//! Input from Brain, and the order in which it is handled.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use base64::Engine;

use super::{COMMAND_TIMEOUT_DEFAULT, COMMAND_TIMEOUT_MAX};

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
    /// Brain wants the page from `imkr remote page`.
    Page,
    /// Type into a pane, via `imkr remote send`.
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

pub(super) const READ_LINES_DEFAULT: u64 = 50;
pub(super) const READ_LINES_MAX: u64 = 2000;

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
        "sitzungen" => return parse_sessions(&value).map(Input::Sessions),
        _ => {}
    }

    let pane = local_pane(&value, kind)?;

    match kind {
        "tasten" => parse_keys(&value, pane),
        "erstbild" => Ok(Input::FirstFrame { pane }),
        "ende" => Ok(Input::End { pane }),
        "befehl" => parse_command(&value, pane).map(Input::Command),
        "lesen" => parse_read(&value, pane).map(Input::Read),
        other => Err(format!("Unknown input kind “{other}”.")),
    }
}

/// `frist` in seconds, defaulted and capped like `rechner-befehl`.
fn timeout_of(value: &serde_json::Value) -> u64 {
    value
        .get("frist")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(COMMAND_TIMEOUT_DEFAULT)
        .clamp(1, COMMAND_TIMEOUT_MAX)
}

/// `sitzungen`: nothing but timeout and job, see [`SessionsRequest`].
fn parse_sessions(value: &serde_json::Value) -> Result<SessionsRequest, String> {
    Ok(SessionsRequest {
        timeout: timeout_of(value),
        job: value
            .get("auftrag")
            .filter(|a| !a.is_null())
            .cloned()
            .ok_or("Sessions without auftrag — the list would have no recipient.")?,
    })
}

/// The `pane` of an input, refused unless it is a pane on this machine.
fn local_pane(value: &serde_json::Value, kind: &str) -> Result<String, String> {
    let pane = value
        .get("pane")
        .and_then(|p| p.as_str())
        .ok_or_else(|| format!("Input “{kind}” without pane."))?;

    if !is_local_pane(pane) {
        return Err(format!(
            "Pane “{pane}” refused: only session/number on this machine."
        ));
    }

    Ok(pane.to_string())
}

/// `tasten`: keystrokes as base64, checked to decode.
fn parse_keys(value: &serde_json::Value, pane: String) -> Result<Input, String> {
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

/// `befehl`: a command for a pane, nested or flat.
fn parse_command(value: &serde_json::Value, pane: String) -> Result<PaneCommand, String> {
    // Contract: `befehl{befehl,frist,auftrag}`. Flat works too, so a
    // small deviation on the other side does not silently fizzle.
    let inner = value
        .get("befehl")
        .filter(|b| b.is_object())
        .unwrap_or(value);

    let command = inner
        .get("befehl")
        .and_then(|b| b.as_str())
        .filter(|b| !b.trim().is_empty())
        .ok_or("Command without text.")?
        .to_string();

    let timeout = timeout_of(inner);

    let job = inner
        .get("auftrag")
        .or_else(|| value.get("auftrag"))
        .filter(|a| !a.is_null())
        .cloned()
        .ok_or("Command without auftrag — the result would have no recipient.")?;

    Ok(PaneCommand {
        pane,
        command,
        timeout,
        job,
    })
}

/// `lesen`: a pane's last lines, see [`ReadRequest`].
fn parse_read(value: &serde_json::Value, pane: String) -> Result<ReadRequest, String> {
    Ok(ReadRequest {
        pane,
        lines: value
            .get("zeilen")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(READ_LINES_DEFAULT)
            .clamp(1, READ_LINES_MAX),
        timeout: timeout_of(value),
        job: value
            .get("auftrag")
            .filter(|a| !a.is_null())
            .cloned()
            .ok_or("Read without auftrag — the result would have no recipient.")?,
    })
}

/// The `auftrag` of a `senden` event, even if the rest is no good.
pub(super) fn send_job(data: &str) -> Option<serde_json::Value> {
    let value: serde_json::Value = serde_json::from_str(data).ok()?;
    if value.get("art")?.as_str()? != "senden" {
        return None;
    }
    value.get("auftrag").filter(|a| !a.is_null()).cloned()
}

/// The `auftrag` of a refused `befehl` or `lesen`; for `befehl` also nested,
/// the way [`parse_input`] accepts it.
pub(super) fn refused_job(data: &str) -> Option<serde_json::Value> {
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
/// `imkr remote send` takes it, not as `session/number`.
pub(super) fn parse_send(value: &serde_json::Value) -> Result<SendRequest, String> {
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
// The order of inputs
// ---------------------------------------------------------------------------

/// The field in which Brain numbers each input event.
pub(super) const INPUT_SEQ: &str = "seq";

/// How long to wait for a missing event before it is skipped.
pub(super) const GAP_WAIT: Duration = Duration::from_millis(300);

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

#[cfg(test)]
mod tests {
    use super::*;

    fn json(s: &str) -> serde_json::Value {
        serde_json::from_str(s).unwrap()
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
}
