//! `agent` — start an agent run on this machine.
//!
//! **The loop is rented, not built.** This program calls `claude` or `codex`.
//! No model calls of its own, no tool dispatch of its own, no context trimming
//! of its own. Two reasons:
//!
//! 1. The Claude Agent SDK *is* Claude Code as a library — a loop of our own
//!    would add nothing for Claude that does not already exist.
//! 2. For Codex, Ollama and `OpenRouter` it solves nothing at all. `NanoClaw`
//!    needs **two** mechanisms (SDK for Claude, codex CLI for Codex); renting
//!    gives **one** for all.
//!
//! What this module adds is what the rented agent lacks: context from AI
//! Brain, a checked environment, an entry in the run register and a log.
//!
//! **Rights: deliberately not widened by default.** Elevated rights
//! (`--permission-mode` and friends) are only set behind the directory grant
//! (`freigabe.rs`) — a lock built after the thing it is meant to secure has
//! never existed. Without a grant a run uses the defaults of the tool.

use std::fmt::Write as _;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::config::{self, Connection};
use crate::freigabe;
use crate::mcp;
use crate::register::{self, NeuerLauf};

/// Session variables an agent started from here must **not** inherit.
///
/// If `claude` is started from inside a running Claude Code session, it takes
/// itself for a child of it: "Transcript saving is off — inherited
/// `CLAUDE_CODE_CHILD_SESSION` marker". A long-lived process that an agent can
/// start must not pass that agent's session environment on.
const INHERITED_SESSION_VARS: &[&str] = &[
    "CLAUDECODE",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDE_CODE_ENTRYPOINT",
    "CLAUDE_PID",
    "CLAUDE_EFFORT",
];

/// How often a heartbeat is written to the register. Well below the
/// register's tolerance (180 s), so a single missed beat does not mark the run
/// as gone.
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(30);

/// The longest a run may take unless told otherwise.
///
/// A default rather than "unlimited": an unattended run that hangs would
/// otherwise keep its heartbeat forever and look healthy to every reader.
/// `--zeitgrenze 0` lifts it.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(3600);

/// Which conversation the run uses.
///
/// Both tools can continue an earlier conversation; without this every run
/// would start from scratch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionChoice {
    /// A fresh conversation. `id` is a self-generated UUID with which this run
    /// can be continued later — only Claude accepts a given one
    /// (`--session-id`); codex assigns its own.
    New { id: Option<String> },
    /// The last conversation in this directory (`claude -c`,
    /// `codex exec resume --last`).
    Last,
    /// A specific one (`claude -r <id>`, `codex exec resume <id>`).
    Specific(String),
}

/// How much a run may do.
///
/// The levels above `Fragend` need a directory grant. That is the whole idea
/// of the lock: what is guarded is not "an agent runs" but "an agent stops
/// asking".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rechte {
    /// The tool's defaults — it asks before it does anything.
    Fragend,
    /// May write files in the workspace; shell commands still ask.
    Schreibend,
    /// Asks nothing any more. "God mode".
    Vollzugriff,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Modell {
    Claude,
    Codex,
}

impl Modell {
    pub fn aus(word: &str) -> Result<Self, String> {
        match word {
            "claude" => Ok(Modell::Claude),
            "codex" => Ok(Modell::Codex),
            "ollama" | "openrouter" => Err(format!(
                "`{word}` is not wired up yet. It runs through the codex CLI \
                 with its own base address — until that is built in here, use \
                 `--model codex` with an account set up for it."
            )),
            other => Err(format!("Unknown model `{other}`. Possible: claude, codex.")),
        }
    }

