//! Messages between the imkr instances of different people.
//!
//! **Pull, as with jobs.** AI Brain does not deliver — this machine asks what
//! is waiting for it and reports back what it has queued. No open port, no
//! duty to be reachable.
//!
//! **At least once, not exactly once.** `abholen` hands out a message without
//! closing it; only `bestaetigen` does that. If imkr dies in between, the
//! message comes again — delivering twice is bearable, losing it is not. imkr
//! skips ids it has already seen.
//!
//! **`abholen --json` is a machine contract.** imkr parses the answer. It is
//! therefore **passed through unchanged**, not rebuilt here: a second place
//! that describes the same shape is a second place that can drift from it.

use serde::Deserialize;

use crate::config;
use crate::mcp;

#[derive(Debug, Deserialize)]
struct Contact {
    person: String,
    #[serde(default)]
    email: Option<String>,
    #[serde(default, rename = "rechner")]
    machines: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct Me {
    person: String,
    #[serde(rename = "rechner")]
    machine: String,
}

#[derive(Debug, Deserialize)]
struct Contacts {
    #[serde(rename = "ich")]
    me: Me,
    #[serde(default, rename = "kontakte")]
    contacts: Vec<Contact>,
}

#[derive(Debug, Deserialize)]
struct Message {
    id: u64,
    #[serde(default, rename = "von_person")]
    from_person: Option<String>,
    #[serde(default, rename = "von")]
    from: Option<String>,
    #[serde(default, rename = "ziel")]
    target: Option<String>,
    text: String,
    #[serde(default, rename = "abholungen")]
    fetches: u64,
}

#[derive(Debug, Deserialize)]
struct Mailbox {
    #[serde(default, rename = "nachrichten")]
    messages: Vec<Message>,
}

#[derive(Debug, Deserialize)]
struct Sent {
    id: u64,
    #[serde(default, rename = "an")]
    to: Option<String>,
}

/// `nachricht <kontakte|senden|abholen|bestaetigen> …`
pub fn fuehren(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("kontakte") => contacts(&args[1..]),
        Some("senden") => send(&args[1..]),
        Some("abholen") => fetch(&args[1..]),
        Some("bestaetigen") => confirm(&args[1..]),
        Some(other) => Err(format!(
            "I do not know `{other}`. Possible: contacts, send, fetch, confirm."
        )),
        None => Err("`ai-brain-harness message <contacts|send|fetch|confirm>`".to_string()),
    }
}

/// Pulls out a flag's value (`--ziel work/2`).
///
/// Returns the value and the flag's position, so the caller does not count
/// both slots as text — otherwise "--ziel" would end up in the message.
///
/// Also used by [`crate::meldung`]: a second implementation of the same rule
/// is a second one that can drift.
pub(crate) fn flagge(args: &[String], name: &str) -> Option<(String, usize)> {
    let pos = args.iter().position(|a| a == name)?;
    let value = args.get(pos + 1)?;

    if value.starts_with("--") {
        return None;
    }

    Some((value.clone(), pos))
}

fn contacts(args: &[String]) -> Result<(), String> {
    let connection = config::load()?;
    let token = mcp::access_token(&connection)?;
    let raw = mcp::call_tool(
        &connection,
        &token,
        "list-agent-contacts-tool",
        serde_json::json!({}),
    )?;

    if args.iter().any(|a| a == "--json") {
        println!(
            "{}",
            serde_json::to_string_pretty(&raw).map_err(|e| format!("{e}"))?
        );

        return Ok(());
    }

    let data: Contacts = serde_json::from_value(raw)
        .map_err(|e| format!("Cannot read the answer of list-agent-contacts-tool: {e}"))?;

    println!("This machine: {} ({})", data.me.machine, data.me.person);
    println!();

    if data.contacts.is_empty() {
        println!("Nobody else has connected a machine — there is no one to fetch it.");

        return Ok(());
    }

    println!("Reachable:");

    for k in &data.contacts {
        println!(
            "  {:<20} {:<34} {}",
            k.person,
            k.email.as_deref().unwrap_or("—"),
            // The machines are listed because addressing a single machine
            // does not work yet — at least you see where it COULD go.
            k.machines.join(", ")
        );
    }

    println!();
    println!("Send:  ai-brain-harness message send <person> <text>   (text `-`: from stdin)");

    Ok(())
}

