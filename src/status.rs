//! `status`: one answer to "is this machine attached?".
//!
//! ## Why this command exists besides the others
//!
//! `status` used to show the stored connection and nothing else. That is a
//! statement about a **file**, not about a connection: a machine whose access
//! had long been revoked read like a connected one. Whoever asks wants to know
//! whether it carries right now.
//!
//! On top of that the state was spread over four commands: `status`,
//! `leitung status`, `tunnel status`, `taktgeber`. A display that writes a line
//! every 30 seconds cannot start four programs.
//!
//! ## What keeps this command cheap
//!
//! Exactly **one** request to the instance (`GET geraete/ich`, three-second
//! timeout), with a token from the store; none is refreshed on the side.
//! Everything else reads files on this machine, plus one `systemctl is-active`.
//!
//! That is the difference to `leitung status --json`, which the tray reads
//! every **two** seconds: an HTTP request there would be constant load, which
//! is why it still shows only the stored access. Here the interval is 30
//! seconds, so a real measurement is affordable.

use std::time::Duration;

use crate::config::{self, Connection};
use crate::leitung::{self, Reachability};
use crate::register::{self, Zustand};
use crate::taktgeber;
use crate::tunnel;

/// How long to wait for the instance.
///
/// Three seconds: the display reading this ticks every 30 seconds, and a
/// measurement that takes longer than a tenth of its interval is a wait loop,
/// not a display. And after three seconds "not reachable" is an honest
/// answer: an instance that takes longer carries no relay.
const TIMEOUT: Duration = Duration::from_secs(3);

const HELP: &str = "\
Shows whether this machine is attached to its AI Brain instance.

  ai-brain-harness status            Connection, reachability, relay, tunnel, scheduler
  ai-brain-harness status --json     The same as JSON, for displays

The check is real: one short authenticated call to the instance
(3 s timeout). No token is refreshed for it.
";

pub fn zeigen(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        None => {
            text();
            Ok(())
        }
        Some("--json") => {
            println!("{}", json()?);
            Ok(())
        }
        Some("--help" | "-h") => {
            print!("{HELP}");
            Ok(())
        }
        Some(other) => Err(format!("Unknown: status {other}\n\n{HELP}")),
    }
}

/// The three words `grund` knows.
///
/// **They are words, not sentences.** A display compares them; a sentence
/// would be a text pattern there that breaks with every rewording. The
/// sentence sits next to it in `meldung`.
fn reason_word(e: &Reachability) -> &'static str {
    match e {
        Reachability::Yes => "ok",
        Reachability::SignedOut(_) => "abgemeldet",
        Reachability::Unreachable(_) => "nicht erreichbar",
    }
}

fn message(e: &Reachability) -> Option<&str> {
    match e {
        Reachability::Yes => None,
        Reachability::SignedOut(m) | Reachability::Unreachable(m) => Some(m),
    }
}

/// How many runs are running, how many are waiting.
///
/// A failure reading the register does not abort here: this command is about
/// the connection, and a machine without a register (no run ever started) is
/// the normal case, not an error.
fn runs() -> (usize, usize) {
    let list = register::liste().unwrap_or_default();

    (
        list.iter().filter(|l| l.zustand == Zustand::Laeuft).count(),
        list.iter().filter(|l| l.zustand == Zustand::Wartet).count(),
    )
}

/// The measurement, once: the same for text and JSON.
///
/// Without stored access there is nothing to measure, and that is "signed
/// out": the machine is not paired. No abort with an error: "not connected"
/// is an answer to the question, not a failure to answer it.
fn measure() -> (Option<Connection>, Reachability) {
    match config::load() {
        Ok(c) => {
            let e = leitung::reachability(&c, TIMEOUT);
            (Some(c), e)
        }
        Err(_) => (
            None,
            // One line on purpose: this message ends up in a status line of
            // maybe thirty characters. The way out is still in it; without it
            // "not paired" is a finding with no exit.
            Reachability::SignedOut(
                "This machine is not paired — ai-brain-harness connect <domain>".to_string(),
            ),
        ),
    }
}

