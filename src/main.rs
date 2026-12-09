//! AI Brain Harness
//!
//! Connects a machine to an AI Brain instance, gives it the instance's tools
//! *and* control over this machine — and holds the conversation in its own
//! screen.
//!
//! **The command used to be called `ai-brain-cli`.** The old name stays as a
//! pointer until every machine has moved. The store under
//! `~/.config/ai-brain-cli` keeps its name — see `config::alter_config_dir`.
//!
//! Two jobs, two subcommands:
//!
//! * `connect <domain>` — pairs the machine. Reads the discovery document at
//!   `/.well-known/ai-brain`, starts the device flow, shows a short code and,
//!   once it is confirmed in the browser, fetches the machine's **own**
//!   device credentials.
//! * `mcp` — runs as an MCP server over stdio. Claude Code starts this
//!   process; it holds the device credentials, gets tokens with them and
//!   passes the calls on to the instance.
//!
//! Why the second part is needed: an access token lives only one hour, but
//! Claude Code's configuration can only hold a fixed value. Without a process
//! that renews tokens, the connection would be dead after an hour. That is
//! why the harness is more than a setup program.

mod agent;
mod anbieter;
mod anzeige;
mod aufgaben;
mod auftrag;
mod chat;
mod cli_names;
mod config;
mod dauerauftrag;
mod devstack;
mod discovery;
mod einrichten;
mod erinnerungen;
mod frage;
mod freigabe;
mod imker;
mod imkr;
mod konto;
mod leitung;
mod maske;
mod mcp;
mod mcp_eintraege;
mod meldung;
mod nachricht;
mod neustart;
mod pairing;
mod pusher;
mod rechner;
mod register;
mod schleife;
mod select;
mod sitzung;
mod stand;
mod sync;
mod taktgeber;
mod tunnel;
mod verbrauch;

use std::process::ExitCode;

const USAGE: &str = "\
AI Brain Harness

Usage:
  ai-brain-harness setup [...]        Everything in one go: connect, sync, register
                                  MCP, offer the relay and the tray
  ai-brain-harness connect [domain]   Connect this machine to an AI Brain instance
                                  (without one: the instance this program came from)
  ai-brain-harness mcp                Run as an MCP server (Claude Code starts it)
  ai-brain-harness select             Choose which entries this machine gets
  ai-brain-harness sync               Sync skills, agents and chosen MCP servers
  ai-brain-harness memories [...]     Sync the memory with AI Brain
  ai-brain-harness publish <name>     Publish a local entry to the repository
  ai-brain-harness chat [...]         Have a conversation here (short: `brain`)
  ai-brain-harness agent [...]        Start an agent run here
  ai-brain-harness agents             Which agent runs are running here
  ai-brain-harness loop [...]         The harness' own agent loop
                                  (<question> | --list | --register | --measure)
  ai-brain-harness tasks [...]        Open tasks of a project (--project, --json)
  ai-brain-harness jobs               What AI Brain has queued for this machine
  ai-brain-harness job <number>       Take a job and work through it
  ai-brain-harness job-report ..      Report a job's result afterwards
  ai-brain-harness routines           This machine's recurring jobs (--run, --json)
  ai-brain-harness scheduler [...]    Timer for jobs and routines
                                  (--install [--interval <calendar>] | --remove;
                                  without a flag: its state)
  ai-brain-harness message ..         Messages between imkrs:
                                  contacts | send <person> <text|-> [--from <address>]
                                  [--to <address>] | fetch | confirm <number>
  ai-brain-harness notice ..          imkr events in the shared inbox:
                                  send --kind <blocked|done|failed|account|message>
                                  --machine <m> --session <s> --pane <n> [--window <n>]
                                  [--agent <name>] [--link <url>] <title> (text on
                                  stdin) | read [--json] | confirm <number>
  ai-brain-harness keepers ..         Mirror imkr keeper folders into AI Brain:
                                  sync --machine <m> --name <n> --folder <path>
                                  [--json] | fetch … --folder <path> (into an empty
                                  folder only) | ended --machine <m> --name <n>
  ai-brain-harness grant [...]        Directories for runs with more rights
                                  (add <dir> | rm <dir> | ls)
  ai-brain-harness relay [...]        Live relay: show an imkr pane in AI Brain
                                  (on [--duration 30m] | off | status), off by default
  ai-brain-harness tunnel [...]       Lend this machine's browser to an agent
                                  (start [--to <host>] [--here] | status | stop)
  ai-brain-harness devstack [..]      Control a local dev stack of the instance
                                  (status | start | stop | liste <project>)
  ai-brain-harness logs <id>          What a run wrote (--lines <n>)
  ai-brain-harness stop <id>          Stop a run
  ai-brain-harness status [--json]    Is this machine stuck? Checks the instance for real
                                  (connection, relay, tunnel, scheduler, runs)
  ai-brain-harness usage [...]        Report tokens and time of sessions
                                  (report | show | state | on | off | hook)
  ai-brain-harness configure          Register the MCP server in Claude Code and Codex
  ai-brain-harness disconnect         Remove the local connection

  The German command and flag names of earlier versions keep working.