fn send(args: &[String]) -> Result<(), String> {
    let from = flagge(args, "--von");
    let target = flagge(args, "--ziel");

    // The positions of the flags and their values are not text.
    let mut taken: Vec<usize> = Vec::new();

    for (_, pos) in [&from, &target].into_iter().flatten() {
        taken.push(*pos);
        taken.push(pos + 1);
    }

    let rest: Vec<&String> = args
        .iter()
        .enumerate()
        .filter(|(i, _)| !taken.contains(i))
        .map(|(_, a)| a)
        .collect();

    let Some(person) = rest.first() else {
        return Err(
            "To whom? `ai-brain-harness message send <person> <text>` (list: `message contacts`)"
                .to_string(),
        );
    };

    let text = rest[1..]
        .iter()
        .map(|s| s.as_str())
        .collect::<Vec<_>>()
        .join(" ");

    // `-`: the text comes from stdin. That way a message is not on the command
    // line, which every account on the machine can read with `ps`.
    let text = if text == "-" {
        let mut read = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut read)
            .map_err(|e| format!("Cannot read the message from stdin: {e}"))?;
        read
    } else {
        text
    };

    if text.trim().is_empty() {
        return Err("The message is empty. `message send <person> <text>`".to_string());
    }

    let connection = config::load()?;
    let token = mcp::access_token(&connection)?;

    let mut payload = serde_json::json!({ "an": person, "text": text });

    if let Some((v, _)) = &from {
        payload["von"] = serde_json::json!(v);
    }

    if let Some((z, _)) = &target {
        payload["ziel"] = serde_json::json!(z);
    }

    let raw = mcp::call_tool(&connection, &token, "send-agent-message-tool", payload)?;

    let sent: Sent = serde_json::from_value(raw)
        .map_err(|e| format!("Cannot read the answer of send-agent-message-tool: {e}"))?;

    println!(
        "Message #{} is ready for {}.",
        sent.id,
        sent.to.as_deref().unwrap_or(person.as_str())
    );

    Ok(())
}

fn fetch(args: &[String]) -> Result<(), String> {
    let connection = config::load()?;
    let token = mcp::access_token(&connection)?;
    let raw = mcp::call_tool(
        &connection,
        &token,
        "fetch-agent-messages-tool",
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

    let mailbox: Mailbox = serde_json::from_value(raw)
        .map_err(|e| format!("Cannot read the answer of fetch-agent-messages-tool: {e}"))?;

    if mailbox.messages.is_empty() {
        println!("No messages.");

        return Ok(());
    }

    for n in &mailbox.messages {
        println!(
            "#{} from {}{}{}",
            n.id,
            n.from_person.as_deref().unwrap_or("?"),
            n.from.as_deref().map_or_default(|v| format!(" ({v})")),
            n.target.as_deref().map_or_default(|z| format!(" → {z}"))
        );

        println!("  {}", n.text.replace('\n', "\n  "));

        // More than one means: fetched before, never confirmed.
        if n.fetches > 1 {
            println!("  (fetched {} times — not confirmed yet)", n.fetches);
        }

        println!();
    }

    println!("Confirm it is queued:  ai-brain-harness message confirm <number>");

    Ok(())
}

fn confirm(args: &[String]) -> Result<(), String> {
    let Some(raw) = args.first() else {
        return Err("`ai-brain-harness message confirm <number>`".to_string());
    };

    let number: u64 = raw
        .trim_start_matches('#')
        .parse()
        .map_err(|_| format!("`{raw}` is not a message number."))?;

    let connection = config::load()?;
    let token = mcp::access_token(&connection)?;

    let answer = mcp::call_tool_text(
        &connection,
        &token,
        "confirm-agent-message-tool",
        serde_json::json!({ "message_id": number }),
    )?;

    println!("{}", answer.trim());

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::flagge;

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn flag_finds_value_and_position() {
        let a = args(&["alice", "hello", "--ziel", "work/2"]);

        assert_eq!(flagge(&a, "--ziel"), Some(("work/2".to_string(), 2)));
        assert_eq!(flagge(&a, "--von"), None);
    }

    #[test]
    fn flag_without_value_does_not_count() {
        // `--ziel --von x` must not take "--von" as the target, and a trailing
        // `--ziel` without a value must not crash.
        assert_eq!(flagge(&args(&["--ziel", "--von", "x"]), "--ziel"), None);
        assert_eq!(flagge(&args(&["hello", "--ziel"]), "--ziel"), None);
    }
}
