//! Standing jobs (routines) of this machine.
//!
//! **The fetcher is the missing piece.** AI Brain knows the routines and their
//! deadlines, but it cannot run anything on this machine. This module fetches
//! what is due, runs it and reports back.
//!
//! ## Without a model, and that is the point
//!
//! Most routines are watchers — scripts on a timer. "Is the newest snapshot
//! younger than 26 hours" is a threshold question, not a thinking task. A model
//! per run costs money for an answer that is already fixed. `art: befehl`
//! therefore runs through the tool layer in `rechner.rs` without starting an
//! engine.
//!
//! `art: auftrag` is the other case — that is what the engine is for, and that
//! is where this module calls `agent`.
//!
//! ## Every run reports
//!
//! Including the run where everything was fine. That is not politeness: the
//! reports show whether the monitoring itself still runs. A routine that only
//! reports problems cannot show its own failure — and silence would then look
//! like calm.

use serde::Deserialize;

use crate::config::{self, Connection};
use crate::mcp;

#[derive(Debug, Deserialize)]
struct Response {
    #[serde(default, rename = "auftraege")]
    routines: Vec<Routine>,
}

#[derive(Debug, Deserialize)]
struct Routine {
    id: u64,
    name: String,
    #[serde(rename = "art")]
    kind: String,
    #[serde(rename = "inhalt")]
    content: String,
    #[serde(default, rename = "aktiv")]
    active: bool,
    #[serde(default, rename = "takt_minuten")]
    interval_minutes: Option<u64>,
    #[serde(default)]
    cron: Option<String>,
    #[serde(default, rename = "naechster_lauf")]
    next_run: Option<String>,
    #[serde(default, rename = "letzte_meldung")]
    last_report: Option<String>,
    #[serde(default, rename = "letzter_status")]
    last_status: Option<String>,
    #[serde(default, rename = "verstummt")]
    silent: bool,
}

const KIND_COMMAND: &str = "befehl";

/// The deadline after which a command is aborted.
///
/// Five minutes are plenty for a check and the upper bound for a timer: a
/// command that hangs longer holds up the next run and so pushes its own report
/// into the quiet period.
const TIMEOUT_SECONDS: u64 = 300;

fn fetch(connection: &Connection, due_only: bool) -> Result<Vec<Routine>, String> {
    let token = mcp::access_token(connection)?;

    let raw = mcp::call_tool(
        connection,
        &token,
        "list-device-jobs-tool",
        serde_json::json!({ "nur_faellige": due_only, "json": true }),
    )?;

    let response: Response = serde_json::from_value(raw)
        .map_err(|e| format!("Cannot read the answer of list-device-jobs-tool: {e}"))?;

    Ok(response.routines)
}

fn report(connection: &Connection, id: u64, status: &str, output: &str) -> Result<(), String> {
    let token = mcp::access_token(connection)?;

    mcp::call_tool_text(
        connection,
        &token,
        "report-device-job-tool",
        serde_json::json!({
            "id": id,
            "status": status,
            // Long enough to carry the measurement, short enough not to burst
            // a column. A command that prints pages has its result at the
            // end — hence the tail, not the head.
            "antwort": tail(output, 2000),
        }),
    )?;

    Ok(())
}

/// The last `limit` characters, cut on a character boundary.
///
/// `len()` counts bytes, not characters — a cut in the middle of a multi-byte
/// character gives invalid UTF-8 and the report does not get through at all.
fn tail(text: &str, limit: usize) -> String {
    let chars: Vec<char> = text.trim().chars().collect();

    if chars.len() <= limit {
        return chars.iter().collect();
    }

    let from = chars.len() - limit;

    format!("…{}", chars[from..].iter().collect::<String>())
}

