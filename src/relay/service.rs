//! Start at login: the service, and holding one relay session.

use std::time::{Duration, Instant};

use serde::Deserialize;

use super::control::Control;
use super::device::{ask_grant, GRANT_POLL_INTERVAL};
use super::http::{request, HttpError};
use super::input::InputOrder;
use super::process::{running_pid, Abort, PidGuard};
use super::state::{set_relay_grants, set_relay_status, STATE_FILE};
use super::switch::{set_auto, state_now, store_path, switch_is_on, SwitchState};
use super::viewer::{heartbeat, send_page_if_new, HEARTBEAT_INTERVAL};
use super::{clock_time, log};
use crate::config::{self, Connection};
use crate::pusher::{self, PusherConnection};

/// The service's autostart entry.
///
/// Its own label, file name and Run value: it sits next to the tray's and not
/// in its place. Both may live on one machine: the tray needs a desktop
/// session, the service does not, and a machine without a bar should still
/// hold its relay.
pub(super) const SERVICE_AUTOSTART: ai_brain_plattform::AutostartEntry =
    ai_brain_plattform::AutostartEntry {
        label: "de.peppermint.ai-brain-leitung",
        file: "ai-brain-leitung",
        name: "AI Brain — Relay",
        comment: "Keeps the relay to AI Brain open while a channel has granted this machine",
        run_value: "ai-brain-leitung",
        args: &["leitung", "dienst"],
    };

pub fn enable_autostart() -> Result<(), String> {
    ai_brain_plattform::autostart::enable(&SERVICE_AUTOSTART)?;

    println!("The service starts from the next login on. To start it right now:");
    println!("  ai-brain-harness relay service &");
    println!();
    println!("The relay then goes on as soon as a channel has granted this machine");
    println!("— and off as soon as the grant is gone. `relay off` switches it off, and it");
    println!("stays that way until you switch it on again.");

    Ok(())
}

pub(super) fn autostart_off() -> Result<(), String> {
    ai_brain_plattform::autostart::disable(&SERVICE_AUTOSTART)
}

/// One word about the switch, for the setup assistant.
///
/// Not `status`, which writes four lines and queries the connection. This is
/// about the one line in a summary, and it should name the reason, not just
/// on/off: "off" reads like "back in a moment", and after a veto it does not
/// come back.
pub fn status_word() -> String {
    match state_now() {
        SwitchState::Manual(until) => format!("on by hand, until {} UTC", clock_time(until)),
        SwitchState::Automatic => "on (automatically, a channel has granted this machine)".into(),
        SwitchState::Veto => "off — switched off until you switch it on".into(),
        SwitchState::Off => "off (no channel has granted this machine)".into(),
    }
}

/// Claims the PID file: one relay per device.
pub(super) fn claim_pid_file() -> Result<PidGuard, String> {
    if let Some(pid) = running_pid().filter(|p| *p != std::process::id()) {
        return Err(format!(
            "A relay is running already (process {pid}). One per device."
        ));
    }

    let path = store_path("leitung.pid")?;
    std::fs::write(&path, format!("{}\n", std::process::id()))
        .map_err(|e| format!("Cannot write {}: {e}", path.display()))?;

    Ok(PidGuard(path))
}

/// Waits, but wakes up at once when someone switches on.
///
/// In one-second steps instead of one long `sleep`: whoever types
/// `leitung an` should not wait up to five minutes for their relay. `true`
/// means "the switch is on now".
pub(super) fn wait_until_on(duration: Duration) -> bool {
    let start = Instant::now();

    while start.elapsed() < duration {
        if switch_is_on() {
            return true;
        }

        std::thread::sleep(Duration::from_secs(1));
    }

    switch_is_on()
}

