//! The `leitung` subcommands and what `status` reports about the relay.

use std::time::{Duration, Instant};

use serde::Serialize;

use super::dienst::{autostart_ein, autostart_off, run, service};
use super::geraet::access_name;
use super::http::{api_url, reason};
use super::prozess::{relay_alive, running_pid, spawn_detached, terminate};
use super::schalter::{
    change_switch, manual_until, parse_duration, state_now, store_path, switch_is_on, SwitchState,
};
use super::zustand::{RelayState, STATE_FILE};
use super::{clock_time, now, DEFAULT_DURATION, HELP};
use crate::config::{self, Connection};
use crate::mcp;

pub fn verwalten(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("an") => switch_on(&args[1..]),
        Some("aus") => switch_off(),
        Some("status") | None if args.get(1).map(String::as_str) == Some("--json") => {
            println!("{}", status_json()?);
            Ok(())
        }
        Some("status") | None => status(),
        Some("laufen") => run(),
        Some("dienst") => service(),
        Some("autostart") => autostart_ein(),
        Some("kein-autostart") => autostart_off(),
        Some("--help" | "-h" | "help") => {
            print!("{HELP}");
            Ok(())
        }
        Some(other) => Err(format!("Unknown: relay {other}\n\n{HELP}")),
    }
}

pub(super) fn switch_on(args: &[String]) -> Result<(), String> {
    let mut duration = DEFAULT_DURATION;
    let mut i = 0;

    while i < args.len() {
        match args[i].as_str() {
            "--dauer" => {
                let value = args
                    .get(i + 1)
                    .ok_or("--duration needs a value, e.g. 30m.")?;
                duration = parse_duration(value)?;
                i += 2;
            }
            other => return Err(format!("Unknown: {other}\n\n{HELP}")),
        }
    }

    // Before the switch: without a connection there would only be a switch
    // that is on and does nothing.
    config::load()?;

    let until = now() + duration;

    // The veto withdraws switching on; that is what it is for. "On" is the
    // action that lifts an "off", and only it.
    change_switch(|s| {
        s.until = until;
        s.veto = false;
    })?;

    if let Some(pid) = running_pid() {
        println!(
            "The relay is running already (process {pid}), now on until {} UTC.",
            clock_time(until)
        );
        return Ok(());
    }

    let pid = spawn_detached()?;

    println!("Relay on until {} UTC (process {pid}).", clock_time(until));
    println!("Log: {}", store_path("leitung.log")?.display());

    Ok(())
}