/// `daueraufgaben` — what is set up for this machine?
pub fn anzeigen(args: &[String]) -> Result<(), String> {
    if args.iter().any(|a| a == "--fahren") {
        return run_due(args);
    }

    let connection = config::load()?;
    let routines = fetch(&connection, false)?;

    if args.iter().any(|a| a == "--json") {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "auftraege": routines.iter().map(|a| serde_json::json!({
                    "id": a.id,
                    "name": a.name,
                    "art": a.kind,
                    "aktiv": a.active,
                    "verstummt": a.silent,
                })).collect::<Vec<_>>()
            }))
            .map_err(|e| format!("{e}"))?
        );

        return Ok(());
    }

    if routines.is_empty() {
        println!("No routine is set up for this machine.");
        println!();
        println!("You can create one in a conversation — tell the chat what should be");
        println!("watched. It uses `create-device-job-tool` for that.");

        return Ok(());
    }

    println!("{} routine(s) for this machine:", routines.len());
    println!();
    println!(
        "  \x1b[2m{:<5} {:<30} {:<10} {:<8} {:<13} State\x1b[0m",
        "#", "Name", "Interval", "Kind", "Last report"
    );

    for a in &routines {
        let interval = match (&a.cron, a.interval_minutes) {
            (Some(c), _) if !c.is_empty() => c.clone(),
            (_, Some(m)) => format!("{m} min"),
            _ => "—".to_string(),
        };

        let state = if !a.active {
            "\x1b[2mOFF\x1b[0m".to_string()
        } else if a.silent {
            "\x1b[31mSILENT\x1b[0m".to_string()
        } else {
            a.last_status.clone().unwrap_or_else(|| "—".to_string())
        };

        println!(
            "  #{:<4} {:<30} {:<10} {:<8} {:<13} {}",
            a.id,
            shorten(&a.name, 30),
            interval,
            a.kind,
            // When something last came in is the number that matters: the
            // quiet period counts from here.
            crate::auftrag::since(a.last_report.as_deref()),
            state
        );
    }

    println!();

    if let Some(next) = routines
        .iter()
        .filter(|a| a.active)
        .filter_map(|a| a.next_run.as_deref())
        .min()
    {
        println!("Next run:  {}", crate::auftrag::since(Some(next)));
    }

    println!("Run what is due now:  ai-brain-harness routines --run");

    Ok(())
}

fn shorten(text: &str, limit: usize) -> String {
    let chars: Vec<char> = text.chars().collect();

    if chars.len() <= limit {
        return text.to_string();
    }

    format!(
        "{}…",
        chars[..limit.saturating_sub(1)].iter().collect::<String>()
    )
}

/// `daueraufgaben --fahren` — fetch, run, report.
///
/// Meant to run from a timer (systemd timer). Every run reports, the
/// successful one too — see the module header.
fn run_due(args: &[String]) -> Result<(), String> {
    let quiet = args.iter().any(|a| a == "--still");
    let connection = config::load()?;
    let due = fetch(&connection, true)?;

    if due.is_empty() {
        if !quiet {
            println!("Nothing due.");
        }

        return Ok(());
    }

    // Pick the working directory once, not per routine: a timer run starts in
    // an arbitrary directory, and a command with a relative path would
    // otherwise hit something different depending on how it was started.
    let workdir = std::env::var("HOME")
        .ok()
        .filter(|h| std::path::Path::new(h).is_dir())
        .unwrap_or_else(|| "/".to_string());

    let mut reported = 0;
    let mut failed = 0;

    for routine in &due {
        if !routine.active {
            continue;
        }

        if routine.kind != KIND_COMMAND {
            // `art: auftrag` needs an engine. This path deliberately does NOT
            // start one: a timer that starts models unattended costs money
            // without oversight. That belongs in its own step, with its own
            // decision.
            if !quiet {
                println!(
                    "  #{} {} — kind `{}` needs an engine, skipped here.",
                    routine.id, routine.name, routine.kind
                );
            }

            continue;
        }

        // Not `fuer_maske`: that is the CONVERSATION's permission grid. A
        // routine's authority comes from when it was set up — see
        // `rechner::fuer_dauerauftrag`.
        let result = crate::rechner::fuer_dauerauftrag(&routine.content, TIMEOUT_SECONDS, &workdir);

        let (status, text) = match result {
            Ok(out) => ("ok", out),
            // For a check, a command ending with a non-zero exit code is the
            // NORMAL way to say "not fine". That is `fehler` for the routine —
            // not an error of the harness.
            Err(e) => ("fehler", e),
        };

        if !quiet {
            println!("  #{} {} → {}", routine.id, routine.name, status);
        }

        match report(&connection, routine.id, status, &text) {
            Ok(()) => reported += 1,
            Err(e) => {
                failed += 1;
                eprintln!(
                    "  #{} {}: report did not arrive — {e}",
                    routine.id, routine.name
                );
            }
        }
    }

    if !quiet || failed > 0 {
        println!();
        println!("{reported} reported, {failed} without a report.");
    }

    // **A report that did not arrive is a failed run.** Otherwise the timer
    // reports success while AI Brain considers the routine silent — and one
    // looks for the fault on the wrong side.
    if failed > 0 {
        return Err(format!(
            "{failed} report(s) did not arrive. AI Brain still considers these routines \
             open and raises an alarm after their quiet period."
        ));
    }

    Ok(())
}

