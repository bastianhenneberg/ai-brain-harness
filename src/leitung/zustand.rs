//! The state file: what the relay is doing right now.

use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use super::now;
use super::schalter::store_path;

/// Where `laufen` records how the relay is doing.
pub(super) const STATE_FILE: &str = "leitung-zustand.json";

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
