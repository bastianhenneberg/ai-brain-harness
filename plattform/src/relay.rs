//! The relay's files on disk, and what they say, for the harness and the tray.
//!
//! ## Why this is here and not in the harness
//!
//! The tray used to start `ai-brain-harness leitung status --json` every two
//! seconds only to read three small files and check one process. That was a
//! process start per tick, all day, for an answer that sits on disk. Now the
//! tray reads the files itself, and so that it reads them exactly the way the
//! harness writes them, both take the names, the formats and the rules from
//! here. A second copy in the tray would drift at the worst spot: a switch
//! rule the bar shows differently from the relay that obeys it.
//!
//! What still needs the harness (the stored connection, which needs the
//! harness's config loader) stays there; see `ai-brain-tray`'s `harness.rs`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::process::harness_alive;

/// The switch: `{"bis": <unix>, "auto": bool, "veto": bool}`.
pub const SWITCH_FILE: &str = "leitung.json";
/// The PID of the running relay, written by `leitung laufen`.
pub const PID_FILE: &str = "leitung.pid";
/// How the relay is doing, see [`RelayState`].
pub const STATE_FILE: &str = "leitung-zustand.json";
/// The relay's log.
pub const LOG_FILE: &str = "leitung.log";
/// The stored connection (instance, device access).
pub const CONNECTION_FILE: &str = "connection.json";
/// The device name as the instance last told it.
pub const DEVICE_FILE: &str = "geraet.json";

/// The relay cannot be switched on by hand for longer than this at once.
pub const MAX_DURATION: i64 = 8 * 3600;

/// The folder all of these live in.
///
/// **It keeps its name `ai-brain-cli` even though the program is now called
/// `ai-brain-harness`**; see `old_config_dir` in the harness for why.
pub fn store_dir() -> Result<PathBuf, String> {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        return Ok(PathBuf::from(xdg).join("ai-brain-cli"));
    }

    // On Windows this belongs in %APPDATA%, not in a hidden folder in the
    // home directory. XDG does not exist there.
    if cfg!(windows) {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            return Ok(PathBuf::from(appdata).join("ai-brain-cli"));
        }
    }

    Ok(crate::home_dir()?.join(".config").join("ai-brain-cli"))
}

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
pub struct SwitchFile {
    /// Switched on by hand, until this time. 0 means: not.
    #[serde(rename = "bis", default)]
    pub until: i64,
    /// On automatically while a channel has granted this machine. Only the
    /// service sets and clears it, after asking AI Brain. No expiry: the
    /// condition is the grant.
    #[serde(default)]
    pub auto: bool,
    /// The human switched off. Holds until the next switch-on.
    #[serde(default)]
    pub veto: bool,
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

