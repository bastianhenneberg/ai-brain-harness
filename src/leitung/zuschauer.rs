//! imkr's web interface (`imkr web page|state|send`): page, state, heartbeat, viewer.

use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::eingabe::SendRequest;
use super::http::{request, HttpError};
use super::log;
use super::schalter::{set_auto, state_now, store_path, switch_is_on, SwitchState};
use super::zustand::{set_relay_grants, RELAY_STATE};
use crate::config::Connection;

// The AI Brain side's contract.
pub(super) const STATE_PATH: &str = "geraete/zustand";
pub(super) const PAGE_PATH: &str = "geraete/seite";
/// `{auftrag, ok, error?}`; Brain shows `error` verbatim, so only sentences a
/// human can read. Reported only with an `auftrag`.
pub(super) const SEND_RESULT_PATH: &str = "geraete/senden-ergebnis";

/// What the page may weigh; above that Brain answers 422.
pub(super) const PAGE_LIMIT: usize = 256_000;

/// How often the state is read; it is pushed on change …
pub(super) const STATE_CHECK: Duration = Duration::from_secs(1);
/// … and after this time at the latest even without one. Brain counts a
/// device as live while its state is at most 15 s old; 3 s leaves room for
/// four missed runs.
pub(super) const STATE_INTERVAL: Duration = Duration::from_secs(3);
/// Brain beats every 10 s; after 30 s of silence the page is closed.
pub(super) const VIEWER_SILENCE: Duration = Duration::from_secs(30);

/// Runs `imkr web …` and returns stdout.
pub(super) fn imkr_web(what: &str, input: Option<&str>) -> Result<String, String> {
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
pub(super) fn imkr_version() -> Option<String> {
    let out = Command::new("imkr").arg("version").output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);

    text.split_whitespace().last().map(str::to_string)
}

/// The page to Brain, and remember which imkr version it is there for.
pub(super) fn push_page(c: &Connection, fatal: &Arc<Mutex<Option<String>>>) {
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
pub(super) fn send_page_if_new(c: &Connection, fatal: &Arc<Mutex<Option<String>>>) {
    let remembered = store_path("leitung-seite.txt")
        .ok()
        .and_then(|p| std::fs::read_to_string(p).ok());

    if imkr_version().is_some_and(|v| remembered.as_deref() != Some(v.as_str())) {
        push_page(c, fatal);
    }
}

/// Heartbeat: while the relay is up, regardless of viewers. Brain uses it to
/// see whether the device is live for agent commands.
pub(super) const HEARTBEAT_PATH: &str = "geraete/herzschlag";
pub(super) const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(60);

pub(super) fn heartbeat_body(imkr: Option<&str>, pane: Option<&str>) -> String {
    serde_json::json!({
        "version": env!("CARGO_PKG_VERSION"),
        "imkr": imkr,
        "pane": pane,
    })
    .to_string()
}

/// Whether Brain has refused the heartbeat with 404 before.
pub(super) static HEARTBEAT_UNKNOWN: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Only the first beat per connection and every error are logged; otherwise
/// the log would fill up every minute.
///
/// **404 is not an error.** It means this Brain instance does not know the
/// heartbeat yet. Brain stays fail-closed and sends commands with a timeout
/// anyway; the beat only makes the message friendlier. So mention it once and
/// keep beating quietly instead of sending someone searching.
pub(super) fn heartbeat(c: &Connection, fatal: &Arc<Mutex<Option<String>>>, first: bool) {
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
pub(super) fn grant_from_beat(answer: &str) {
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

pub(super) fn forbid(fatal: &Arc<Mutex<Option<String>>>, reason: &str) {
    if let Ok(mut g) = fatal.lock() {
        *g = Some(format!(
            "AI Brain refuses: {reason} — hanging up, no retry."
        ));
    }
}

/// The thread that pushes the state while heartbeats come.
pub(super) struct Viewer {
    heartbeat: Arc<Mutex<Instant>>,
    halt: Arc<std::sync::atomic::AtomicBool>,
    handle: JoinHandle<()>,
}

impl Viewer {
    pub(super) fn start(c: &Connection, fatal: Arc<Mutex<Option<String>>>) -> Viewer {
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

    pub(super) fn beat(&self) {
        if let Ok(mut z) = self.heartbeat.lock() {
            *z = Instant::now();
        }
    }

    pub(super) fn alive(&self) -> bool {
        !self.handle.is_finished()
    }

    pub(super) fn stop(self) {
        self.halt.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = self.handle.join();
    }
}

/// Types via `imkr web send` and reports the result to Brain.
pub(super) fn send_and_report(c: &Connection, s: &SendRequest) {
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
pub(super) fn report_send_result(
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

#[cfg(test)]
mod tests {
    use super::*;

    fn json(s: &str) -> serde_json::Value {
        serde_json::from_str(s).unwrap()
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
}
