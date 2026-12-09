//! `brain`: the entry point.
//!
//! **One word, and it opens.** That is the whole purpose. Technically `chat`
//! can do nothing `claude` could not do as well, but nobody should have to
//! know which directory they are in, which rights apply and what the project
//! is called. The command takes that off them and shows it.
//!
//! **The window still belongs to the tool.** We rent the loop (see
//! `agent.rs`), so we rent the input line too. What is ours is everything
//! before it: project, identity, rights, register, and the screen that shows
//! what you are working with.
//!
//! Difference to `agent`: there the input is closed and the output goes into a
//! log; here the tool inherits the terminal. That is why we keep no log of a
//! conversation: the history lives with the tool.

use std::path::Path;
use std::process::Command;

use crate::agent::{Modell, Rechte};
use crate::config::{self, Connection};
use crate::{freigabe, register};

/// Read the project slug from the nearest CLAUDE.md that names one.
///
/// **Same rule as the imkr plugin** (`plugins/ai-brain/start.sh`): section
/// `## AI Brain`, with a slug in backticks inside. Two programs that answer the
/// same directory differently would be worse than neither.
pub fn projekt_aus_claude_md(start: &Path) -> Option<String> {
    let mut dir = Some(start);

    while let Some(d) = dir {
        if let Ok(text) = std::fs::read_to_string(d.join("CLAUDE.md")) {
            if let Some(slug) = slug_from_text(&text) {
                return Some(slug);
            }
        }

        dir = d.parent();
    }

    None
}

/// The slug from the `## AI Brain` section, nothing else.
///
/// Only there on purpose: a backtick word anywhere else in a CLAUDE.md is a
/// code example, not a project name.
fn slug_from_text(text: &str) -> Option<String> {
    let mut in_section = false;

    for line in text.lines() {
        if line.starts_with("## ") {
            in_section = line.trim_end().eq_ignore_ascii_case("## AI Brain");
            continue;
        }

        if !in_section {
            continue;
        }

        let lower = line.to_ascii_lowercase();

        if !lower.contains("slug") {
            continue;
        }

        if let Some(rest) = line.split_once('`') {
            if let Some((word, _)) = rest.1.split_once('`') {
                let word = word.trim();

                if !word.is_empty() {
                    return Some(word.to_string());
                }
            }
        }
    }

    None
}

/// What the environment says about provider and model.
///
/// The CLI does NOT manage this: imkr does, through accounts
/// (`imkr account add … --url … --model …`), and a child process inherits the
/// variables. They are only read here to show them: whoever cannot see whom
/// they are talking to cannot check it either.
fn provider() -> Option<String> {
    let model = std::env::var("ANTHROPIC_MODEL")
        .ok()
        .filter(|s| !s.is_empty());
    let address = std::env::var("ANTHROPIC_BASE_URL")
        .ok()
        .filter(|s| !s.is_empty());

    match (address, model) {
        (Some(a), Some(m)) => Some(format!("{m} via {}", host_only(&a))),
        (Some(a), None) => Some(host_only(&a)),
        (None, Some(m)) => Some(m),
        (None, None) => None,
    }
}

/// Of an address only the host name stays: more does not fit on one line.
fn host_only(address: &str) -> String {
    address
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .split('/')
        .next()
        .unwrap_or(address)
        .to_string()
}

/// How many entries the sync has put on disk.
fn count_skills() -> usize {
    let Ok(home) = std::env::var("HOME") else {
        return 0;
    };

    ["skills", "agents"]
        .iter()
        .map(|kind| {
            std::fs::read_dir(Path::new(&home).join(".claude").join(kind)).map_or(0, |d| {
                d.filter_map(Result::ok)
                    .filter(|e| e.path().is_dir())
                    .count()
            })
        })
        .sum()
}

/// The instance's name, fresh instead of from the stored connection.
///
/// **Why not just `connection.instance_name`?** Because that was recorded at
/// pairing and may be stale since: an instance renamed after pairing would
/// still greet with its old name. A welcome screen with the wrong name is worse
/// than none.
///
/// The profile needs no sign-in and is a short request. If it fails (no
/// network, instance down), the stored name applies: a stale name must not hold
/// up the conversation.
pub fn instanzname(connection: &Connection) -> String {
    let url = format!(
        "{}/.well-known/ai-brain",
        connection.base_url.trim_end_matches('/')
    );

    ureq::get(&url)
        .timeout(std::time::Duration::from_millis(1500))
        .call()
        .ok()
        .and_then(|a| a.into_json::<serde_json::Value>().ok())
        .and_then(|v| v.get("name").and_then(|n| n.as_str()).map(str::to_string))
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| connection.instance_name.clone())
}

fn welcome_screen(
    connection: &Connection,
    model: Modell,
    project: Option<&str>,
    dir: &Path,
    rights: Rechte,
    run: &str,
) {
    let width = 64;

    let name = instanzname(connection);

    println!();
    println!("  \x1b[1m{name}\x1b[0m · {}", connection.base_url);
    println!("  {}", "─".repeat(width));

    // NOT `connection.device_name` on purpose: that comes from pairing and may
    // have been renamed on the instance since. Owner and host name can both be
    // read locally and cannot go stale.
    println!(
        "  Signed in  {} · {}",
        connection.owner,
        gethostname::gethostname().to_string_lossy()
    );

    match project {
        Some(p) => println!("  Project    {p}  ·  {}", dir.display()),
        None => println!(
            "  Project    —  ·  {}  \x1b[2m(no CLAUDE.md with a slug)\x1b[0m",
            dir.display()
        ),
    }

    let engine_line = provider().map_or_else(
        || format!("{}  ·  default account", model.programm()),
        |a| format!("{}  ·  {a}", model.programm()),
    );

    println!("  Engine     {engine_line}");
    println!(
        "  Rights     {}",
        match rights {
            Rechte::Fragend => "asks before every action",
            Rechte::Schreibend => "may write",
            Rechte::Vollzugriff => "full access",
        }
    );

    let skills = count_skills();

    println!("  Loaded     tools of {name}  ·  {skills} entry(ies) from the repository");
    println!("  Run        {run}");
    println!("  {}", "─".repeat(width));
    println!();
}

