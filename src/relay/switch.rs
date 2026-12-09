//! The switch: whether the relay may run, and the rule that decides it.

use std::path::PathBuf;

use super::{log, now, MAX_DURATION};
use crate::config;

// The rule and the file format are shared with the tray, which reads the
// switch itself instead of asking this program every two seconds.
use ai_brain_plattform::relay::{switch_now, SWITCH_FILE};
pub use ai_brain_plattform::relay::{SwitchFile, SwitchState};

pub(super) fn store_path(name: &str) -> Result<PathBuf, String> {
    Ok(config::config_dir()?.join(name))
}

pub(super) fn switch_raw() -> Option<String> {
    store_path(SWITCH_FILE)
        .ok()
        .and_then(|p| std::fs::read_to_string(p).ok())
}

pub(super) fn state_now() -> SwitchState {
    match config::config_dir() {
        Ok(dir) => switch_now(&dir, now()),
        Err(_) => SwitchState::Off,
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

    let path = store_path(SWITCH_FILE)?;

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
