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

mod befehl;
mod buendler;
mod dienst;
mod eingabe;
mod geraet;
mod http;
mod prozess;
mod schalter;
mod steuerung;
mod verwaltung;
mod zuschauer;
mod zustand;

use std::time::Duration;

pub use dienst::{autostart_ein, stand_wort};
pub use verwaltung::{reachability, summary, verwalten, Reachability};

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