Example:
  ai-brain-harness connect brain.example.com

Options for `sync`:
  --apply               Really write the changes (without: ask first)
  --only <name>         Only this one entry
  --force               Also overwrite what was changed locally
                        (the local version is backed up)
  --prune               Remove entries that are no longer chosen — only those the
                        harness wrote itself and that are unchanged since
  --yes                 Do not ask, take the safe default: apply, but overwrite
                        and remove nothing; --force and --prune still apply.

  At a terminal `sync` asks before applying and for each disputed entry
  (keep / overwrite / show the difference). Without a terminal it NEVER asks —
  then the options given decide.

  `sync` registers MCP servers (type mcp) only when they are chosen one by one
  on this machine with `select` — never through \u{201c}all\u{201d}. They go into every
  Claude configuration (~/.claude.json, $CLAUDE_CONFIG_DIR, imkr accounts) and
  through `codex mcp add` into Codex. The configuration is backed up first.

Options for `agent`:
  --task <N>            A task from AI Brain (its description is fetched)
  --project <slug>      The project to work in
  --model claude|codex  Which loop is used (default: claude)
  --dir <path>          Working directory (default: the current one)
  --continue            Continue the last conversation in this directory
  --session <id>        Continue a given conversation (see `logs`)
  --imkr                In a new imkr window instead of as a child process
  --timeout <sec>       Stop after this time (default 3600, 0 = none)
  --write               May write files without asking
  --full-access         Asks nothing any more
  --dry-run             Only show what would start, with its preamble

  --write and --full-access work ONLY in granted directories:
    ai-brain-harness grant add ~/Development

  Free words become the task: `agent --project x \"write the changelog\"`.

Options for `select`:
  --show                Only show, ask nothing and change nothing
  --add a,b             Add without asking; the mode stays (all stays all)
  --remove a,b          Remove without asking; the mode stays
                        Names as type/slug (mcp/playwright) or a unique slug
  --set a,b,c           Set exactly these entries without asking. CAUTION: switches
                        to choice mode and REPLACES the whole list — use --add to add
  --all                 Switch to all without asking (future entries too; never
                        MCP servers — they stay as chosen one by one)
  --device <name>       Set up another device of yours (default: this machine)

  Without a terminal it never asks — then `select` only shows.

Options for `connect`:
  --name <device name>  Another device name (default: the hostname)
  --no-claude-config    Leave Claude Code's configuration alone
  --no-browser          Do not open the confirmation page. The code and the
                        address are in the terminal anyway — over ssh without a
                        display it is not opened on its own.
  --new                 Pair even when this machine is connected already.
                        Creates a SECOND device access — not needed for an
                        update, replacing the program is enough.
";

