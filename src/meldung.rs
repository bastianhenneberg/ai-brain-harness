//! imkr notices in the shared inbox.
//!
//! **What passes through here.** When an agent waits for an answer, is done,
//! was cancelled, has run out of account quota, or a contact has written,
//! imkr reports it here, and the line shows up under the kind `imkr` in the
//! AI Brain inbox — in addition to the bell and ntfy, not instead of them.
//!
//! **Why through the harness and not directly.** As with the messages
//! between imkrs: imkr holds no login to AI Brain, the harness does. So imkr
//! calls this program and only knows this contract.
//!
//! **The way back is what is new.** imkr keeps its own ✦ ("something
//! happened, you have not seen it yet"). Once someone checks the line off in
//! the inbox, it has been seen — a ✦ still in the terminal after that would be
//! a second truth. So `gelesen` fetches what was checked off, and
//! `bestaetigen` closes it.
//!
//! **At least once, not exactly once.** `gelesen` hands out a line without
//! closing it. If imkr dies in between, it comes again — removing a ✦ twice
//! costs nothing, leaving it standing once does.
//!
//! **`gelesen --json` is a machine contract.** imkr parses the answer, so it
//! is **passed through unchanged**, not rebuilt here: a second place that
//! describes the same shape is a second place that can drift from it. Same
//! decision as in [`crate::nachricht`].

use std::io::Read;

use serde::Deserialize;

use crate::config;
use crate::mcp;
use crate::nachricht::flagge;

/// The kinds AI Brain accepts. Only here to refuse early and clearly — the
/// binding list lives there.
const KINDS: [&str; 5] = ["blocked", "done", "failed", "account", "message"];

#[derive(Debug, Deserialize)]
struct Reported {
    id: u64,
}

#[derive(Debug, Deserialize)]
struct ReadNotice {
    id: u64,
    #[serde(default, rename = "sitzung")]
    session: Option<String>,
    #[serde(default)]
    pane: Option<u64>,
    #[serde(default, rename = "art")]
    kind: Option<String>,
    #[serde(default, rename = "abholungen")]
    fetches: u64,
}

#[derive(Debug, Deserialize)]
struct ReadBack {
    #[serde(default, rename = "gelesen")]
    read: Vec<ReadNotice>,
}

/// `meldung <senden|gelesen|bestaetigen> …`
pub fn fuehren(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("senden") => send(&args[1..]),
        Some("gelesen") => fetch_read(&args[1..]),
        Some("bestaetigen") => confirm(&args[1..]),
        Some(other) => Err(format!(
            "I do not know `{other}`. Possible: send, read, confirm."
        )),
        None => Err("`ai-brain-harness notice <send|read|confirm>`".to_string()),
    }
}

/// Pull out all flags at once; what is left is the title.
///
/// One loop rather than nine single calls with a hand-kept list of taken
/// positions: that is exactly where "--agent" would one day end up in the
/// title, because someone added a flag and forgot to count it.
fn flags<'a>(args: &[String], names: &[&'a str]) -> (Vec<(&'a str, String)>, String) {
    let mut found = Vec::new();
    let mut taken: Vec<usize> = Vec::new();

    for name in names {
        if let Some((value, pos)) = flagge(args, name) {
            found.push((*name, value));
            taken.push(pos);
            taken.push(pos + 1);
        }
    }

    let title = args
        .iter()
        .enumerate()
        .filter(|(i, _)| !taken.contains(i))
        .map(|(_, a)| a.as_str())
        .collect::<Vec<_>>()
        .join(" ");

    (found, title)
}

fn value<'a>(found: &'a [(&str, String)], name: &str) -> Option<&'a str> {
    found
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, w)| w.as_str())
}

fn number(found: &[(&str, String)], name: &str) -> Result<Option<u64>, String> {
    match value(found, name) {
        None => Ok(None),
        Some(raw) => raw.parse().map(Some).map_err(|_| {
            let name = if name == "--fenster" {
                "--window"
            } else {
                name
            };
            format!("`{name} {raw}` is not a number.")
        }),
    }
}