/// `brain` / `ai-brain-harness chat [...]`
pub fn starten(args: &[String]) -> Result<(), String> {
    let value = |name: &str| -> Option<String> {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .filter(|w| !w.starts_with("--"))
            .cloned()
    };

    let has = |name: &str| args.iter().any(|a| a == name);

    let model = match value("--modell").or_else(|| value("--model")) {
        Some(w) => Modell::aus(&w)?,
        None => Modell::Claude,
    };

    let dir = match value("--verzeichnis").or_else(|| value("--dir")) {
        Some(p) => freigabe::aufloesen(&p)?,
        None => std::env::current_dir()
            .map_err(|e| format!("cannot read the working directory: {e}"))?,
    };

    let rights = if has("--vollzugriff") {
        Rechte::Vollzugriff
    } else if has("--schreibend") {
        Rechte::Schreibend
    } else {
        Rechte::Fragend
    };

    if rights != Rechte::Fragend && !freigabe::ist_frei(&dir) {
        return Err(format!(
            "{} is not granted — more rights apply only in granted directories.\n\
             Grant it:  ai-brain-harness grant add {}",
            dir.display(),
            dir.display()
        ));
    }

    let project = value("--projekt")
        .or_else(|| value("--project"))
        .or_else(|| projekt_aus_claude_md(&dir));

    let connection = config::load()?;

    // A conversation in an imkr pane takes over THAT pane's address instead of
    // creating a new pane: `brain` is called from inside the pane, not before
    // it.
    let pane = std::env::var("IMKR_PANE").ok().filter(|p| !p.is_empty());

    let run = register::anlegen(register::NeuerLauf {
        modell: model.programm().to_string(),
        verzeichnis: dir.display().to_string(),
        projekt: project.clone(),
        task: None,
        auftrag: Some("conversation".to_string()),
        pid: None,
        pane,
    })?;

    welcome_screen(
        &connection,
        model,
        project.as_deref(),
        &dir,
        rights,
        &run.id,
    );

    // Without a terminal there is no conversation. Without this check `claude`
    // falls into its print mode and reports "Input must be provided either
    // through stdin or as a prompt argument when using --print", an error that
    // points at the wrong problem.
    if !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
        register::abschliessen(&run.id, None, Some("no terminal".to_string()))?;

        return Err(format!(
            "`chat` needs a terminal — here the input comes from a file or a pipe.\n\
             For an unattended run:  ai-brain-harness agent \"…\"{}",
            project.map_or_default(|p| format!(" --project {p}"))
        ));
    }

    let mut command = Command::new(model.programm());
    command.current_dir(&dir);
    command.args(model.gespraech_args(rights, has("--weiter"))?);

    // Input and output are INHERITED. That is the whole difference to a run:
    // there the input is closed and the output goes into a file, here the
    // terminal is the interface.
    let mut child = command
        .spawn()
        .map_err(|e| format!("could not start {}: {e}", model.programm()))?;

    register::pid_setzen(&run.id, child.id())?;

    // **Why this polls instead of calling `status()`.** A run without an imkr
    // pane has no other supervisor than this process. Without a heartbeat the
    // register declares it gone after three minutes, and a conversation someone
    // is typing in would show up in `agents` as failed.
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                let _ = register::herzschlag(&run.id);
                std::thread::sleep(std::time::Duration::from_secs(30));
            }
            Err(e) => return Err(format!("cannot watch the run: {e}")),
        }
    };

    register::abschliessen(&run.id, status.code(), None)?;

    println!();
    println!("  Conversation ended. Continue:  ai-brain-harness chat --continue");

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{host_only, slug_from_text};

    #[test]
    fn slug_comes_only_from_the_ai_brain_section() {
        let text = "# Project\n\n## Other\n\nProject slug: `wrong`\n\n\
                    ## AI Brain\n\nProject slug: `right`\n";

        assert_eq!(slug_from_text(text).as_deref(), Some("right"));
    }

    #[test]
    fn a_section_ends_at_the_next_heading() {
        // Without ending it, the section would run to the end of the file and
        // a code example further down would become the project name.
        let text = "## AI Brain\n\nno slug here\n\n## Lint\n\nProject slug: `wrong`\n";

        assert_eq!(slug_from_text(text), None);
    }

    #[test]
    fn no_section_no_slug() {
        assert_eq!(slug_from_text("# Just a title\n\n`anything`\n"), None);
    }

    #[test]
    fn address_is_cut_to_the_host_name() {
        assert_eq!(host_only("https://openrouter.ai/api/v1"), "openrouter.ai");
        assert_eq!(host_only("http://127.0.0.1:11434"), "127.0.0.1:11434");
        assert_eq!(host_only("ollama.local"), "ollama.local");
    }
}