    pub fn programm(&self) -> &'static str {
        match self {
            Modell::Claude => "claude",
            Modell::Codex => "codex",
        }
    }

    fn name(&self) -> &'static str {
        match self {
            Modell::Claude => "claude",
            Modell::Codex => "codex",
        }
    }

    /// The command line for a CONVERSATION — like `interactive_args`, only
    /// without an instruction.
    ///
    /// The missing text is the only difference: without it the tool starts in
    /// its conversation mode instead of working through a task. That is why
    /// this lives here and not in `chat.rs` — the rules for which flag means
    /// which rights exist exactly once.
    pub fn gespraech_args(&self, rights: Rechte, resume: bool) -> Result<Vec<String>, String> {
        let mut args = Vec::new();

        match (self, resume) {
            (Modell::Claude, true) => args.push("-c".to_string()),
            // `codex resume --last` is a subcommand of its own and must come
            // BEFORE the flags.
            (Modell::Codex, true) => {
                args.push("resume".to_string());
                args.push("--last".to_string());
            }
            _ => {}
        }

        // `in_resume` only applies to `codex exec resume`; the interactive
        // `codex resume` still knows the flags.
        args.extend(self.rights_args(rights, false)?);

        Ok(args)
    }

    /// The rights flags, taken from the tools' `--help`.
    fn rights_args(&self, rights: Rechte, in_resume: bool) -> Result<Vec<String>, String> {
        Ok(match (self, rights) {
            (_, Rechte::Fragend) => Vec::new(),
            (Modell::Claude, Rechte::Schreibend) => {
                vec!["--permission-mode".into(), "acceptEdits".into()]
            }
            (Modell::Claude, Rechte::Vollzugriff) => {
                vec!["--permission-mode".into(), "bypassPermissions".into()]
            }
            // `codex exec resume` has NO `-s/--sandbox` — only the full-access
            // flag. Silently dropping the level would be the worst option: the
            // run would have different rights than requested, and nobody would
            // notice.
            (Modell::Codex, Rechte::Schreibend) if in_resume => {
                return Err("`codex exec resume` has no `-s/--sandbox` — `--write` \
                            cannot be expressed when continuing with codex. Either \
                            `--full-access`, or leave out the rights level, or \
                            `--model claude`."
                    .to_string());
            }
            (Modell::Codex, Rechte::Schreibend) => vec!["-s".into(), "workspace-write".into()],
            (Modell::Codex, Rechte::Vollzugriff) => {
                vec!["--dangerously-bypass-approvals-and-sandbox".into()]
            }
        })
    }

    /// The command line for a pane: **interactive**, with the preamble as
    /// argument.
    ///
    /// No `-p`: a pane is there to watch and talk along. With `-p` the answer
    /// would be printed and the pane closed right away — then going through
    /// imkr would be pointless. Both tools take an initial instruction as
    /// argument (`claude [options] [prompt]`, `codex [OPTIONS] [PROMPT]`).
    fn interactive_args(
        &self,
        instruction: &str,
        rights: Rechte,
        session: &SessionChoice,
    ) -> Result<Vec<String>, String> {
        let mut args = Vec::new();

        match (self, session) {
            (Modell::Claude, SessionChoice::New { id: Some(k) }) => {
                args.push("--session-id".to_string());
                args.push(k.clone());
            }
            (Modell::Claude, SessionChoice::Last) => args.push("-c".to_string()),
            (Modell::Claude, SessionChoice::Specific(id)) => {
                args.push("-r".to_string());
                args.push(id.clone());
            }
            // Interactive codex continues a session via `codex resume`; that is
            // a different invocation and deliberately not built here, rather
            // than inventing a flag.
            (Modell::Codex, SessionChoice::Last | SessionChoice::Specific(_)) => {
                return Err(
                    "Continuing in a pane works only with `--model claude`; for codex \
                            the interactive way is `codex resume`, and it is not \
                            wired up here."
                        .to_string(),
                );
            }
            _ => {}
        }

        args.extend(self.rights_args(rights, false)?);
        args.push(instruction.to_string());

        Ok(args)
    }

    /// The command line for an unattended run.
    ///
    /// The flags are taken from `--help`, not invented:
    /// `claude -p [--session-id|-c|-r] [--permission-mode …]` and
    /// `codex exec [resume [id|--last]] [-s …]`.
    ///
    /// **There is no turn limit** — `claude` has no `--max-turns`. So the CLI
    /// only enforces the timeout, and it does so itself.
    fn run_args(
        &self,
        instruction: &str,
        rights: Rechte,
        session: &SessionChoice,
    ) -> Result<Vec<String>, String> {
        let mut args = Vec::new();

        match self {
            Modell::Claude => {
                args.push("-p".to_string());

                match session {
                    SessionChoice::New { id: Some(k) } => {
                        args.push("--session-id".to_string());
                        args.push(k.clone());
                    }
                    SessionChoice::New { id: None } => {}
                    SessionChoice::Last => args.push("-c".to_string()),
                    SessionChoice::Specific(id) => {
                        args.push("-r".to_string());
                        args.push(id.clone());
                    }
                }

                args.extend(self.rights_args(rights, false)?);
            }
            Modell::Codex => {
                args.push("exec".to_string());

                let resuming = match session {
                    SessionChoice::Last => {
                        args.push("resume".to_string());
                        args.push("--last".to_string());
                        true
                    }
                    SessionChoice::Specific(id) => {
                        args.push("resume".to_string());
                        args.push(id.clone());
                        true
                    }
                    SessionChoice::New { .. } => false,
                };

                args.extend(self.rights_args(rights, resuming)?);
            }
        }

        args.push(instruction.to_string());

        Ok(args)
    }
}

#[derive(Debug, Clone)]
pub struct RunRequest {
    pub model: Modell,
    pub dir: PathBuf,
    pub project: Option<String>,
    pub task: Option<u64>,
    pub text: Option<String>,
    pub dry_run: bool,
    pub rights: Rechte,
    /// Run in an imkr pane instead of as a supervised child process.
    pub in_imkr: bool,
    pub session: SessionChoice,
    /// `None` means no limit. The default is one hour — an unattended run that
    /// hangs would otherwise keep its heartbeat forever.
    pub timeout: Option<Duration>,
    /// Prefix for the register entry, e.g. `[Taktgeber]`.
    ///
    /// **Why.** A run started by a scheduler would otherwise look exactly
    /// like one a human started. Unattended runs must be countable (daily
    /// limit) and distinguishable when one goes wrong.
    pub label: Option<String>,
}

/// Parses the command line.
///
/// A function of its own so it can be tested without network and without
/// starting a process — parsing is where careless mistakes settle in.
pub fn parse_args(args: &[String], working_dir: PathBuf) -> Result<RunRequest, String> {
    let mut request = RunRequest {
        model: Modell::Claude,
        dir: working_dir,
        project: None,
        task: None,
        text: None,
        dry_run: false,
        rights: Rechte::Fragend,
        in_imkr: false,
        session: SessionChoice::New { id: None },
        timeout: Some(DEFAULT_TIMEOUT),
        label: None,
    };
    let mut free = Vec::new();

    let mut i = 0;

    while i < args.len() {
        match args[i].as_str() {
            other if other.starts_with("--") => {
                i += request.read_flag(args, i)?;
            }
            other => {
                free.push(other.to_string());
                i += 1;
            }
        }
    }

    if request.project.is_none() && request.task.is_none() && free.is_empty() {
        return Err(
            "Without an instruction, a project or a task there is nothing to do.\n\
                    Examples:\n  \
                    ai-brain-harness agent --task 7666\n  \
                    ai-brain-harness agent --project ai-brain \"write the changelog\""
                .to_string(),
        );
    }

    if !free.is_empty() {
        request.text = Some(free.join(" "));
    }

    Ok(request)
}

