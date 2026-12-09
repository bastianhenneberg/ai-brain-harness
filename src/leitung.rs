//! The live relay to AI Brain.
//!
//! **What it does.** The machine opens an OUTGOING WebSocket connection to
//! Reverb, listens on its own input channel and passes an imkr pane through:
//! what the pane shows goes to AI Brain as bundled output via POST, what is
//! typed in the browser comes back as `geraet.eingabe`. Brain never calls
//! anything on the machine (the same direction of trust as for jobs), and only
//! that way does it work behind NAT.
//!
//! ```text
//! imkr tap PANE --max 40000            Brain (/api/v1/geraete/…)        Reverb
//!   screen/out/gap/exit  ──▶ bundler ──▶ POST ausgabe  ──▶ broadcast ──▶ browser
//!   stdin {"input"|"screen"} ◀─────────────────────────── geraet.eingabe ◀─┘
//! ```
//!
//! ## The switch is local, OFF by default, and expires
//!
//! Without a valid switch not even the channel is requested. The switch is a
//! file with an expiry (`leitung.json`, `{"bis": <unix>}`); if it is missing,
//! unreadable, expired, or its expiry lies further ahead than the maximum
//! duration, it counts as OFF. The same stance as for permissions in
//! `rechner.rs`: what is not explicitly allowed is not allowed.
//!
//! The relay checks the switch continuously (every read tick, 100 ms) and
//! hangs up **by itself** when it drops. An expiry enforced only by the other
//! side is none: if the other side fails, the terminal would stay open.
//!
//! ## What the relay deliberately does NOT do
//!
//! * **No other machines.** A pane is called `session/number`. An address with
//!   a machine name (`server:api/1`) would make imkr reach beyond this machine,
//!   and owning this device is no permission for that one. Such addresses are
//!   refused.
//! * **No keystrokes in the log.** Passwords are typed on this account too; a
//!   recording in the log would be one nobody ordered. For the same reason a
//!   command's text is not logged, only its job.
//! * **One pane per device.** An event for another pane ends the old one. The
//!   browser would see two simultaneous taps mixed up.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use base64::Engine;
use serde::{Deserialize, Serialize};

use crate::config::{self, Connection};
use crate::imkr::{self, PaneZustand};
use crate::mcp;
use crate::pusher::{self, Verbindung};

/// The most a whole output payload may weigh (`BLOCK_GRENZE_BYTES` in Brain).
/// Above that Brain answers 422.
pub const BLOCK_LIMIT: usize = 60_000;

/// At most this many raw bytes go into one block.
///
/// Each block picks the shorter form of `text` and `b64`, so the encoded part
/// weighs at most as much as base64: 40 000 · 4/3 ≈ 53 334 bytes. The rest up
/// to 60 000 is room for pane, seq and size. A test pins the arithmetic.
const RAW_BLOCK: usize = 40_000;

/// The most `imkr tap` delivers at once before it reports a gap.
const TAP_MAX: &str = "40000";

/// The most command output that goes back.
const RESULT_LIMIT: usize = 16 * 1024;

/// The relay cannot be switched on for longer than this at once.
const MAX_DURATION: i64 = 8 * 3600;
const DEFAULT_DURATION: i64 = 30 * 60;

const HTTP_TIMEOUT: Duration = Duration::from_secs(15);

/// From this size on the log starts fresh at the next start (the old one stays
/// as `leitung.log.1`).
const LOG_ROTATE_SIZE: u64 = 1024 * 1024;

/// Default and ceiling of a command timeout, as for `rechner-befehl`.
const COMMAND_TIMEOUT_DEFAULT: u64 = 60;
const COMMAND_TIMEOUT_MAX: u64 = 600;

const HELP: &str = "\
Live relay to AI Brain: show and control an imkr pane in the browser.

Usage:
  ai-brain-harness relay on [--duration 30m]  switch on (at most 8h; s, m or h)
  ai-brain-harness relay off                  switch off and hang up
  ai-brain-harness relay status [--json]      show the switch and the connection
  ai-brain-harness relay run                  hold the relay in the foreground
  ai-brain-harness relay service              hold it and switch on/off by itself
  ai-brain-harness relay autostart            start the service at login
  ai-brain-harness relay no-autostart         undo that

The service switches the relay on by itself as soon as a channel has granted
this machine in AI Brain — and off again as soon as the grant is gone.
Without a grant it stays off.

`relay off` and the checkbox in the tray menu take precedence: it stays off
until you switch it on again, not just until the next heartbeat.

Switched on by hand it lasts at most 8 h; the automatic relay has no time
limit, but a condition. AI Brain decides which pane is shown —
but only panes on this machine.
";

// ---------------------------------------------------------------------------
// The switch
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
struct SwitchFile {
    /// Switched on by hand, until this time. 0 means: not.
    #[serde(rename = "bis", default)]
    until: i64,
    /// On automatically while a channel has granted this machine. Only the
    /// service sets and clears it, after asking AI Brain. No expiry: the
    /// condition is the grant.
    #[serde(default)]
    auto: bool,
    /// The human switched off. Holds until the next switch-on.
    #[serde(default)]
    veto: bool,
}

/// Why the relay is on or off.
///
/// **The order IS the rule**, so it lives in one pure function and not spread
/// over three `if`s in three places (see [`switch_state`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwitchState {
    /// Nobody switched on.
    Off,
    /// The human switched off, and it stays that way until they switch on
    /// again. Not until the next heartbeat.
    Veto,
    /// By hand, until this time (at most 8 h).
    Manual(i64),
    /// Automatic, because a grant exists.
    Automatic,
}

impl SwitchState {
    pub fn is_on(self) -> bool {
        matches!(self, SwitchState::Manual(_) | SwitchState::Automatic)
    }

    /// One word for human and tray.
    pub fn word(self) -> &'static str {
        match self {
            SwitchState::Off => "aus",
            SwitchState::Veto => "abgeschaltet",
            SwitchState::Manual(_) => "von Hand",
            SwitchState::Automatic => "automatisch",
        }
    }
}

/// The precedence rule, as one function.
///
/// | `veto` | `bis` valid | `auto` | result |
/// |---|---|---|---|
/// | yes | — | — | [`SwitchState::Veto`]: OFF |
/// | no | yes | — | [`SwitchState::Manual`]: ON |
/// | no | no | yes | [`SwitchState::Automatic`]: ON |
/// | no | no | no | [`SwitchState::Off`] |
///
/// **The veto comes first, and it has no expiry.** It is written by
/// `leitung aus`, by the "Live relay" checkbox in the tray menu, and by a
/// **left click** on the icon, which does the same as the checkbox. If it were
/// only a cleared `auto`, the next answer from AI Brain would set it again
/// within a minute; a switch that resets itself is no switch. And a veto with
/// an expiry would come back on when nobody is looking; whoever wants to share
/// again switches on, and that is one click.
///
/// **The manual switch keeps its maximum duration**, the automatic relay has
/// none. The cap exists because nobody remembers to switch off; a condition
/// re-read every minute does that strictly better, and it hangs on the owner
/// in AI Brain's form instead of on whoever last sat at the machine. A `bis`
/// beyond the maximum counts as unset: nobody wrote it through `leitung an`,
/// and a file extended by hand is exactly what the cap protects against.
///
/// Pure, so the rule can be tested without clock and file system: one test
/// per table row.
pub fn switch_state(raw: Option<&str>, now: i64) -> SwitchState {
    let Some(raw) = raw else {
        return SwitchState::Off;
    };

    // Unreadable is OFF, not ON: a half-written or foreign file is no
    // switch-on command.
    let Ok(switch) = serde_json::from_str::<SwitchFile>(raw) else {
        return SwitchState::Off;
    };

    if switch.veto {
        return SwitchState::Veto;
    }

    if switch.until > now && switch.until <= now + MAX_DURATION {
        return SwitchState::Manual(switch.until);
    }

    if switch.auto {
        return SwitchState::Automatic;
    }

    SwitchState::Off
}

fn store_path(name: &str) -> Result<PathBuf, String> {
    Ok(config::config_dir()?.join(name))
}

fn switch_raw() -> Option<String> {
    store_path("leitung.json")
        .ok()
        .and_then(|p| std::fs::read_to_string(p).ok())
}

fn state_now() -> SwitchState {
    switch_state(switch_raw().as_deref(), now())
}

/// Until when the MANUAL switch holds. The automatic relay has no "until".
fn manual_until() -> Option<i64> {
    match state_now() {
        SwitchState::Manual(until) => Some(until),
        _ => None,
    }
}

fn switch_is_on() -> bool {
    state_now().is_on()
}

/// Changes the switch file without losing the other fields.
///
/// Read-modify-write, not a rewrite: `an`, `aus` and the service each touch a
/// different field. Overwriting the file would silently delete the human's
/// veto or the service's answer.
fn change_switch(f: impl FnOnce(&mut SwitchFile)) -> Result<SwitchFile, String> {
    let mut switch = switch_raw()
        .and_then(|raw| serde_json::from_str::<SwitchFile>(&raw).ok())
        .unwrap_or_default();

    f(&mut switch);

    let path = store_path("leitung.json")?;

    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
    }

    // Always write all three fields, even empty ones: an older harness
    // requires `bis` and could not cope with a file without it; it would read
    // it as "unreadable" and so as OFF. That is the right outcome, but only if
    // it can read the file at all.
    std::fs::write(&path, serde_json::to_string(&switch).unwrap_or_default())
        .map_err(|e| format!("Cannot write {}: {e}", path.display()))?;

    Ok(switch)
}

/// The service says whether a grant exists. It does not touch `bis` and `veto`.
fn set_auto(on: bool) {
    if let Ok(raw) = switch_raw().ok_or(()) {
        // Write nothing if nothing changes: the file lives in the config
        // directory, and one write per minute for a value that rarely changes
        // is just wear.
        if serde_json::from_str::<SwitchFile>(&raw).is_ok_and(|s| s.auto == on) {
            return;
        }
    }

    if let Err(reason) = change_switch(|s| s.auto = on) {
        log(&format!("Cannot write the switch: {reason}"));
    }
}

/// Reads a duration: `90s`, `30m`, `2h`; a bare number is minutes.
pub fn parse_duration(text: &str) -> Result<i64, String> {
    let text = text.trim();
    let (number, factor) = match text.chars().last() {
        Some('s') => (&text[..text.len() - 1], 1),
        Some('m') => (&text[..text.len() - 1], 60),
        Some('h') => (&text[..text.len() - 1], 3600),
        _ => (text, 60),
    };

    let seconds = number
        .parse::<i64>()
        .ok()
        .filter(|z| *z > 0)
        .map(|z| z * factor)
        .ok_or_else(|| format!("“{text}” is not a duration (e.g. 30m, 2h, 90s)."))?;

    if seconds > MAX_DURATION {
        return Err(format!(
            "At most {} hours at a time — switch it on again after that.",
            MAX_DURATION / 3600
        ));
    }

    Ok(seconds)
}

// ---------------------------------------------------------------------------
// Subcommands
// ---------------------------------------------------------------------------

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

fn switch_on(args: &[String]) -> Result<(), String> {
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
fn switch_off() -> Result<(), String> {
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
fn connection_open(state: &str) -> bool {
    matches!(state, "verbindet" | "verbunden" | "getrennt")
}

/// Reads the state file without judging it.
///
/// `None` means "no file or no readable file", which is different from "no
/// connection open". See [`switch_off`]: without information the old, careful way
/// applies.
fn relay_state_from_file() -> Option<RelayState> {
    let raw = std::fs::read_to_string(store_path(STATE_FILE).ok()?).ok()?;

    serde_json::from_str::<RelayState>(&raw).ok()
}

fn status() -> Result<(), String> {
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
fn status_json() -> Result<String, String> {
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

fn state_counts(relay_state: &RelayState, relay_alive: bool) -> bool {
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
fn connection_summary() -> Option<ConnectionSummary> {
    let c = config::load().ok()?;
    let device = access_name(&c);

    Some(ConnectionSummary {
        instance: c.instance_name,
        device,
        base: c.base_url,
    })
}

// ---------------------------------------------------------------------------
// What this device access is called
// ---------------------------------------------------------------------------

/// Where the name AI Brain keeps for this access is stored.
const DEVICE_FILE: &str = "geraet.json";

/// How long a copy holds before asking again.
///
/// Six hours: renaming is rare, and the name shows in a menu, not on an
/// invoice. Asking more often would be load without value, less often a
/// display that lies for half a day.
const DEVICE_NAME_TTL: i64 = 6 * 3600;

/// The timeout for exactly this question: short, see `request_with_timeout`.
const DEVICE_HTTP_TIMEOUT: Duration = Duration::from_secs(4);

#[derive(Serialize, Deserialize)]
struct DeviceNameCopy {
    name: String,
    /// Which access the name belongs to. Without it, after a `disconnect` and
    /// a new `connect` the OLD access's name would stay.
    client_id: String,
    /// When we last asked (Unix seconds), not when an answer came: a failure
    /// should start the period too, otherwise every call asks again and waits.
    #[serde(rename = "gefragt")]
    asked_at: i64,
}

/// The device access's name as AI Brain keeps it.
///
/// ## Why not simply `connection.device_name`
///
/// That is a **copy from pairing day**. Renaming the access later under "My
/// devices" does not change it. It was reported from the tray: it said
/// `Device omarchy (linux x86_64)`, the hostname, and because two machines are
/// both called `omarchy`, the display was right and still useless.
///
/// We ask at most every six hours, and the timestamp is written BEFORE the
/// request: an instance that does not answer then costs four seconds once,
/// not on every call.
fn access_name(c: &Connection) -> String {
    let copy = store_path(DEVICE_FILE)
        .ok()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|raw| serde_json::from_str::<DeviceNameCopy>(&raw).ok())
        .filter(|a| a.client_id == c.client_id);

    if let Some(a) = &copy {
        if a.asked_at + DEVICE_NAME_TTL > now() {
            return a.name.clone();
        }
    }

    // What we show until the answer: the old copy, else the name from
    // pairing. Never an empty slot: "no name" is no answer.
    let previous = copy.map_or_else(|| c.device_name.clone(), |a| a.name);

    remember_device_name(c, &previous);

    match ask_device_name(c) {
        Some(new) if new != previous => {
            remember_device_name(c, &new);
            new
        }
        _ => previous,
    }
}

fn remember_device_name(c: &Connection, name: &str) {
    let Ok(path) = store_path(DEVICE_FILE) else {
        return;
    };

    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }

    let copy = DeviceNameCopy {
        name: name.to_string(),
        client_id: c.client_id.clone(),
        asked_at: now(),
    };

    let _ = std::fs::write(&path, serde_json::to_string(&copy).unwrap_or_default());
}

/// How long the service sleeps between two grant questions.
///
/// Five minutes, not one: a checkbox is rarely set, and whoever sets it waits
/// a few seconds at the browser anyway. One minute is the heartbeat interval,
/// but that applies to a relay that is UP, where the request runs anyway.
/// This is about a machine that waits, and it should not knock on an instance
/// every minute.
const GRANT_POLL_INTERVAL: Duration = Duration::from_mins(5);

/// Is there a grant, and from whom? One call for both. `None` means "no
/// answer".
///
/// **And "no answer" is not "yes".** No network, an instance without the field
/// (older version), a broken answer: in all three cases the automatic relay
/// does not open. Fail-closed is the right direction here, unlike for "is the
/// machine alive?" (`GeraeteHerzschlag` on the Brain side): there the missing
/// knowledge was OURS and would have blocked a command someone sent
/// explicitly. Here nobody asked for anything; the relay opens only BECAUSE a
/// checkbox says so, and without word about the checkbox there is no reason.
///
/// Switching on by hand keeps working regardless.
///
/// One call, not two (one for the yes, one for the names): two requests for
/// one answer are not just double load, they can also contradict each other
/// if a checkbox drops between them.
fn ask_grant(c: &Connection) -> Option<(bool, Vec<String>)> {
    let text = request_with_timeout(c, "GET", "geraete/ich", None, DEVICE_HTTP_TIMEOUT).ok()?;

    Some((grant_from_me(&text)?, channels_from_me(&text)))
}

/// The grant from the `geraete/ich` answer.
pub fn grant_from_me(text: &str) -> Option<bool> {
    serde_json::from_str::<serde_json::Value>(text)
        .ok()?
        .get("imkr")?
        .get("freigegeben")?
        .as_bool()
}

/// The channel names from the same answer.
pub fn channels_from_me(text: &str) -> Vec<String> {
    serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .and_then(|v| {
            Some(
                v.get("imkr")?
                    .get("channels")?
                    .as_array()?
                    .iter()
                    .filter_map(|c| c.as_str().map(str::to_owned))
                    .collect(),
            )
        })
        .unwrap_or_default()
}

fn ask_device_name(c: &Connection) -> Option<String> {
    let text = request_with_timeout(c, "GET", "geraete/ich", None, DEVICE_HTTP_TIMEOUT).ok()?;

    let name = serde_json::from_str::<serde_json::Value>(&text)
        .ok()?
        .get("name")?
        .as_str()?
        .trim()
        .to_string();

    (!name.is_empty()).then_some(name)
}

// ---------------------------------------------------------------------------
// The state file
// ---------------------------------------------------------------------------

/// Where `laufen` records how the relay is doing.
const STATE_FILE: &str = "leitung-zustand.json";

/// How the relay is doing, for the tray, which only displays it.
///
/// A file instead of a socket: the tray calls `leitung status --json` anyway,
/// and this way there is no second path into the running process.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelayState {
    /// `verbindet`, `verbunden`, `getrennt` (retrying) or `aufgelegt` (final,
    /// e.g. 403).
    ///
    /// Plus two states only the service knows: `wartet`, it lives but the
    /// relay is not up, which on a machine without a grant is the normal case
    /// and no error; `abgeschaltet`, a human said `leitung aus`. The `grund`
    /// next to it says which of the two it is.
    #[serde(rename = "stand")]
    pub state: String,
    /// Since when (Unix seconds).
    #[serde(rename = "seit")]
    pub since: i64,
    #[serde(rename = "grund", skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The pane being shown right now.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pane: Option<String>,
    /// Which channels have granted this machine.
    ///
    /// **The tray shows them, and that is the point.** "On automatically"
    /// answers only half the question; the whole one is *who is watching?*.
    /// Someone with several channels reads "a channel" and does not know.
    ///
    /// Empty means "no information", not "none": an older instance does not
    /// send the names, and a relay switched on by hand does not need them.
    #[serde(rename = "freigaben", default, skip_serializing_if = "Vec::is_empty")]
    pub grants: Vec<String>,
}

static RELAY_STATE: Mutex<Option<RelayState>> = Mutex::new(None);

/// Sets the state and writes the file; the pane stays as it is.
fn set_relay_status(state: &str, reason: Option<&str>) {
    change_relay_state(|l| {
        if l.state != state {
            l.since = now();
        }
        l.state = state.to_string();
        l.reason = reason.map(str::to_string);
    });
}

fn set_relay_pane(pane: Option<&str>) {
    change_relay_state(|l| l.pane = pane.map(str::to_string));
}

/// Who has granted this machine, for the bar.
///
/// Only write when something changes: the file is touched on every heartbeat,
/// and one rename per minute for a value that rarely changes is just wear.
fn set_relay_grants(channels: &[String]) {
    let same = RELAY_STATE
        .lock()
        .is_ok_and(|g| g.as_ref().is_some_and(|l| l.grants == channels));

    if same {
        return;
    }

    change_relay_state(|l| l.grants = channels.to_vec());
}

fn change_relay_state(f: impl FnOnce(&mut RelayState)) {
    let Ok(mut g) = RELAY_STATE.lock() else {
        return;
    };
    let relay_state = g.get_or_insert_with(RelayState::default);
    f(relay_state);

    // Write next to it first, then rename: the tray never reads half a file.
    if let Ok(path) = store_path(STATE_FILE) {
        let new = path.with_extension("json.neu");
        if std::fs::write(&new, serde_json::to_string(relay_state).unwrap_or_default()).is_ok() {
            let _ = std::fs::rename(&new, &path);
        }
    }
}

// ---------------------------------------------------------------------------
// The process
// ---------------------------------------------------------------------------

/// Starts `leitung laufen` detached from the terminal.
///
/// Its own process group instead of `setsid`: macOS has no such command, but
/// `process_group(0)` works everywhere on Unix. Ctrl+C in the terminal that
/// ran `leitung an` does not hit the relay.
fn spawn_detached() -> Result<u32, String> {
    let program = std::env::current_exe().map_err(|e| format!("Own path unknown: {e}"))?;
    let log_path = store_path("leitung.log")?;

    // Append instead of truncate: the last lines before a restart are exactly
    // the ones you look for after a drop. Once too big, the file moves to `.1`
    // once.
    if std::fs::metadata(&log_path).is_ok_and(|m| m.len() > LOG_ROTATE_SIZE) {
        let _ = std::fs::rename(&log_path, log_path.with_extension("log.1"));
    }

    let datei = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .map_err(|e| format!("Cannot write {}: {e}", log_path.display()))?;
    let err = datei
        .try_clone()
        .map_err(|e| format!("Cannot duplicate the log: {e}"))?;

    let mut command = Command::new(program);
    command
        .args(["leitung", "laufen"])
        .stdin(Stdio::null())
        .stdout(Stdio::from(datei))
        .stderr(Stdio::from(err));

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        command.creation_flags(DETACHED_PROCESS);
    }

    let child = command
        .spawn()
        .map_err(|e| format!("Could not start the relay: {e}"))?;

    Ok(child.id())
}

/// The PID of the running relay, if one runs.
///
/// `laufen` writes the marker itself, so a relay someone holds in the
/// foreground by hand counts too.
fn running_pid() -> Option<u32> {
    let text = std::fs::read_to_string(store_path("leitung.pid").ok()?).ok()?;
    let pid: u32 = text.trim().parse().ok()?;

    relay_alive(pid).then_some(pid)
}

/// Is `pid` alive, and is it still a relay of this program?
///
/// "Alive" alone was not enough: after a reboot or crash the PID file holds a
/// number that a foreign process carries by now, and `leitung aus` would have
/// sent it SIGTERM. So we ask for the program behind the number.
fn relay_alive(pid: u32) -> bool {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_link(format!("/proc/{pid}/exe"))
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .is_some_and(|name| is_harness_name(&name))
    }

    #[cfg(all(unix, not(target_os = "linux")))]
    {
        Command::new("ps")
            .args(["-p", &pid.to_string(), "-o", "comm="])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .is_some_and(|o| {
                let path = String::from_utf8_lossy(&o.stdout).trim().to_string();
                let name = path.rsplit('/').next().unwrap_or("").to_string();
                is_harness_name(&name)
            })
    }

    #[cfg(not(unix))]
    {
        Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
            .output()
            .is_ok_and(|o| tasklist_matches(&String::from_utf8_lossy(&o.stdout), pid))
    }
}

