//! The setup assistant: one command, then everything runs.
//!
//! ## Why the flow lives here and not in the install script
//!
//! Every setup question used to live in **three** files: this repository's
//! `install.sh` and the two scripts AI Brain generates (`install.sh` and
//! `install.ps1`, as heredocs in PHP). Two questions meant six question
//! blocks.
//!
//! Two of those sit in PHP strings that no tool checks: no `shellcheck`, no
//! compiler, no test. A typo there is only noticed by whoever installs — while
//! they are installing.
//!
//! Here it is one version, the same on all three platforms, with tests. The
//! scripts fetch the program and call this command.
//!
//! ## What aborts and what carries on
//!
//! Only **step 1 is fatal**: without a connection no later step makes sense.
//! Everything after it reports its failure and carries on.
//!
//! That is on purpose. A machine where the sync failed on the network but the
//! MCP entry is in place is usable — and the summary says what is missing. An
//! assistant that stops at step 2 leaves someone wondering which of the five
//! steps already happened.
//!
//! ## The summary MEASURES
//!
//! Every line at the end comes from reading back, not from "we tried". A
//! display that repeats its own intention is technically right and answers
//! nothing.

use crate::{config, erinnerungen, leitung, neustart, pairing, select, sync};

const HELP: &str = "\
Sets this machine up completely for AI Brain — in one command.

Usage:
  ai-brain-harness setup [options]

Steps:
  1 Connect          Get a device code, open the browser, have it confirmed
  2 Sync             Fetch skills, agents and chosen MCP servers
  3 Tools            MCP entry in Claude Code, Codex, pi and the imkr accounts
  4 Memories         Sync the memory and apply it
  5 Relay, tray      Offer the relay service and the tray

Options:
  --yes               Do not ask, take the safe defaults
  --no-service        Do not set up the relay service
  --no-tray           Do not set up the tray autostart
  --no-browser        Do not open a browser when connecting
  --refresh-only      Only restart the tray and the relay service if they still
                      run an older version — nothing else
  --instance <address> Instance to connect to
  --device <name>     Name of this device access

Connected already? Then step 1 is skipped — a second run would otherwise
create a SECOND device access.

Step 4 writes, but overwrites nothing: what was changed both here and there
since the last sync stays as it is, nothing is ever deleted.
";