impl RunRequest {
    /// Applies the flag at `args[i]`. Returns how many arguments it took:
    /// 1 for a switch, 2 for a flag with a value.
    fn read_flag(&mut self, args: &[String], i: usize) -> Result<usize, String> {
        let value = |flag: &str| -> Result<String, String> {
            args.get(i + 1)
                .cloned()
                .ok_or_else(|| format!("`{flag}` needs a value."))
        };

        match args[i].as_str() {
            "--modell" | "--model" => {
                self.model = Modell::aus(&value("--modell")?)?;
                Ok(2)
            }
            "--marke" => {
                self.label = Some(value("--marke")?);
                Ok(2)
            }
            "--dir" | "--verzeichnis" => {
                self.dir = PathBuf::from(value("--dir")?);
                Ok(2)
            }
            "--projekt" | "--project" => {
                self.project = Some(value("--projekt")?);
                Ok(2)
            }
            "--task" | "--aufgabe" => {
                let raw = value("--task")?;
                let number = raw.trim_start_matches('#');
                self.task = Some(
                    number
                        .parse::<u64>()
                        .map_err(|_| format!("`{raw}` is not a task number."))?,
                );
                Ok(2)
            }
            "--trocken" | "--dry-run" => {
                self.dry_run = true;
                Ok(1)
            }
            "--fortsetzen" | "--weiter" => {
                self.session = SessionChoice::Last;
                Ok(1)
            }
            "--sitzung" | "--session" => {
                self.session = SessionChoice::Specific(value("--sitzung")?);
                Ok(2)
            }
            "--imkr" | "--pane" => {
                self.in_imkr = true;
                Ok(1)
            }
            "--schreibend" => {
                self.rights = Rechte::Schreibend;
                Ok(1)
            }
            "--vollzugriff" => {
                self.rights = Rechte::Vollzugriff;
                Ok(1)
            }
            "--zeitgrenze" => {
                let raw = value("--zeitgrenze")?;
                let seconds: u64 = raw
                    .parse()
                    .map_err(|_| format!("`{raw}` is not a number of seconds."))?;
                self.timeout = if seconds == 0 {
                    None
                } else {
                    Some(Duration::from_secs(seconds))
                };
                Ok(2)
            }
            other => Err(format!("Unknown option `{other}`.")),
        }
    }
}

/// What the agent is told up front.
///
/// **Keep it short, do not copy everything in.** The agent has the AI Brain
/// MCP; it can fetch projects, memories and tasks itself. Embedding the whole
/// context here would create a second copy that goes stale — the same shape as
/// a summary drifting away from its source. What belongs here is what the
/// agent **cannot** ask for: which task is meant, and that the house rules
/// apply.
pub fn preamble(request: &RunRequest, task: Option<&str>) -> String {
    let mut text = String::new();

    text.push_str(
        "You run as an AI Brain agent on this machine, started by `ai-brain-harness agent`.\n\n",
    );

    if let Some(project) = &request.project {
        let _ = writeln!(text, "Project: {project}");
    }

    let _ = write!(text, "Working directory: {}\n\n", request.dir.display());

    text.push_str(
        "Start with the `/brain` workflow (load context, timer, documentation). \
         The AI Brain tools are available to you over MCP — fetch the \
         project context, memories and tasks yourself instead of guessing.\n\n",
    );

    if let Some(task) = task {
        text.push_str("The task you are working on:\n\n");
        text.push_str(task);
        text.push_str("\n\n");
    }

    if let Some(own) = &request.text {
        text.push_str("Instruction:\n\n");
        text.push_str(own);
        text.push('\n');
    }

    text
}

/// Checks what is missing — and says so, instead of running into an error.
fn check_environment(request: &RunRequest) -> Result<Vec<String>, String> {
    let mut notes = Vec::new();

    if !request.dir.is_dir() {
        return Err(format!("{} is not a directory.", request.dir.display()));
    }

    // Is the tool on the path at all? `--version` instead of `which`: that
    // does not exist on Windows, and a program that cannot be started is as
    // useless as a missing one.
    let available = Command::new(request.model.programm())
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok();

    if !available {
        return Err(format!(
            "`{}` cannot be run on this machine. A run needs the \
             tool itself — the CLI rents its loop, it does not replace it.",
            request.model.programm()
        ));
    }

    // `codex exec` refuses to work outside a Git directory: "Not inside a
    // trusted directory and --skip-git-repo-check was not specified." — exit
    // 1 without doing anything (inside a repository the same instruction runs
    // through).
    //
    // Reported, not bypassed: `--skip-git-repo-check` would be a lock we click
    // away for the user — the same decision as Claude Code's trust prompt, and
    // it is theirs to make.
    if request.model == Modell::Codex && !is_git_dir(&request.dir) {
        notes.push(format!(
            "{} is not a Git directory — `codex exec` stops there with \"Not inside a \
             trusted directory\" without doing anything. Use a repository, or \
             `--model claude`.",
            request.dir.display()
        ));
    }

    if request.in_imkr && dir_trusted(&request.dir) != Some(true) {
        notes.push(format!(
            "{} is not marked as trusted in Claude Code yet — the pane \
             will ask for that first and do nothing until then. Confirm it there once, \
             then it runs.",
            request.dir.display()
        ));
    }

    if request.in_imkr && !crate::imkr::verfuegbar() {
        return Err(
            "`--imkr` needs imkr, which cannot be run here. Without the flag \
             the same instruction runs as a supervised run with a log."
                .to_string(),
        );
    }

    // Without an MCP entry the agent runs without the AI Brain tools. That is
    // no reason to abort — but the user must know, or they will wonder about
    // an agent that cannot find its context.
    if !mcp_configured() {
        notes.push(
            "No MCP entry for AI Brain found — the agent then runs without \
             the AI Brain tools. `ai-brain-harness configure` adds it."
                .to_string(),
        );
    }

    Ok(notes)
}

