//! Runs in an imkr pane.
//!
//! **Why at all.** A supervised run (`agent` without `--imkr`) is a child
//! process: the CLI holds it, writes its log and stamps its heartbeat. That is
//! right for unattended work, but nobody can watch it or call into it.
//!
//! An agent running in an imkr pane gets exactly that: watching (`imkr read`),
//! calling in (`imkr msg`), state from the hooks (`imkr status`), and the
//! overview of all machines (`imkr agents --all`). The CLI does **not** rebuild
//! any of it.
//!
//! **What this means for the register: nobody stamps.** A pane run has no
//! supervisor, so no heartbeat either; the register's gone-missing rule would
//! mark it `fehler` after three minutes although it is working. So for runs
//! with a pane address the register asks **imkr** for the state instead of
//! waiting for a stamp.
//!
//! **imkr stays optional.** Without imkr only this mode is missing; the CLI
//! stands on its own. And `imkr new` does not start a session, it needs a
//! running one. Asking for `--imkr` outside imkr gets told so, instead of
//! running into "no imkr server running".

use std::path::Path;
use std::process::{Command, Stdio};

/// Can imkr be called on this machine?
pub fn verfuegbar() -> bool {
    Command::new("imkr")
        .arg("version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// The session this program runs in, if it runs inside imkr.
///
/// `imkr new` always acts on a session. From outside there is none, and imkr
/// does not start one: a pane in a session that does not exist makes no sense.
fn session() -> Option<String> {
    std::env::var("IMKR_SESSION").ok().filter(|s| !s.is_empty())
}

/// Starts a program in a new imkr window and returns its address.
///
/// `--window 0` is deliberate: a new **window**, not a split of the window
/// someone is working in.
///
/// `imkr new` prints the pane number. We read the last line that is only a
/// number, not the whole output blindly, so a future notice before it breaks
/// nothing.
pub fn pane_starten(dir: &Path, program: &str, args: &[String]) -> Result<String, String> {
    let session = session().ok_or_else(|| {
        "`--imkr` only works from inside an imkr session (IMKR_SESSION is not set).\n\
         `imkr new` does not start a session, it needs a running one.\n\
         Without `--imkr` the same job runs as a supervised run with a log."
            .to_string()
    })?;

    let mut command = Command::new("imkr");
    command
        .arg("new")
        .arg("--window")
        .arg("0")
        .arg("--dir")
        .arg(dir)
        .arg("--")
        .arg(program)
        .args(args);

    let output = command
        .output()
        .map_err(|e| format!("Could not start `imkr new`: {e}"))?;

    if !output.status.success() {
        return Err(format!(
            "`imkr new` failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }

    let pane = pane_from_output(&String::from_utf8_lossy(&output.stdout)).ok_or_else(|| {
        format!(
            "`imkr new` named no pane number: {}",
            String::from_utf8_lossy(&output.stdout).trim()
        )
    })?;

    Ok(format!("{session}/{pane}"))
}

/// The pane number from the output of `imkr new`.
fn pane_from_output(output: &str) -> Option<u32> {
    output
        .lines()
        .rev()
        .find_map(|l| l.trim().parse::<u32>().ok())
}

/// A pane's state as imkr sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneZustand {
    Arbeitet,
    Wartet,
    Ruht,
    Weg,
}

/// Translates imkr's state words.
///
/// `idle` and `done` become `Ruht`: for a job, "the agent no longer works"
/// means exactly that its turn is over. The pane lives on; the human can keep
/// talking there, and that is the point of this mode.
fn state_from_word(word: &str) -> PaneZustand {
    match word {
        "working" => PaneZustand::Arbeitet,
        "blocked" => PaneZustand::Wartet,
        "idle" | "done" | "clear" => PaneZustand::Ruht,
        _ => PaneZustand::Weg,
    }
}

/// Finds an address's state in the JSON output of `imkr agents`.
///
/// A pure function so it can be tested without a running imkr, and because
/// the real source of mistakes sits here: addresses look like
/// `machine:session/pane`, while `session/pane` is what is stored.
fn state_from_json(json: &str, address: &str) -> PaneZustand {
    let Ok(list) = serde_json::from_str::<Vec<serde_json::Value>>(json) else {
        return PaneZustand::Weg;
    };

    for entry in list {
        let Some(full) = entry.get("address").and_then(|a| a.as_str()) else {
            continue;
        };

        // `agent-host:cli-tool/2` ends in `cli-tool/2`. The match is exact up
        // to the separator so `tool/2` does not match `cli-tool/2` (the same
        // trap as with directory grants).
        let matches = full == address
            || full
                .strip_suffix(address)
                .is_some_and(|rest| rest.ends_with(':'));

        if matches {
            return entry
                .get("state")
                .and_then(|s| s.as_str())
                .map_or(PaneZustand::Weg, state_from_word);
        }
    }

    PaneZustand::Weg
}

/// Asks imkr for a pane's state.
///
/// **Without `--all`, and that matters.** The stored address is the local
/// `session/pane` without a machine name, so the match is a suffix match. If
/// the list held other machines too, a pane of the same name there could
/// supply the state. Whoever adds `--all` here must store the full address
/// first; a test pins this limit.
pub fn zustand(address: &str) -> PaneZustand {
    let Ok(output) = Command::new("imkr").args(["agents", "--json"]).output() else {
        return PaneZustand::Weg;
    };

    if !output.status.success() {
        return PaneZustand::Weg;
    }

    state_from_json(&String::from_utf8_lossy(&output.stdout), address)
}

/// What is on a pane's screen.
pub fn schirm(address: &str, lines: usize) -> Result<String, String> {
    let output = Command::new("imkr")
        .args(["read", address, "--lines", &lines.to_string()])
        .output()
        .map_err(|e| format!("Could not start `imkr read`: {e}"))?;

    if !output.status.success() {
        return Err(format!(
            "`imkr read {address}` failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }

    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pane_number_from_output() {
        assert_eq!(pane_from_output("2\n"), Some(2));
        assert_eq!(pane_from_output("2"), Some(2));

        // A notice before it must not disturb: we read from the end.
        assert_eq!(pane_from_output("Notice: something\n7\n"), Some(7));

        assert_eq!(pane_from_output(""), None);
        assert_eq!(pane_from_output("no pane\n"), None);
    }

    #[test]
    fn state_is_found_by_address() {
        let json = r#"[
            {"address":"agent-host:ai-brain/0","state":"working"},
            {"address":"agent-host:cli-tool/2","state":"blocked"},
            {"address":"other:cli-tool/9","state":"idle"}
        ]"#;

        assert_eq!(state_from_json(json, "cli-tool/2"), PaneZustand::Wartet);
        assert_eq!(state_from_json(json, "ai-brain/0"), PaneZustand::Arbeitet);

        // Pinned because it is a limit: a stored address without a machine name
        // also matches a pane of the same name on ANOTHER machine. That is
        // harmless only because `zustand()` asks `imkr agents` WITHOUT `--all`,
        // so the list holds only this machine. Whoever adds `--all` must store
        // the full address first.
        assert_eq!(
            state_from_json(json, "cli-tool/9"),
            PaneZustand::Ruht,
            "suffix match also hits other machines; only valid without --all"
        );

        // A full address works too.
        assert_eq!(
            state_from_json(json, "agent-host:cli-tool/2"),
            PaneZustand::Wartet
        );

        // The trap: a fragment must not match. `tool/2` is not `cli-tool/2`;
        // otherwise a run would show another pane's state.
        assert_eq!(state_from_json(json, "tool/2"), PaneZustand::Weg);

        // Unknown and garbage: gone, not guessed.
        assert_eq!(state_from_json(json, "does-not-exist/0"), PaneZustand::Weg);
        assert_eq!(state_from_json("not json", "cli-tool/2"), PaneZustand::Weg);
        assert_eq!(state_from_json("[]", "cli-tool/2"), PaneZustand::Weg);
    }

    #[test]
    fn state_words() {
        assert_eq!(state_from_word("working"), PaneZustand::Arbeitet);
        assert_eq!(state_from_word("blocked"), PaneZustand::Wartet);
        assert_eq!(state_from_word("idle"), PaneZustand::Ruht);
        assert_eq!(state_from_word("done"), PaneZustand::Ruht);
        assert_eq!(state_from_word("something-new"), PaneZustand::Weg);
    }
}
