//! What this device access is called, and whether AI Brain grants a relay.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::http::request_with_timeout;
use super::now;
use super::schalter::store_path;
use crate::config::Connection;

/// Where the name AI Brain keeps for this access is stored.
pub(super) const DEVICE_FILE: &str = "geraet.json";

/// How long a copy holds before asking again.
///
/// Six hours: renaming is rare, and the name shows in a menu, not on an
/// invoice. Asking more often would be load without value, less often a
/// display that lies for half a day.
pub(super) const DEVICE_NAME_TTL: i64 = 6 * 3600;

/// The timeout for exactly this question: short, see `request_with_timeout`.
pub(super) const DEVICE_HTTP_TIMEOUT: Duration = Duration::from_secs(4);

#[derive(Serialize, Deserialize)]
pub(super) struct DeviceNameCopy {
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
pub(super) fn access_name(c: &Connection) -> String {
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

pub(super) fn remember_device_name(c: &Connection, name: &str) {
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
pub(super) const GRANT_POLL_INTERVAL: Duration = Duration::from_mins(5);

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
pub(super) fn ask_grant(c: &Connection) -> Option<(bool, Vec<String>)> {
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

pub(super) fn ask_device_name(c: &Connection) -> Option<String> {
    let text = request_with_timeout(c, "GET", "geraete/ich", None, DEVICE_HTTP_TIMEOUT).ok()?;

    let name = serde_json::from_str::<serde_json::Value>(&text)
        .ok()?
        .get("name")?
        .as_str()?
        .trim()
        .to_string();

    (!name.is_empty()).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