fn text() {
    let (connection, reach) = measure();

    match &connection {
        Some(c) => {
            println!("Instance      : {} ({})", c.instance_name, c.base_url);
            println!("Device        : {}", c.device_name);
            println!("Owner         : {}", c.owner);
            println!("MCP endpoint  : {}", c.mcp_url);
        }
        None => println!("Instance      : not paired"),
    }

    match &reach {
        Reachability::Yes => println!("Reachable     : yes"),
        Reachability::SignedOut(_) => println!("Reachable     : no — signed out"),
        Reachability::Unreachable(_) => println!("Reachable     : no — not reachable"),
    }

    // The reason goes under the line, indented, not in brackets after it: an
    // instance error is multi-line as soon as it gets serious, and in
    // brackets the table falls apart at the first line break.
    if let Some(m) = message(&reach) {
        for line in m.lines() {
            println!("                {line}");
        }
    }

    let l = leitung::summary();
    println!(
        "Relay         : {}{}",
        english(l.reason),
        match &l.relay_state {
            Some(state) => format!(" — {}", english(&state.state)),
            None => String::new(),
        }
    );

    let t = tunnel::kurzstand();
    println!("Tunnel        : {} (port {})", english(t.grund), t.port);

    let scheduler = taktgeber::kurzstand();
    println!(
        "Scheduler     : {}",
        match (&scheduler.eingerichtet, &scheduler.aktiv) {
            (false, _) => "not installed".to_string(),
            (true, Some(a)) => a.clone(),
            (true, None) => "installed, no answer".to_string(),
        }
    );

    let (running, waiting) = runs();
    println!("Runs          : {running} running, {waiting} waiting");
}

/// The state words of relay and tunnel, for the text output.
///
/// The JSON keeps the German words: displays compare them.
fn english(word: &str) -> &str {
    match word {
        "aus" => "off",
        "abgeschaltet" => "switched off",
        "von Hand" => "on by hand",
        "automatisch" => "automatic",
        "verbindet" => "connecting",
        "verbunden" => "connected",
        "getrennt" => "disconnected",
        "aufgelegt" => "hung up",
        "wartet" => "waiting",
        "laeuft" => "running",
        "halb" => "half up",
        other => other,
    }
}

fn json() -> Result<String, String> {
    let (connection, reach) = measure();
    let (running, waiting) = runs();

    serde_json::to_string(&serde_json::json!({
        // The one question as a boolean: did the instance just answer an
        // authenticated call from this machine?
        "verbunden": matches!(reach, Reachability::Yes),
        // `ok`, `abgemeldet` or `nicht erreichbar`.
        "grund": reason_word(&reach),
        // The sentence for the reason: for people, not for comparing.
        "meldung": message(&reach),
        "instanz": connection.as_ref().map(|c| c.instance_name.clone()),
        "basis": connection.as_ref().map(|c| c.base_url.clone()),
        "geraet": connection.as_ref().map(|c| c.device_name.clone()),
        "zugerechnet": connection.as_ref().map(|c| c.owner.clone()),
        "leitung": leitung::summary(),
        "tunnel": tunnel::kurzstand(),
        "taktgeber": taktgeber::kurzstand(),
        // The runs are included so a display need not start TWO programs to
        // write one line. They are the extra, not the answer:
        // `ai-brain-harness agents` stays the place that lists runs one by one.
        "laeufe": { "laeuft": running, "wartet": waiting },
    }))
    .map_err(|e| format!("Cannot write the status as JSON: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_three_reasons_are_words_and_stay_so() {
        // A display compares exactly these three. Rewording them breaks the
        // display silently, so they are pinned here.
        assert_eq!(reason_word(&Reachability::Yes), "ok");
        assert_eq!(
            reason_word(&Reachability::SignedOut(String::new())),
            "abgemeldet"
        );
        assert_eq!(
            reason_word(&Reachability::Unreachable(String::new())),
            "nicht erreichbar"
        );
    }

    #[test]
    fn only_yes_is_connected() {
        for e in [
            Reachability::SignedOut("x".into()),
            Reachability::Unreachable("y".into()),
        ] {
            assert!(!matches!(e, Reachability::Yes));
            // And the sentence is not lost: whoever reads "nicht erreichbar"
            // should also read why.
            assert!(message(&e).is_some());
        }

        assert!(message(&Reachability::Yes).is_none());
    }
}