    /// Until when the MANUAL switch holds. The automatic relay has no "until".
    pub fn until(self) -> Option<i64> {
        match self {
            SwitchState::Manual(until) => Some(until),
            _ => None,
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

/// How the relay is doing, for the tray, which only displays it.
///
/// A file instead of a socket: this way there is no second path into the
/// running process.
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

/// Does what a relay left in the state file still count?
///
/// Only while the process lives, or when it hung up for good, so the reason
/// stays visible. What a crashed process left behind does not count.
pub fn state_counts(relay_state: &RelayState, relay_alive: bool) -> bool {
    relay_alive || relay_state.state == "aufgelegt"
}

/// The state file in `dir`; `None` if missing or unreadable.
pub fn read_state(dir: &Path) -> Option<RelayState> {
    let raw = std::fs::read_to_string(dir.join(STATE_FILE)).ok()?;

    serde_json::from_str::<RelayState>(&raw).ok()
}

/// The PID in `dir`'s PID file, alive or not.
pub fn read_pid(dir: &Path) -> Option<u32> {
    std::fs::read_to_string(dir.join(PID_FILE))
        .ok()?
        .trim()
        .parse()
        .ok()
}

/// The PID of the running relay, if one runs.
///
/// `laufen` writes the marker itself, so a relay someone holds in the
/// foreground by hand counts too. A number whose process is gone, or that a
/// foreign program carries by now, is no relay: see [`harness_alive`].
pub fn running_pid(dir: &Path) -> Option<u32> {
    read_pid(dir).filter(|pid| harness_alive(*pid))
}

/// The switch as it stands in `dir` at `now`.
pub fn switch_now(dir: &Path, now: i64) -> SwitchState {
    switch_state(
        std::fs::read_to_string(dir.join(SWITCH_FILE))
            .ok()
            .as_deref(),
        now,
    )
}

/// Everything about the relay that the files in `dir` say, without a single
/// process start and without the network.
///
/// The JSON keys are those of `leitung status --json`; the harness builds that
/// answer from this, and the tray reads this directly.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LocalStatus {
    #[serde(rename = "an")]
    pub on: bool,
    #[serde(rename = "bis")]
    pub until: Option<i64>,
    #[serde(rename = "grund")]
    pub reason: &'static str,
    #[serde(rename = "prozess")]
    pub process: Option<u32>,
    #[serde(rename = "lage")]
    pub relay_state: Option<RelayState>,
    #[serde(rename = "protokoll")]
    pub log: PathBuf,
}

pub fn local_status(dir: &Path, now: i64) -> LocalStatus {
    let process = running_pid(dir);
    let state = switch_now(dir, now);

    LocalStatus {
        on: state.is_on(),
        until: state.until(),
        reason: state.word(),
        process,
        relay_state: read_state(dir).filter(|l| state_counts(l, process.is_some())),
        log: dir.join(LOG_FILE),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh, empty folder per test.
    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ai-brain-plattform-relay-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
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

        for file in [
            r#"{"bis":0,"auto":false,"veto":true}"#,
            r#"{"bis":1001800,"auto":false,"veto":true}"#,
            r#"{"bis":0,"auto":true,"veto":true}"#,
            r#"{"bis":1001800,"auto":true,"veto":true}"#,
        ] {
            let state = switch_state(Some(file), now);

            assert_eq!(state, SwitchState::Veto, "{file}");
            assert!(!state.is_on(), "{file}");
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
        assert_eq!(state.until(), None);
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

    /// And the new file stays readable for an OLDER harness.
    #[test]
    fn new_switch_file_does_not_break_an_older_harness() {
        // The old one required `bis`. That is why the harness writes all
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

    /// The PID file is read the way `laufen` writes it: a number and a line
    /// break. Missing or garbage is no PID.
    #[test]
    fn pid_file_reads_number_and_ignores_garbage() {
        let dir = folder("pid");
        assert_eq!(read_pid(&dir), None, "no file");

        std::fs::write(dir.join(PID_FILE), "4242\n").unwrap();
        assert_eq!(read_pid(&dir), Some(4242));

        std::fs::write(dir.join(PID_FILE), "not a pid").unwrap();
        assert_eq!(read_pid(&dir), None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A PID file whose number a foreign program carries is no running relay:
    /// here the test runner itself, alive and not called `ai-brain-harness`.
    #[test]
    fn foreign_pid_in_the_file_is_not_running() {
        let dir = folder("foreign");
        std::fs::write(dir.join(PID_FILE), std::process::id().to_string()).unwrap();

        assert_eq!(read_pid(&dir), Some(std::process::id()));
        assert_eq!(running_pid(&dir), None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The whole local answer from files, as the tray now reads it every tick.
    ///
    /// Without a living relay a `verbunden` from the state file does not count
    /// (crash leftover), a final `aufgelegt` does, so the reason stays visible.
    #[test]
    fn local_status_from_files() {
        let dir = folder("status");
        let now = 1_000_000;

        let empty = local_status(&dir, now);
        assert!(!empty.on);
        assert_eq!(empty.reason, "aus");
        assert_eq!(empty.process, None);
        assert_eq!(empty.relay_state, None);
        assert_eq!(empty.log, dir.join(LOG_FILE));

        std::fs::write(
            dir.join(SWITCH_FILE),
            r#"{"bis":1001800,"auto":false,"veto":false}"#,
        )
        .unwrap();
        std::fs::write(dir.join(STATE_FILE), r#"{"stand":"verbunden","seit":5}"#).unwrap();

        let manual = local_status(&dir, now);
        assert!(manual.on);
        assert_eq!(manual.until, Some(1_001_800));
        assert_eq!(manual.reason, "von Hand");
        assert_eq!(manual.relay_state, None, "no process: leftover");

        std::fs::write(
            dir.join(STATE_FILE),
            r#"{"stand":"aufgelegt","seit":5,"grund":"403"}"#,
        )
        .unwrap();
        let hung_up = local_status(&dir, now)
            .relay_state
            .expect("final state counts");
        assert_eq!(hung_up.reason.as_deref(), Some("403"));

        // The keys are those of `leitung status --json`.
        let json = serde_json::to_value(local_status(&dir, now)).unwrap();
        for key in ["an", "bis", "grund", "prozess", "lage", "protokoll"] {
            assert!(json.get(key).is_some(), "{key} missing in {json}");
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}