/// The relay's program name, also after an update, when Linux appends
/// " (deleted)" to the replaced file's name.
fn is_harness_name(name: &str) -> bool {
    name.starts_with("ai-brain-harness")
}

/// A line of `tasklist /FO CSV /NH`: `"ai-brain-harness.exe","1234",…`.
/// The PID is compared as a whole field; as a substring PID 12 would match
/// 123.
#[cfg_attr(unix, allow(dead_code))]
fn tasklist_matches(output: &str, pid: u32) -> bool {
    output.lines().any(|line| {
        let mut fields = line.split(',').map(|f| f.trim().trim_matches('"'));
        let name = fields.next().unwrap_or("");
        let number = fields.next().unwrap_or("");
        number == pid.to_string() && is_harness_name(name)
    })
}

/// SIGTERM, not SIGKILL: `Child::kill` sends KILL on Unix, and then imkr does
/// not clean up the tap.
fn terminate(pid: u32) {
    #[cfg(unix)]
    let _ = Command::new("kill")
        .args(["-TERM", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();

    #[cfg(not(unix))]
    let _ = Command::new("taskkill")
        .args(["/PID", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Removes the marker when `laufen` ends, also on an error.
struct PidGuard(PathBuf);

impl Drop for PidGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

enum Abort {
    /// Reconnecting is pointless (403: ownership or permission missing).
    Fatal(String),
    /// Reconnect after a pause.
    Retry(String),
}

// ---------------------------------------------------------------------------
// Start at login
// ---------------------------------------------------------------------------

/// The service's autostart entry.
///
/// Its own label, file name and Run value: it sits next to the tray's and not
/// in its place. Both may live on one machine: the tray needs a desktop
/// session, the service does not, and a machine without a bar should still
/// hold its relay.
const SERVICE_AUTOSTART: ai_brain_plattform::Eintrag = ai_brain_plattform::Eintrag {
    label: "de.peppermint.ai-brain-leitung",
    datei: "ai-brain-leitung",
    name: "AI Brain — Relay",
    kommentar: "Keeps the relay to AI Brain open while a channel has granted this machine",
    run_wert: "ai-brain-leitung",
    args: &["leitung", "dienst"],
};

pub fn autostart_ein() -> Result<(), String> {
    ai_brain_plattform::autostart::ein(&SERVICE_AUTOSTART)?;

    println!("The service starts from the next login on. To start it right now:");
    println!("  ai-brain-harness relay service &");
    println!();
    println!("The relay then goes on as soon as a channel has granted this machine");
    println!("— and off as soon as the grant is gone. `relay off` switches it off, and it");
    println!("stays that way until you switch it on again.");

    Ok(())
}

fn autostart_off() -> Result<(), String> {
    ai_brain_plattform::autostart::aus(&SERVICE_AUTOSTART)
}

/// One word about the switch, for the setup assistant.
///
/// Not `status`, which writes four lines and queries the connection. This is
/// about the one line in a summary, and it should name the reason, not just
/// on/off: "off" reads like "back in a moment", and after a veto it does not
/// come back.
pub fn stand_wort() -> String {
    match state_now() {
        SwitchState::Manual(until) => format!("on by hand, until {} UTC", clock_time(until)),
        SwitchState::Automatic => "on (automatically, a channel has granted this machine)".into(),
        SwitchState::Veto => "off — switched off until you switch it on".into(),
        SwitchState::Off => "off (no channel has granted this machine)".into(),
    }
}

/// Claims the PID file: one relay per device.
fn claim_pid_file() -> Result<PidGuard, String> {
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
fn wait_until_on(duration: Duration) -> bool {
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
static INSTANCE_SILENT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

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
fn service() -> Result<(), String> {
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
        let grant = ask_grant(&connection);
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

        // 3 ─ On? Then hold. Otherwise wait and ask again.
        if !switch_is_on() {
            set_relay_status(
                "wartet",
                Some(match &grant {
                    Some((false, _)) => "no channel has granted this machine",
                    Some((true, _)) => "the switch is off",
                    None => "AI Brain does not answer",
                }),
            );

            wait_until_on(GRANT_POLL_INTERVAL);
            continue;
        }

        // A final no (403: ownership or permission missing) ends the service.
        // Running against it would not change the answer, and an autostart
        // without KeepAlive brings it back at the next login.
        hold(&connection)?;
    }
}

fn run() -> Result<(), String> {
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
fn hold(connection: &Connection) -> Result<(), String> {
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
fn run_session(c: &Connection, st: &mut Control, pause: &mut u64) -> Result<(), Abort> {
    let raw = request(c, "GET", "geraete/kanal", None).map_err(HttpError::into_abort)?;
    let channel: ChannelInfo = serde_json::from_str(&raw)
        .map_err(|e| Abort::Retry(format!("Cannot read the channel info: {e}")))?;

    let mut conn = Verbindung::oeffnen(&pusher::url(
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

    conn.abonnieren(&channel.input_channel, &auth)
        .map_err(Abort::Retry)?;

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

    // New per connection: after a reconnect the other side may count on
    // differently, and an old buffer would then hold on to events.
    let mut order = InputOrder::new();
    let mut last_beat: Option<Instant> = None;

    loop {
        if !switch_is_on() {
            st.end_all();
            conn.schliessen();
            return Ok(());
        }

        if last_beat.is_none_or(|t| t.elapsed() >= HEARTBEAT_INTERVAL) {
            let first = last_beat.is_none();
            last_beat = Some(Instant::now());
            let c = c.clone();
            let e = st.fatal.clone();
            std::thread::spawn(move || heartbeat(&c, &e, first));
        }

        st.clean_up();

        if let Some(reason) = st.fatal.lock().ok().and_then(|mut g| g.take()) {
            st.end_all();
            conn.schliessen();
            return Err(Abort::Fatal(reason));
        }

        for data in order.tick(Instant::now()) {
            st.process(&data);
        }

        match conn.naechster() {
            Ok(Some(frame))
                if frame.ereignis == "geraet.eingabe"
                    && frame.kanal.as_deref() == Some(channel.input_channel.as_str()) =>
            {
                for data in order.arrive(frame.daten, Instant::now()) {
                    st.process(&data);
                }
            }
            // Only name and channel, never the payload: an event that arrives
            // here and silently fizzles would otherwise look like one that
            // never came.
            Ok(Some(frame)) => log(&format!(
                "unexpected event “{}” on {} — ignored",
                frame.ereignis,
                frame.kanal.as_deref().unwrap_or("(no channel)")
            )),
            Ok(None) => {}
            Err(reason) => return Err(Abort::Retry(reason)),
        }
    }
}

#[derive(Deserialize)]
struct ChannelInfo {
    app_key: String,
    host: String,
    port: u16,
    scheme: String,
    #[serde(rename = "kanal_eingabe")]
    input_channel: String,
    #[allow(dead_code)]
    #[serde(rename = "kanal_ausgabe")]
    output_channel: String,
}

// ---------------------------------------------------------------------------
// HTTP to Brain
// ---------------------------------------------------------------------------

#[derive(Debug)]
enum HttpError {
    /// 403: ownership or permission missing. Do not retry in circles.
    Forbidden(String),
    /// 409: Brain ended the tap; start over, with a full screen.
    Gone,
    /// 404: unknown, expired, foreign or already done.
    NotFound(String),
    /// 422: block too large (then with `grenze` and `gewicht`), or a refused
    /// payload (Laravel validation, without the two).
    TooLarge {
        reason: String,
        limit: Option<u64>,
        weight: Option<u64>,
    },
    Other(String),
}

impl HttpError {
    fn into_abort(self) -> Abort {
        match self {
            HttpError::Forbidden(reason) => Abort::Fatal(format!(
                "AI Brain refuses the relay: {reason} — hanging up, no retry."
            )),
            HttpError::Gone => Abort::Retry("AI Brain reports 409.".to_string()),
            HttpError::TooLarge { reason, .. }
            | HttpError::NotFound(reason)
            | HttpError::Other(reason) => Abort::Retry(reason),
        }
    }
}

fn api_url(c: &Connection, path: &str) -> String {
    format!("{}/api/v1/{path}", c.base_url.trim_end_matches('/'))
}

/// What the instance names as the reason: `message` (Laravel) or `fehler`.
fn reason(answer: ureq::Response) -> String {
    reason_from(&answer.into_string().unwrap_or_default())
}

/// The readable part of an error answer. An HTML page (say from the proxy
/// while Brain restarts) is not dumped into the log.
fn reason_from(text: &str) -> String {
    if text.trim_start().starts_with('<') {
        return "HTML page instead of JSON (proxy or restart?)".to_string();
    }

    serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .and_then(|v| {
            v.get("message")
                .or_else(|| v.get("fehler"))
                .and_then(|m| m.as_str())
                .map(str::to_string)
        })
        .unwrap_or_else(|| text.chars().take(300).collect())
}

/// A request to `/api/v1/…`, with a fresh token on 401.
///
/// The body goes as a finished string: exactly the one whose weight the
/// bundler measured. `send_json` would serialize again; the same today, but
/// the limit hangs on this one byte counter.
fn request(
    c: &Connection,
    method: &str,
    path: &str,
    body: Option<&str>,
) -> Result<String, HttpError> {
    request_with_timeout(c, method, path, body, HTTP_TIMEOUT)
}

/// The same with its own timeout.
///
/// For calls on a path that must not wait for anything: the tray reads
/// `leitung status --json` every two seconds, and an instance not answering
/// for 15 s would leave a visibly hanging tray.
fn request_with_timeout(
    c: &Connection,
    method: &str,
    path: &str,
    body: Option<&str>,
    timeout: Duration,
) -> Result<String, HttpError> {
    for attempt in 0..2 {
        let token = mcp::access_token(c).map_err(HttpError::Other)?;

        let request = ureq::request(method, &api_url(c, path))
            .timeout(timeout)
            .set("Accept", "application/json")
            .set("Authorization", &format!("Bearer {token}"));

        let answer = match body {
            Some(r) => request
                .set("Content-Type", "application/json")
                .send_string(r),
            None => request.call(),
        };

        return match answer {
            Ok(a) => Ok(a.into_string().unwrap_or_default()),
            Err(ureq::Error::Status(401, _)) if attempt == 0 => {
                mcp::token_verwerfen();
                continue;
            }
            Err(ureq::Error::Status(403, a)) => Err(HttpError::Forbidden(reason(a))),
            Err(ureq::Error::Status(409, _)) => Err(HttpError::Gone),
            Err(ureq::Error::Status(404, a)) => {
                Err(HttpError::NotFound(format!("{path}: 404 {}", reason(a))))
            }
            Err(ureq::Error::Status(422, a)) => {
                let text = a.into_string().unwrap_or_default();
                let value = serde_json::from_str::<serde_json::Value>(&text).ok();
                let number = |field: &str| value.as_ref()?.get(field)?.as_u64();

                Err(HttpError::TooLarge {
                    reason: format!("{path}: 422 {text}"),
                    limit: number("grenze"),
                    weight: number("gewicht"),
                })
            }
            Err(ureq::Error::Status(code, a)) => {
                Err(HttpError::Other(format!("{path}: {code} {}", reason(a))))
            }
            Err(e) => Err(HttpError::Other(format!("{path}: {e}"))),
        };
    }

    Err(HttpError::Other(format!(
        "{path}: 401 even with a fresh token."
    )))
}

// ---------------------------------------------------------------------------
// Input from Brain
// ---------------------------------------------------------------------------

#[derive(Debug, PartialEq, Eq)]
pub enum Input {
    /// Keystrokes, base64, the way `imkr tap` takes them.
    Keys {
        pane: String,
        b64: String,
    },
    /// The browser's size request. Ignored for now: the pane keeps its own.
    Resize,
    FirstFrame {
        pane: String,
    },
    Command(PaneCommand),
    End {
        pane: String,
    },
    /// Heartbeat of the full-screen page: while it comes, the state is pushed.
    Viewer,
    /// Brain wants the page from `imkr web page`.
    Page,
    /// Type into a pane, via `imkr web send`.
    Send(SendRequest),
    /// Read a pane's last lines, for an agent.
    Read(ReadRequest),
    /// List sessions, windows and panes, for an agent.
    Sessions(SessionsRequest),
}

#[derive(Debug, PartialEq, Eq)]
pub struct SendRequest {
    /// Brain's UUID, to be returned unchanged; without it no result.
    pub job: Option<serde_json::Value>,
    /// Brain sends none; a foreign name would be an error there. Otherwise
    /// `null` or a name of THIS device. Brain routes by device and puts the
    /// device name from "My devices" here, not imkr's.
    pub host: Option<String>,
    pub session: String,
    pub pane: u64,
    pub text: String,
    pub enter: bool,
}

/// `art: lesen`: a pane's last lines, for an agent.
///
/// **Deliberately without a text field.** Only `imkr read <pane> --lines
/// <lines>` is run, built here from address and number. If a `lesen` could run
/// a command sent along, "may see" would just be another word for "may
/// command", and that line is drawn here alone.
#[derive(Debug, PartialEq, Eq)]
pub struct ReadRequest {
    pub pane: String,
    pub lines: u64,
    pub timeout: u64,
    pub job: serde_json::Value,
}

const READ_LINES_DEFAULT: u64 = 50;
const READ_LINES_MAX: u64 = 2000;

/// `art: sitzungen`: which sessions, windows and panes exist here.
///
/// **The payload carries nothing but job and timeout.** One step stricter than
/// [`ReadRequest`]: there a number is involved, here not even that. Only
/// `imkr ls --json` is run, built in [`sessions_command_line`] from nothing but the
/// kind. There is no field through which the caller could influence the
/// command line: no option, no `--all`, no machine name. An `--all` would
/// query other machines over ssh, and the harness stays strictly local.
#[derive(Debug, PartialEq, Eq)]
pub struct SessionsRequest {
    pub timeout: u64,
    pub job: serde_json::Value,
}

#[derive(Debug, PartialEq, Eq)]
pub struct PaneCommand {
    pub pane: String,
    pub command: String,
    pub timeout: u64,
    /// Goes back unchanged: number or string, as Brain sends it.
    pub job: serde_json::Value,
}

/// Is this a pane address on THIS machine (`session/number`)?
pub fn is_local_pane(pane: &str) -> bool {
    let Some((session, number)) = pane.split_once('/') else {
        return false;
    };

    // No leading `-`: otherwise imkr would read the address as an option.
    !session.is_empty()
        && !session.starts_with('-')
        && session
            .chars()
            .all(|z| z.is_ascii_alphanumeric() || matches!(z, '-' | '_' | '.'))
        && !number.is_empty()
        && number.chars().all(|z| z.is_ascii_digit())
}

/// Reads the payload of a `geraet.eingabe`.
pub fn parse_input(data: &str) -> Result<Input, String> {
    let value: serde_json::Value =
        serde_json::from_str(data).map_err(|e| format!("Cannot read the input: {e}"))?;

    let kind = value
        .get("art")
        .and_then(|a| a.as_str())
        .ok_or("Input without art.")?;

    match kind {
        "groesse" => return Ok(Input::Resize),
        "zuschauer" => return Ok(Input::Viewer),
        "seite" => return Ok(Input::Page),
        "senden" => return parse_send(&value).map(Input::Send),
        // Up here because it HAS no pane: the question is "which panes
        // exist". A pane as a required field would be the answer in the
        // question.
        "sitzungen" => {
            return Ok(Input::Sessions(SessionsRequest {
                timeout: value
                    .get("frist")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(COMMAND_TIMEOUT_DEFAULT)
                    .clamp(1, COMMAND_TIMEOUT_MAX),
                job: value
                    .get("auftrag")
                    .filter(|a| !a.is_null())
                    .cloned()
                    .ok_or("Sessions without auftrag — the list would have no recipient.")?,
            }))
        }
        _ => {}
    }

    let pane = value
        .get("pane")
        .and_then(|p| p.as_str())
        .ok_or_else(|| format!("Input “{kind}” without pane."))?;

    if !is_local_pane(pane) {
        return Err(format!(
            "Pane “{pane}” refused: only session/number on this machine."
        ));
    }

    let pane = pane.to_string();

    match kind {
        "tasten" => {
            let b64 = value
                .get("b64")
                .or_else(|| value.get("tasten"))
                .and_then(|t| t.as_str())
                .ok_or("Keys without b64.")?;

            base64::engine::general_purpose::STANDARD
                .decode(b64)
                .map_err(|_| "Keys are not valid base64.".to_string())?;

            Ok(Input::Keys {
                pane,
                b64: b64.to_string(),
            })
        }
        "erstbild" => Ok(Input::FirstFrame { pane }),
        "ende" => Ok(Input::End { pane }),
        "befehl" => {
            // Contract: `befehl{befehl,frist,auftrag}`. Flat works too, so a
            // small deviation on the other side does not silently fizzle.
            let inner = value
                .get("befehl")
                .filter(|b| b.is_object())
                .unwrap_or(&value);

            let command = inner
                .get("befehl")
                .and_then(|b| b.as_str())
                .filter(|b| !b.trim().is_empty())
                .ok_or("Command without text.")?
                .to_string();

            let timeout = inner
                .get("frist")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(COMMAND_TIMEOUT_DEFAULT)
                .clamp(1, COMMAND_TIMEOUT_MAX);

            let job = inner
                .get("auftrag")
                .or_else(|| value.get("auftrag"))
                .filter(|a| !a.is_null())
                .cloned()
                .ok_or("Command without auftrag — the result would have no recipient.")?;

            Ok(Input::Command(PaneCommand {
                pane,
                command,
                timeout,
                job,
            }))
        }
        "lesen" => Ok(Input::Read(ReadRequest {
            pane,
            lines: value
                .get("zeilen")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(READ_LINES_DEFAULT)
                .clamp(1, READ_LINES_MAX),
            timeout: value
                .get("frist")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(COMMAND_TIMEOUT_DEFAULT)
                .clamp(1, COMMAND_TIMEOUT_MAX),
            job: value
                .get("auftrag")
                .filter(|a| !a.is_null())
                .cloned()
                .ok_or("Read without auftrag — the result would have no recipient.")?,
        })),
        other => Err(format!("Unknown input kind “{other}”.")),
    }
}

/// The `auftrag` of a `senden` event, even if the rest is no good.
fn send_job(data: &str) -> Option<serde_json::Value> {
    let value: serde_json::Value = serde_json::from_str(data).ok()?;
    if value.get("art")?.as_str()? != "senden" {
        return None;
    }
    value.get("auftrag").filter(|a| !a.is_null()).cloned()
}

/// The `auftrag` of a refused `befehl` or `lesen`; for `befehl` also nested,
/// the way [`parse_input`] accepts it.
fn refused_job(data: &str) -> Option<serde_json::Value> {
    let value: serde_json::Value = serde_json::from_str(data).ok()?;
    let kind = value.get("art")?.as_str()?;

    if kind != "befehl" && kind != "lesen" && kind != "sitzungen" {
        return None;
    }

    value
        .get("auftrag")
        .or_else(|| value.get("befehl")?.get("auftrag"))
        .filter(|a| !a.is_null())
        .cloned()
}

/// Reads a `senden`. The pane comes as a number plus session here, the way
/// `imkr web send` takes it, not as `session/number`.
fn parse_send(value: &serde_json::Value) -> Result<SendRequest, String> {
    let job = value.get("auftrag").filter(|a| !a.is_null()).cloned();

    let session = value
        .get("session")
        .and_then(|s| s.as_str())
        .ok_or("Send without session.")?
        .to_string();

    let pane = match value.get("pane") {
        Some(serde_json::Value::Number(n)) => n.as_u64(),
        Some(serde_json::Value::String(t)) => t.parse().ok(),
        _ => None,
    }
    .ok_or("Send without a valid pane number.")?;

    if !is_local_pane(&format!("{session}/{pane}")) {
        return Err(format!("Session “{session}” refused."));
    }

    let host = match value.get("host") {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::String(h)) => Some(h.clone()),
        Some(_) => return Err("host is neither null nor a name.".to_string()),
    };

    let text = value
        .get("text")
        .and_then(|t| t.as_str())
        .ok_or("Send without text.")?
        .to_string();

    let enter = value
        .get("enter")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);

    Ok(SendRequest {
        job,
        host,
        session,
        pane,
        text,
        enter,
    })
}

// ---------------------------------------------------------------------------
// imkr's web interface (`imkr web page|state|send`)
// ---------------------------------------------------------------------------

// The AI Brain side's contract.
const STATE_PATH: &str = "geraete/zustand";
const PAGE_PATH: &str = "geraete/seite";
/// `{auftrag, ok, error?}`; Brain shows `error` verbatim, so only sentences a
/// human can read. Reported only with an `auftrag`.
const SEND_RESULT_PATH: &str = "geraete/senden-ergebnis";

/// What the page may weigh; above that Brain answers 422.
const PAGE_LIMIT: usize = 256_000;

/// How often the state is read; it is pushed on change …
const STATE_CHECK: Duration = Duration::from_secs(1);
/// … and after this time at the latest even without one. Brain counts a
/// device as live while its state is at most 15 s old; 3 s leaves room for
/// four missed runs.
const STATE_INTERVAL: Duration = Duration::from_secs(3);
/// Brain beats every 10 s; after 30 s of silence the page is closed.
const VIEWER_SILENCE: Duration = Duration::from_secs(30);

/// Runs `imkr web …` and returns stdout.
fn imkr_web(what: &str, input: Option<&str>) -> Result<String, String> {
    let mut child = Command::new("imkr")
        .args(["web", what])
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Could not start `imkr web {what}`: {e}"))?;

    if let (Some(text), Some(mut stdin)) = (input, child.stdin.take()) {
        let _ = stdin.write_all(text.as_bytes());
    }

    let output = child
        .wait_with_output()
        .map_err(|e| format!("`imkr web {what}`: {e}"))?;

    let out = String::from_utf8_lossy(&output.stdout).to_string();

    if !output.status.success() && out.trim().is_empty() {
        return Err(format!(
            "`imkr web {what}` failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }

    Ok(out)
}

/// The state as Brain gets it: without other machines.
///
/// `imkr web state` also shows the sessions of machines imkr reaches from
/// here over SSH. Owning THIS device grants no access to those, so they do not
/// leave the machine at all. Also returned is the name imkr knows this
/// machine by.
pub fn filter_state(raw: &str) -> Result<(String, String), String> {
    let mut value: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| format!("Cannot read the imkr state: {e}"))?;

    let machine = value
        .get("machine")
        .and_then(|m| m.as_str())
        .ok_or("imkr state without machine.")?
        .to_string();

    if let Some(obj) = value.as_object_mut() {
        obj.insert("hosts".to_string(), serde_json::json!([]));
    }

    Ok((machine, value.to_string()))
}

/// May a `senden` with this host run here?
///
/// Only names of THIS device are allowed: the one imkr knows the machine by,
/// and the device name from "My devices"; for duplicate names Brain appends
/// the first characters of the client ID. Brain only delivers own things
/// anyway; we check regardless, because the relay ends here.
pub fn host_allowed(host: Option<&str>, machine: &str, device: &str, client_id: &str) -> bool {
    let Some(h) = host else {
        return true;
    };

    if h == machine || h == device {
        return true;
    }

    // `geraet` plus suffix: the characters after it (without separators)
    // must be the start of the client ID, at least four.
    let Some(rest) = h.strip_prefix(device) else {
        return false;
    };

    let suffix: String = rest.chars().filter(char::is_ascii_alphanumeric).collect();
    let id: String = client_id
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect();

    suffix.len() >= 4 && id.starts_with(&suffix)
}

/// `imkr 0.21.68` -> `0.21.68`.
fn imkr_version() -> Option<String> {
    let out = Command::new("imkr").arg("version").output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);

    text.split_whitespace().last().map(str::to_string)
}

/// The page to Brain, and remember which imkr version it is there for.
fn push_page(c: &Connection, fatal: &Arc<Mutex<Option<String>>>) {
    let Some(version) = imkr_version() else {
        log("imkr version unknown, page not sent.");
        return;
    };

    let html = match imkr_web("page", None) {
        Ok(h) => h,
        Err(reason) => {
            log(&reason);
            return;
        }
    };

    let body = serde_json::json!({ "html": html, "version": version }).to_string();

    if body.len() > PAGE_LIMIT {
        log(&format!(
            "ERROR: the page weighs {} bytes, not sent.",
            body.len()
        ));
        return;
    }

    match request(c, "POST", PAGE_PATH, Some(&body)) {
        Ok(_) => {
            log(&format!(
                "Page for imkr {version} sent ({} bytes).",
                body.len()
            ));
            if let Ok(path) = store_path("leitung-seite.txt") {
                let _ = std::fs::write(path, &version);
            }
        }
        Err(HttpError::Forbidden(reason)) => forbid(fatal, &reason),
        Err(e) => log(&format!("Page not sent: {e:?}")),
    }
}

/// On connect: send the page only if Brain does not have this imkr version yet.
fn send_page_if_new(c: &Connection, fatal: &Arc<Mutex<Option<String>>>) {
    let remembered = store_path("leitung-seite.txt")
        .ok()
        .and_then(|p| std::fs::read_to_string(p).ok());

    if imkr_version().is_some_and(|v| remembered.as_deref() != Some(v.as_str())) {
        push_page(c, fatal);
    }
}

/// Heartbeat: while the relay is up, regardless of viewers. Brain uses it to
/// see whether the device is live for agent commands.
const HEARTBEAT_PATH: &str = "geraete/herzschlag";
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(60);

fn heartbeat_body(imkr: Option<&str>, pane: Option<&str>) -> String {
    serde_json::json!({
        "version": env!("CARGO_PKG_VERSION"),
        "imkr": imkr,
        "pane": pane,
    })
    .to_string()
}

/// Whether Brain has refused the heartbeat with 404 before.
static HEARTBEAT_UNKNOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Only the first beat per connection and every error are logged; otherwise
/// the log would fill up every minute.
///
/// **404 is not an error.** It means this Brain instance does not know the
/// heartbeat yet. Brain stays fail-closed and sends commands with a timeout
/// anyway; the beat only makes the message friendlier. So mention it once and
/// keep beating quietly instead of sending someone searching.
fn heartbeat(c: &Connection, fatal: &Arc<Mutex<Option<String>>>, first: bool) {
    use std::sync::atomic::Ordering;

    let pane = RELAY_STATE
        .lock()
        .ok()
        .and_then(|l| l.as_ref()?.pane.clone());
    let body = heartbeat_body(imkr_version().as_deref(), pane.as_deref());

    match request(c, "POST", HEARTBEAT_PATH, Some(&body)) {
        Ok(answer) => {
            if first || HEARTBEAT_UNKNOWN.swap(false, Ordering::Relaxed) {
                log("Heartbeat accepted, continuing every 60 s.");
            }

            grant_from_beat(&answer);
        }
        Err(HttpError::NotFound(_)) => {
            if !HEARTBEAT_UNKNOWN.swap(true, Ordering::Relaxed) {
                log("Brain does not know the heartbeat yet (404) — beating on quietly.");
            }
        }
        Err(HttpError::Forbidden(reason)) => forbid(fatal, &reason),
        Err(e) => log(&format!("Heartbeat not accepted: {e:?}")),
    }
}

/// What the beat says about the grant: the way back for a REVOCATION.
///
/// **Without this way back an automatic relay would stay open until someone
/// restarts the machine.** The checkbox drops in AI Brain, and the machine
/// never learns of it; the heartbeat used to be a one-way signal.
///
/// When the checkbox drops, `auto` disappears, and the relay sees its switch
/// drop within a second and hangs up by itself: the same way as when the
/// manual switch expires, so one way instead of two.
///
/// **An answer WITHOUT the field changes nothing.** An older instance answers
/// 204 without a body; that means "I cannot answer the question", not "no".
/// Clearing `auto` here would hang up a relay that was rightly up, for lack of
/// knowledge.
fn grant_from_beat(answer: &str) {
    let Some(grant) = grant_in_beat(answer) else {
        return;
    };

    if !grant && matches!(state_now(), SwitchState::Automatic) {
        log("This machine is no longer granted — hanging up the automatic relay.");
    }

    set_auto(grant);

    // The names for the bar, HERE and not only when the relay is set up: a
    // second checkbox added while it is up would otherwise leave the display
    // silently incomplete, and "who is watching?" is exactly the question it
    // is for. An older instance does not send the field; then the list stays
    // as it was instead of going empty.
    if let Some(channels) = channels_in_beat(answer) {
        set_relay_grants(&channels);
    }
}

/// What the body of a heartbeat answer says. `None` = no statement.
pub fn grant_in_beat(answer: &str) -> Option<bool> {
    serde_json::from_str::<serde_json::Value>(answer)
        .ok()?
        .get("freigabe")?
        .as_bool()
}

/// The channel names from the same answer. `None` = the field is missing.
///
/// The difference to an empty list is the point: an older instance says
/// nothing about the names, and then the display should keep what it has. An
/// empty list instead means "none right now".
pub fn channels_in_beat(answer: &str) -> Option<Vec<String>> {
    Some(
        serde_json::from_str::<serde_json::Value>(answer)
            .ok()?
            .get("channels")?
            .as_array()?
            .iter()
            .filter_map(|c| c.as_str().map(str::to_owned))
            .collect(),
    )
}

fn forbid(fatal: &Arc<Mutex<Option<String>>>, reason: &str) {
    if let Ok(mut g) = fatal.lock() {
        *g = Some(format!(
            "AI Brain refuses: {reason} — hanging up, no retry."
        ));
    }
}

/// The thread that pushes the state while heartbeats come.
struct Viewer {
    heartbeat: Arc<Mutex<Instant>>,
    halt: Arc<std::sync::atomic::AtomicBool>,
    handle: JoinHandle<()>,
}

impl Viewer {
    fn start(c: &Connection, fatal: Arc<Mutex<Option<String>>>) -> Viewer {
        let heartbeat = Arc::new(Mutex::new(Instant::now()));
        let halt = Arc::new(std::sync::atomic::AtomicBool::new(false));

        let c = c.clone();
        let h = heartbeat.clone();
        let stop_flag = halt.clone();

        let handle = std::thread::spawn(move || {
            // imkr can update itself under a running relay; whoever watches
            // now should get the page of the version that answers.
            send_page_if_new(&c, &fatal);

            let mut last_sent: Option<(Instant, String)> = None;
            // Brain restarts now and then; then the first error and the
            // recovery count, not every second in between.
            let mut failing = false;

            loop {
                let silent = h.lock().map_or(VIEWER_SILENCE, |z| z.elapsed());

                if stop_flag.load(std::sync::atomic::Ordering::Relaxed)
                    || silent >= VIEWER_SILENCE
                    || !switch_is_on()
                {
                    break;
                }

                match imkr_web("state", None).and_then(|raw| filter_state(&raw)) {
                    Ok((_, state)) => {
                        let due = last_sent.as_ref().is_none_or(|(when, old)| {
                            *old != state || when.elapsed() >= STATE_INTERVAL
                        });

                        if due {
                            let body = serde_json::json!({ "zustand": serde_json::from_str::<serde_json::Value>(&state).unwrap_or_default() }).to_string();

                            match request(&c, "POST", STATE_PATH, Some(&body)) {
                                Ok(_) => {
                                    if failing {
                                        log("State accepted again.");
                                        failing = false;
                                    }
                                    if last_sent.is_none() {
                                        log(&format!("State accepted ({} bytes).", body.len()));
                                    }
                                    last_sent = Some((Instant::now(), state));
                                }
                                Err(HttpError::Forbidden(reason)) => {
                                    forbid(&fatal, &reason);
                                    break;
                                }
                                Err(e) => {
                                    if !failing {
                                        log(&format!(
                                            "State not sent: {e:?} — will report only the recovery."
                                        ));
                                    }
                                    failing = true;
                                }
                            }
                        }
                    }
                    Err(reason) => log(&reason),
                }

                std::thread::sleep(STATE_CHECK);
            }

            log("Viewer gone — no longer pushing the state.");
        });

        log("Viewer present — pushing the state.");

        Viewer {
            heartbeat,
            halt,
            handle,
        }
    }

    fn beat(&self) {
        if let Ok(mut z) = self.heartbeat.lock() {
            *z = Instant::now();
        }
    }

    fn alive(&self) -> bool {
        !self.handle.is_finished()
    }

    fn stop(self) {
        self.halt.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = self.handle.join();
    }
}

/// Types via `imkr web send` and reports the result to Brain.
fn send_and_report(c: &Connection, s: &SendRequest) {
    let result = (|| -> Result<(), String> {
        let (own, _) = filter_state(&imkr_web("state", None)?)?;

        if !host_allowed(s.host.as_deref(), &own, &c.device_name, &c.client_id) {
            return Err(format!(
                "Foreign machine “{}”: this relay only shows “{}”.",
                s.host.as_deref().unwrap_or_default(),
                c.device_name
            ));
        }

        // host always null: the own machine, without imkr addressing it as a
        // remote machine over SSH.
        let job = serde_json::json!({
            "host": null, "session": s.session, "pane": s.pane,
            "text": s.text, "enter": s.enter,
        })
        .to_string();

        let answer = imkr_web("send", Some(&job))?;
        let value: serde_json::Value = serde_json::from_str(answer.trim()).map_err(|_| {
            format!(
                "`imkr web send` gave an unreadable answer: {}",
                answer.trim()
            )
        })?;

        match value.get("error").and_then(|e| e.as_str()) {
            Some(err) => Err(err.to_string()),
            None => Ok(()),
        }
    })();

    report_send_result(c, s.job.as_ref(), &result);
}

/// Reports to Brain whether a `senden` arrived. Without `auftrag` nobody asks.
fn report_send_result(
    c: &Connection,
    job: Option<&serde_json::Value>,
    result: &Result<(), String>,
) {
    let Some(job) = job else {
        if let Err(err) = result {
            log(&format!("Send failed: {err}"));
        }
        return;
    };

    let body = match result {
        Ok(()) => serde_json::json!({ "auftrag": job, "ok": true }),
        Err(err) => serde_json::json!({ "auftrag": job, "ok": false, "error": err }),
    }
    .to_string();

    // The text never goes into the log, only whether it worked.
    match request(c, "POST", SEND_RESULT_PATH, Some(&body)) {
        Ok(_) => log(&format!(
            "Send for job {job} reported ({}).",
            if result.is_ok() { "ok" } else { "error" }
        )),
        Err(e) => log(&format!("Send result for job {job} not reported: {e:?}")),
    }
}

// ---------------------------------------------------------------------------
// The order of inputs
// ---------------------------------------------------------------------------

/// The field in which Brain numbers each input event.
const INPUT_SEQ: &str = "seq";

/// How long to wait for a missing event before it is skipped.
const GAP_WAIT: Duration = Duration::from_millis(300);

/// Orders input events by their `seq`.
///
/// **Why.** In the first real test "echo hallo-äöü-e2e" arrived as
/// "ech ohllao-äöüe-2e": Brain broadcast every key in its own request, and
/// parallel requests overtake each other. The relay itself swaps nothing, but
/// it is the last place that can set it right.
///
/// If a number is missing, we wait [`GAP_WAIT`] and then carry on: a lost
/// event must not stop the terminal. What arrives after that goes through at
/// once instead of being lost; a key too late beats a swallowed one.
/// Everything except `tasten` goes through unordered, even with `seq`.
pub struct InputOrder {
    next_seq: Option<u64>,
    buffer: BTreeMap<u64, String>,
    /// Since when the buffer has been waiting for a missing number.
    since: Option<Instant>,
}

impl InputOrder {
    pub fn new() -> Self {
        InputOrder {
            next_seq: None,
            buffer: BTreeMap::new(),
            since: None,
        }
    }

    /// An event arrives; returned is what can be processed now.
    pub fn arrive(&mut self, data: String, now: Instant) -> Vec<String> {
        // Only keys count on the same sequence; `seite` has its own counter
        // per device and would otherwise fake gaps.
        let seq = serde_json::from_str::<serde_json::Value>(&data)
            .ok()
            .filter(|v| v.get("art").and_then(|a| a.as_str()) == Some("tasten"))
            .and_then(|v| v.get(INPUT_SEQ)?.as_u64());

        let Some(seq) = seq else {
            return vec![data];
        };

        let next_seq = *self.next_seq.get_or_insert(seq);

        if seq < next_seq {
            // A count from the start (freshly opened view): first flush
            // everything buffered, then carry on from here.
            if seq == 0 || next_seq - seq > 100 {
                let mut out = self.drain_all();
                out.push(data);
                self.next_seq = Some(seq + 1);
                return out;
            }

            // A straggler after a skipped gap.
            return vec![data];
        }

        self.buffer.insert(seq, data);
        let out = self.ready();
        self.clock(now, !out.is_empty());

        out
    }

    /// Skips the gap once the wait is over.
    pub fn tick(&mut self, now: Instant) -> Vec<String> {
        let Some(since) = self.since else {
            return Vec::new();
        };

        if now.duration_since(since) < GAP_WAIT {
            return Vec::new();
        }

        self.next_seq = self.buffer.keys().next().copied();
        let out = self.ready();
        self.clock(now, true);

        out
    }

    fn ready(&mut self) -> Vec<String> {
        let mut out = Vec::new();

        while let Some(next_seq) = self.next_seq {
            let Some(data) = self.buffer.remove(&next_seq) else {
                break;
            };

            out.push(data);
            self.next_seq = Some(next_seq + 1);
        }

        out
    }

    /// The wait runs from the first gap, and anew as soon as there was progress.
    fn clock(&mut self, now: Instant, progressed: bool) {
        if self.buffer.is_empty() {
            self.since = None;
        } else if progressed || self.since.is_none() {
            self.since = Some(now);
        }
    }

    fn drain_all(&mut self) -> Vec<String> {
        self.since = None;
        std::mem::take(&mut self.buffer).into_values().collect()
    }
}

// ---------------------------------------------------------------------------
// The control: which pane, which tap
// ---------------------------------------------------------------------------

struct Control {
    c: Connection,
    tap: Option<Tap>,
    viewer: Option<Viewer>,
    /// Set by a bundler on 403; the main loop then hangs up.
    fatal: Arc<Mutex<Option<String>>>,
}

impl Control {
    fn new(c: Connection) -> Self {
        Control {
            c,
            tap: None,
            viewer: None,
            fatal: Arc::new(Mutex::new(None)),
        }
    }

    fn process(&mut self, data: &str) {
        let input = match parse_input(data) {
            Ok(e) => e,
            Err(reason) => {
                log(&reason);
                // An unreadable `senden` with a job still gets an answer;
                // otherwise the browser waits in vain.
                if let Some(job) = send_job(data) {
                    let c = self.c.clone();
                    std::thread::spawn(move || report_send_result(&c, Some(&job), &Err(reason)));
                } else if let Some(job) = refused_job(data) {
                    // The same for `befehl` and `lesen`: the agent should read
                    // the reason instead of seeing "no answer" until the timeout.
                    let c = self.c.clone();
                    std::thread::spawn(move || report_refusal(&c, &job, &reason));
                }
                return;
            }
        };

        match input {
            Input::Resize => {}
            Input::Viewer => match &self.viewer {
                Some(z) if z.alive() => z.beat(),
                _ => {
                    if let Some(old) = self.viewer.take() {
                        old.stop();
                    }
                    self.viewer = Some(Viewer::start(&self.c, self.fatal.clone()));
                }
            },
            Input::Page => {
                log("Page requested.");
                let c = self.c.clone();
                let e = self.fatal.clone();
                std::thread::spawn(move || push_page(&c, &e));
            }
            Input::Send(send_req) => {
                let c = self.c.clone();
                std::thread::spawn(move || send_and_report(&c, &send_req));
            }
            Input::Keys { pane, b64 } => {
                if let Some((tap, _)) = self.tap_for(&pane) {
                    tap.write_json(&serde_json::json!({ "input": b64 }));
                }
            }
            Input::FirstFrame { pane } => {
                // A fresh tap starts with a full screen anyway; a second one
                // right behind it would be double load.
                if let Some((tap, false)) = self.tap_for(&pane) {
                    tap.write_json(&serde_json::json!({ "screen": true }));
                }
            }
            Input::End { pane } => {
                if self.tap.as_ref().is_some_and(|t| t.pane == pane) {
                    self.end_tap("end from the browser");
                }
            }
            Input::Command(command) => {
                log(&format!(
                    "Command for job {} in {} (timeout {} s)",
                    command.job, command.pane, command.timeout
                ));
                let c = self.c.clone();
                std::thread::spawn(move || run_and_report_command(&c, &command));
            }
            Input::Read(req) => {
                log(&format!(
                    "Read for job {}: {} lines from {}",
                    req.job, req.lines, req.pane
                ));
                let c = self.c.clone();
                std::thread::spawn(move || report_read(&c, &req));
            }
            Input::Sessions(sessions) => {
                log(&format!(
                    "Sessions for job {} (timeout {} s)",
                    sessions.job, sessions.timeout
                ));
                let c = self.c.clone();
                std::thread::spawn(move || report_sessions(&c, &sessions));
            }
        }
    }

    /// The tap for this pane, started if there is none yet. The `bool` says
    /// whether it is new.
    fn tap_for(&mut self, pane: &str) -> Option<(&mut Tap, bool)> {
        if self.tap.as_ref().is_some_and(|t| t.pane != pane) {
            self.end_tap(&format!("switch to {pane}"));
        }

        let new = self.tap.is_none();

        if new {
            match Tap::start(&self.c, pane, self.fatal.clone()) {
                Ok(tap) => {
                    log(&format!("showing {pane}"));
                    set_relay_pane(Some(pane));
                    self.tap = Some(tap);
                }
                Err(reason) => {
                    log(&reason);
                    return None;
                }
            }
        }

        self.tap.as_mut().map(|t| (t, new))
    }

    /// Ends the tap and waits until its end marker has reached Brain.
    ///
    /// **The waiting is the point.** Brain keeps the live session per DEVICE,
    /// not per pane, and does not enforce "one pane per device" itself. If the
    /// old tap's `ende` arrived only after the new one's first full screen, it
    /// would close that session, and the new one's `geraet_live_begonnen` would
    /// go nowhere, because Brain still saw the session open at that point. A
    /// pane switch costs at most one POST this way, and that is worth it.
    fn end_tap(&mut self, reason: &str) {
        if let Some(tap) = self.tap.take() {
            log(&format!("ending {}: {reason}", tap.pane));
            set_relay_pane(None);

            if let Some(bundler) = tap.stop() {
                let _ = bundler.join();
            }
        }
    }

    /// A tap whose pane ended is cleared away.
    fn clean_up(&mut self) {
        if self.tap.as_mut().is_some_and(|t| !t.alive()) {
            self.end_tap("pane or tap ended");
        }
    }

    fn end_all(&mut self) {
        if let Some(z) = self.viewer.take() {
            z.stop();
        }

        self.end_tap("relay hangs up");
    }
}

struct Tap {
    pane: String,
    child: Child,
    /// Shared with the bundler: after a 409 it requests a full screen itself.
    input: Arc<Mutex<Option<ChildStdin>>>,
    bundler: Option<JoinHandle<()>>,
}

impl Tap {
    fn start(c: &Connection, pane: &str, fatal: Arc<Mutex<Option<String>>>) -> Result<Tap, String> {
        let mut child = Command::new("imkr")
            .args(["tap", pane, "--max", TAP_MAX])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| format!("Could not start `imkr tap {pane}`: {e}"))?;

        let output = child.stdout.take().ok_or("imkr tap without output.")?;
        let input = Arc::new(Mutex::new(child.stdin.take()));

        // Reading and sending apart: while a POST runs, one thread keeps
        // reading and imkr does not back up. The other bundles what has
        // gathered by then into one block.
        let (tx, rx) = mpsc::channel();

        std::thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                let Ok(line) = line else { break };

                if let Some(z) = parse_tap_line(&line) {
                    if tx.send(z).is_err() {
                        break;
                    }
                }
            }
        });

        let c = c.clone();
        let p = pane.to_string();
        let e = input.clone();
        let bundler = std::thread::spawn(move || post_blocks(&c, &p, rx, &e, &fatal));

        Ok(Tap {
            pane: pane.to_string(),
            child,
            input,
            bundler: Some(bundler),
        })
    }

    fn write_json(&self, value: &serde_json::Value) {
        if let Ok(mut input) = self.input.lock() {
            if let Some(stdin) = input.as_mut() {
                let _ = writeln!(stdin, "{value}");
                let _ = stdin.flush();
            }
        }
    }

    fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// SIGTERM to imkr tap; the bundler runs out and sends the end marker.
    fn stop(mut self) -> Option<JoinHandle<()>> {
        if let Ok(mut input) = self.input.lock() {
            input.take();
        }

        if self.alive() {
            terminate(self.child.id());

            let start = Instant::now();
            while self.alive() && start.elapsed() < Duration::from_secs(3) {
                std::thread::sleep(Duration::from_millis(50));
            }

            if self.alive() {
                let _ = self.child.kill();
            }
        }

        let _ = self.child.wait();

        self.bundler.take()
    }
}

/// The bundler thread: takes tap lines and sends them to Brain as blocks.
fn post_blocks(
    c: &Connection,
    pane: &str,
    rx: mpsc::Receiver<TapLine>,
    input: &Arc<Mutex<Option<ChildStdin>>>,
    fatal: &Arc<Mutex<Option<String>>>,
) {
    let mut b = Bundler::new(pane);

    let request_full_screen = || {
        if let Ok(mut e) = input.lock() {
            if let Some(stdin) = e.as_mut() {
                let _ = writeln!(stdin, "{}", serde_json::json!({ "screen": true }));
                let _ = stdin.flush();
            }
        }
    };

    while !b.finished {
        let lines: Vec<TapLine> = match rx.recv() {
            Ok(first) => std::iter::once(first)
                .chain(rx.try_iter().take(255))
                .collect(),
            Err(_) => {
                // imkr is gone without saying `exit` (SIGTERM). The browser
                // should still know that this is the end.
                vec![TapLine::Exit]
            }
        };

        for block in b.take_lines(lines) {
            // The bolt before the network: Brain would say 422, Reverb nothing
            // at all. It also shrinks: otherwise the same full screen would come
            // again just as heavy, and the relay would go in circles.
            if block.json.len() > b.limit {
                log(&format!(
                    "ERROR: block of {} bytes not sent, bundling smaller.",
                    block.json.len()
                ));
                b.shrink(b.limit as u64, block.json.len() as u64);
                b.not_accepted(&block);
                b.lost(block.json.len() as u64);
                request_full_screen();
                break;
            }

            match request(c, "POST", "geraete/ausgabe", Some(&block.json)) {
                Ok(_) => b.delivered(&block),
                Err(HttpError::Gone) => {
                    log(&format!(
                        "{pane}: Brain ended the tap (409), starting over with a full frame."
                    ));
                    b.restart();
                    request_full_screen();
                    break;
                }
                Err(HttpError::Forbidden(reason)) => {
                    if let Ok(mut g) = fatal.lock() {
                        *g = Some(format!(
                            "AI Brain refuses the output: {reason} — hanging up, no retry."
                        ));
                    }
                    return;
                }
                Err(HttpError::TooLarge {
                    reason,
                    limit,
                    weight,
                }) => {
                    // With correct chunking this must not happen, so it is a
                    // protocol error. It is handled anyway: drop the block,
                    // bundle smaller, new full screen.
                    log(&format!("ERROR: block refused — {reason}"));

                    if let (Some(limit), Some(weight)) = (limit, weight) {
                        b.shrink(limit, weight);
                    }

                    b.not_accepted(&block);
                    b.lost(block.json.len() as u64);
                    request_full_screen();
                    break;
                }
                Err(HttpError::Other(reason) | HttpError::NotFound(reason)) => {
                    // Whether Brain still got the block is unknown. So not the
                    // same seq again but a fresh start: whatever comes before
                    // the next full screen is outdated anyway.
                    log(&format!("{pane}: output not delivered — {reason}"));
                    b.lost(block.json.len() as u64);
                    request_full_screen();
                    break;
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// The bundler (pure, no network)
// ---------------------------------------------------------------------------

/// One line of `imkr tap`.
#[derive(Debug, PartialEq, Eq)]
pub enum TapLine {
    Screen {
        bytes: Vec<u8>,
        rows: u64,
        cols: u64,
    },
    Output(Vec<u8>),
    Gap(u64),
    Exit,
}

pub fn parse_tap_line(line: &str) -> Option<TapLine> {
    let value: serde_json::Value = serde_json::from_str(line).ok()?;
    let b64 = |s: &serde_json::Value| {
        base64::engine::general_purpose::STANDARD
            .decode(s.as_str()?)
            .ok()
    };

    if let Some(screen) = value.get("screen") {
        return Some(TapLine::Screen {
            bytes: b64(screen)?,
            rows: value.get("rows")?.as_u64()?,
            cols: value.get("cols")?.as_u64()?,
        });
    }

    if let Some(out) = value.get("out") {
        return Some(TapLine::Output(b64(out)?));
    }

    if let Some(n) = value.get("gap") {
        return Some(TapLine::Gap(n.as_u64()?));
    }

    value.get("exit").map(|_| TapLine::Exit)
}

/// How many bytes at the end are an incomplete UTF-8 character.
///
/// They are held back and put in front of the next block. Otherwise a block
/// ending in the middle of an "ä" would no longer be UTF-8 and would go as
/// base64, and so would the next one.
pub fn incomplete_utf8_tail(bytes: &[u8]) -> usize {
    let n = bytes.len();

    for k in 1..=n.min(3) {
        let b = bytes[n - k];

        if b & 0xC0 == 0x80 {
            continue;
        }

        let needed = match b {
            0xF0.. => 4,
            0xE0.. => 3,
            0xC0.. => 2,
            _ => 1,
        };

        return if needed > k { k } else { 0 };
    }

    0
}

/// Splits into pieces of at most `raw` bytes, never inside a UTF-8 character.
pub fn split_utf8(bytes: &[u8], raw: usize) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut i = 0;

    while i < bytes.len() {
        let mut end = (i + raw).min(bytes.len());

        if end < bytes.len() {
            while end > i && bytes[end] & 0xC0 == 0x80 {
                end -= 1;
            }

            if end == i {
                end = (i + raw).min(bytes.len());
            }
        }

        out.push(&bytes[i..end]);
        i = end;
    }

    out
}

/// `text` if that is shorter as JSON than base64, else `b64`.
///
/// Terminal output is full of ESC, and each one becomes six characters in
/// JSON. For colourful output base64 is therefore sometimes the shorter form.
pub fn encode_bytes(bytes: &[u8]) -> (&'static str, String) {
    let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);

    if let Ok(text) = std::str::from_utf8(bytes) {
        let escaped = serde_json::to_string(text).map_or(usize::MAX, |s| s.len() - 2);

        if escaped <= b64.len() {
            return ("text", text.to_string());
        }
    }

    ("b64", b64)
}

/// A finished payload for `/geraete/ausgabe`.
#[derive(Debug)]
pub struct Block {
    pub json: String,
    pub seq: u64,
    pub full_screen: bool,
}

pub struct Bundler {
    pane: String,
    seq: u64,
    rest: Vec<u8>,
    dropped: u64,
    awaiting_screen: bool,
    /// Has a full screen for this tap ARRIVED at Brain yet? Without it no
    /// `ende`: Brain keeps the session per device, and an `ende` without a
    /// start might hit someone else's.
    started: bool,
    pub finished: bool,
    /// Raw bytes per block; shrinks when Brain answers 422 with `grenze`.
    raw: usize,
    /// What a whole payload may weigh: Brain's `grenze` once known.
    pub limit: usize,
}

impl Bundler {
    pub fn new(pane: &str) -> Self {
        Bundler {
            pane: pane.to_string(),
            seq: 0,
            rest: Vec::new(),
            dropped: 0,
            awaiting_screen: true,
            started: false,
            finished: false,
            raw: RAW_BLOCK,
            limit: BLOCK_LIMIT,
        }
    }

    /// Takes a run of tap lines and returns the finished payloads.
    ///
    /// Consecutive `out` lines are merged; that is the bundling. Everything
    /// before the first full screen (and after a gap until the next one) is
    /// only counted: without a full screen before it the browser cannot place
    /// it.
    pub fn take_lines(&mut self, lines: Vec<TapLine>) -> Vec<Block> {
        let mut out = Vec::new();
        let mut buffer = Vec::new();

        for line in lines {
            match line {
                TapLine::Output(bytes) => {
                    if self.awaiting_screen {
                        self.dropped += bytes.len() as u64;
                    } else {
                        buffer.extend(bytes);
                    }
                }
                TapLine::Screen { bytes, rows, cols } => {
                    self.flow(&mut buffer, &mut out);
                    self.screen(&bytes, rows, cols, &mut out);
                }
                TapLine::Gap(n) => {
                    self.flow(&mut buffer, &mut out);
                    self.dropped += n + self.rest.len() as u64;
                    self.rest.clear();
                    self.awaiting_screen = true;
                }
                TapLine::Exit => {
                    self.flow(&mut buffer, &mut out);
                    self.finished = true;

                    // A full screen from THIS batch counts too: it goes out
                    // before the `ende` and opens the session.
                    if self.started || out.iter().any(|b| b.full_screen) {
                        out.push(self.end_block());
                    }

                    return out;
                }
            }
        }

        self.flow(&mut buffer, &mut out);

        out
    }

    /// After 409: from the start, seq 0, again only from a full screen on.
    ///
    /// `finished` resets too: if the end marker got lost in the same batch, the
    /// thread sends it again as soon as imkr is gone.
    pub fn restart(&mut self) {
        self.seq = 0;
        self.started = false;
        self.finished = false;
        self.rest.clear();
        self.awaiting_screen = true;
    }

    /// Brain surely did NOT accept the block (422, or our own bolt): its seq
    /// and all after it count as never assigned.
    ///
    /// Otherwise the next accepted run would start with a gap, and the browser
    /// would take that for lost output. This does NOT apply on a network
    /// error: there it is open whether Brain got the block.
    pub fn not_accepted(&mut self, block: &Block) {
        self.seq = self.seq.min(block.seq);
    }

    /// Brain accepted the block.
    pub fn delivered(&mut self, block: &Block) {
        if block.full_screen {
            self.started = true;
        }
    }

    /// Brain reports 422 with `grenze` and `gewicht`: bundle smaller from now on.
    ///
    /// The ratio of the two says how far the block was over the limit; ten
    /// percent off on top, so the next block is not just barely over again.
    /// Never below 1 KB: smaller does not help, it only means more requests.
    pub fn shrink(&mut self, limit: u64, weight: u64) {
        self.limit = self.limit.min(usize::try_from(limit).unwrap_or(usize::MAX));

        if weight > 0 {
            let raw = u128::try_from(self.raw).unwrap_or(u128::MAX);
            let new =
                raw.saturating_mul(u128::from(limit)).saturating_mul(9) / (u128::from(weight) * 10);
            let new = usize::try_from(new).unwrap_or(usize::MAX);
            self.raw = new.clamp(1024, self.raw.max(1024));
        }
    }

    /// A block did not arrive: count it and wait for the next full screen.
    pub fn lost(&mut self, bytes: u64) {
        self.dropped += bytes;
        self.finished = false;
        self.rest.clear();
        self.awaiting_screen = true;
    }

    fn flow(&mut self, buffer: &mut Vec<u8>, out: &mut Vec<Block>) {
        if buffer.is_empty() {
            return;
        }

        let mut bytes = std::mem::take(&mut self.rest);
        bytes.append(buffer);

        let halt = incomplete_utf8_tail(&bytes);
        self.rest = bytes.split_off(bytes.len() - halt);

        for piece in split_utf8(&bytes, self.raw) {
            out.push(self.block(piece, false, None));
        }
    }

    fn screen(&mut self, bytes: &[u8], rows: u64, cols: u64, out: &mut Vec<Block>) {
        // A full screen replaces everything before it, an incomplete
        // character too.
        self.dropped += self.rest.len() as u64;
        self.rest.clear();
        self.awaiting_screen = false;

        let pieces = split_utf8(bytes, self.raw);
        let pieces: Vec<&[u8]> = if pieces.is_empty() {
            vec![&[][..]]
        } else {
            pieces
        };

        for (i, piece) in pieces.into_iter().enumerate() {
            let size = (i == 0).then_some((rows, cols));
            out.push(self.block(piece, i == 0, size));
        }
    }

    fn end_block(&mut self) -> Block {
        let rest = std::mem::take(&mut self.rest);

        let mut block = self.raw_block(&rest, false, None);
        block.insert("ende".to_string(), true.into());

        Block {
            json: serde_json::Value::Object(block).to_string(),
            seq: self.seq - 1,
            full_screen: false,
        }
    }

    fn block(&mut self, bytes: &[u8], full_screen: bool, size: Option<(u64, u64)>) -> Block {
        let json = serde_json::Value::Object(self.raw_block(bytes, full_screen, size)).to_string();

        Block {
            json,
            seq: self.seq - 1,
            full_screen,
        }
    }

    fn raw_block(
        &mut self,
        bytes: &[u8],
        full_screen: bool,
        size: Option<(u64, u64)>,
    ) -> serde_json::Map<String, serde_json::Value> {
        let mut m = serde_json::Map::new();
        m.insert("pane".to_string(), self.pane.clone().into());
        m.insert("seq".to_string(), self.seq.into());
        self.seq += 1;

        if full_screen {
            m.insert("vollbild".to_string(), true.into());
            m.insert(
                "verworfen".to_string(),
                std::mem::take(&mut self.dropped).into(),
            );
        }

        if let Some((rows, cols)) = size {
            m.insert(
                "groesse".to_string(),
                serde_json::json!({ "rows": rows, "cols": cols }),
            );
        }

        let (field, value) = encode_bytes(bytes);
        m.insert(field.to_string(), value.into());

        m
    }
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

/// Cuts to at most `limit` bytes and keeps the END: for a command, that is
/// where it says what went wrong.
///
/// **What is measured is what goes on the wire: the JSON form.** Brain refuses
/// a result above 40 000 bytes, and command output is often colourful; every
/// ESC becomes six characters in JSON. 16 KB of raw bytes could so become up
/// to 96 KB. The `bool` says whether it was cut (`gekuerzt` in the result).
pub fn truncate_tail(bytes: &[u8], limit: usize) -> (String, bool) {
    let text = String::from_utf8_lossy(bytes);

    if json_len(&text) <= limit {
        return (text.into_owned(), false);
    }

    let note = format!("[… {} bytes cut]\n", text.len());
    let mut room = limit.saturating_sub(json_len(&note));
    let mut start = text.len();

    for (i, z) in text.char_indices().rev() {
        let weight = json_char_len(z);

        if weight > room {
            break;
        }

        room -= weight;
        start = i;
    }

    (format!("{note}{}", &text[start..]), true)
}

/// How long a character becomes in a JSON string (the way `serde_json` writes).
fn json_char_len(z: char) -> usize {
    match z {
        '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
        z if (z as u32) < 0x20 => 6,
        z => z.len_utf8(),
    }
}

fn json_len(text: &str) -> usize {
    text.chars().map(json_char_len).sum()
}

/// Runs a command and reports the result to Brain.
fn run_and_report_command(c: &Connection, command: &PaneCommand) {
    let (exit, output, aborted) = run_command(command);
    report_result(c, &command.job, exit, &output, aborted);
}

/// The command line for `lesen`, built only from address and number.
pub fn read_command_line(req: &ReadRequest) -> Vec<String> {
    vec![
        "read".into(),
        req.pane.clone(),
        "--lines".into(),
        req.lines.to_string(),
    ]
}

/// Reads the pane and reports the window content the same way as a command
/// result.
fn report_read(c: &Connection, req: &ReadRequest) {
    let (exit, output, aborted) =
        imkr_with_timeout(&read_command_line(req), Duration::from_secs(req.timeout));
    report_result(c, &req.job, exit, &output, aborted);
}

/// The command line for `sitzungen`, built from nothing but the kind.
///
/// **No `--all`.** That would query other machines over ssh; the harness stays
/// strictly local, and the agent has a grant for THIS machine, not for its
/// neighbours.
pub fn sessions_command_line() -> Vec<String> {
    vec!["ls".into(), "--json".into()]
}

/// The fields that leave from `imkr ls --json`: an ALLOWLIST.
///
/// **Why an allowlist and not a ban on `tail`.** `imkr ls --json` attaches a
/// `tail` to each pane, the bottom edge of the screen; that is content, and
/// content is only available through `lesen`, which is its own tool with its
/// own checkbox. Removing it via a denylist would work the same today; the
/// difference comes with the next imkr version. If it adds a field (a
/// preview, a clipboard, a command history), a denylist lets it through by
/// itself, silently. Here someone has to write that field down first.
///
/// So what passes is exactly what an agent needs to address and place a pane:
/// address, window, program, state, title.
fn filtered_pane(session: &str, pane: &serde_json::Value) -> serde_json::Value {
    let number = pane
        .get("pane")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    let text = |field: &str| {
        pane.get(field)
            .and_then(|w| w.as_str())
            .unwrap_or_default()
            .to_string()
    };

    let mut m = serde_json::Map::new();

    // Exactly the form `pane` expects in imkr-lesen and imkr-befehl. It is
    // ready-made here so the agent need not assemble it; a self-built address
    // is the source of mistakes this tool is meant to remove.
    m.insert("adresse".into(), format!("{session}/{number}").into());
    m.insert("pane".into(), number.into());
    m.insert(
        "fenster".into(),
        pane.get("workspace")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0)
            .into(),
    );
    // In imkr `dir` is the window name, else the directory name: what tells
    // apart agents that are all called `claude`.
    m.insert("fenster_name".into(), text("dir").into());
    m.insert("programm".into(), text("program").into());
    m.insert("zustand".into(), text("state").into());
    m.insert(
        "seit".into(),
        pane.get("since")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0)
            .into(),
    );
    m.insert("meta".into(), text("meta").into());
    m.insert("titel".into(), text("title").into());

    serde_json::Value::Object(m)
}

/// The most the session list may weigh.
///
/// **The reason is not taste but a bug that would otherwise happen silently.**
/// A result above [`RESULT_LIMIT`] goes through [`truncate_tail`], which keeps
/// the END and puts a note in front. For command output that is right (the
/// bottom says what went wrong); for JSON it yields an **invalid document**,
/// and the agent gets something it cannot read, without learning why.
///
/// Measured: 16 sessions with 10 panes weighed 3.3 kB compact. A machine with
/// 16 RUNNING sessions of 5 panes each would come to five times that and be
/// over. So cap beforehand, do not cut afterwards.
///
/// The reserve is for the note that then gets added.
const SESSIONS_BUDGET: usize = RESULT_LIMIT - 512;

/// Assembles the document; the last `without_list` sessions without panes.
fn sessions_document(sessions: &[serde_json::Value], without_list: usize) -> String {
    let limit = sessions.len().saturating_sub(without_list);
    let mut out = Vec::with_capacity(sessions.len());

    for (i, session) in sessions.iter().enumerate() {
        let mut m = session.as_object().cloned().unwrap_or_default();

        if i >= limit {
            m.remove("pane_liste");
            // Explicitly, not by absence: a missing field looks just like a
            // session without panes, and that is a different statement.
            m.insert("pane_liste_fehlt".into(), true.into());
        }

        out.push(serde_json::Value::Object(m));
    }

    let mut root = serde_json::Map::new();
    root.insert("sitzungen".into(), out.into());

    if without_list > 0 {
        root.insert(
            "gekuerzt".into(),
            serde_json::json!({
                "sitzungen_ohne_pane_liste": without_list,
                "hinweis": "Too many panes for one answer. All sessions are listed, \
                            the last ones lack their pane list. The addresses of the others \
                            are unchanged.",
            }),
        );
    }

    // Compact, not indented: indentation cost 70 % more bytes in the
    // measurement above, and those come off the panes that still fit.
    serde_json::Value::Object(root).to_string()
}

/// Projects the answer of `imkr ls --json` onto the allowlist.
///
/// What is not explicitly copied here does not leave the machine.
pub fn filter_sessions(raw: &str) -> Result<String, String> {
    let value: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| format!("Cannot read imkr ls --json: {e}"))?;

    let list = value.as_array().ok_or("imkr ls --json returned no list.")?;

    let mut sessions = Vec::new();

    for session in list {
        let name = session
            .get("name")
            .and_then(|n| n.as_str())
            .unwrap_or_default()
            .to_string();

        let mut m = serde_json::Map::new();
        m.insert("name".into(), name.clone().into());
        m.insert(
            "fenster".into(),
            session
                .get("windows")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0)
                .into(),
        );
        m.insert(
            "panes".into(),
            session
                .get("panes")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0)
                .into(),
        );

        // State count per session, as `imkr ls` shows it.
        if let Some(agents) = session.get("agents").filter(|a| a.is_object()) {
            m.insert("agenten".into(), agents.clone());
        }

        // A dormant session has no panes to read; that needs saying, otherwise
        // an agent looks for addresses that do not exist.
        if let Some(dormant) = session.get("dormant").and_then(|d| d.as_str()) {
            m.insert("ruht".into(), dormant.into());
        }

        let panes: Vec<serde_json::Value> = session
            .get("all_panes")
            .and_then(|p| p.as_array())
            .map_or_default(|p| p.iter().map(|e| filtered_pane(&name, e)).collect());

        // `pane_liste` and not `fenster_panes`: next to it `panes` is a NUMBER,
        // and "fenster_panes" reads like "panes per window", a grouping that
        // does not exist here. The list is flat, each entry names its window.
        m.insert("pane_liste".into(), panes.into());

        sessions.push(serde_json::Value::Object(m));
    }

    // Drop pane lists from the back until it fits. From the back and not by a
    // ranking: any other choice would mean deciding here which session matters
    // more, and the agent knows that, not we.
    for without_list in 0..=sessions.len() {
        let doc = sessions_document(&sessions, without_list);

        if json_len(&doc) <= SESSIONS_BUDGET {
            return Ok(doc);
        }
    }

    // Too big even without any pane list: then the session names go out alone.
    // Not more than a statement about the number of sessions is left, but it
    // is true, and invalid JSON would not be.
    Ok(sessions_document(&sessions, sessions.len()))
}

/// Lists the sessions and reports the list the same way as a command result.
///
/// **The filtering happens here, not at Brain.** The machine is the place that
/// must decide what leaves it: what is out once sits in a job book and in a
/// log, and a later filter cannot catch up with either.
fn report_sessions(c: &Connection, sessions: &SessionsRequest) {
    let (exit, raw, aborted) = imkr_with_timeout(
        &sessions_command_line(),
        Duration::from_secs(sessions.timeout),
    );

    // Only a successful answer is filtered. On a failure `raw` holds imkr's
    // message and no JSON; that goes through unchanged, because it is the
    // answer.
    if exit != Some(0) || aborted {
        report_result(c, &sessions.job, exit, &raw, aborted);
        return;
    }

    match filter_sessions(&String::from_utf8_lossy(&raw)) {
        Ok(list) => report_result(c, &sessions.job, exit, list.as_bytes(), false),
        // Unreadable means refused, not "then unfiltered": an answer we cannot
        // take apart we cannot clean either.
        Err(reason) => report_refusal(c, &sessions.job, &reason),
    }
}

/// A refused `befehl`/`lesen`: no exit code, the reason as output. None of it
/// ran, not even partly.
pub fn refusal_body(job: &serde_json::Value, reason: &str) -> String {
    serde_json::json!({
        "auftrag": job,
        "exit": null,
        "ausgabe": reason,
        "gekuerzt": false,
        "abgebrochen": false,
        "abgelehnt": true,
    })
    .to_string()
}

fn report_refusal(c: &Connection, job: &serde_json::Value, reason: &str) {
    match request(
        c,
        "POST",
        "geraete/befehl-ergebnis",
        Some(&refusal_body(job, reason)),
    ) {
        Ok(_) => log(&format!("Refusal for job {job} reported.")),
        Err(e) => log(&format!("Refusal for job {job} not reported: {e:?}")),
    }
}

/// Reports a result to `geraete/befehl-ergebnis`, for `befehl` and `lesen`.
fn report_result(
    c: &Connection,
    job: &serde_json::Value,
    exit: Option<i32>,
    output: &[u8],
    aborted: bool,
) {
    let (output, truncated) = truncate_tail(output, RESULT_LIMIT);

    // `exit` is ALWAYS present, also as null (contract): a missing field would
    // mean something else to Brain than "no exit code".
    let body = serde_json::json!({
        "auftrag": job,
        "exit": exit,
        "ausgabe": output,
        "gekuerzt": truncated,
        "abgebrochen": aborted,
    })
    .to_string();

    match request(c, "POST", "geraete/befehl-ergebnis", Some(&body)) {
        Ok(_) => log(&format!("Result for job {job} reported (exit {exit:?}).")),
        // Unknown, expired, foreign or already reported: a retry would get the
        // same answer.
        Err(HttpError::NotFound(reason)) => log(&format!(
            "Brain does not know job {job} (any more) — dropped: {reason}"
        )),
        Err(e) => log(&format!("Result for job {job} not reported: {e:?}")),
    }
}

/// The command line: into the pane's shell, or as a message to the agent in it.
pub fn command_line(command: &PaneCommand, is_agent: bool) -> Vec<String> {
    if is_agent {
        return vec![
            "msg".into(),
            "--wait".into(),
            command.pane.clone(),
            command.command.clone(),
        ];
    }

    let (session, number) = command.pane.split_once('/').unwrap_or(("", &command.pane));

    vec![
        "-s".into(),
        session.into(),
        "run".into(),
        "--pane".into(),
        number.into(),
        "--timeout".into(),
        command.timeout.to_string(),
        "--".into(),
        format!("sh -c {}", sh_quote(&command.command)),
    ]
}

/// Single quotes for the shell; a `'` inside becomes `'\''`.
///
/// **Needed because `imkr run` types the words after `--` unquoted into the
/// pane** (measured: `-- echo "a b;echo ZWEI"` gave two lines). Passed
/// separately, `sh -c ls; exit 3` would run in the pane's shell, and the
/// `exit` would close the pane. So the whole command goes as ONE ready-quoted
/// word.
pub fn sh_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

fn run_command(command: &PaneCommand) -> (Option<i32>, Vec<u8>, bool) {
    let is_agent = imkr::zustand(&command.pane) != PaneZustand::Weg;
    let start = Instant::now();

    // imkr run has its own timeout; ours is the bolt behind it, and
    // `msg --wait` has none.
    let (exit, output, mut aborted) = imkr_with_timeout(
        &command_line(command, is_agent),
        Duration::from_secs(command.timeout + 5),
    );

    // `imkr run` gives up after its timeout, but the command in the pane keeps
    // running (checked: `sleep 30` with timeout 2 was still there afterwards).
    // It is only aborted with a Ctrl+C.
    if !is_agent && start.elapsed() >= Duration::from_secs(command.timeout) {
        aborted = true;

        if let Some((session, number)) = command.pane.split_once('/') {
            let _ = Command::new("imkr")
                .args([
                    "-s",
                    session,
                    "send",
                    "--pane",
                    number,
                    "--no-enter",
                    "\u{3}",
                ])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }

    (exit, output, aborted)
}

/// Calls imkr with a timeout; after it the call is ended.
fn imkr_with_timeout(args: &[String], timeout: Duration) -> (Option<i32>, Vec<u8>, bool) {
    let mut child = match Command::new("imkr")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(k) => k,
        Err(e) => {
            return (
                None,
                format!("Could not start imkr: {e}").into_bytes(),
                false,
            )
        }
    };

    // Drain both streams in their own threads: a full pipe buffer would stall
    // the command, and the timeout would run out without it doing anything
    // wrong.
    let drain = |mut source: Box<dyn Read + Send>| {
        std::thread::spawn(move || {
            let mut buffer = Vec::new();
            let _ = source.read_to_end(&mut buffer);
            buffer
        })
    };

    let out = child.stdout.take().map(|s| drain(Box::new(s)));
    let err_out = child.stderr.take().map(|s| drain(Box::new(s)));

    let start = Instant::now();
    let mut aborted = false;

    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if start.elapsed() > timeout => {
                aborted = true;
                terminate(child.id());
                std::thread::sleep(Duration::from_millis(500));
                let _ = child.kill();
                break child.wait().ok();
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(_) => break None,
        }
    };

    let mut output = out.and_then(|h| h.join().ok()).unwrap_or_default();
    output.extend(err_out.and_then(|h| h.join().ok()).unwrap_or_default());

    (status.and_then(|s| s.code()), output, aborted)
}

// ---------------------------------------------------------------------------
// Odds and ends
// ---------------------------------------------------------------------------

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

fn clock_time(unix: i64) -> String {
    let s = unix.rem_euclid(86_400);
    format!("{:02}:{:02}", s / 3600, (s % 3600) / 60)
}

fn log(text: &str) {
    let s = now().rem_euclid(86_400);
    eprintln!(
        "[{:02}:{:02}:{:02}] leitung: {text}",
        s / 3600,
        (s % 3600) / 60,
        s % 60
    );
}

#[cfg(test)]
mod tests {
    #[test]
    fn foreign_pid_is_not_a_relay() {
        assert!(super::is_harness_name("ai-brain-harness"));
        assert!(super::is_harness_name("ai-brain-harness (deleted)"));
        assert!(!super::is_harness_name("firefox"));
        // This test process is alive but is no relay.
        assert!(!super::relay_alive(std::process::id()));
    }

    #[test]
    fn tasklist_compares_the_whole_pid() {
        let line = "\"ai-brain-harness.exe\",\"123\",\"Console\",\"1\",\"9.000 K\"";
        assert!(super::tasklist_matches(line, 123));
        assert!(!super::tasklist_matches(line, 12));
        assert!(!super::tasklist_matches("\"notepad.exe\",\"123\"", 123));
    }

    use super::*;

    #[test]
    fn refused_read_and_command_have_a_recipient() {
        assert_eq!(
            refused_job(r#"{"art":"lesen","pane":"-s/0","auftrag":"a1"}"#),
            Some(serde_json::json!("a1"))
        );
        assert_eq!(
            refused_job(r#"{"art":"befehl","pane":"x","befehl":{"befehl":"ls","auftrag":7}}"#),
            Some(serde_json::json!(7))
        );
        assert_eq!(refused_job(r#"{"art":"lesen","pane":"-s/0"}"#), None);
        assert_eq!(refused_job(r#"{"art":"tasten","auftrag":"a1"}"#), None);

        let r: serde_json::Value =
            serde_json::from_str(&refusal_body(&serde_json::json!("a1"), "Pane refused.")).unwrap();
        assert_eq!(r["exit"], serde_json::Value::Null);
        assert_eq!(r["abgelehnt"], true);
        assert_eq!(r["ausgabe"], "Pane refused.");
    }

    #[test]
    fn read_runs_only_imkr_read_whatever_comes_along() {
        let Ok(Input::Read(l)) = parse_input(
            r#"{"art":"lesen","pane":"bau/2","auftrag":"a1","befehl":"rm -rf ~","text":"x"}"#,
        ) else {
            panic!("lesen not recognised");
        };
        assert_eq!(l.lines, READ_LINES_DEFAULT);
        assert_eq!(l.timeout, COMMAND_TIMEOUT_DEFAULT);
        assert_eq!(
            read_command_line(&l),
            vec!["read", "bau/2", "--lines", "50"]
        );
    }

    #[test]
    fn read_caps_and_requires_job() {
        let Ok(Input::Read(l)) = parse_input(
            r#"{"art":"lesen","pane":"bau/2","zeilen":99999,"frist":99999,"auftrag":"a1"}"#,
        ) else {
            panic!("lesen not recognised");
        };
        assert_eq!((l.lines, l.timeout), (READ_LINES_MAX, COMMAND_TIMEOUT_MAX));

        assert!(parse_input(r#"{"art":"lesen","pane":"bau/2"}"#).is_err());
        assert!(parse_input(r#"{"art":"lesen","pane":"laptop:bau/2","auftrag":"a"}"#).is_err());
    }

    // ── Listing sessions ────────────────────────────────────────────

    #[test]
    fn sessions_runs_only_imkr_ls_json_whatever_comes_along() {
        // Everything a caller could slip in is here: a command, a text, a
        // pane, an option, a machine name. None of it may reach the command
        // line; that is fixed in `sessions_command_line()` and does not even know
        // the payload.
        let Ok(Input::Sessions(sz)) = parse_input(
            r#"{"art":"sitzungen","auftrag":"a1","befehl":"rm -rf ~","text":"x",
                "pane":"-s/0","args":["--all"],"host":"anderer"}"#,
        ) else {
            panic!("sitzungen not recognised");
        };
        assert_eq!(sz.timeout, COMMAND_TIMEOUT_DEFAULT);
        assert_eq!(sessions_command_line(), vec!["ls", "--json"]);
        // And explicitly: no --all, not even at the end.
        assert!(!sessions_command_line().iter().any(|a| a == "--all"));
    }

    #[test]
    fn sessions_caps_timeout_and_requires_job() {
        let Ok(Input::Sessions(sz)) =
            parse_input(r#"{"art":"sitzungen","frist":99999,"auftrag":7}"#)
        else {
            panic!("sitzungen not recognised");
        };
        assert_eq!(sz.timeout, COMMAND_TIMEOUT_MAX);
        assert_eq!(sz.job, serde_json::json!(7));

        // Without a job the list would have no recipient.
        assert!(parse_input(r#"{"art":"sitzungen"}"#).is_err());
        assert!(parse_input(r#"{"art":"sitzungen","auftrag":null}"#).is_err());
    }

    #[test]
    fn sessions_needs_no_pane() {
        // The other kinds' pane requirement must not apply here: the question
        // is "which panes exist".
        assert!(parse_input(r#"{"art":"sitzungen","auftrag":"a1"}"#).is_ok());
        // Counter-check that the requirement is still there at all.
        assert!(parse_input(r#"{"art":"lesen","auftrag":"a1"}"#).is_err());
    }

    #[test]
    fn sessions_filter_keeps_screen_content_in() {
        // `tail` is the bottom edge of the screen. Content is only available
        // through `lesen`, which hangs on its own checkbox.
        let raw = r#"[{"name":"imkr","panes":2,"windows":1,
            "agents":{"working":1,"idle":1},
            "all_panes":[
              {"pane":3,"program":"claude","workspace":1,"dir":"ai-brain",
               "state":"working","since":42,"meta":"opus 5 · 300k",
               "tail":"SECRET: the password is hunter2","title":"builds the relay"},
              {"pane":0,"program":"bash","workspace":1,"dir":"ai-brain",
               "state":"","since":0}
            ]}]"#;

        let filtered = filter_sessions(raw).expect("filtern");
        assert!(
            !filtered.contains("hunter2") && !filtered.contains("tail"),
            "screen content in the result: {filtered}"
        );

        let v: serde_json::Value = serde_json::from_str(&filtered).unwrap();
        let s0 = &v["sitzungen"][0];
        assert_eq!(s0["name"], "imkr");
        assert_eq!(s0["fenster"], 1);
        assert_eq!(s0["panes"], 2);
        assert_eq!(s0["agenten"]["working"], 1);

        let p0 = &s0["pane_liste"][0];
        // The address is ready-made: exactly the form imkr-lesen wants.
        assert_eq!(p0["adresse"], "imkr/3");
        assert_eq!(p0["programm"], "claude");
        assert_eq!(p0["zustand"], "working");
        assert_eq!(p0["titel"], "builds the relay");
        assert_eq!(p0["fenster_name"], "ai-brain");
        assert_eq!(p0["seit"], 42);
        assert_eq!(p0["meta"], "opus 5 · 300k");

        // A shell without an agent is listed too: a command should be able to
        // run there, and without an address nobody finds it.
        assert_eq!(s0["pane_liste"][1]["adresse"], "imkr/0");
        assert_eq!(s0["pane_liste"][1]["zustand"], "");
    }

    #[test]
    fn sessions_filter_is_an_allowlist_not_a_denylist() {
        // The actual reason for the allowlist: a field a later imkr version
        // adds. A denylist against `tail` would have let this one through
        // silently.
        let raw = r#"[{"name":"x","panes":1,"windows":1,"secret":"in my head",
            "all_panes":[{"pane":1,"program":"bash","preview":"more content",
                          "clipboard":"a token"}]}]"#;

        let filtered = filter_sessions(raw).expect("filtern");

        for foreign in ["secret", "in my head", "preview", "clipboard", "a token"] {
            assert!(
                !filtered.contains(foreign),
                "\u{201c}{foreign}\u{201d} got through: {filtered}"
            );
        }
    }

    #[test]
    fn sessions_filter_names_a_dormant_session() {
        let raw = r#"[{"name":"alt","panes":4,"windows":2,"dormant":"stopped",
            "dormant_since":1700000000}]"#;

        let v: serde_json::Value = serde_json::from_str(&filter_sessions(raw).unwrap()).unwrap();

        assert_eq!(v["sitzungen"][0]["ruht"], "stopped");
        // No addresses: there is nothing to read, and invented addresses
        // would be work that goes nowhere.
        assert_eq!(v["sitzungen"][0]["pane_liste"].as_array().unwrap().len(), 0);
    }

    #[test]
    fn sessions_filter_refuses_unreadable_input() {
        assert!(filter_sessions("no sessions here").is_err());
        assert!(filter_sessions(r#"{"name":"x"}"#).is_err());
        // Empty is fine: a machine without a session is an answer.
        let v: serde_json::Value = serde_json::from_str(&filter_sessions("[]").unwrap()).unwrap();
        assert_eq!(v["sitzungen"].as_array().unwrap().len(), 0);
    }

    #[test]
    #[allow(non_snake_case)]
    fn sessions_filter_pins_the_REAL_form_of_imkr_ls_json() {
        // Verbatim from `imkr ls --json` (machine name replaced), only with a
        // `tail` added; imkr delivers one for a waiting agent, and this test
        // run had none at the time.
        //
        // **Against the source, not against a description.** When the
        // embedded interface was built, an invented protocol was the most
        // expensive mistake of the day. A field imkr renames shows up here,
        // and not only when an agent reads empty program names.
        let raw = r#"[{"name":"avatar-imkr","panes":2,"windows":2,
            "agents":{"working":1},
            "agent_panes":[{"pane":1,"program":"claude","workspace":2,"dir":"avatar",
              "state":"working","since":883,"meta":"opus 5 \u00b7 252k",
              "tail":"Shall I use the password?","title":"Avatar finds imkr sessions"}],
            "all_panes":[
              {"pane":0,"program":"zsh","workspace":1,"dir":"agent-host","state":"",
               "since":0,"title":"agent-host@omarchy:~"},
              {"pane":1,"program":"claude","workspace":2,"dir":"avatar","state":"working",
               "since":883,"meta":"opus 5 \u00b7 252k",
               "tail":"Shall I use the password?","title":"Avatar finds imkr sessions"}]}]"#;

        let filtered = filter_sessions(raw).expect("filtern");

        // The `tail` is in BOTH lists here. `agent_panes` is a subset of
        // `all_panes`; the filter only reads the second, so the first cannot
        // let anything through.
        assert!(
            !filtered.contains("Passwort") && !filtered.contains("agent_panes"),
            "{filtered}"
        );

        let v: serde_json::Value = serde_json::from_str(&filtered).unwrap();
        let panes = v["sitzungen"][0]["pane_liste"].as_array().unwrap();

        assert_eq!(panes.len(), 2);
        assert_eq!(panes[0]["adresse"], "avatar-imkr/0");
        assert_eq!(panes[0]["programm"], "zsh");
        assert_eq!(panes[1]["adresse"], "avatar-imkr/1");
        assert_eq!(panes[1]["programm"], "claude");
        assert_eq!(panes[1]["titel"], "Avatar finds imkr sessions");
        assert_eq!(panes[1]["fenster"], 2);
    }

    #[test]
    #[allow(non_snake_case)]
    fn sessions_filter_stays_under_the_cap_and_yields_VALID_json() {
        // The bug this cap prevents: above RESULT_LIMIT `truncate_tail` kicks in,
        // which keeps the END with a note in front. For command output that is
        // right; for JSON it is a document the agent cannot read, and it does
        // not learn why.
        let mut sessions = Vec::new();

        for s in 0..40 {
            let panes: Vec<String> = (0..8)
                .map(|p| {
                    format!(
                        r#"{{"pane":{p},"program":"claude","workspace":{p},
                            "dir":"a-rather-long-directory-name-{s}",
                            "state":"working","since":1234,
                            "meta":"opus 5 · 300k",
                            "title":"a window title as long as real titles are {s}/{p}"}}"#
                    )
                })
                .collect();

            sessions.push(format!(
                r#"{{"name":"sitzung-nummer-{s}","panes":8,"windows":8,
                    "agents":{{"working":8}},"all_panes":[{}]}}"#,
                panes.join(",")
            ));
        }

        let raw = format!("[{}]", sessions.join(","));
        let filtered = filter_sessions(&raw).expect("filtern");

        // 1 ─ It fits under the limit `truncate_tail` would otherwise apply.
        assert!(
            json_len(&filtered) <= RESULT_LIMIT,
            "{} characters",
            json_len(&filtered)
        );

        // 2 ─ And it is valid JSON. That is the actual point.
        let v: serde_json::Value = serde_json::from_str(&filtered).expect("valid JSON");

        // 3 ─ EVERY session is there, also those without a pane list. An agent
        //     looking for a session should not be told it does not exist.
        assert_eq!(v["sitzungen"].as_array().unwrap().len(), 40);

        // 4 ─ And it says what is missing: explicitly, not by absence.
        let missing = v["gekuerzt"]["sitzungen_ohne_pane_liste"].as_u64().unwrap();
        assert!(missing > 0, "this amount must be cut");
        assert!(missing < 40, "not everything, something fits");

        let without: Vec<_> = v["sitzungen"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s["pane_liste_fehlt"].as_bool() == Some(true))
            .collect();

        assert_eq!(without.len() as u64, missing);
        // The omitted ones are at the END, not scattered: whoever builds in a
        // ranking decides which session matters more.
        assert!(without[0]["pane_liste"].is_null());
        assert_ne!(v["sitzungen"][0]["pane_liste"], serde_json::json!([]));
    }

    #[test]
    fn small_session_list_is_left_alone() {
        // Counter-check: the cap must do nothing in the normal case. Otherwise
        // nobody notices when it is set too tight.
        let raw = r#"[{"name":"imkr","panes":1,"windows":1,
            "all_panes":[{"pane":0,"program":"zsh","workspace":1,"dir":"x","state":""}]}]"#;

        let v: serde_json::Value = serde_json::from_str(&filter_sessions(raw).unwrap()).unwrap();

        assert!(v.get("gekuerzt").is_none(), "nothing to cut");
        assert!(v["sitzungen"][0].get("pane_liste_fehlt").is_none());
        assert_eq!(v["sitzungen"][0]["pane_liste"][0]["adresse"], "imkr/0");
    }

    #[test]
    fn refused_session_list_finds_its_job() {
        assert_eq!(
            refused_job(r#"{"art":"sitzungen","auftrag":"a1"}"#),
            Some(serde_json::json!("a1"))
        );
    }

    #[test]
    fn session_with_leading_dash_is_no_address() {
        assert!(!is_local_pane("-s/0"));
        assert!(!is_local_pane("--help/1"));
        assert!(is_local_pane("mein-bau/1"));
    }

    #[test]
    fn html_error_page_stays_out_of_the_log() {
        assert_eq!(
            reason_from("<!doctype html>\n<html><title>NetBird Service</title>"),
            "HTML page instead of JSON (proxy or restart?)"
        );
        assert_eq!(reason_from(r#"{"message":"too large"}"#), "too large");
        assert_eq!(reason_from(&"x".repeat(1000)).len(), 300);
    }

    #[test]
    fn heartbeat_is_small_and_names_missing_as_null() {
        let r: serde_json::Value = serde_json::from_str(&heartbeat_body(None, None)).unwrap();
        assert_eq!(r["imkr"], serde_json::Value::Null);
        assert_eq!(r["pane"], serde_json::Value::Null);
        assert_eq!(r["version"], env!("CARGO_PKG_VERSION"));

        let r = heartbeat_body(Some("0.21.70"), Some("default/0"));
        assert!(r.len() < 100);
    }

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

    #[test]
    fn page_with_own_seq_does_not_disturb_keys() {
        let t = Instant::now();
        let mut o = InputOrder::new();
        let key = |n: u64| format!(r#"{{"art":"tasten","pane":"imkr/3","b64":"YQ==","seq":{n}}}"#);
        assert_eq!(o.arrive(key(0), t), vec![key(0)]);
        let page = r#"{"art":"seite","seq":7}"#.to_string();
        assert_eq!(o.arrive(page.clone(), t), vec![page]);
        assert_eq!(o.arrive(key(1), t), vec![key(1)]);
    }

    #[test]
    fn job_even_from_unreadable_send() {
        let data = r#"{"art":"senden","pane":"","session":"bau","text":"x","enter":true,"auftrag":"9f1c"}"#;
        assert!(parse_input(data).is_err());
        assert_eq!(send_job(data), Some(serde_json::json!("9f1c")));
        assert_eq!(send_job(r#"{"art":"senden","pane":1}"#), None);
        assert_eq!(send_job(r#"{"art":"befehl","auftrag":"9f1c"}"#), None);
    }

    fn b64(bytes: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    fn json(s: &str) -> serde_json::Value {
        serde_json::from_str(s).unwrap()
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

    #[test]
    fn switch_is_fail_closed() {
        let now = 1_000_000;

        assert_eq!(switch_state(None, now), SwitchState::Off, "no file = off");
        assert_eq!(
            switch_state(Some("broken"), now),
            SwitchState::Off,
            "unreadable = off"
        );
        assert_eq!(
            switch_state(Some(r#"{"bis":999999}"#), now),
            SwitchState::Off,
            "expired = off"
        );
        assert_eq!(
            switch_state(Some(r#"{"bis":1000000}"#), now),
            SwitchState::Off,
            "exactly now = off"
        );
        assert_eq!(
            switch_state(
                Some(&format!(r#"{{"bis":{}}}"#, now + MAX_DURATION + 1)),
                now
            ),
            SwitchState::Off,
            "beyond the maximum = off, not capped"
        );
        assert_eq!(
            switch_state(Some(r#"{"bis":1001800}"#), now),
            SwitchState::Manual(1_001_800)
        );
    }

    // ── The precedence rule, one test per table row ─────────────────
    //
    // | veto | bis valid | auto | result |
    // |---|---|---|---|
    // | yes  | —    | —    | Veto: OFF         |
    // | no   | yes  | —    | VonHand: ON       |
    // | no   | no   | yes  | Automatisch: ON   |
    // | no   | no   | no   | Aus               |

    /// Row 1: the veto beats EVERYTHING. Also a valid manual period, also a
    /// grant. Otherwise "off" would be a request and not an instruction.
    #[test]
    fn row_1_veto_beats_everything() {
        let now = 1_000_000;

        for datei in [
            r#"{"bis":0,"auto":false,"veto":true}"#,
            r#"{"bis":1001800,"auto":false,"veto":true}"#,
            r#"{"bis":0,"auto":true,"veto":true}"#,
            r#"{"bis":1001800,"auto":true,"veto":true}"#,
        ] {
            let state = switch_state(Some(datei), now);

            assert_eq!(state, SwitchState::Veto, "{datei}");
            assert!(!state.is_on(), "{datei}");
        }
    }

    /// Row 2: manual beats the grant, and is the only thing with an expiry.
    #[test]
    fn row_2_manual_holds_and_expires() {
        let now = 1_000_000;

        assert_eq!(
            switch_state(Some(r#"{"bis":1001800,"auto":false,"veto":false}"#), now),
            SwitchState::Manual(1_001_800)
        );
        // Even with a grant next to it the manual switch wins: it names an
        // expiry, and whoever set it should find it again in `status`.
        assert_eq!(
            switch_state(Some(r#"{"bis":1001800,"auto":true,"veto":false}"#), now),
            SwitchState::Manual(1_001_800)
        );
        // When the manual period expires, the grant takes over: no hole.
        assert_eq!(
            switch_state(Some(r#"{"bis":999999,"auto":true,"veto":false}"#), now),
            SwitchState::Automatic
        );
    }

    /// Row 3: on automatically, without expiry. The condition lives in AI Brain.
    #[test]
    fn row_3_automatic_holds_without_expiry() {
        let now = 1_000_000;
        let state = switch_state(Some(r#"{"bis":0,"auto":true,"veto":false}"#), now);

        assert_eq!(state, SwitchState::Automatic);
        assert!(state.is_on());
        // No "bis": an invented expiry would be a number nobody could rely on.
        assert!(!matches!(state, SwitchState::Manual(_)));
        // And no maximum duration that would drop it after 8 h: that would be
        // "install the harness = everything runs" with an expiry date.
        assert_eq!(
            switch_state(
                Some(r#"{"bis":0,"auto":true,"veto":false}"#),
                now + 100 * MAX_DURATION
            ),
            SwitchState::Automatic
        );
    }

    /// Row 4: nothing set is off, and distinguishable from the veto.
    #[test]
    fn row_4_nothing_set_is_off_not_vetoed() {
        let now = 1_000_000;
        let state = switch_state(Some(r#"{"bis":0,"auto":false,"veto":false}"#), now);

        assert_eq!(state, SwitchState::Off);
        assert!(!state.is_on());
        // The difference is not cosmetic: under a veto the service does not
        // even ask for the grant, under "off" it does.
        assert_ne!(state, SwitchState::Veto);
        assert_eq!(state.word(), "aus");
        assert_eq!(SwitchState::Veto.word(), "abgeschaltet");
    }

    /// A file from before the veto reads unchanged.
    #[test]
    fn old_switch_file_still_holds() {
        // This is exactly how it used to sit in the config directory. Whoever
        // updates should not lose their running relay.
        assert_eq!(
            switch_state(Some(r#"{"bis":1001800}"#), 1_000_000),
            SwitchState::Manual(1_001_800)
        );
    }

    // ── AI Brain's answer ──────────────────────────────────────────

    #[test]
    fn grant_is_in_geraete_ich() {
        let with = r#"{"id":"a5","name":"My laptop","besitzer":"Alice",
            "imkr":{"freigegeben":true,"sehen":1,"befehlen":1,"channels":["avatar-1"]}}"#;

        assert_eq!(grant_from_me(with), Some(true));
        assert_eq!(channels_from_me(with), vec!["avatar-1".to_string()]);

        let without = r#"{"id":"a5","name":"My laptop",
            "imkr":{"freigegeben":false,"sehen":0,"befehlen":0,"channels":[]}}"#;

        assert_eq!(grant_from_me(without), Some(false));
        assert_eq!(channels_from_me(without), Vec::<String>::new());
    }

    #[test]
    #[allow(non_snake_case)]
    fn instance_without_the_field_does_NOT_say_no() {
        // The difference everything hangs on: `None` means "no answer", and
        // then the automatic relay does not open; but it does not hang up one
        // that was rightly up either. An older instance answers exactly like
        // this.
        let old = r#"{"id":"a5","name":"My laptop","besitzer":"Alice"}"#;

        assert_eq!(grant_from_me(old), None);
        assert_eq!(grant_from_me("no answer"), None);
        assert_eq!(grant_from_me(r#"{"imkr":null}"#), None);
        assert_eq!(channels_from_me(old), Vec::<String>::new());
    }

    #[test]
    fn heartbeat_brings_the_names_too() {
        let with = r#"{"freigabe":true,"channels":["avatar-1","workshop"]}"#;

        assert_eq!(
            channels_in_beat(with),
            Some(vec!["avatar-1".to_string(), "workshop".to_string()])
        );
        // An empty list means "none right now" …
        assert_eq!(
            channels_in_beat(r#"{"freigabe":false,"channels":[]}"#),
            Some(vec![])
        );
        // … the MISSING field means "no answer". An older instance says nothing
        // about it, and then the bar should keep what it has.
        assert_eq!(channels_in_beat(r#"{"freigabe":true}"#), None);
        assert_eq!(channels_in_beat(""), None);
    }

    #[test]
    fn heartbeat_brings_the_grant() {
        assert_eq!(grant_in_beat(r#"{"freigabe":true}"#), Some(true));
        assert_eq!(grant_in_beat(r#"{"freigabe":false}"#), Some(false));
        // 204 without a body: an older instance. No statement, so no change to
        // the switch; otherwise a partial rollout would hang up every
        // automatic relay.
        assert_eq!(grant_in_beat(""), None);
        assert_eq!(grant_in_beat("<html>502</html>"), None);
        assert_eq!(grant_in_beat(r#"{"freigabe":"ja"}"#), None);
    }

    /// And the new file stays readable for an OLDER harness.
    #[test]
    fn new_switch_file_does_not_break_an_older_harness() {
        // The old one required `bis`. That is why `change_switch` writes all
        // three fields, even empty ones: a file without `bis` would be
        // unreadable for it, which sets it to OFF (right), but it should be
        // able to judge the state at all.
        #[derive(serde::Deserialize)]
        struct Old {
            #[serde(rename = "bis")]
            until: i64,
        }

        let new = serde_json::to_string(&SwitchFile {
            until: 0,
            auto: true,
            veto: false,
        })
        .unwrap();

        let old: Old = serde_json::from_str(&new).expect("the old harness reads the file");

        // It sees `bis: 0`, so "expired", so off. An old harness loses an
        // automatic relay; it does not switch one on by accident.
        assert_eq!(old.until, 0);
    }

    #[test]
    fn durations() {
        assert_eq!(parse_duration("30m"), Ok(1800));
        assert_eq!(parse_duration("2h"), Ok(7200));
        assert_eq!(parse_duration("90s"), Ok(90));
        assert_eq!(parse_duration("15"), Ok(900));
        assert!(parse_duration("9h").is_err());
        assert!(parse_duration("0m").is_err());
        assert!(parse_duration("soon").is_err());
    }

    #[test]
    fn only_panes_on_this_machine() {
        assert!(is_local_pane("imkr/3"));
        assert!(is_local_pane("ai-brain_2.x/10"));
        assert!(!is_local_pane("server:api/1"), "foreign machine");
        assert!(!is_local_pane("imkr"));
        assert!(!is_local_pane("imkr/"));
        assert!(!is_local_pane("/3"));
        assert!(!is_local_pane("imkr/3/4"));
        assert!(
            !is_local_pane("imkr/claude"),
            "numbers only: a name could move"
        );
    }

    #[test]
    fn parse_inputs() {
        assert_eq!(
            parse_input(r#"{"art":"erstbild","pane":"imkr/3"}"#),
            Ok(Input::FirstFrame {
                pane: "imkr/3".into()
            })
        );
        assert_eq!(
            parse_input(r#"{"art":"tasten","pane":"imkr/3","b64":"bHMN"}"#),
            Ok(Input::Keys {
                pane: "imkr/3".into(),
                b64: "bHMN".into()
            })
        );
        assert_eq!(
            parse_input(r#"{"art":"groesse","cols":80,"rows":24}"#),
            Ok(Input::Resize)
        );
        assert_eq!(
            parse_input(r#"{"art":"ende","pane":"imkr/3"}"#),
            Ok(Input::End {
                pane: "imkr/3".into()
            })
        );
        assert!(parse_input(r#"{"art":"tasten","pane":"imkr/3","b64":"%%"}"#).is_err());
        assert!(parse_input(r#"{"art":"erstbild","pane":"laptop:imkr/3"}"#).is_err());
        assert!(parse_input(r#"{"art":"erstbild"}"#).is_err());
        assert!(parse_input(r#"{"art":"loeschen","pane":"imkr/3"}"#).is_err());
    }

    #[test]
    fn command_nested_and_flat() {
        let expected = Input::Command(PaneCommand {
            pane: "imkr/1".into(),
            command: "ls".into(),
            timeout: 600,
            job: json("42"),
        });

        assert_eq!(
            parse_input(
                r#"{"art":"befehl","pane":"imkr/1","befehl":{"befehl":"ls","frist":9999,"auftrag":42}}"#
            ),
            Ok(expected)
        );

        let Ok(Input::Command(flat)) =
            parse_input(r#"{"art":"befehl","pane":"imkr/1","befehl":"ls","auftrag":"a-1"}"#)
        else {
            panic!("flat command not parsed");
        };
        assert_eq!(flat.timeout, COMMAND_TIMEOUT_DEFAULT);
        assert_eq!(flat.job, json(r#""a-1""#));

        assert!(
            parse_input(r#"{"art":"befehl","pane":"imkr/1","befehl":{"befehl":"ls"}}"#).is_err(),
            "without auftrag there would be no recipient"
        );
    }

    fn event(seq: u64, key: &str) -> String {
        format!(r#"{{"art":"tasten","pane":"default/0","b64":"{key}","seq":{seq}}}"#)
    }

    fn keys(out: &[String]) -> String {
        out.iter()
            .map(|d| json(d)["b64"].as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn inputs_are_ordered() {
        let t0 = Instant::now();
        let mut o = InputOrder::new();

        assert_eq!(keys(&o.arrive(event(1, "e"), t0)), "e");
        assert!(o.arrive(event(3, "h"), t0).is_empty(), "2 still missing");
        assert_eq!(keys(&o.arrive(event(2, "c"), t0)), "ch");
        assert_eq!(keys(&o.arrive(event(4, "o"), t0)), "o");
        assert!(
            o.tick(t0 + Duration::from_secs(5)).is_empty(),
            "nothing open"
        );
    }

    #[test]
    fn gap_holds_at_most_300_ms() {
        let t0 = Instant::now();
        let mut o = InputOrder::new();

        o.arrive(event(1, "a"), t0);
        assert_eq!(o.arrive(event(3, "c"), t0), Vec::<String>::new());
        assert_eq!(
            o.arrive(event(4, "d"), t0 + Duration::from_millis(100)),
            Vec::<String>::new()
        );
        assert!(
            o.tick(t0 + Duration::from_millis(250)).is_empty(),
            "keep waiting"
        );
        assert_eq!(keys(&o.tick(t0 + Duration::from_millis(300))), "cd");

        // The straggler goes through at once instead of getting lost.
        assert_eq!(
            keys(&o.arrive(event(2, "b"), t0 + Duration::from_millis(400))),
            "b"
        );
        assert_eq!(
            keys(&o.arrive(event(5, "e"), t0 + Duration::from_millis(400))),
            "e"
        );
    }

    #[test]
    fn without_seq_and_new_count() {
        let t0 = Instant::now();
        let mut o = InputOrder::new();

        let without = r#"{"art":"erstbild","pane":"default/0"}"#.to_string();
        assert_eq!(o.arrive(without.clone(), t0), vec![without]);

        o.arrive(event(40, "x"), t0);
        assert_eq!(o.arrive(event(42, "z"), t0), Vec::<String>::new());

        // A freshly opened view counts from 0: the buffered part goes out first.
        assert_eq!(keys(&o.arrive(event(0, "n"), t0)), "zn");
        assert_eq!(keys(&o.arrive(event(1, "e"), t0)), "e");
    }

    #[test]
    fn web_inputs() {
        assert_eq!(
            parse_input(r#"{"art":"zuschauer","seq":3}"#),
            Ok(Input::Viewer)
        );
        assert_eq!(parse_input(r#"{"art":"seite","seq":4}"#), Ok(Input::Page));

        let Ok(Input::Send(s)) = parse_input(
            r#"{"art":"senden","seq":5,"auftrag":"s-1","host":null,"session":"default","pane":2,"text":"ls","enter":true}"#,
        ) else {
            panic!("senden not parsed");
        };
        assert_eq!(
            (s.session.as_str(), s.pane, s.enter, s.host),
            ("default", 2, true, None)
        );

        let Ok(Input::Send(s)) = parse_input(
            r#"{"art":"senden","auftrag":7,"host":"laptop","session":"imker","pane":"0","text":""}"#,
        ) else {
            panic!("pane as text not parsed");
        };
        assert_eq!(
            (s.pane, s.enter, s.host.as_deref()),
            (0, false, Some("laptop"))
        );

        let Ok(Input::Send(without)) =
            parse_input(r#"{"art":"senden","session":"x","pane":"1","text":"a","enter":true}"#)
        else {
            panic!("senden without auftrag (Brain contract) not parsed");
        };
        assert_eq!(without.job, None);
        assert!(
            parse_input(r#"{"art":"senden","auftrag":1,"session":"a b","pane":1,"text":"a"}"#)
                .is_err()
        );
        assert!(
            parse_input(r#"{"art":"senden","auftrag":1,"session":"x","pane":-1,"text":"a"}"#)
                .is_err()
        );
    }

    #[test]
    fn foreign_machines_stay_out() {
        let raw = r#"{"machine":"laptop","version":"0.21.68","device":null,"sessions":[{"name":"imker"}],"hosts":[{"host":"agent-host","sessions":[]}]}"#;
        let (machine, state) = filter_state(raw).unwrap();
        let state = json(&state);

        assert_eq!(machine, "laptop");
        assert_eq!(state["hosts"], json("[]"));
        assert_eq!(state["sessions"][0]["name"], "imker", "own stays");
        assert!(filter_state("{}").is_err());

        let id = "011dbb98-3dee-4a43";
        assert!(host_allowed(None, "laptop", "harness-probe", id));
        assert!(host_allowed(Some("laptop"), "laptop", "harness-probe", id));
        assert!(
            host_allowed(Some("harness-probe"), "laptop", "harness-probe", id),
            "device name from Brain"
        );
        assert!(
            host_allowed(Some("harness-probe 011d"), "laptop", "harness-probe", id),
            "with suffix"
        );
        assert!(host_allowed(
            Some("harness-probe·011dbb"),
            "laptop",
            "harness-probe",
            id
        ));
        assert!(
            !host_allowed(Some("harness-probe 99ab"), "laptop", "harness-probe", id),
            "foreign suffix"
        );
        assert!(
            !host_allowed(Some("harness-probe-x"), "laptop", "harness-probe", id),
            "too short"
        );
        assert!(!host_allowed(
            Some("agent-host"),
            "laptop",
            "harness-probe",
            id
        ));
    }

    #[test]
    fn command_lines() {
        let b = PaneCommand {
            pane: "imkr/3".into(),
            command: "echo 'a b'".into(),
            timeout: 30,
            job: json("1"),
        };

        assert_eq!(
            command_line(&b, false),
            [
                "-s",
                "imkr",
                "run",
                "--pane",
                "3",
                "--timeout",
                "30",
                "--",
                r"sh -c 'echo '\''a b'\'''"
            ]
        );
        assert_eq!(
            command_line(&b, true),
            ["msg", "--wait", "imkr/3", "echo 'a b'"]
        );
    }

    #[test]
    fn quoting() {
        assert_eq!(sh_quote("ls; exit 3"), "'ls; exit 3'");
        assert_eq!(sh_quote("it's"), r"'it'\''s'");
    }

    #[test]
    fn tap_lines() {
        assert_eq!(
            parse_tap_line(&format!(
                r#"{{"screen":"{}","rows":24,"cols":80}}"#,
                b64(b"hallo")
            )),
            Some(TapLine::Screen {
                bytes: b"hallo".to_vec(),
                rows: 24,
                cols: 80
            })
        );
        assert_eq!(
            parse_tap_line(&format!(r#"{{"out":"{}"}}"#, b64(b"x"))),
            Some(TapLine::Output(b"x".to_vec()))
        );
        assert_eq!(
            parse_tap_line(r#"{"gap":412000}"#),
            Some(TapLine::Gap(412_000))
        );
        assert_eq!(parse_tap_line(r#"{"exit":true}"#), Some(TapLine::Exit));
        assert_eq!(parse_tap_line("not json"), None);
    }

    #[test]
    fn incomplete_utf8() {
        let ae = "ä".as_bytes(); // C3 A4
        let euro = "€".as_bytes(); // E2 82 AC

        assert_eq!(incomplete_utf8_tail(b"abc"), 0);
        assert_eq!(incomplete_utf8_tail(ae), 0);
        assert_eq!(incomplete_utf8_tail(&ae[..1]), 1);
        assert_eq!(incomplete_utf8_tail(&euro[..2]), 2);
        assert_eq!(incomplete_utf8_tail(&[b'a', euro[0]]), 1);
        assert_eq!(incomplete_utf8_tail(&[0xF0, 0x9F, 0x98]), 3);
        assert_eq!(incomplete_utf8_tail(&[]), 0);
    }

    #[test]
    fn text_or_b64() {
        assert_eq!(encode_bytes(b"ls -la\r\n").0, "text");
        // All ESC: six times as long escaped, base64 only 4/3.
        assert_eq!(encode_bytes(&[0x1b; 30]).0, "b64");
        assert_eq!(encode_bytes(&[0xff, 0xfe]).0, "b64", "not UTF-8");
    }

    fn parse(blocks: &[Block]) -> Vec<serde_json::Value> {
        blocks.iter().map(|b| json(&b.json)).collect()
    }

    #[test]
    fn before_first_full_screen_only_counted() {
        let mut b = Bundler::new("imkr/3");
        let out = b.take_lines(vec![
            TapLine::Output(b"before".to_vec()),
            TapLine::Screen {
                bytes: b"frame".to_vec(),
                rows: 24,
                cols: 80,
            },
            TapLine::Output(b"a".to_vec()),
            TapLine::Output(b"b".to_vec()),
        ]);
        let out = parse(&out);

        assert_eq!(out.len(), 2, "two out bundled into one block");
        assert_eq!(out[0]["seq"], 0);
        assert_eq!(out[0]["vollbild"], true);
        assert_eq!(out[0]["verworfen"], 6);
        assert_eq!(out[0]["groesse"], json(r#"{"rows":24,"cols":80}"#));
        assert_eq!(out[0]["text"], "frame");
        assert_eq!(out[1]["seq"], 1);
        assert_eq!(out[1]["text"], "ab");
        assert!(out[1].get("vollbild").is_none());
    }

    #[test]
    fn gap_drops_until_next_full_screen() {
        let mut b = Bundler::new("imkr/3");
        b.take_lines(vec![TapLine::Screen {
            bytes: b"x".to_vec(),
            rows: 1,
            cols: 1,
        }]);

        let out = parse(&b.take_lines(vec![
            TapLine::Gap(1000),
            TapLine::Output(b"old".to_vec()),
            TapLine::Screen {
                bytes: b"neu".to_vec(),
                rows: 1,
                cols: 1,
            },
        ]));

        assert_eq!(out.len(), 1);
        assert_eq!(out[0]["seq"], 1, "seq stays gapless");
        assert_eq!(out[0]["verworfen"], 1003);
    }

    #[test]
    fn utf8_is_held_across_block_boundaries() {
        let mut b = Bundler::new("imkr/3");
        b.take_lines(vec![TapLine::Screen {
            bytes: vec![],
            rows: 1,
            cols: 1,
        }]);

        let ae = "ä".as_bytes();
        let first_part = parse(&b.take_lines(vec![TapLine::Output(vec![b'a', ae[0]])]));
        let then_part = parse(&b.take_lines(vec![TapLine::Output(vec![ae[1], b'b'])]));

        assert_eq!(first_part[0]["text"], "a");
        assert_eq!(then_part[0]["text"], "äb");
    }

    #[test]
    fn large_is_chunked_and_stays_under_the_limit() {
        let mut b = Bundler::new(&format!("{}/1", "s".repeat(100)));

        // The worst case for text: all control characters.
        let screen: Vec<u8> = (0..100_000u32).map(|i| (i % 32) as u8).collect();
        let colourful: Vec<u8> = (0..150_000u32)
            .map(|i| if i % 2 == 0 { 0x1b } else { b'[' })
            .collect();
        let umlauts = "äöü€".repeat(30_000).into_bytes();

        let out = b.take_lines(vec![
            TapLine::Screen {
                bytes: screen,
                rows: 1000,
                cols: 1000,
            },
            TapLine::Output(colourful),
            TapLine::Output(umlauts.clone()),
        ]);

        assert!(out.len() > 5);
        for (i, block) in out.iter().enumerate() {
            assert!(
                block.json.len() <= BLOCK_LIMIT,
                "block {i} weighs {}",
                block.json.len()
            );
        }

        let out = parse(&out);
        for (i, block) in out.iter().enumerate() {
            assert_eq!(block["seq"], i as u64);
        }
        assert_eq!(out[0]["vollbild"], true);
        assert!(
            out[1].get("vollbild").is_none(),
            "only the first piece is a full screen"
        );

        // The umlauts arrive as text, not cut apart.
        let text: String = out
            .iter()
            .filter_map(|b| b.get("text").and_then(|t| t.as_str()))
            .collect();
        assert!(text.ends_with(&"äöü€".repeat(100)));
    }

    #[test]
    fn end_carries_rest_and_marker() {
        let mut b = Bundler::new("imkr/3");
        for block in b.take_lines(vec![TapLine::Screen {
            bytes: b"x".to_vec(),
            rows: 1,
            cols: 1,
        }]) {
            b.delivered(&block);
        }
        let out = parse(&b.take_lines(vec![TapLine::Output(b"bye".to_vec()), TapLine::Exit]));

        assert_eq!(out.len(), 2);
        assert_eq!(out[1]["ende"], true);
        assert_eq!(out[1]["seq"], 2);
        assert!(b.finished);
    }

    #[test]
    fn no_end_without_start() {
        let mut b = Bundler::new("imkr/3");
        let out = b.take_lines(vec![TapLine::Output(b"before".to_vec()), TapLine::Exit]);

        assert!(
            out.is_empty(),
            "an ende without a full screen would hit the whole device's session"
        );
        assert!(b.finished);

        // A full screen that never arrived opens no session either.
        let mut b = Bundler::new("imkr/3");
        b.take_lines(vec![TapLine::Screen {
            bytes: b"x".to_vec(),
            rows: 1,
            cols: 1,
        }]);
        assert!(b.take_lines(vec![TapLine::Exit]).is_empty());

        // In the same batch it counts: it goes out before the ende.
        let mut b = Bundler::new("imkr/3");
        let out = parse(&b.take_lines(vec![
            TapLine::Screen {
                bytes: b"x".to_vec(),
                rows: 1,
                cols: 1,
            },
            TapLine::Exit,
        ]));
        assert_eq!(out.len(), 2);
        assert_eq!(out[1]["ende"], true);
    }

    #[test]
    fn after_422_bundle_smaller() {
        let mut b = Bundler::new("imkr/3");
        b.shrink(20_000, 50_000);

        assert_eq!(b.limit, 20_000);
        assert_eq!(b.raw, RAW_BLOCK * 9 / 25);

        let colourful: Vec<u8> = (0..100_000u32).map(|i| (i % 32) as u8).collect();
        let out = b.take_lines(vec![TapLine::Screen {
            bytes: colourful,
            rows: 1,
            cols: 1,
        }]);

        assert!(out.iter().all(|block| block.json.len() <= 20_000));

        b.shrink(1, 1_000_000);
        assert_eq!(b.raw, 1024, "never below 1 KB");

        // The refused block gives its seq back: the next run starts where the
        // refused one started.
        let first = out.into_iter().next().unwrap();
        b.not_accepted(&first);
        b.lost(0);
        let new = parse(&b.take_lines(vec![TapLine::Screen {
            bytes: b"y".to_vec(),
            rows: 1,
            cols: 1,
        }]));
        assert_eq!(new[0]["seq"], 0);
    }

    #[test]
    fn after_409_from_the_start() {
        let mut b = Bundler::new("imkr/3");
        b.take_lines(vec![TapLine::Screen {
            bytes: b"x".to_vec(),
            rows: 1,
            cols: 1,
        }]);
        b.restart();

        let out = parse(&b.take_lines(vec![
            TapLine::Output(b"too early".to_vec()),
            TapLine::Screen {
                bytes: b"y".to_vec(),
                rows: 1,
                cols: 1,
            },
        ]));

        assert_eq!(out.len(), 1);
        assert_eq!(out[0]["seq"], 0);
        assert_eq!(out[0]["vollbild"], true);
    }

    #[test]
    fn truncate_keeps_the_end() {
        assert_eq!(truncate_tail(b"short", 100), ("short".to_string(), false));

        let long = format!("{}ENDE", "ä".repeat(20_000));
        let (k, truncated) = truncate_tail(long.as_bytes(), RESULT_LIMIT);

        assert!(truncated);
        assert!(k.len() <= RESULT_LIMIT);
        assert!(k.starts_with("[… "));
        assert!(k.ends_with("ENDE"));
    }

    #[test]
    fn colourful_output_stays_under_brains_limit() {
        // 16 KB of ESC would be small raw, but 96 KB in JSON.
        let colourful = vec![0x1b_u8; 16 * 1024];
        let (k, truncated) = truncate_tail(&colourful, RESULT_LIMIT);

        assert!(truncated);
        assert!(serde_json::to_string(&k).unwrap().len() - 2 <= RESULT_LIMIT);

        let body = serde_json::json!({
            "auftrag": "x".repeat(100), "exit": null, "ausgabe": k,
            "gekuerzt": true, "abgebrochen": false,
        })
        .to_string();
        assert!(
            body.len() <= 40_000,
            "Brain refuses above 40 000 bytes: {}",
            body.len()
        );

        // The measurement agrees with serde_json.
        for z in ["a", "\"", "\\", "\n", "\u{1}", "\u{7f}", "ä", "€", "😀"] {
            assert_eq!(
                json_len(z),
                serde_json::to_string(z).unwrap().len() - 2,
                "{z:?}"
            );
        }
    }
}