/// Whether the last grant question went unanswered.
pub(super) static INSTANCE_SILENT: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// The service: starts at login and stays.
///
/// **What it does, and what it deliberately does not.** It holds the relay
/// while the switch is on, and it keeps the `auto` field in line with AI
/// Brain's answer. It decides nothing about permissions: whether an agent may
/// do something, Brain checks on every call against `channel_geraete`. This
/// service only removes the second switch that stood next to the checkbox.
///
/// **Not a systemd service but the autostart mechanism** from
/// `ai-brain-plattform` (XDG `.desktop`, `LaunchAgent`, Run key). The relay
/// belongs in the user session: it talks to this user's imkr server and reads
/// their config directory. A system service would be the wrong scope, and
/// `systemd --user` exists only on Linux.
///
/// **It holds the PID file for its whole lifetime**, also while waiting.
/// Otherwise `leitung an` would start a second process next to it, and two
/// relays on one device send each other end markers. Instead `an` only writes
/// the switch, and this service wakes up.
pub(super) fn service() -> Result<(), String> {
    let _pid_guard = claim_pid_file()?;
    let connection = config::load()?;

    log("Service started.");

    loop {
        // 1 ─ Veto: do not ask, do not open. A switched-off machine should not
        //     fetch answers either; that would be load for an answer it must
        //     not act on.
        if matches!(state_now(), SwitchState::Veto) {
            set_relay_status("abgeschaltet", Some("switched off by hand"));
            wait_until_on(GRANT_POLL_INTERVAL);
            continue;
        }

        // 2 ─ Track the grant. Only the service writes `auto`.
        let grant = track_grant(&connection);

        // 3 ─ On? Then hold. Otherwise wait and ask again.
        if !switch_is_on() {
            set_relay_status("wartet", Some(waiting_reason(grant.as_ref())));

            wait_until_on(GRANT_POLL_INTERVAL);
            continue;
        }

        // A final no (403: ownership or permission missing) ends the service.
        // Running against it would not change the answer, and an autostart
        // without KeepAlive brings it back at the next login.
        hold(&connection)?;
    }
}

/// Asks AI Brain for the grant and writes the answer into `auto`.
fn track_grant(connection: &Connection) -> Option<(bool, Vec<String>)> {
    let grant = ask_grant(connection);
    let before = matches!(state_now(), SwitchState::Automatic);

    match &grant {
        Some((on, channels)) => {
            set_auto(*on);
            set_relay_grants(channels);

            if *on && !before {
                log(&format!(
                    "This machine is granted: {} — the relay goes on automatically.",
                    if channels.is_empty() {
                        "yes".to_string()
                    } else {
                        channels.join(", ")
                    }
                ));
            }
        }
        // No answer does not mean "no": `auto` stays as it was. A network
        // outage should not hang up a relay that was rightly up.
        //
        // Only the FIRST outage and the recovery are logged, not every
        // attempt (the same pattern as for the heartbeat and the bundler's
        // Brain outages). The same line every five minutes makes the log
        // unreadable exactly when you search it for a real event.
        None => {
            if !INSTANCE_SILENT.swap(true, std::sync::atomic::Ordering::Relaxed) {
                log("No answer about the grant — the switch stays as it is.");
            }
        }
    }

    if grant.is_some() && INSTANCE_SILENT.swap(false, std::sync::atomic::Ordering::Relaxed) {
        log("AI Brain answers again.");
    }

    grant
}

/// Why the service waits instead of holding the relay.
fn waiting_reason(grant: Option<&(bool, Vec<String>)>) -> &'static str {
    match grant {
        Some((false, _)) => "no channel has granted this machine",
        Some((true, _)) => "the switch is off",
        None => "AI Brain does not answer",
    }
}

pub(super) fn run() -> Result<(), String> {
    if !switch_is_on() {
        return Err(
            "The relay is switched off. Switch it on: ai-brain-harness relay on [--duration 30m]"
                .to_string(),
        );
    }

    let _pid_guard = claim_pid_file()?;
    let connection = config::load()?;

    hold(&connection)
}

/// Holds the relay until the switch drops or Brain refuses for good.
///
/// Assumes the PID file is already claimed; [`run`] and [`service`] take
/// care of that, and only they.
pub(super) fn hold(connection: &Connection) -> Result<(), String> {
    set_relay_status("verbindet", None);

    let mut control = Control::new(connection.clone());
    let mut pause = 1;

    let result = loop {
        if !switch_is_on() {
            log("Switch off or expired — hanging up.");
            break Ok(());
        }

        match run_session(connection, &mut control, &mut pause) {
            Ok(()) => {
                log("Switch off or expired — hanging up.");
                break Ok(());
            }
            Err(Abort::Fatal(reason)) => {
                log(&reason);
                set_relay_status("aufgelegt", Some(&reason));
                break Err(reason);
            }
            Err(Abort::Retry(reason)) => {
                log(&format!("{reason} — retrying in {pause} s."));
                set_relay_status("getrennt", Some(&reason));

                // In one-second steps so switching off takes effect at once,
                // also during the pause.
                for _ in 0..pause {
                    if !switch_is_on() {
                        break;
                    }
                    std::thread::sleep(Duration::from_secs(1));
                }

                pause = (pause * 2).min(30);
            }
        }
    };

    control.end_all();

    // A final hang-up stays so the tray shows the reason; switching off
    // cleans up.
    if result.is_ok() {
        let _ = std::fs::remove_file(store_path(STATE_FILE)?);
    }

    result
}