/// Hang up, UNTIL THE NEXT SWITCH-ON.
///
/// **The file is not deleted but gets a veto.** Deleting used to be right:
/// without a file the relay was off, full stop. Since there is an automatic
/// relay, deleting would be a trap: the service asks AI Brain, sees the grant,
/// writes `auto` and would be back within a minute. The human would have
/// switched off and watched it come back on by itself.
///
/// So the veto has no expiry, and `leitung an` is the only thing that lifts
/// it. See the table at [`switch_state`].
///
/// ## Why this no longer kills blindly
///
/// This function used to wait eight seconds for the process behind
/// `leitung.pid` to **end**, and then sent it SIGTERM. That was right while the
/// process was a single relay: when the switch drops, it hangs up and is done.
///
/// Since the automatic relay exists, the **service** holds the PID file for
/// its whole lifetime, on purpose, so `leitung an` does not start a second
/// process next to it (see [`service`]). It does not exit on a veto, it hangs
/// up and waits. So after eight seconds exactly the service the user had
/// started at login got shot:
///
/// ```text
/// The relay is off (process 3444922 did not respond and was stopped).
/// ```
///
/// After that no service ran until the next login, and autostart had no
/// effect for that session. The veto only "held" because nobody was left who
/// could have broken it.
///
/// **So the question is no longer "who are you" but "is a connection still
/// up".** That is a measurement, not an assumption about the role: the state
/// file says what the holder is doing right now. If no connection is open
/// there, there is nothing to hang up; this command ends and the holder lives
/// on.
///
/// The kill stays as a last resort for the case it was always meant for: a
/// connection is up and the holder does not respond. Without a state file the
/// old way applies: about a holder that says nothing about itself we know
/// nothing, and assuming an open relay is "probably closed already" would be
/// the wrong guess.
pub(super) fn switch_off() -> Result<(), String> {
    change_switch(|s| {
        s.until = 0;
        s.veto = true;
    })?;

    let Some(pid) = running_pid() else {
        println!("The relay is off — and stays off until you switch it on.");
        return Ok(());
    };

    let relay_state = relay_state_from_file();

    // Nobody has a connection open: the normal case on a machine with a
    // service and no grant. Nothing to end, nothing to wait for.
    if let Some(l) = &relay_state {
        if !connection_open(&l.state) {
            println!("The relay is off — and stays off until you switch it on.");
            println!("There was no connection; process {pid} keeps running.");

            return Ok(());
        }
    }

    // Let the relay hang up by itself first: it sees the switch drop within a
    // second, ends the tap and sends the end marker. A kill would cut that
    // off, and the browser would see a terminal that freezes.
    let start = Instant::now();

    while start.elapsed() < Duration::from_secs(8) {
        if !relay_alive(pid) {
            println!("The relay is off, connection ended — and stays off until you switch it on.");
            return Ok(());
        }

        // Hung up but still there: the service. That is the wanted outcome,
        // not the exception; it accepts a later `leitung an` without a new
        // login.
        if relay_state.is_some()
            && relay_state_from_file().is_some_and(|l| !connection_open(&l.state))
        {
            println!("The relay is off, hung up — and stays off until you switch it on.");
            println!("Process {pid} keeps running and will accept a later “on”.");

            return Ok(());
        }

        std::thread::sleep(Duration::from_millis(200));
    }

    terminate(pid);
    let _ = std::fs::remove_file(store_path("leitung.pid")?);

    println!("The relay is off (process {pid} did not respond and was stopped).");

    Ok(())
}

/// Is there still a connection behind this state that should be hung up?
///
/// `getrennt` counts: it means "the connection is gone, I am retrying"; a
/// holder in this state reconnects right away, and that is exactly what a
/// veto must prevent. `wartet` and `abgeschaltet` are the service's states
/// without a relay, `aufgelegt` is the final end.
///
/// Pure, so the list can be tested without process and file.
pub(super) fn connection_open(state: &str) -> bool {
    matches!(state, "verbindet" | "verbunden" | "getrennt")
}

/// Reads the state file without judging it.
///
/// `None` means "no file or no readable file", which is different from "no
/// connection open". See [`switch_off`]: without information the old, careful way
/// applies.
pub(super) fn relay_state_from_file() -> Option<RelayState> {
    let raw = std::fs::read_to_string(store_path(STATE_FILE).ok()?).ok()?;

    serde_json::from_str::<RelayState>(&raw).ok()
}

pub(super) fn status() -> Result<(), String> {
    // The connection first, then the relay: whoever reads "switch: off"
    // should not think the machine is attached to no instance.
    match connection_summary() {
        Some(v) => println!("Connection: {} ({})", v.instance, v.device),
        None => println!("Connection: not connected — `ai-brain-harness connect`"),
    }

    match state_now() {
        SwitchState::Manual(until) => {
            println!("Switch    : on by hand, until {} UTC", clock_time(until));
        }
        SwitchState::Automatic => {
            println!("Switch    : on automatically (a channel has granted this machine)");
        }
        SwitchState::Veto => {
            println!("Switch    : off — switched off until you switch it on again");
        }
        SwitchState::Off => println!("Switch    : off"),
    }

    match running_pid() {
        Some(pid) => println!("Process   : running ({pid})"),
        None if switch_is_on() => {
            println!("Process   : not running — switch on, but hung up; reason in the log");
        }
        None => println!("Process   : not running"),
    }

    println!("Log       : {}", store_path("leitung.log")?.display());

    Ok(())
}