/// What the assistant reports at the end. Every field is a measurement.
#[derive(Default)]
struct Report {
    connection: Option<String>,
    sync: String,
    claude: String,
    codex: String,
    pi: String,
    imkr: String,
    memories: String,
    relay: String,
    tray: String,
    /// What happened to the RUNNING processes.
    refreshed: Vec<(&'static str, neustart::Lage)>,
}

struct Wish {
    ask: bool,
    /// Only refresh the running programs, nothing else.
    refresh_only: bool,
    service: bool,
    tray: bool,
    browser: bool,
    instance: Option<String>,
    device: Option<String>,
}

/// Read the command line. Pure, so the defaults can be checked without a run.
fn parse(args: &[String]) -> Result<Wish, String> {
    let mut w = Wish {
        ask: true,
        refresh_only: false,
        service: true,
        tray: true,
        browser: true,
        instance: None,
        device: None,
    };

    let mut i = 0;

    while i < args.len() {
        match args[i].as_str() {
            "--ja" => w.ask = false,
            "--kein-dienst" => w.service = false,
            "--kein-tray" => w.tray = false,
            "--kein-browser" => w.browser = false,
            "--nur-auffrischen" => w.refresh_only = true,
            "--instanz" => {
                i += 1;
                w.instance = Some(args.get(i).ok_or("--instance needs an address.")?.clone());
            }
            "--geraet" | "--gerät" => {
                i += 1;
                w.device = Some(args.get(i).ok_or("--device needs a name.")?.clone());
            }
            other => return Err(format!("Unknown: {other}\n\n{HELP}")),
        }

        i += 1;
    }

    Ok(w)
}

pub fn verwalten(args: &[String]) -> Result<(), String> {
    if args
        .iter()
        .any(|a| a == "--help" || a == "-h" || a == "help")
    {
        print!("{HELP}");
        return Ok(());
    }

    let wish = parse(args)?;
    let mut report = Report::default();

    // ## Refresh only
    //
    // The short path after an update: bring what runs up to the version on
    // disk — and nothing else. No connecting, no sync, no entries.
    //
    // It exists for two reasons. First, someone whose restart failed in the
    // full run needs a second try that does not take five minutes. Second,
    // this step can be checked **on its own**: otherwise the only test would
    // hang on a run that needs a network connection.
    if wish.refresh_only {
        println!("── Refresh running programs");
        println!();
        refresh(&mut report);
        println!();

        for (what, state) in &report.refreshed {
            println!("  {what:<22}: {}", state.wort());
        }

        println!();
        advise(&report);

        return Ok(());
    }

    step(1, "Connection");
    connect(&wish, &mut report)?;

    step(2, "Sync skills, agents and MCP servers");
    sync_selection(&mut report);

    step(3, "MCP entry in the tools");

    // The guard sits BEFORE step 3 and does not abort: connection and sync
    // are done, and the summary should say what is missing. See
    // `config::riegel_bauverzeichnis` for the reason behind it.
    match config::riegel_bauverzeichnis() {
        Ok(()) => tools(&mut report),
        Err(reason) => {
            println!("{reason}");

            let note = "skipped (running from the build directory)".to_string();

            report.claude = note.clone();
            report.codex = note.clone();
            report.pi = note.clone();
            report.imkr = note;
        }
    }

    step(4, "Memories");
    report.memories = sync_memories();

    step(5, "Relay and tray");
    relay_and_tray(&wish, &mut report);

    summarize(&report);

    Ok(())
}

fn step(number: u8, what: &str) {
    println!();
    println!("── Step {number}/5 · {what}");
    println!();
}

/// Step 1. The only one that aborts.
fn connect(wish: &Wish, report: &mut Report) -> Result<(), String> {
    // Already connected is the normal case on an update — and a second
    // `connect` would not renew but create a SECOND device access: the same
    // machine twice under "My devices", the new one with the default set
    // instead of the curated choice, and time tracking under two names.
    if let Ok(existing) = config::load() {
        println!(
            "Connected already to {} as \"{}\" — skipped.",
            existing.base_url, existing.device_name
        );
        println!("Pairing again is a step of its own: first `disconnect`, then `connect`.");

        report.connection = Some(format!(
            "{} as \"{}\", belongs to {}",
            existing.base_url, existing.device_name, existing.owner
        ));

        return Ok(());
    }

    let mut args: Vec<String> = Vec::new();

    if let Some(address) = &wish.instance {
        args.push(address.clone());
    }

    if let Some(name) = &wish.device {
        args.push("--name".to_string());
        args.push(name.clone());
    }

    if !wish.browser {
        args.push("--kein-browser".to_string());
    }

    pairing::connect(&args)?;

    let new = config::load()?;

    report.connection = Some(format!(
        "{} as \"{}\", belongs to {}",
        new.base_url, new.device_name, new.owner
    ));

    Ok(())
}

/// Step 2. Show what is chosen — then fetch it.
///
/// **No interactive `select`.** It would be the obvious step ("let them pick
/// what they want"), and it would be wrong: an assistant that jumps into a
/// selection screen is no longer "one command, then everything runs".
/// Instead `select --zeigen` — the same information without a question — and
/// a hint how to change it.
///
/// `sync --apply --ja` means: apply, but overwrite nothing and remove
/// nothing. An assistant that overwrites local changes during setup is one
/// you use once.
fn sync_selection(report: &mut Report) {
    if let Err(reason) = select::run(&["--zeigen".to_string()]) {
        println!("Cannot read the choice: {reason}");
    }

    println!();

    let args = ["--apply".to_string(), "--ja".to_string()];

    report.sync = match sync::run(&args) {
        Ok(()) => "applied (nothing overwritten, nothing removed)".to_string(),
        Err(reason) => format!("not synced: {}", short(&reason)),
    };

    println!();
    println!("To change the choice later:  ai-brain-harness select");
}

/// Step 3. The order matters: `imkr account sync` spreads FROM
/// `~/.claude.json`, so it has to come after the write.
fn tools(report: &mut Report) {
    // Asked BEFORE writing, or the answer is always "yes". The write happens
    // either way: it also clears out old keys, and a second run should be
    // able to catch up on that.
    let claude_before = config::claude_eintrag_genau();

    report.claude = match config::write_claude_config_mit_bericht() {
        Ok((path, removed)) => {
            println!("Claude Code   : {}", path.display());

            for key in &removed {
                println!("                old entry \"{key}\" removed");
            }

            // Read back, not claimed.
            if !config::claude_hat_eintrag() {
                "written, but not found again — please check".to_string()
            } else if claude_before {
                format!("unchanged in {}", path.display())
            } else {
                format!("registered in {}", path.display())
            }
        }
        Err(reason) => {
            println!("Claude Code   : {reason}");
            format!("not registered: {}", short(&reason))
        }
    };

    report.codex = entry_line("Codex         ", config::write_codex_config());
    report.pi = entry_line("pi            ", config::write_pi_config());

    // A message of its own, not `entry_line`: that would say "entry created",
    // which is wrong here. `imkr account sync` creates no entry — it SPREADS
    // the one from `~/.claude.json` into the accounts, and there may be no
    // accounts at all. A line that claims more than happened is worse than
    // none.
    report.imkr = match config::imkr_konten_versorgen() {
        Ok(Some(_)) => {
            println!("imkr accounts : spread through \"imkr account sync\"");

            // Read back AFTER spreading, not before — otherwise one would
            // check the state one just meant to change.
            //
            // `None` means "no information": older imkr does not know
            // `account ls --json`. That is different from "no accounts", and
            // the line says the two apart.
            match config::imkr_konten_stand() {
                Some(accounts) if accounts.is_empty() => {
                    println!("                no claude accounts");
                    "spread, no claude accounts".to_string()
                }
                Some(accounts) => {
                    for (name, present) in &accounts {
                        println!(
                            "                {name}: {}",
                            if *present {
                                "entry there"
                            } else {
                                "entry MISSING"
                            }
                        );
                    }

                    let missing: Vec<&str> = accounts
                        .iter()
                        .filter(|(_, present)| !present)
                        .map(|(n, _)| n.as_str())
                        .collect();

                    if missing.is_empty() {
                        format!("{}, entry everywhere", accounts_word(accounts.len()))
                    } else {
                        format!(
                            "{}, entry missing in: {}",
                            accounts_word(accounts.len()),
                            missing.join(", ")
                        )
                    }
                }
                None => {
                    println!("                cannot check per account (imkr before v0.21.76)");
                    "spread (not checked per account)".to_string()
                }
            }
        }
        Ok(None) => {
            println!("imkr accounts : imkr not installed, skipped");
            "imkr not installed".to_string()
        }
        Err(reason) => {
            println!("imkr accounts : {reason}");
            format!("not spread: {}", short(&reason))
        }
    };
}

/// Step 4. Sync the memory — and APPLY it.
///
/// ## Why it is applied and not only shown
///
/// A dry run here once led to a summary that said "synced" anyway. The
/// choice was to report honestly or to apply. It applies, because the promise
/// is "one command, then everything runs" — and because `--apply` **without**
/// a conflict side provably loses nothing:
///
/// - A file that differs here from the last sync counts as a local change and
///   goes TO AI Brain — it is not overwritten.
/// - Only what does not exist here, or changed only THERE since the last
///   sync, is written here.
/// - What changed on both sides stays untouched; that takes an explicit
///   `--hier-gewinnt` or `--dort-gewinnt`.
/// - Nothing is ever deleted, on either side.
///
/// Without a remembered state the rule is strictest: every difference counts
/// as a conflict, and a conflict is not touched. That makes the first run on
/// an unfamiliar machine harmless.
///
/// ## And the line gives the numbers
///
/// Not "synced", but what moved. Single entries failing do not abort the
/// assistant — they are in the line.
fn sync_memories() -> String {
    let args = ["--apply".to_string()];

    match erinnerungen::abgleichen_mit_bilanz(&args) {
        Ok((tally, dir)) => erinnerungen::bilanz_wort(&tally, &dir),
        Err(reason) => format!("not synced: {}", short(&reason)),
    }
}

/// "1 account", not "1 accounts". A line with the wrong plural reads like one
/// nobody has read.
fn accounts_word(n: usize) -> String {
    if n == 1 {
        "1 account".to_string()
    } else {
        format!("{n} accounts")
    }
}

/// Shorten long error texts for the summary.
///
/// An overview whose lines wrap over three lines is no overview — a DNS
/// message once took half the summary. The full text is up at the step; here
/// what counts is THAT something is missing and roughly why.
fn short(reason: &str) -> String {
    let first = reason.lines().next().unwrap_or(reason).trim();

    if first.chars().count() <= 70 {
        return first.to_string();
    }

    let cut: String = first.chars().take(70).collect();

    format!("{cut}… (full text above at the step)")
}

/// A line for a tool that may or may not be installed.
///
/// **The state comes from reading back.** This line once said "entry created"
/// on every run: Codex and `pi` replace an existing entry silently, so on the
/// second run the line claimed something that had not happened. See
/// `config::Eintragsstand`.
fn entry_line(column: &str, result: Result<Option<config::Eintragsstand>, String>) -> String {
    match result {
        Ok(Some(state)) => {
            println!("{column}: {}", state.wort());
            state.kurz().clone()
        }
        Ok(None) => {
            println!("{column}: not installed, skipped");
            "not installed".to_string()
        }
        Err(reason) => {
            println!("{column}: {reason}");
            format!("not registered: {}", short(&reason))
        }
    }
}

/// Step 5. The two questions that are explicitly wanted — and only those.
fn relay_and_tray(wish: &Wish, report: &mut Report) {
    report.relay = if wish.service {
        println!("The live relay lets AI Brain see this machine's windows —");
        println!("but only while a channel there has shared it. Without that it");
        println!("stays off, and `relay off` switches it off at any time.");
        println!();

        if ask("Start the relay service at login?", wish.ask) {
            match leitung::autostart_ein() {
                Ok(()) => "set up".to_string(),
                Err(reason) => format!("not set up: {}", short(&reason)),
            }
        } else {
            println!("Later:  ai-brain-harness relay autostart");
            "declined".to_string()
        }
    } else {
        println!("Relay service: skipped as asked.");
        "not set up (--no-service)".to_string()
    };

    println!();

    report.tray = if wish.tray {
        offer_tray(wish.ask)
    } else {
        println!("Tray: skipped as asked.");
        "not set up (--no-tray)".to_string()
    };

    println!();
    refresh(report);
}

/// Step 5b: bring what already runs up to the new version.
///
/// ## Why this is a step of its own and not part of the autostart
///
/// The autostart is a promise for the **next login**. After an update,
/// though, someone sits at a machine where the old version still runs — and
/// checks right away whether the fix is there. Without this step the summary
/// said "Tray: set up" while the process was still the old one, with the old
/// behaviour.
///
/// Only what already ran is started. Whoever quit their tray has quit it.
fn refresh(report: &mut Report) {
    let own = std::env::current_exe().ok();

    if let Some(tray) = tray_program() {
        let state = neustart::tray_auffrischen(&tray);
        println!("Tray, running         : {}", state.wort());
        report.refreshed.push(("Tray", state));
    }

    if let Some(harness) = own {
        let state = neustart::dienst_auffrischen(&harness);
        println!("Relay service, running: {}", state.wort());
        report.refreshed.push(("Relay service", state));
    }
}

/// The tray is a program of its own — we only set up its autostart, and only
/// if it is there. The install script fetched it.
fn offer_tray(ask_user: bool) -> String {
    let Some(tray) = tray_program() else {
        println!("Tray: not installed, skipped.");
        return "not installed".to_string();
    };

    if !ask("Start the tray at login?", ask_user) {
        println!("Later:  ai-brain-tray --autostart");
        return "declined".to_string();
    }

    match std::process::Command::new(&tray)
        .arg("--autostart")
        .status()
    {
        Ok(s) if s.success() => "set up".to_string(),
        Ok(s) => format!("not set up (exit code {:?})", s.code()),
        Err(e) => format!("not set up: {e}"),
    }
}

/// Look for the tray next to this program, then in PATH.
///
/// The same order as the tray uses to find the harness, for the same reason:
/// both are installed into the same directory, and an autostart entry starts
/// without the user's shell — `~/.local/bin` is often not in PATH there.
fn tray_program() -> Option<std::path::PathBuf> {
    let name = if cfg!(windows) {
        "ai-brain-tray.exe"
    } else {
        "ai-brain-tray"
    };

    if let Some(dir) = std::env::current_exe().ok().and_then(|p| {
        let o = p.parent()?.to_path_buf();
        Some(o)
    }) {
        let beside = dir.join(name);

        if beside.is_file() {
            return Some(beside);
        }
    }

    let path = std::env::var_os("PATH")?;

    std::env::split_paths(&path)
        .map(|v| v.join(name))
        .find(|k| k.is_file())
}

/// A yes/no question — or the default when not asking.
///
/// **Without a terminal the answer is YES, not a question.** That is the
/// difference from the install scripts: there "no terminal" meant no, because
/// a script should set nothing up unasked. Here someone typed `setup` — that
/// IS the consent to set up. Whoever does not want single steps says
/// `--no-service` or `--no-tray`.
fn ask(text: &str, ask_user: bool) -> bool {
    use std::io::{BufRead, IsTerminal, Write};

    if !ask_user {
        println!("{text} yes (--yes)");
        return true;
    }

    if !std::io::stdin().is_terminal() {
        println!("{text} yes (no terminal, default)");
        return true;
    }

    print!("{text} [Y/n] ");
    let _ = std::io::stdout().flush();

    let mut line = String::new();

    if std::io::stdin().lock().read_line(&mut line).is_err() {
        return true;
    }

    let answer = line.trim().to_lowercase();

    answer.is_empty() || answer.starts_with('j') || answer.starts_with('y')
}

/// The hints for the refreshed programs — the same on both paths.
///
/// A function of its own, because `--refresh-only` returns early and never
/// reaches the summary. Otherwise the hint would be missing in exactly the
/// case it is meant for — the one someone sees over ssh.
///
/// The advice itself lives with the state, not here: `neustart` knows which
/// sentence belongs to which outcome.
fn advise(b: &Report) {
    for (what, state) in &b.refreshed {
        if let Some(advice) = state.rat() {
            println!("⚠ {what}: {}", state.wort());

            for line in advice.split_inclusive(". ") {
                println!("  {}", line.trim());
            }

            println!();
        }
    }
}

fn summarize(b: &Report) {
    println!();
    println!("── Done");
    println!();
    println!(
        "  Connection    : {}",
        b.connection.as_deref().unwrap_or("none")
    );
    println!("  Sync          : {}", b.sync);
    println!("  Claude Code   : {}", b.claude);
    println!("  Codex         : {}", b.codex);
    println!("  pi            : {}", b.pi);
    println!("  imkr accounts : {}", b.imkr);
    println!("  Memories      : {}", b.memories);
    println!("  Relay service : {}", b.relay);
    println!("  Tray          : {}", b.tray);

    // What is set up says nothing about what RUNS. Both once shared one line,
    // and the line claimed the wrong thing.
    for (what, state) in &b.refreshed {
        println!("  {what:<14}: {} (running process)", state.wort());
    }

    println!("  Relay now     : {}", leitung::stand_wort());
    println!();

    advise(b);

    println!("Restart your tools so that the MCP entries take effect.");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_reasons_do_not_break_the_overview() {
        // A DNS message that once took three lines of the summary.
        let long = "Cannot get a token: https://attrappe.example.invalid/oauth/token: \
                    Dns Failed: resolve dns name 'attrappe.example.invalid:443': failed to \
                    lookup address information: Name or service not known";

        let k = short(long);

        assert!(k.chars().count() < 120, "{k}");
        assert!(k.contains("full text above"), "{k}");
        // The start stays readable — it says WHAT went wrong.
        assert!(k.starts_with("Cannot get a token"), "{k}");
    }

    #[test]
    fn one_account_is_not_accounts() {
        assert_eq!(accounts_word(1), "1 account");
        assert_eq!(accounts_word(3), "3 accounts");
        assert_eq!(accounts_word(0), "0 accounts");
    }

    #[test]
    fn a_short_reason_stays_untouched() {
        assert_eq!(short("network gone"), "network gone");
        // Only the first line: a multi-line error would tear the table apart.
        assert_eq!(short("first line\nsecond line"), "first line");
    }

    #[test]
    fn without_options_everything_is_offered() {
        let w = parse(&[]).unwrap();

        assert!(w.ask);
        assert!(w.service);
        assert!(w.tray);
        assert!(w.browser);
        assert!(w.instance.is_none());
        assert!(w.device.is_none());
    }

    #[test]
    fn opting_out_applies_one_by_one() {
        let w = parse(&[
            "--kein-tray".to_string(),
            "--ja".to_string(),
            "--instanz".to_string(),
            "https://brain.example.com".to_string(),
        ])
        .unwrap();

        assert!(!w.ask);
        assert!(!w.tray);
        // The service is NOT affected: two questions, two switches.
        assert!(w.service);
        assert_eq!(w.instance.as_deref(), Some("https://brain.example.com"));
    }

    #[test]
    fn an_option_without_a_value_aborts_instead_of_guessing() {
        assert!(parse(&["--instanz".to_string()]).is_err());
        assert!(parse(&["--geraet".to_string()]).is_err());
        assert!(parse(&["--quatsch".to_string()]).is_err());
    }

    /// The umlaut spelling works too — `select` takes it as well.
    #[test]
    fn device_with_umlaut_too() {
        let w = parse(&["--gerät".to_string(), "Laptop".to_string()]).unwrap();

        assert_eq!(w.device.as_deref(), Some("Laptop"));
    }
}