/// Is the directory inside a Git work tree?
fn is_git_dir(dir: &Path) -> bool {
    Command::new("git")
        .args(["rev-parse", "--is-inside-work-tree"])
        .current_dir(dir)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Has Claude Code already marked this directory as trusted?
///
/// In an unknown directory Claude Code first asks "Is this a project you
/// trust?". In print mode (`-p`) that does not happen, in a pane it does — and
/// there the run hangs on a dialog while imkr reports `done`.
///
/// We deliberately do **not** answer the question. Clicking away a security
/// prompt for someone else by writing a flag into their configuration is not
/// a convenience but a decision that belongs to them. We only warn that it is
/// coming.
fn dir_trusted(dir: &Path) -> Option<bool> {
    let path = config::claude_config_path().ok()?;
    let raw = std::fs::read_to_string(path).ok()?;
    let value: serde_json::Value = serde_json::from_str(&raw).ok()?;

    let entry = value
        .get("projects")?
        .get(dir.to_str()?)?
        .get("hasTrustDialogAccepted")?;

    Some(entry.as_bool().unwrap_or(false))
}

fn mcp_configured() -> bool {
    let Ok(path) = config::claude_config_path() else {
        return false;
    };

    let Ok(raw) = std::fs::read_to_string(path) else {
        return false;
    };

    serde_json::from_str::<serde_json::Value>(&raw)
        .ok()
        .and_then(|w| w.pointer("/mcpServers/ai-brain").cloned())
        .is_some()
}

/// A well-formed UUID derived from the run id.
///
/// Claude accepts a **given** session id (`--session-id <uuid>`). That is the
/// clean way: we know it without parsing the output — `--output-format json`
/// would have turned the log from readable text into JSON just to learn one
/// string.
///
/// Derived rather than random, because the CLI keeps its dependencies small
/// (no `uuid`, no `rand`) — and because it makes the run ↔ session mapping
/// traceable. The run id is already unique (the file system claimed it), so
/// the derived value is too.
fn session_id_for(run_id: &str) -> String {
    use sha2::{Digest, Sha256};

    let digest = Sha256::digest(format!("ai-brain-harness-sitzung:{run_id}").as_bytes());
    let mut b = [0u8; 16];
    b.copy_from_slice(&digest[..16]);

    // Set version 4 and variant 1, so it is a valid UUID and does not just
    // look like one — `claude --session-id` requires a real one.
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;

    let h: Vec<String> = b.iter().map(|x| format!("{x:02x}")).collect();
    let h = h.join("");

    format!(
        "{}-{}-{}-{}-{}",
        &h[0..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    )
}

/// Reports an event of the run to AI Brain — best effort, never blocking.
///
/// **A failed report must not prevent the run.** The work happens on this
/// machine; if AI Brain is unreachable right now, that is a reason for a line
/// on stderr, not for cancelling the work. The other way round would be the
/// kind of dependency you never get rid of later.
///
/// Nobody needs to pass person and device here: AI Brain fills in the person
/// from the token (`BelongsToActingUser`) and the device name from the OAuth
/// client.
fn report(
    connection: Option<&Connection>,
    action: &str,
    project: Option<&str>,
    status: &str,
    context: &str,
    payload: serde_json::Value,
    duration_ms: Option<u64>,
) {
    let Some(connection) = connection else {
        return;
    };

    let token = match mcp::access_token(connection) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("Note: run not reported to AI Brain ({e}).");

            return;
        }
    };

    let mut arguments = serde_json::json!({
        "agent": "ai-brain-harness",
        "action": action,
        "status": status,
        "context": context,
        "input": payload,
    });

    if let Some(project) = project {
        arguments["project"] = serde_json::json!(project);
    }

    if let Some(ms) = duration_ms {
        arguments["duration_ms"] = serde_json::json!(ms);
    }

    if let Err(e) = mcp::call_tool_text(connection, &token, "log-agent-action-tool", arguments) {
        eprintln!("Note: run not reported to AI Brain ({e}).");
    }
}

/// Fetches the task description from AI Brain when a number is given.
fn fetch_task(connection: &Connection, task: u64) -> Result<String, String> {
    let token = mcp::access_token(connection)?;

    mcp::call_tool_text(
        connection,
        &token,
        "get-task-tool",
        serde_json::json!({ "id": task }),
    )
}

pub fn starten(args: &[String]) -> Result<(), String> {
    let (request, connection, text) = prepare(args)?;

    if request.dry_run {
        return print_dry_run(&request, &text);
    }

    let run = register_run(&request, connection.as_ref())?;

    // The imkr way ends here: the pane belongs to imkr, not to us. There is
    // nothing to supervise, no log to write and no heartbeat to stamp — imkr
    // provides the state, and `logs` shows the screen instead of a file. If we
    // waited here anyway, the CLI would hold on to a terminal nobody needs.
    if request.in_imkr {
        return start_in_imkr(&request, &run, &text);
    }

    let child = start_supervised(&request, &run, &text)?;
    let start = std::time::Instant::now();
    let (outcome, aborted) = wait(&request, &run, child, start);

    finish(
        &request,
        connection.as_ref(),
        &run,
        outcome,
        aborted,
        start.elapsed(),
    )
}

/// Parses and checks the request, loads the connection and the task, and
/// writes the preamble.
fn prepare(args: &[String]) -> Result<(RunRequest, Option<Connection>, String), String> {
    let here = std::env::current_dir().map_err(|e| format!("no working directory: {e}"))?;
    let request = parse_args(args, here)?;

    let notes = check_environment(&request)?;

    for note in &notes {
        eprintln!("Note: {note}");
    }

    check_rights(&request)?;

    // Load the connection once — for the task AND for reporting. Without a
    // connection the agent still runs: the work is local, and a machine that
    // is not connected to AI Brain right now should not stand still. Only with
    // `--task` is it mandatory, because a run "on task N" that does not know
    // the task works on something made up.
    let connection = match (config::load(), request.task) {
        (Ok(c), _) => Some(c),
        (Err(e), Some(_)) => return Err(e),
        (Err(e), None) => {
            eprintln!("Note: not connected to AI Brain ({e}) — the run is not reported.");

            None
        }
    };

    let task = match (request.task, connection.as_ref()) {
        (Some(number), Some(c)) => Some(fetch_task(c, number)?),
        _ => None,
    };

    let text = preamble(&request, task.as_deref());

    Ok((request, connection, text))
}

/// `--dry-run`: shows what would start, starts nothing.
fn print_dry_run(request: &RunRequest, text: &str) -> Result<(), String> {
    println!(
        "Would start: {} {:?}",
        request.model.programm(),
        request
            .model
            .run_args("<preamble>", request.rights, &request.session)?
    );
    println!("Directory    : {}", request.dir.display());
    println!("Rights       : {}", rights_label(request.rights));
    println!(
        "Way          : {}",
        if request.in_imkr {
            "imkr pane (interactive, state from imkr)"
        } else {
            "supervised (child process, log, heartbeat)"
        }
    );
    println!(
        "Timeout      : {}",
        request
            .timeout
            .map_or_else(|| "none".to_string(), |g| format!("{} s", g.as_secs()))
    );
    println!();
    println!("--- Preamble ---");
    print!("{text}");

    Ok(())
}

