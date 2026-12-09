//! AI Brain Harness
//!
//! Verbindet einen Rechner mit einer AI-Brain-Instanz, gibt ihm deren Werkzeuge
//! *und* die Hoheit über diesen Rechner — und hält das Gespräch in einer
//! eigenen Maske.
//!
//! **Der Befehl hiess bis zum 15.10.2026 `ai-brain-cli`.** Der alte Name bleibt
//! als Verweis, bis alle Rechner umgestellt sind. Die Ablage unter
//! `~/.config/ai-brain-cli` behält ihren Namen — siehe `config::alter_config_dir`.
//!
//! Zwei Aufgaben, zwei Unterbefehle:
//!
//! * `connect <domain>` — koppelt den Rechner. Liest den Instanz-Steckbrief
//!   unter `/.well-known/ai-brain`, startet den Device-Flow, zeigt einen kurzen
//!   Code an und holt nach der Bestätigung im Browser **eigene**
//!   Gerätezugangsdaten ab.
//! * `mcp` — läuft als MCP-Server über stdio. Claude Code startet diesen
//!   Prozess; er hält die Gerätezugangsdaten, besorgt sich damit Token und
//!   reicht die Aufrufe an die Instanz weiter.
//!
//! Warum der zweite Teil nötig ist: Ein Zugangstoken lebt nur eine Stunde,
//! Claude Codes Konfiguration kann aber nur einen festen Wert halten. Ohne
//! einen Prozess, der Token erneuert, wäre die Verbindung nach einer Stunde
//! tot. Genau deshalb ist die CLI nicht nur ein Einrichtungsprogramm.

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

/// Trägt den MCP-Server nachträglich in die vorhandenen Werkzeuge ein.
///
/// Gebraucht von allen, die mit `--no-claude-config` gekoppelt haben — und
/// beim Umstellen eines Rechners, der vorher auf einem anderen Weg an AI Brain
/// hing. Ohne diesen Befehl bliebe als Ausweg nur, ein zweites Mal zu koppeln,
/// und das legt einen überflüssigen zweiten Gerätezugang an.
///
/// `configure-claude` bleibt als Zweitname bestehen — der Befehl stand so in
/// der README, und wer ihn sich notiert hat, soll nicht ins Leere laufen.
fn configure_tools() -> Result<(), String> {
    // Hier bricht der Riegel ab, anders als im Assistenten: Einträge
    // schreiben IST der ganze Zweck dieses Befehls. Bliebe er stehen und täte
    // nichts, wäre das die schlechtere Antwort.
    config::riegel_bauverzeichnis()?;

    // Erst prüfen, ob überhaupt eine Verbindung existiert: sonst schreiben wir
    // einen MCP-Eintrag, der beim Start sofort scheitert.
    let connection = config::load()?;

    println!("Instanz : {}", connection.base_url);
    println!("Gerät   : {}", connection.device_name);
    println!();

    let (path, geraeumt) = config::write_claude_config_mit_bericht()?;
    println!("Claude Code : {}", path.display());

    // Was weggeraeumt wurde, gehoert gesagt. Ein Eintrag, der ohne ein Wort
    // verschwindet, ist spaeter nicht nachvollziehbar — und wer ihn vermisst,
    // sucht an der falschen Stelle.
    for schluessel in &geraeumt {
        println!(
            "              alter Eintrag „{schluessel}“ entfernt (zeigte auf eine frühere Fassung)"
        );
    }

    // Nachgelesen statt behauptet: Beide Werkzeuge ersetzen einen
    // vorhandenen Eintrag stillschweigend, und „angelegt" war beim zweiten
    // Lauf schlicht falsch.
    match config::write_codex_config()? {
        Some(stand) => println!("Codex       : {}", stand.wort()),
        None => println!("Codex       : nicht installiert, übersprungen"),
    }

    match config::write_pi_config()? {
        Some(stand) => println!("pi          : {}", stand.wort()),
        None => println!("pi          : nicht installiert, übersprungen"),
    }

    // Zuletzt, und das ist keine Reihenfolge nach Geschmack: `imkr account
    // sync` verteilt die mcpServers AUS `~/.claude.json` in die Konten. Vor
    // dem Schreiben aufgerufen, verteilte es den alten Stand.
    match config::imkr_konten_versorgen()? {
        Some(_) => println!("imkr-Konten : über „imkr account sync“ versorgt"),
        None => println!("imkr-Konten : imkr nicht installiert, übersprungen"),
    }

    println!();
    println!("Starte die Werkzeuge neu, damit die Einträge greifen.");

    Ok(())
}

fn main() -> ExitCode {
    let args = cli_names::normalize(std::env::args().skip(1).collect());

    // Vor allem anderen: die Ablage des alten Namens herüberholen.
    // Steht hier und nicht in `config_dir()`, weil das eine reine
    // Pfadfunktion ist — ein Seiteneffekt darin würde in jedem Test feuern.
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
        // Die Maske ist der Normalfall; `--durchreichen` gibt das Terminal
        // wie fruehr direkt an das Werkzeug ab.
        Some("chat") | Some("maske") => {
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
        Some("configure") | Some("configure-claude") => configure_tools(),
        Some("disconnect") => config::disconnect(),
        Some("--help") | Some("-h") | Some("help") | None => {
            print!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Some(other) => {
            eprintln!("Unbekannter Befehl: {other}\n");
            print!("{USAGE}");
            return ExitCode::FAILURE;
        }
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            // Fehler gehen immer nach stderr: im `mcp`-Modus ist stdout der
            // JSON-RPC-Kanal, dort würde eine Fehlermeldung das Protokoll
            // zerstören und Claude Code mit einem Parse-Fehler abbrechen.
            eprintln!("Fehler: {err}");
            ExitCode::FAILURE
        }
    }
}