/// The same as `status`, for programs; the tray reads it.
///
/// `lage` comes from `leitung-zustand.json` and only counts while the process
/// lives, or when it hung up for good, so the reason stays visible. What a
/// crashed process left behind does not count.
pub(super) fn status_json() -> Result<String, String> {
    let process = running_pid();
    let relay_state = relay_state_from_file().filter(|l| state_counts(l, process.is_some()));

    let state = state_now();

    Ok(serde_json::json!({
        // `an` stays the question "is the switch on" and now includes the
        // automatic relay too. An older tray shows the right thing without
        // knowing about `grund`.
        "an": state.is_on(),
        // Only the MANUAL switch has a "bis". The automatic relay has a
        // condition, and an invented expiry next to it would be a number
        // nobody could rely on.
        "bis": manual_until(),
        // Additive: `aus`, `abgeschaltet`, `von Hand` or `automatisch`. A
        // switch that turns on by itself needs a word for it.
        "grund": state.word(),
        "prozess": process,
        "lage": relay_state,
        "protokoll": store_path("leitung.log")?,
        // Additive: an older tray does not read the field and stays intact, a
        // newer one sees from `null` that this machine has no access.
        "verbindung": connection_summary(),
    })
    .to_string())
}

/// What `status` takes into its answer about the relay.
///
/// The same values as `leitung status --json`, only without log path and
/// connection; `status` shows those next to it already. Its own type instead
/// of `serde_json::json!` so the fields are named in one place.
#[derive(Serialize)]
pub struct RelaySummary {
    #[serde(rename = "an")]
    pub on: bool,
    #[serde(rename = "grund")]
    pub reason: &'static str,
    #[serde(rename = "bis", skip_serializing_if = "Option::is_none")]
    pub until: Option<i64>,
    #[serde(rename = "prozess", skip_serializing_if = "Option::is_none")]
    pub process: Option<u32>,
    #[serde(rename = "lage", skip_serializing_if = "Option::is_none")]
    pub relay_state: Option<RelayState>,
}

/// The relay's state, without a single request to the instance.
///
/// Everything here comes from files on this machine. Changing that makes
/// `status` expensive, and `status` is read every 30 seconds.
pub fn summary() -> RelaySummary {
    let process = running_pid();
    let state = state_now();

    RelaySummary {
        on: state.is_on(),
        reason: state.word(),
        until: manual_until(),
        process,
        relay_state: relay_state_from_file().filter(|l| state_counts(l, process.is_some())),
    }
}

/// Does the instance answer this device access right now?
///
/// Three answers, not two: an access the instance refuses is something else
/// than an instance that does not answer. Showing both as "not connected"
/// sends the reader the wrong way.
pub enum Reachability {
    /// The instance answered an authenticated call.
    Yes,
    /// The instance is there and says no: access revoked or blocked.
    SignedOut(String),
    /// No network, timeout, proxy, restart.
    Unreachable(String),
}

/// One short authenticated call to the instance, nothing more.
///
/// `GET geraete/ich` is the cheapest authenticated answer there is: the relay
/// asks it every five minutes anyway, and it answers with the own device
/// record instead of a list.
///
/// **The token comes from the store; none is refreshed on the side.** A
/// fetcher minting a token every 30 seconds costs the instance 120 mints per
/// hour at half a second each. So `access_token` stores it with its full
/// lifetime; it is minted at most once an hour, and only when none is valid.
///
/// **Not through `request_with_timeout`.** That would discard and re-mint on 401:
/// right for a command that should get something done, wrong for a
/// measurement, which should say what is and not help along. And a `TokenFehler::Sonst`
/// with the sentence in it could not tell "signed out" from "not reachable".
pub fn reachability(c: &Connection, timeout: Duration) -> Reachability {
    let token = match mcp::access_token_typisiert(c) {
        Ok(t) => t,
        Err(mcp::TokenFehler::Abgewiesen(m)) => return Reachability::SignedOut(m),
        Err(mcp::TokenFehler::Sonst(m)) => return Reachability::Unreachable(m),
    };

    match ureq::get(&api_url(c, "geraete/ich"))
        .timeout(timeout)
        .set("Accept", "application/json")
        .set("Authorization", &format!("Bearer {token}"))
        .call()
    {
        Ok(_) => Reachability::Yes,
        // 401 here means the stored token is no longer valid. It is dropped so
        // the next call does not take the same dead token, but it is not
        // replaced here.
        Err(ureq::Error::Status(401, _)) => {
            mcp::token_verwerfen();
            Reachability::SignedOut("The instance refused the login (401).".to_string())
        }
        Err(ureq::Error::Status(403, a)) => Reachability::SignedOut(reason(a)),
        Err(ureq::Error::Status(code, a)) => {
            Reachability::Unreachable(format!("geraete/ich: {code} {}", reason(a)))
        }
        Err(e) => Reachability::Unreachable(format!("geraete/ich: {e}")),
    }
}