/// Creates the register entry and reports the start.
fn register_run(
    request: &RunRequest,
    connection: Option<&Connection>,
) -> Result<register::Lauf, String> {
    let run = register::anlegen(NeuerLauf {
        modell: request.model.name().to_string(),
        verzeichnis: request.dir.display().to_string(),
        projekt: request.project.clone(),
        task: request.task,
        // The prefix makes it visible in the register that a scheduler started
        // the run — the daily limit counts by it as well.
        auftrag: match (&request.label, &request.text, request.task) {
            (Some(m), Some(t), _) => Some(format!("{m} {t}")),
            // A job from AI Brain has no free text — the instruction is in the
            // task. Without its number the entry would only say `[Taktgeber]`
            // and nobody would know afterwards what it was about.
            (Some(m), None, Some(nr)) => Some(format!("{m} task #{nr}")),
            (Some(m), None, None) => Some(m.clone()),
            (None, t, _) => t.clone(),
        },
        pid: None,
        pane: None,
    })?;

    report(
        connection,
        "agent_run_started",
        request.project.as_deref(),
        "success",
        &format!("Run {} ({})", run.id, request.model.name()),
        serde_json::json!({
            "lauf": run.id,
            "modell": request.model.name(),
            "verzeichnis": request.dir.display().to_string(),
            "rechte": rights_label(request.rights),
            "weg": if request.in_imkr { "imkr-pane" } else { "beaufsichtigt" },
            "task": request.task,
        }),
        None,
    );

    Ok(run)
}

/// Starts the run in an imkr pane and leaves it there.
fn start_in_imkr(request: &RunRequest, run: &register::Lauf, text: &str) -> Result<(), String> {
    let args = request
        .model
        .interactive_args(text, request.rights, &request.session)?;

    match crate::imkr::pane_starten(&request.dir, request.model.programm(), &args) {
        Ok(address) => {
            let mut with_pane = register::lesen(&run.id)?;
            with_pane.pane = Some(address.clone());
            register::schreiben(&with_pane)?;

            println!("Run {} is running in pane {address}.", run.id);
            println!("  Directory : {}", request.dir.display());
            println!();
            println!("  imkr read {address}");
            println!("  imkr msg {address} \"...\"");
            println!("  ai-brain-harness agents");

            Ok(())
        }
        Err(e) => {
            // The run has already been created — without closing it here
            // it would stay "running" forever although nothing started.
            register::abschliessen(&run.id, None, Some(e.clone()))?;

            Err(e)
        }
    }
}

/// Starts the run as a child process writing into its log.
fn start_supervised(
    request: &RunRequest,
    run: &register::Lauf,
    text: &str,
) -> Result<std::process::Child, String> {
    // Now the run id is fixed, and so is the derived session id. Only Claude
    // accepts a given one; codex assigns its own, so `New` stays without an
    // id there.
    let session = match (&request.session, &request.model) {
        (SessionChoice::New { .. }, Modell::Claude) => SessionChoice::New {
            id: Some(session_id_for(&run.id)),
        },
        (other, _) => other.clone(),
    };

    if let SessionChoice::New { id: Some(k) } = &session {
        let mut entry = register::lesen(&run.id)?;
        entry.sitzung = Some(k.clone());
        register::schreiben(&entry)?;
    } else if let SessionChoice::Specific(id) = &session {
        let mut entry = register::lesen(&run.id)?;
        entry.sitzung = Some(id.clone());
        register::schreiben(&entry)?;
    }

    let log = register::protokoll_pfad(&run.id)?;
    let file =
        std::fs::File::create(&log).map_err(|e| format!("cannot create {}: {e}", log.display()))?;
    let err_file = file
        .try_clone()
        .map_err(|e| format!("cannot share the log file: {e}"))?;

    let mut command = Command::new(request.model.programm());
    command
        .args(request.model.run_args(text, request.rights, &session)?)
        .current_dir(&request.dir)
        .stdin(Stdio::null())
        .stdout(Stdio::from(file))
        .stderr(Stdio::from(err_file));

    for name in INHERITED_SESSION_VARS {
        command.env_remove(name);
    }

    let child = command
        .spawn()
        .map_err(|e| format!("could not start {}: {e}", request.model.programm()))?;

    // Record the process id so `stop` can reach it.
    let mut with_pid = register::lesen(&run.id)?;
    with_pid.pid = Some(child.id());
    register::schreiben(&with_pid)?;

    println!("Run {} started ({}).", run.id, request.model.name());
    println!("  Directory : {}", request.dir.display());
    println!("  Log       : {}", log.display());
    println!();
    println!("  ai-brain-harness agents");
    println!("  ai-brain-harness logs {}", run.id);

    Ok(child)
}

/// Waits for the child: writes heartbeats, enforces the timeout, detects
/// the end. Returns how it ended and, after a timeout, why it was stopped.
///
/// Polling loop on the main thread, in one-second slices so the end is not
/// delayed until a beat is due — with a 30 s interval that would be up to
/// 30 s between "done" and the report.
fn wait(
    request: &RunRequest,
    run: &register::Lauf,
    mut child: std::process::Child,
    start: std::time::Instant,
) -> (std::io::Result<std::process::ExitStatus>, Option<String>) {
    let mut since_beat = Duration::ZERO;
    let mut aborted = None;

    let outcome = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Err(e) => break Err(e),
            Ok(None) => {}
        }

        std::thread::sleep(Duration::from_secs(1));
        since_beat += Duration::from_secs(1);

        match next_action(start.elapsed(), since_beat, request.timeout) {
            Action::Wait => {}
            Action::Heartbeat => {
                since_beat = Duration::ZERO;
                let _ = register::herzschlag(&run.id);
            }
            Action::Abort => {
                let limit = request.timeout.map_or(0, |g| g.as_secs());
                eprintln!("\nTimeout of {limit} s reached — the run is stopped.");

                // Kill, then wait: without waiting a zombie remains, and
                // `agents` would show a run that does not exist.
                let _ = child.kill();
                aborted = Some(format!("Timeout of {limit} s reached"));

                break child.wait();
            }
        }
    };

    (outcome, aborted)
}