/// What the prompt screen shows under `/daueraufgaben`.
pub fn fuer_maske() -> Result<String, String> {
    let connection = config::load()?;
    let routines = fetch(&connection, false)?;

    if routines.is_empty() {
        return Ok("No routine is set up for this machine.".to_string());
    }

    let mut lines = Vec::new();

    for a in &routines {
        let state = if !a.active {
            "off"
        } else if a.silent {
            "SILENT"
        } else {
            a.last_status.as_deref().unwrap_or("—")
        };

        lines.push(format!(
            "  #{:<4} {:<30} {:<8} {:<13} {}",
            a.id,
            shorten(&a.name, 30),
            a.kind,
            crate::auftrag::since(a.last_report.as_deref()),
            state
        ));
    }

    Ok(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tail_cuts_on_character_boundaries() {
        // `len()` counts bytes: a cut in the middle of a multi-byte character
        // would give invalid UTF-8, and the report would not get through.
        let text = "ä".repeat(50);
        let cut = tail(&text, 10);

        assert_eq!(cut.chars().count(), 11, "ten characters plus ellipsis");
        assert!(cut.starts_with('…'));
    }

    #[test]
    fn short_text_stays_untouched() {
        assert_eq!(tail("  short  ", 100), "short");
    }

    #[test]
    fn tail_keeps_the_end_not_the_start() {
        // A command's measurement is at the END of its output.
        assert_eq!(tail("start-middle-END", 3), "…END");
    }

    #[test]
    fn names_are_shortened_with_ellipsis() {
        assert_eq!(shorten("abcdefghij", 5), "abcd…");
        assert_eq!(shorten("abc", 5), "abc");
    }

    #[test]
    fn response_without_routines_is_read() {
        // Without `#[serde(default)]` an empty response would fail to parse —
        // and "nothing due" would look like an outage.
        let a: Response = serde_json::from_value(serde_json::json!({})).unwrap();

        assert!(a.routines.is_empty());
    }

    #[test]
    fn a_routine_is_read_completely() {
        let a: Response = serde_json::from_value(serde_json::json!({
            "geraet": "omarchy",
            "auftraege": [{
                "id": 7,
                "name": "Check restic",
                "art": "befehl",
                "inhalt": "systemctl show restic-backup.service -p Result --value",
                "aktiv": true,
                "takt_minuten": 1440,
                "cron": null,
                "stillfrist_minuten": 2160,
                "naechster_lauf": "2026-10-16T03:00:00+00:00",
                "letzte_meldung": null,
                "letzter_status": null,
                "verstummt": true
            }]
        }))
        .unwrap();

        let j = &a.routines[0];

        assert_eq!(j.id, 7);
        assert_eq!(j.kind, KIND_COMMAND);
        assert!(j.active);
        assert!(j.silent);
        assert_eq!(j.interval_minutes, Some(1440));
        assert!(j.cron.is_none());
    }
}