pub(super) fn state_counts(relay_state: &RelayState, relay_alive: bool) -> bool {
    relay_alive || relay_state.state == "aufgelegt"
}

/// What the tray needs to know about the connection, and nothing beyond.
///
/// Neither client secret nor token endpoint: this ends up in a menu that
/// anyone sitting at the machine can see.
#[derive(Serialize)]
pub struct ConnectionSummary {
    #[serde(rename = "instanz")]
    pub instance: String,
    #[serde(rename = "geraet")]
    pub device: String,
    #[serde(rename = "basis")]
    pub base: String,
}

/// The stored connection, or `None` if this machine has none.
///
/// ## This is the access, not the reachability
///
/// "Connected" here means: there is a device access to an instance. Whether
/// the instance answers this second is NOT here, on purpose: the tray reads
/// this status every two seconds, and an HTTP request at that rate would be
/// constant load on Brain for an answer nobody needs that often.
///
/// The relay itself reports reachability while it runs: `lage` then says
/// `verbunden` or names the reason. So the tray shows both side by side
/// instead of one number mixing them.
///
/// **Whoever wants to "unify" this, read the interval first.** The real
/// measurement lives in `ai-brain-harness status [--json]`, see
/// [`crate::stand`] and [`reachability`]. It is there and not here because
/// `status` is read every **30** seconds (imkr plugin) and this command every
/// **two** (tray). The same request every two seconds would be fifteen times
/// the load for an answer that does not change that fast.
pub(super) fn connection_summary() -> Option<ConnectionSummary> {
    let c = config::load().ok()?;
    let device = access_name(&c);

    Some(ConnectionSummary {
        instance: c.instance_name,
        device,
        base: c.base_url,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_counts_only_with_process_except_hung_up() {
        let relay_state = |state: &str| RelayState {
            state: state.to_string(),
            ..RelayState::default()
        };
        assert!(state_counts(&relay_state("verbunden"), true));
        assert!(!state_counts(&relay_state("verbunden"), false));
        assert!(state_counts(&relay_state("aufgelegt"), false));

        let json = serde_json::to_string(&relay_state("verbunden")).unwrap();
        assert!(!json.contains("grund") && !json.contains("pane"));
    }

    /// How `leitung aus` recognises that there is nothing to end.
    ///
    /// The list decides whether a process gets SIGTERM. So it is pinned, in
    /// both directions: a state wrongly counted as "open" costs the service
    /// (exactly the bug that happened here once); one wrongly counted as
    /// "closed" would leave a relay up that someone switched off.
    #[test]
    fn only_an_open_connection_is_open() {
        // Open: here there really is something to hang up.
        assert!(connection_open("verbindet"));
        assert!(connection_open("verbunden"));
        // "getrennt" means "gone, I am retrying": the holder reconnects right
        // away, and that is exactly what the veto should prevent.
        assert!(connection_open("getrennt"));

        // The service's states WITHOUT a relay. It used to get shot for these
        // after eight seconds.
        assert!(!connection_open("wartet"));
        assert!(!connection_open("abgeschaltet"));
        // Hung up for good (e.g. 403).
        assert!(!connection_open("aufgelegt"));

        // What we do not know is not "open"; but without a state file the
        // old, careful way applies. See `switch_off`.
        assert!(!connection_open(""));
        assert!(!connection_open("anything"));
    }
}