/// Closes the register entry, reports the end and turns the exit code into
/// the command's result.
fn finish(
    request: &RunRequest,
    connection: Option<&Connection>,
    run: &register::Lauf,
    outcome: std::io::Result<std::process::ExitStatus>,
    aborted: Option<String>,
    elapsed: Duration,
) -> Result<(), String> {
    match outcome {
        Ok(status) => {
            let code = status.code();
            register::abschliessen(&run.id, code, aborted.clone())?;

            report(
                connection,
                "agent_run_finished",
                request.project.as_deref(),
                if code == Some(0) && aborted.is_none() {
                    "success"
                } else {
                    "error"
                },
                &format!("Run {} finished", run.id),
                serde_json::json!({
                    "lauf": run.id,
                    "exit_code": code,
                    "grund": aborted,
                    "task": request.task,
                }),
                Some(u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)),
            );

            let mut out = std::io::stdout();
            let _ = writeln!(
                out,
                "\nRun {} finished{}.",
                run.id,
                code.map_or_default(|c| format!(" (code {c})"))
            );

            if let Some(reason) = aborted {
                return Err(format!("{reason}. Log: ai-brain-harness logs {}", run.id));
            }

            if code == Some(0) {
                Ok(())
            } else {
                Err(format!(
                    "The run ended with code {}. Log: ai-brain-harness logs {}",
                    code.map_or_else(|| "?".into(), |c| c.to_string()),
                    run.id
                ))
            }
        }
        Err(e) => {
            register::abschliessen(&run.id, None, Some(format!("{e}")))?;

            Err(format!("could not wait for the run: {e}"))
        }
    }
}

fn rights_label(rights: Rechte) -> &'static str {
    match rights {
        Rechte::Fragend => "asking (the tool's defaults)",
        Rechte::Schreibend => "write",
        Rechte::Vollzugriff => "FULL ACCESS — asks nothing any more",
    }
}

/// The lock: everything above `Fragend` needs a directory grant.
///
/// Checked here and not only at the tool call, so no run is created that must
/// not exist — and so the message says what to do instead of just "not
/// allowed".
fn check_rights(request: &RunRequest) -> Result<(), String> {
    if request.rights == Rechte::Fragend {
        return Ok(());
    }

    // Compare resolved paths, not strings: `--dir ~/granted/../secret` would
    // otherwise look like a granted path.
    let dir = std::fs::canonicalize(&request.dir)
        .map_err(|e| format!("cannot resolve {}: {e}", request.dir.display()))?;

    if freigabe::ist_frei(&dir) {
        return Ok(());
    }

    Err(format!(
        "{} is not granted — `{}` is not available there.\n\n\
         A run without these flags asks before it does anything and needs \
         no grant. Only when it stops asking does the directory count:\n\n  \
         ai-brain-harness grant add {}\n\n\
         What is granted:  ai-brain-harness grant",
        dir.display(),
        if request.rights == Rechte::Vollzugriff {
            "--full-access"
        } else {
            "--write"
        },
        dir.display()
    ))
}

/// What the supervisor should do at this moment.
///
/// A pure function over times — so the **rules** are testable without
/// threads, sleeping or storage. The timeout needs a polling loop on the main
/// thread anyway (`try_wait`), and a second thread next to it would just be
/// one more place for things to go wrong.
#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    Wait,
    Heartbeat,
    Abort,
}