/// Registers the MCP server in the installed tools after the fact.
///
/// Needed by everyone who paired with `--no-claude-config` — and when moving
/// a machine that was attached to AI Brain some other way before. Without this
/// command the only way out would be to pair a second time, which creates a
/// needless second device access.
///
/// `configure-claude` stays as an alias — the README used to name it so, and
/// whoever noted it down should not hit a dead end.
fn configure_tools() -> Result<(), String> {
    // Unlike in the setup wizard, the build-directory guard aborts here:
    // writing entries IS the whole point of this command. Carrying on and
    // doing nothing would be the worse answer.
    config::riegel_bauverzeichnis()?;

    // Check first that a connection exists at all: otherwise we would write
    // an MCP entry that fails right at startup.
    let connection = config::load()?;

    println!("Instance : {}", connection.base_url);
    println!("Device   : {}", connection.device_name);
    println!();

    let (path, removed) = config::write_claude_config_mit_bericht()?;
    println!("Claude Code : {}", path.display());

    // What was removed must be said. An entry that disappears without a word
    // cannot be traced later — and whoever misses it looks in the wrong place.
    for key in &removed {
        println!("              old entry \"{key}\" removed (pointed to an earlier version)");
    }

    // Read back instead of assumed: both tools replace an existing entry
    // silently, so "created" was simply wrong on the second run.
    match config::write_codex_config()? {
        Some(state) => println!("Codex       : {}", state.wort()),
        None => println!("Codex       : not installed, skipped"),
    }

    match config::write_pi_config()? {
        Some(state) => println!("pi          : {}", state.wort()),
        None => println!("pi          : not installed, skipped"),
    }

    // Last, and not by taste: `imkr account sync` copies the mcpServers FROM
    // `~/.claude.json` into the accounts. Called before writing, it would
    // copy the old state.
    match config::imkr_konten_versorgen()? {
        Some(_) => println!("imkr accounts: supplied via \"imkr account sync\""),
        None => println!("imkr accounts: imkr not installed, skipped"),
    }

    println!();
    println!("Restart the tools so the entries take effect.");

    Ok(())
}

fn main() -> ExitCode {
    let args = cli_names::normalize(std::env::args().skip(1).collect());

    // Before anything else: move over the store of the old name. It sits
    // here and not in `config_dir()` because that is a pure path function —
    // a side effect there would fire in every test.
    config::uebernimm_alte_ablage();

    let result = match args.first().map(String::as_str) {
        Some("connect") => pairing::connect(&args[1..]),
        Some("einrichten") => einrichten::verwalten(&args[1..]),
        Some("mcp") => mcp::serve(),
        Some("rechner-mcp") => rechner::serve(),
        Some("sync") => sync::run(&args[1..]),
        Some("select") => select::run(&args[1..]),
        Some("publish") => sync::publish(&args[1..]),
        Some("agent") => agent::starten(&args[1..]),
        Some("freigabe") => freigabe::verwalten(&args[1..]),
        // The own screen is the default; `--durchreichen` hands the terminal
        // straight to the tool, as it used to.
        Some("chat" | "maske") => {
            if args[1..].iter().any(|a| a == "--durchreichen") {
                chat::starten(&args[1..])
            } else {
                maske::starten(&args[1..])
            }
        }
        Some("agents") => register::anzeigen(&args[1..]),
        Some("aufgaben") => aufgaben::anzeigen(&args[1..]),
        Some("daueraufgaben") => dauerauftrag::anzeigen(&args[1..]),
        Some("taktgeber") => taktgeber::verwalten(&args[1..]),
        Some("schleife") => schleife::verwalten(&args[1..]),
        Some("verbrauch") => verbrauch::verwalten(&args[1..]),
        Some("tunnel") => tunnel::verwalten(&args[1..]),
        Some("devstack") => devstack::verwalten(&args[1..]),
        Some("leitung") => leitung::verwalten(&args[1..]),
        Some("erinnerungen") => erinnerungen::abgleichen(&args[1..]),
        Some("auftraege") => auftrag::anzeigen(&args[1..]),
        Some("auftrag") => auftrag::annehmen(&args[1..]),
        Some("auftrag-melden") => auftrag::nachmelden(&args[1..]),
        Some("nachricht") => nachricht::fuehren(&args[1..]),
        Some("meldung") => meldung::fuehren(&args[1..]),
        Some("imker") => imker::fuehren(&args[1..]),
        Some("logs") => register::protokoll_zeigen(&args[1..]),
        Some("stop") => register::stoppen(&args[1..]),
        Some("status") => stand::zeigen(&args[1..]),
        Some("configure" | "configure-claude") => configure_tools(),
        Some("disconnect") => config::disconnect(),
        Some("--help" | "-h" | "help") | None => {
            print!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Some(other) => {
            eprintln!("Unknown command: {other}\n");
            print!("{USAGE}");
            return ExitCode::FAILURE;
        }
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            // Errors always go to stderr: in `mcp` mode stdout is the
            // JSON-RPC channel, where an error message would break the
            // protocol and make Claude Code abort with a parse error.
            eprintln!("Error: {err}");
            ExitCode::FAILURE
        }
    }
}
