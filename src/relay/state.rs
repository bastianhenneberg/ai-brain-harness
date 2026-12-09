//! The state file: what the relay is doing right now.

use std::sync::Mutex;

use super::now;
use super::switch::store_path;

/// The file and its format are shared with the tray, which reads it directly.
pub use ai_brain_plattform::relay::{RelayState, STATE_FILE};

pub(super) static RELAY_STATE: Mutex<Option<RelayState>> = Mutex::new(None);

/// Sets the state and writes the file; the pane stays as it is.
pub(super) fn set_relay_status(state: &str, reason: Option<&str>) {
    change_relay_state(|l| {
        if l.state != state {
            l.since = now();
        }
        l.state = state.to_string();
        l.reason = reason.map(str::to_string);
    });
}

pub(super) fn set_relay_pane(pane: Option<&str>) {
    change_relay_state(|l| l.pane = pane.map(str::to_string));
}

/// Who has granted this machine, for the bar.
///
/// Only write when something changes: the file is touched on every heartbeat,
/// and one rename per minute for a value that rarely changes is just wear.
pub(super) fn set_relay_grants(channels: &[String]) {
    let same = RELAY_STATE
        .lock()
        .is_ok_and(|g| g.as_ref().is_some_and(|l| l.grants == channels));

    if same {
        return;
    }

    change_relay_state(|l| l.grants = channels.to_vec());
}

pub(super) fn change_relay_state(f: impl FnOnce(&mut RelayState)) {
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
