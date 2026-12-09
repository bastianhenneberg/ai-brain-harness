//! The switch: whether the relay may run, and the rule that decides it.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::{log, now, MAX_DURATION};
use crate::config;

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
pub(super) struct SwitchFile {
    /// Switched on by hand, until this time. 0 means: not.
    #[serde(rename = "bis", default)]
    pub(super) until: i64,
    /// On automatically while a channel has granted this machine. Only the
    /// service sets and clears it, after asking AI Brain. No expiry: the
    /// condition is the grant.
    #[serde(default)]
    auto: bool,
    /// The human switched off. Holds until the next switch-on.
    #[serde(default)]
    pub(super) veto: bool,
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

pub(super) fn store_path(name: &str) -> Result<PathBuf, String> {
    Ok(config::config_dir()?.join(name))
}

pub(super) fn switch_raw() -> Option<String> {
    store_path("leitung.json")
        .ok()
        .and_then(|p| std::fs::read_to_string(p).ok())
}

pub(super) fn state_now() -> SwitchState {
    switch_state(switch_raw().as_deref(), now())
}

/// Until when the MANUAL switch holds. The automatic relay has no "until".
pub(super) fn manual_until() -> Option<i64> {
    match state_now() {
        SwitchState::Manual(until) => Some(until),
        _ => None,
    }
}

pub(super) fn switch_is_on() -> bool {
    state_now().is_on()
}

/// Changes the switch file without losing the other fields.
///
/// Read-modify-write, not a rewrite: `an`, `aus` and the service each touch a
/// different field. Overwriting the file would silently delete the human's
/// veto or the service's answer.
pub(super) fn change_switch(f: impl FnOnce(&mut SwitchFile)) -> Result<SwitchFile, String> {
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
pub(super) fn set_auto(on: bool) {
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