/// One connection from setup to drop. `Ok` means: the switch dropped.
pub(super) fn run_session(c: &Connection, st: &mut Control, pause: &mut u64) -> Result<(), Abort> {
    let (conn, channel) = connect(c)?;

    log(&format!(
        "connected, listening on {}",
        channel.input_channel
    ));
    set_relay_status("verbunden", None);
    *pause = 1;

    {
        let c = c.clone();
        let e = st.fatal.clone();
        std::thread::spawn(move || send_page_if_new(&c, &e));
    }

    listen(c, st, conn, &channel.input_channel)
}

/// Asks Brain for the channel, opens the socket and subscribes to the input
/// channel with Brain's signature.
fn connect(c: &Connection) -> Result<(PusherConnection, ChannelInfo), Abort> {
    let raw = request(c, "GET", "geraete/kanal", None).map_err(HttpError::into_abort)?;
    let channel: ChannelInfo = serde_json::from_str(&raw)
        .map_err(|e| Abort::Retry(format!("Cannot read the channel info: {e}")))?;

    let mut conn = PusherConnection::open(&pusher::url(
        &channel.scheme,
        &channel.host,
        channel.port,
        &channel.app_key,
    ))
    .map_err(Abort::Retry)?;

    let signature = request(
        c,
        "POST",
        "geraete/kanal/auth",
        Some(
            &serde_json::json!({
                "socket_id": conn.socket_id,
                "channel_name": channel.input_channel,
            })
            .to_string(),
        ),
    )
    .map_err(HttpError::into_abort)?;

    let auth = serde_json::from_str::<serde_json::Value>(&signature)
        .ok()
        .and_then(|v| v.get("auth").and_then(|a| a.as_str()).map(str::to_string))
        .ok_or_else(|| Abort::Retry("Signature answer without auth.".to_string()))?;

    conn.subscribe(&channel.input_channel, &auth)
        .map_err(Abort::Retry)?;

    Ok((conn, channel))
}

/// The read loop of an open connection: switch, heartbeat, fatal errors,
/// held-back inputs, then the next frame.
fn listen(
    c: &Connection,
    st: &mut Control,
    mut conn: PusherConnection,
    input_channel: &str,
) -> Result<(), Abort> {
    // New per connection: after a reconnect the other side may count on
    // differently, and an old buffer would then hold on to events.
    let mut order = InputOrder::new();
    let mut last_beat: Option<Instant> = None;

    loop {
        if !switch_is_on() {
            st.end_all();
            conn.close();
            return Ok(());
        }

        beat_if_due(c, st, &mut last_beat);

        st.clean_up();

        if let Some(reason) = st.fatal.lock().ok().and_then(|mut g| g.take()) {
            st.end_all();
            conn.close();
            return Err(Abort::Fatal(reason));
        }

        for data in order.tick(Instant::now()) {
            st.process(&data);
        }

        match conn.next_frame() {
            Ok(Some(frame))
                if frame.event == "geraet.eingabe"
                    && frame.channel.as_deref() == Some(input_channel) =>
            {
                for data in order.arrive(frame.data, Instant::now()) {
                    st.process(&data);
                }
            }
            // Only name and channel, never the payload: an event that arrives
            // here and silently fizzles would otherwise look like one that
            // never came.
            Ok(Some(frame)) => log(&format!(
                "unexpected event “{}” on {} — ignored",
                frame.event,
                frame.channel.as_deref().unwrap_or("(no channel)")
            )),
            Ok(None) => {}
            Err(reason) => return Err(Abort::Retry(reason)),
        }
    }
}

/// Sends a heartbeat in the background once the interval has passed.
fn beat_if_due(c: &Connection, st: &Control, last_beat: &mut Option<Instant>) {
    if last_beat.is_none_or(|t| t.elapsed() >= HEARTBEAT_INTERVAL) {
        let first = last_beat.is_none();
        *last_beat = Some(Instant::now());
        let c = c.clone();
        let e = st.fatal.clone();
        std::thread::spawn(move || heartbeat(&c, &e, first));
    }
}

#[derive(Deserialize)]
pub(super) struct ChannelInfo {
    app_key: String,
    host: String,
    port: u16,
    scheme: String,
    #[serde(rename = "kanal_eingabe")]
    input_channel: String,
    #[expect(
        dead_code,
        reason = "never read: a required key, so a reply without it is refused as before"
    )]
    #[serde(rename = "kanal_ausgabe")]
    output_channel: String,
}