pub fn next_action(elapsed: Duration, since_beat: Duration, limit: Option<Duration>) -> Action {
    // The limit beats the heartbeat: once time is up, no heartbeat is written
    // for a run that is about to be aborted. Otherwise the register would show
    // a fresh heartbeat next to the abort — and whoever reads it would think
    // the run is healthy.
    if limit.is_some_and(|g| elapsed >= g) {
        return Action::Abort;
    }

    if since_beat >= HEARTBEAT_INTERVAL {
        return Action::Heartbeat;
    }

    Action::Wait
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_args_understands_the_command_line() {
        let here = PathBuf::from("/tmp");

        // The default is claude and the working directory.
        let a = parse_args(&["Mach etwas".to_string()], here.clone()).unwrap();
        assert_eq!(a.model, Modell::Claude);
        assert_eq!(a.dir, here);
        assert_eq!(a.text.as_deref(), Some("Mach etwas"));

        // Several free words become one instruction — so quotes are not
        // mandatory.
        let a = parse_args(
            &["Mach".to_string(), "etwas".to_string(), "Gutes".to_string()],
            here.clone(),
        )
        .unwrap();
        assert_eq!(a.text.as_deref(), Some("Mach etwas Gutes"));

        // Options in any order, a hash before the number is allowed.
        let a = parse_args(
            &[
                "--task".to_string(),
                "#7666".to_string(),
                "--modell".to_string(),
                "codex".to_string(),
                "--dir".to_string(),
                "/tmp/x".to_string(),
                "--projekt".to_string(),
                "ai-brain".to_string(),
            ],
            here.clone(),
        )
        .unwrap();
        assert_eq!(a.task, Some(7666));
        assert_eq!(a.model, Modell::Codex);
        assert_eq!(a.dir, PathBuf::from("/tmp/x"));
        assert_eq!(a.project.as_deref(), Some("ai-brain"));

        // Missing values and nonsense are reported, not swallowed.
        assert!(parse_args(&[], here.clone()).is_err());
        assert!(parse_args(&["--modell".to_string()], here.clone()).is_err());
        assert!(parse_args(&["--modell".to_string(), "gpt".to_string()], here.clone()).is_err());
        assert!(parse_args(&["--task".to_string(), "bald".to_string()], here.clone()).is_err());
        assert!(parse_args(&["--quatsch".to_string()], here.clone()).is_err());

        // Ollama names the way, instead of just saying "unknown".
        let error = parse_args(
            &["--modell".to_string(), "ollama".to_string()],
            here.clone(),
        )
        .unwrap_err();
        assert!(
            error.contains("codex"),
            "the note must name the detour: {error}"
        );
    }

    #[test]
    fn label_is_read_from_the_command_line() {
        // A run started by a scheduler would otherwise look exactly like one a
        // human started in the register — and the daily limit counts by it.
        let a = parse_args(
            &[
                "--marke".to_string(),
                "[Taktgeber]".to_string(),
                "etwas tun".to_string(),
            ],
            PathBuf::from("/tmp"),
        )
        .unwrap();

        assert_eq!(a.label.as_deref(), Some("[Taktgeber]"));
        // And the label does NOT end up in the instruction text.
        assert_eq!(a.text.as_deref(), Some("etwas tun"));
    }

    #[test]
    fn without_label_it_stays_empty() {
        let a = parse_args(&["etwas tun".to_string()], PathBuf::from("/tmp")).unwrap();

        assert!(a.label.is_none());
    }

    #[test]
    fn preamble_names_the_task_and_embeds_no_context() {
        let request = RunRequest {
            model: Modell::Claude,
            dir: PathBuf::from("/tmp/projekt"),
            project: Some("ai-brain".to_string()),
            task: Some(7666),
            text: Some("Register verdrahten".to_string()),
            dry_run: false,
            rights: Rechte::Fragend,
            in_imkr: false,
            session: SessionChoice::New { id: None },
            timeout: Some(DEFAULT_TIMEOUT),
            label: None,
        };

        let text = preamble(&request, Some("# Task #7666\nLauf-Register anbinden"));

        assert!(text.contains("ai-brain"));
        assert!(text.contains("/tmp/projekt"));
        assert!(text.contains("/brain"), "the house rules must be in it");
        assert!(
            text.contains("Lauf-Register anbinden"),
            "the task belongs in it"
        );
        assert!(text.contains("Register verdrahten"));

        // The preamble stays small: it says WHERE the agent looks instead of
        // embedding the context — an embedded copy goes stale.
        assert!(
            text.len() < 1200,
            "the preamble should stay short, but is {} characters",
            text.len()
        );
    }

    #[test]
    fn next_action_keeps_the_rules() {
        let s = Duration::from_secs;

        // Normal operation: do nothing until the interval is full.
        assert_eq!(next_action(s(5), s(5), Some(s(3600))), Action::Wait);
        assert_eq!(next_action(s(29), s(29), Some(s(3600))), Action::Wait);
        assert_eq!(next_action(s(30), s(30), Some(s(3600))), Action::Heartbeat);
        assert_eq!(next_action(s(600), s(45), Some(s(3600))), Action::Heartbeat);

        // Without a limit nothing is ever aborted, however long it takes.
        assert_eq!(next_action(s(999_999), s(1), None), Action::Wait);
        assert_eq!(next_action(s(999_999), s(60), None), Action::Heartbeat);

        // The limit applies exactly when reached, not later.
        assert_eq!(next_action(s(60), s(1), Some(s(60))), Action::Abort);
        assert_eq!(next_action(s(59), s(1), Some(s(60))), Action::Wait);

        // And it beats the heartbeat. Otherwise the register would show a
        // fresh heartbeat next to the abort, and the run would look healthy.
        assert_eq!(next_action(s(60), s(300), Some(s(60))), Action::Abort);
    }

    #[test]
    fn rights_set_the_documented_flags() {
        // Checked against the tools' `--help`, not from memory.
        let new = SessionChoice::New { id: None };
        let claude = Modell::Claude;
        assert_eq!(
            claude.run_args("hi", Rechte::Fragend, &new).unwrap(),
            vec!["-p", "hi"]
        );
        assert_eq!(
            claude.run_args("hi", Rechte::Schreibend, &new).unwrap(),
            vec!["-p", "--permission-mode", "acceptEdits", "hi"]
        );
        assert_eq!(
            claude.run_args("hi", Rechte::Vollzugriff, &new).unwrap(),
            vec!["-p", "--permission-mode", "bypassPermissions", "hi"]
        );

        let codex = Modell::Codex;
        assert_eq!(
            codex.run_args("hi", Rechte::Fragend, &new).unwrap(),
            vec!["exec", "hi"]
        );
        assert_eq!(
            codex.run_args("hi", Rechte::Schreibend, &new).unwrap(),
            vec!["exec", "-s", "workspace-write", "hi"]
        );
        assert_eq!(
            codex.run_args("hi", Rechte::Vollzugriff, &new).unwrap(),
            vec!["exec", "--dangerously-bypass-approvals-and-sandbox", "hi"]
        );

        // The instruction is ALWAYS last — if it came before a flag, the tool
        // would take it as that flag's value.
        for rights in [Rechte::Fragend, Rechte::Schreibend, Rechte::Vollzugriff] {
            for model in [Modell::Claude, Modell::Codex] {
                let args = model.run_args("DER-AUFTRAG", rights, &new).unwrap();
                assert_eq!(args.last().unwrap(), "DER-AUFTRAG");
            }
        }
    }

    #[test]
    fn imkr_way_is_interactive_and_optional() {
        // The default is the supervised way.
        let a = parse_args(&["x".to_string()], PathBuf::from("/tmp")).unwrap();
        assert!(!a.in_imkr);

        let a = parse_args(
            &["--imkr".to_string(), "x".to_string()],
            PathBuf::from("/tmp"),
        )
        .unwrap();
        assert!(a.in_imkr);

        // The pane invocation must NOT carry -p: with -p the answer would be
        // printed and the pane closed right away — then the detour through
        // imkr is pointless.
        for model in [Modell::Claude, Modell::Codex] {
            let args = model
                .interactive_args(
                    "AUFTRAG",
                    Rechte::Vollzugriff,
                    &SessionChoice::New { id: None },
                )
                .unwrap();

            assert!(
                !args.contains(&"-p".to_string()),
                "interactive must not set -p: {args:?}"
            );
            assert!(
                !args.contains(&"exec".to_string()),
                "interactive must not set `exec`: {args:?}"
            );
            assert_eq!(args.last().unwrap(), "AUFTRAG");
        }

        // Rights apply the same on both ways.
        let new = SessionChoice::New { id: None };
        assert_eq!(
            Modell::Claude
                .interactive_args("x", Rechte::Vollzugriff, &new)
                .unwrap(),
            vec!["--permission-mode", "bypassPermissions", "x"]
        );
        assert_eq!(
            Modell::Codex
                .interactive_args("x", Rechte::Schreibend, &new)
                .unwrap(),
            vec!["-s", "workspace-write", "x"]
        );
        assert_eq!(
            Modell::Claude
                .interactive_args("x", Rechte::Fragend, &new)
                .unwrap(),
            vec!["x"]
        );
    }

    #[test]
    fn resume_sets_the_documented_flags() {
        // Checked against `--help` and verified with the real tool: a
        // self-generated UUID passed to `claude -p --session-id`, then
        // continued with `-r` — the model remembered.
        let last = SessionChoice::Last;
        let specific = SessionChoice::Specific("abc-123".to_string());
        let with_id = SessionChoice::New {
            id: Some("7f3a9c21-4e5b-4a7d-8c91-2b6e4f1a0d33".to_string()),
        };

        assert_eq!(
            Modell::Claude
                .run_args("w", Rechte::Fragend, &with_id)
                .unwrap(),
            vec![
                "-p",
                "--session-id",
                "7f3a9c21-4e5b-4a7d-8c91-2b6e4f1a0d33",
                "w"
            ]
        );
        assert_eq!(
            Modell::Claude
                .run_args("w", Rechte::Fragend, &last)
                .unwrap(),
            vec!["-p", "-c", "w"]
        );
        assert_eq!(
            Modell::Claude
                .run_args("w", Rechte::Fragend, &specific)
                .unwrap(),
            vec!["-p", "-r", "abc-123", "w"]
        );

        // codex does NOT take a given id — `New` stays bare there.
        assert_eq!(
            Modell::Codex
                .run_args("w", Rechte::Fragend, &with_id)
                .unwrap(),
            vec!["exec", "w"]
        );
        assert_eq!(
            Modell::Codex.run_args("w", Rechte::Fragend, &last).unwrap(),
            vec!["exec", "resume", "--last", "w"]
        );
        assert_eq!(
            Modell::Codex
                .run_args("w", Rechte::Vollzugriff, &specific)
                .unwrap(),
            vec![
                "exec",
                "resume",
                "abc-123",
                "--dangerously-bypass-approvals-and-sandbox",
                "w"
            ]
        );

        // And the combination that does NOT work: `codex exec resume` has no
        // `-s/--sandbox`. Silently dropping it would be the worst option — the
        // run would have different rights than requested, and nobody would
        // notice.
        let error = Modell::Codex
            .run_args("w", Rechte::Schreibend, &last)
            .unwrap_err();
        assert!(error.contains("resume"), "{error}");
        assert!(error.contains("full-access"), "{error}");

        // Without resuming, `--schreibend` works fine with codex.
        assert!(Modell::Codex
            .run_args("w", Rechte::Schreibend, &SessionChoice::New { id: None })
            .is_ok());
    }

    #[test]
    fn session_id_is_a_valid_and_stable_uuid() {
        let a = session_id_for("1760440000-999");
        let b = session_id_for("1760440000-999");
        let c = session_id_for("1760440000-998");

        assert_eq!(a, b, "the same run id must yield the same session");
        assert_ne!(a, c, "different runs need different sessions");

        // `claude --session-id` requires a REAL UUID — shape, version 4 and
        // variant must be right, not just look right.
        let parts: Vec<&str> = a.split('-').collect();
        assert_eq!(
            parts.iter().map(|t| t.len()).collect::<Vec<_>>(),
            vec![8, 4, 4, 4, 12],
            "{a}"
        );
        assert!(a.chars().all(|c| c.is_ascii_hexdigit() || c == '-'), "{a}");
        assert_eq!(parts[2].chars().next().unwrap(), '4', "version 4: {a}");
        assert!(
            matches!(parts[3].chars().next().unwrap(), '8' | '9' | 'a' | 'b'),
            "variant 1: {a}"
        );
    }

    #[test]
    fn defaults_are_cautious() {
        let a = parse_args(&["etwas".to_string()], PathBuf::from("/tmp")).unwrap();

        assert_eq!(
            a.rights,
            Rechte::Fragend,
            "without flags a run must not be allowed more than asking"
        );
        assert_eq!(
            a.timeout,
            Some(DEFAULT_TIMEOUT),
            "without a value a limit must apply — a hanging run would otherwise keep its heartbeat forever"
        );

        // And the flags take effect.
        let a = parse_args(
            &["--vollzugriff".to_string(), "x".to_string()],
            PathBuf::from("/tmp"),
        )
        .unwrap();
        assert_eq!(a.rights, Rechte::Vollzugriff);

        let a = parse_args(
            &["--zeitgrenze".to_string(), "0".to_string(), "x".to_string()],
            PathBuf::from("/tmp"),
        )
        .unwrap();
        assert_eq!(a.timeout, None, "0 lifts the limit");

        // The default is a fresh conversation, not the last one — otherwise a
        // run would silently attach to someone else's conversation.
        let a = parse_args(&["x".to_string()], PathBuf::from("/tmp")).unwrap();
        assert_eq!(a.session, SessionChoice::New { id: None });

        let a = parse_args(
            &["--fortsetzen".to_string(), "x".to_string()],
            PathBuf::from("/tmp"),
        )
        .unwrap();
        assert_eq!(a.session, SessionChoice::Last);

        let a = parse_args(
            &["--sitzung".to_string(), "abc".to_string(), "x".to_string()],
            PathBuf::from("/tmp"),
        )
        .unwrap();
        assert_eq!(a.session, SessionChoice::Specific("abc".to_string()));

        assert!(parse_args(&["--sitzung".to_string()], PathBuf::from("/tmp")).is_err());

        assert!(parse_args(
            &["--zeitgrenze".to_string(), "bald".to_string()],
            PathBuf::from("/tmp")
        )
        .is_err());
    }

    /// The case that has already bitten twice: an agent starts a process, and
    /// that process inherits its session variables.
    #[test]
    fn inherited_session_vars_are_complete() {
        for required in [
            "CLAUDECODE",
            "CLAUDE_CODE_SESSION_ID",
            "CLAUDE_CODE_CHILD_SESSION",
            "CLAUDE_PID",
        ] {
            assert!(
                INHERITED_SESSION_VARS.contains(&required),
                "{required} must be removed, or the agent takes itself for a child"
            );
        }
    }
}
