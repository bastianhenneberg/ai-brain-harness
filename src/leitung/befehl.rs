//! Commands: read, sessions and pane commands, and their results.

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::eingabe::{PaneCommand, ReadRequest, SessionsRequest};
use super::http::{request, HttpError};
use super::prozess::terminate;
use super::{log, RESULT_LIMIT};
use crate::config::Connection;
use crate::imkr::{self, PaneZustand};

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
pub(super) fn json_char_len(z: char) -> usize {
    match z {
        '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
        z if (z as u32) < 0x20 => 6,
        z => z.len_utf8(),
    }
}

pub(super) fn json_len(text: &str) -> usize {
    text.chars().map(json_char_len).sum()
}

/// Runs a command and reports the result to Brain.
pub(super) fn run_and_report_command(c: &Connection, command: &PaneCommand) {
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
pub(super) fn report_read(c: &Connection, req: &ReadRequest) {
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
pub(super) fn filtered_pane(session: &str, pane: &serde_json::Value) -> serde_json::Value {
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
pub(super) const SESSIONS_BUDGET: usize = RESULT_LIMIT - 512;

/// Assembles the document; the last `without_list` sessions without panes.
pub(super) fn sessions_document(sessions: &[serde_json::Value], without_list: usize) -> String {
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
pub(super) fn report_sessions(c: &Connection, sessions: &SessionsRequest) {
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

pub(super) fn report_refusal(c: &Connection, job: &serde_json::Value, reason: &str) {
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
pub(super) fn report_result(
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

pub(super) fn run_command(command: &PaneCommand) -> (Option<i32>, Vec<u8>, bool) {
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
pub(super) fn imkr_with_timeout(
    args: &[String],
    timeout: Duration,
) -> (Option<i32>, Vec<u8>, bool) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::leitung::eingabe::{parse_input, refused_job, Input, READ_LINES_DEFAULT};
    use crate::leitung::COMMAND_TIMEOUT_DEFAULT;

    fn json(s: &str) -> serde_json::Value {
        serde_json::from_str(s).unwrap()
    }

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