fn send(args: &[String]) -> Result<(), String> {
    let (found, title) = flags(
        args,
        &[
            "--art",
            "--rechner",
            "--sitzung",
            "--pane",
            "--fenster",
            "--agent",
            "--link",
        ],
    );

    let kind = value(&found, "--art")
        .ok_or_else(|| format!("`--kind` is missing. Possible: {}.", KINDS.join(", ")))?;

    if !KINDS.contains(&kind) {
        return Err(format!(
            "`{kind}` is not a notice kind. Possible: {}.",
            KINDS.join(", ")
        ));
    }

    // Machine, session and pane are the return address. Without them the
    // check-off cannot find its way back and the ✦ would stay in the
    // terminal — a line whose checkbox does nothing is worse than no line.
    let machine = value(&found, "--rechner").ok_or("`--machine` is missing.")?;
    let session = value(&found, "--sitzung").ok_or("`--session` is missing.")?;
    let pane = number(&found, "--pane")?.ok_or("`--pane` is missing.")?;

    if title.trim().is_empty() {
        return Err(
            "Without a title the inbox shows an empty line. `notice send --kind … <title>`"
                .to_string(),
        );
    }

    // The accompanying text comes on stdin: it is the bottom of an agent's
    // screen, so multi-line and full of whatever a terminal prints. On the
    // command line that would be a quoting problem for no gain.
    let mut text = String::new();
    let _ = std::io::stdin().read_to_string(&mut text);

    let mut payload = serde_json::json!({
        "art": kind,
        "rechner": machine,
        "sitzung": session,
        "pane": pane,
        "titel": title.trim(),
    });

    if let Some(window) = number(&found, "--fenster")? {
        payload["fenster"] = serde_json::json!(window);
    }

    for (name, field) in [("--agent", "agent"), ("--link", "link")] {
        if let Some(v) = value(&found, name) {
            payload[field] = serde_json::json!(v);
        }
    }

    if !text.trim().is_empty() {
        payload["text"] = serde_json::json!(text.trim_end());
    }

    let connection = config::load()?;
    let token = mcp::access_token(&connection)?;
    let raw = mcp::call_tool(&connection, &token, "report-imkr-event-tool", payload)?;

    if args.iter().any(|a| a == "--json") {
        println!(
            "{}",
            serde_json::to_string(&raw).map_err(|e| format!("{e}"))?
        );

        return Ok(());
    }

    let reported: Reported = serde_json::from_value(raw)
        .map_err(|e| format!("Cannot read the answer of report-imkr-event-tool: {e}"))?;

    println!("Notice #{} is in the inbox.", reported.id);

    Ok(())
}

fn fetch_read(args: &[String]) -> Result<(), String> {
    let connection = config::load()?;
    let token = mcp::access_token(&connection)?;
    let raw = mcp::call_tool(
        &connection,
        &token,
        "fetch-imkr-read-tool",
        serde_json::json!({}),
    )?;

    // Pass through unchanged — this is the shape imkr relies on.
    if args.iter().any(|a| a == "--json") {
        println!(
            "{}",
            serde_json::to_string(&raw).map_err(|e| format!("{e}"))?
        );

        return Ok(());
    }

    let back: ReadBack = serde_json::from_value(raw)
        .map_err(|e| format!("Cannot read the answer of fetch-imkr-read-tool: {e}"))?;

    if back.read.is_empty() {
        println!("Nothing checked off.");

        return Ok(());
    }

    for g in &back.read {
        println!(
            "#{} {} {}/{}{}",
            g.id,
            g.kind.as_deref().unwrap_or("?"),
            g.session.as_deref().unwrap_or("?"),
            g.pane.map_or("?".into(), |p| p.to_string()),
            // More than one means: fetched before, never confirmed.
            if g.fetches > 1 {
                format!(" (fetched {} times)", g.fetches)
            } else {
                String::new()
            }
        );
    }

    println!();
    println!("Report as done:  ai-brain-harness notice confirm <number>");

    Ok(())
}

fn confirm(args: &[String]) -> Result<(), String> {
    let Some(raw) = args.first() else {
        return Err("`ai-brain-harness notice confirm <number>`".to_string());
    };

    let id: u64 = raw
        .trim_start_matches('#')
        .parse()
        .map_err(|_| format!("`{raw}` is not a notice number."))?;

    let connection = config::load()?;
    let token = mcp::access_token(&connection)?;

    let answer = mcp::call_tool_text(
        &connection,
        &token,
        "confirm-imkr-read-tool",
        serde_json::json!({ "meldung_id": id }),
    )?;

    println!("{}", answer.trim());

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{flags, number, value};

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn flags_leave_only_the_title() {
        let a = args(&[
            "--art",
            "blocked",
            "claude",
            "needs",
            "you",
            "--pane",
            "3",
            "--sitzung",
            "imkr",
        ]);
        let (found, title) = flags(&a, &["--art", "--pane", "--sitzung", "--agent"]);

        assert_eq!(title, "claude needs you");
        assert_eq!(value(&found, "--art"), Some("blocked"));
        assert_eq!(value(&found, "--agent"), None);
        assert_eq!(number(&found, "--pane"), Ok(Some(3)));
        assert_eq!(number(&found, "--fenster"), Ok(None));
    }

    #[test]
    fn a_number_that_is_not_one_is_reported() {
        let a = args(&["--pane", "drei"]);
        let (found, _) = flags(&a, &["--pane"]);

        assert!(number(&found, "--pane").is_err());
    }
}
