//! The harness chat screen.
//!
//! **How this differs from `chat.rs`.** `chat` hands the terminal over to the
//! tool — after that the input line belongs to `claude`, and everything we
//! show comes before it. The chat screen keeps the terminal: it asks, it
//! renders, it keeps the books. The engine is called once per turn and never
//! sees the terminal.
//!
//! **Why it still uses an external engine.** An agent loop of our own needs
//! its own model access, and that is a cost decision that must not be made
//! while building. The split therefore sits in `engine_args()`: interface,
//! tools, history and bookkeeping are ours, the compute is bought in. If a key
//! is granted later, this one function is what gets swapped.
//!
//! ## Two tool servers in one hand
//!
//! The chat screen attaches both:
//!
//! - `ai-brain` — access to the instance (tasks, memory, servers, privilege
//!   windows). This is `ai-brain-harness mcp`.
//! - `rechner` — this machine (services, disks, screen, keyboard). This is
//!   `ai-brain-harness rechner-mcp`, see `rechner.rs`.
//!
//! So one conversation has both at once, which was the whole point: other
//! tools could reach the machine but not our data; the AI Brain tools could
//! reach our data but not the machine.
//!
//! ## The engine keeps the history, we keep the trail
//!
//! Every turn runs as its own process. The conversation is held together by
//! the session id the engine reports in the first turn and every later turn
//! picks up again via `--resume`. If the chat screen dies, the conversation
//! is not lost — the id is in the register.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::agent::Rechte;
use crate::anzeige::{self, Anzeige};
use crate::config::{self, Connection};
use crate::{aufgaben, auftrag, chat, erinnerungen, freigabe, konto, register};

/// What the chat screen reads out of one engine turn.
struct Turn {
    session: Option<String>,
    cost: Option<f64>,
    aborted: bool,
    /// Name of the tool whose arguments are currently streaming in.
    open_tool: Option<String>,
    /// The arguments, piece by piece, as they arrive.
    open_args: String,
    /// How many tool calls this turn made.
    tool_calls: usize,
    /// The last tool call as it was printed — so a test can check what was on
    /// screen, not merely that something was printed.
    last_call: Option<(String, String)>,
}

impl Turn {
    fn new() -> Self {
        Self {
            session: None,
            cost: None,
            aborted: false,
            open_tool: None,
            open_args: String::new(),
            tool_calls: 0,
            last_call: None,
        }
    }
}

/// `brain` — the chat screen.
pub fn starten(args: &[String]) -> Result<(), String> {
    let (dir, rights, project) = read_options(args)?;

    let connection = config::load()?;

    if !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
        return Err(
            "The chat screen needs a terminal — here the input comes from a file or a pipe.\n\
             For an unattended run:  ai-brain-harness agent \"…\""
                .to_string(),
        );
    }

    let run = register::anlegen(register::NeuerLauf {
        modell: "harness".to_string(),
        verzeichnis: dir.display().to_string(),
        projekt: project.clone(),
        task: None,
        auftrag: Some("chat screen".to_string()),
        pid: Some(std::process::id()),
        pane: std::env::var("IMKR_PANE").ok().filter(|p| !p.is_empty()),
    })?;

    let mut env = open(&connection, project.as_deref(), &dir, rights, &run.id);

    conversation(&run.id, &dir, project.as_deref(), rights, &mut env);

    register::abschliessen(&run.id, Some(0), None)?;

    println!("\n  See you.");

    Ok(())
}

/// Directory, rights and project from the command line.
fn read_options(args: &[String]) -> Result<(PathBuf, Rechte, Option<String>), String> {
    let has = |name: &str| args.iter().any(|a| a == name);

    let value = |name: &str| -> Option<String> {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .filter(|v| !v.starts_with("--"))
            .cloned()
    };

    let dir = match value("--verzeichnis").or_else(|| value("--dir")) {
        Some(p) => freigabe::aufloesen(&p)?,
        None => std::env::current_dir()
            .map_err(|e| format!("cannot read the working directory: {e}"))?,
    };

    let rights = if has("--steuernd") || has("--vollzugriff") {
        Rechte::Vollzugriff
    } else {
        Rechte::Fragend
    };

    if rights != Rechte::Fragend && !freigabe::ist_frei(&dir) {
        return Err(format!(
            "{} is not granted — control rights apply only in granted directories.\n\
             Grant it:  ai-brain-harness grant add {}",
            dir.display(),
            dir.display()
        ));
    }

    let project = value("--projekt")
        .or_else(|| value("--project"))
        .or_else(|| chat::projekt_aus_claude_md(&dir));

    Ok((dir, rights, project))
}

/// Sets up the account, shows the banner and syncs the memory. Returns the
/// environment of the chosen account.
fn open(
    connection: &Connection,
    project: Option<&str>,
    dir: &Path,
    rights: Rechte,
    run: &str,
) -> BTreeMap<String, String> {
    // The environment of the chosen account. Empty means: whatever the session
    // already brings. Set up BEFORE the banner, because the banner shows it.
    let mut env: BTreeMap<String, String> = BTreeMap::new();

    // The fallback chain: imkr → this machine → AI Brain. AI Brain is only
    // asked when the first two yield nothing — fetching a token moves a
    // credential over the network and leaves an entry in the audit log.
    // Someone who is signed in does not need that.
    let (source, chain_label) = konto::kette(&mut env);

    banner(
        connection,
        project,
        dir,
        rights,
        run,
        AccountState {
            env: &env,
            source,
            label: if source == konto::Quelle::AiBrain {
                chain_label.as_deref()
            } else {
                None
            },
        },
    );

    // A fetched token must be mentioned: it uses up the quota of a shared
    // account, not one's own.
    if source == konto::Quelle::AiBrain {
        if let Some(label) = &chain_label {
            println!(
                "  \x1b[2mNo local account found — token fetched from AI Brain ({label}).\x1b[0m"
            );
            println!("  \x1b[2mYour own account for good:  claude login\x1b[0m");
        }
    }

    // Memory syncs on startup, not on request. A sync that has to be
    // triggered eventually stops happening — and then the harness remembers
    // things that have long changed elsewhere.
    sync_on_start(project);

    env
}

/// The conversation: read a line, run a command or a turn — until `/ende`
/// or the end of input.
fn conversation(
    run: &str,
    dir: &Path,
    project: Option<&str>,
    mut rights: Rechte,
    env: &mut BTreeMap<String, String>,
) {
    let mut session: Option<String> = None;
    let stdin = std::io::stdin();

    loop {
        print!("\n\x1b[1;36m▸\x1b[0m ");
        let _ = std::io::stdout().flush();

        let mut input = String::new();

        match stdin.lock().read_line(&mut input) {
            // Ctrl-D: same as `/ende`.
            Ok(0) => break,
            Ok(_) => {}
            Err(e) => {
                eprintln!("  cannot read input: {e}");
                break;
            }
        }

        let text = input.trim();

        if text.is_empty() {
            continue;
        }

        if text.starts_with('/') {
            match command(text, &mut rights, &mut session, env, dir, project) {
                Next::Continue => continue,
                Next::Quit => break,
            }
        }

        // **Before the turn, not after.** Without a login the engine passes
        // through its own message, which reads like a program error. The
        // person in front of it needs a sentence that says what to do.
        if !konto::angemeldet(env) {
            eprintln!();
            for line in konto::anmeldehinweis(env).lines() {
                eprintln!("  {line}");
            }

            continue;
        }

        let _ = register::herzschlag(run);

        match run_turn(text, dir, rights, session.as_deref(), env) {
            Ok(turn) => {
                if let Some(new) = turn.session {
                    session = Some(new);
                }

                if turn.aborted {
                    println!("\n  \x1b[2mTurn aborted.\x1b[0m");
                } else if let Some(cost) = turn.cost {
                    println!("\n  \x1b[2m{cost:.4} $\x1b[0m");
                }
            }
            Err(e) => eprintln!("\n  \x1b[31m{e}\x1b[0m"),
        }
    }
}

enum Next {
    Continue,
    Quit,
}

/// The chat screen's commands — whatever works without a model runs without
/// a model.
///
/// **Why own commands at all.** A look at the open tasks or the failed
/// services is a lookup, not a thinking task. Sending it through a model
/// costs money and waiting time.
fn command(
    line: &str,
    rights: &mut Rechte,
    session: &mut Option<String>,
    env: &mut BTreeMap<String, String>,
    dir: &Path,
    project: Option<&str>,
) -> Next {
    let mut parts = line.splitn(2, char::is_whitespace);
    let name = parts.next().unwrap_or("");
    let rest = parts.next().unwrap_or("").trim();

    let project_args = || -> Vec<String> {
        project.map_or_default(|p| vec!["--projekt".to_string(), p.to_string()])
    };

    match name {
        "/ende" | "/quit" | "/exit" => return Next::Quit,

        "/hilfe" | "/help" | "/?" => help(),

        "/neu" => new_conversation(session),

        "/aufgaben" => report(aufgaben::anzeigen(&project_args())),

        "/auftraege" => report(auftrag::anzeigen(&[])),

        "/daueraufgaben" => match crate::dauerauftrag::fuer_maske() {
            Ok(t) => println!("{t}"),
            Err(e) => eprintln!("  {e}"),
        },

        "/erinnerungen" => report(erinnerungen::abgleichen(&[])),

        "/dienste" => services(rest),

        "/rechner" => machine(),

        "/konto" => match rest {
            "" => account_overview(env),
            name => switch_account(name, env, session),
        },

        "/rechte" => set_rights(rest, rights, dir),

        other => eprintln!("  I do not know `{other}`. `/help` shows what there is."),
    }

    Next::Continue
}

/// `/neu`
fn new_conversation(session: &mut Option<String>) {
    *session = None;
    println!("  New conversation — the history of the last one stays with the engine.");
}

/// `/dienste [name …]`
fn services(rest: &str) {
    // Straight into the tool layer, without the engine and without MCP.
    let args = if rest.is_empty() {
        serde_json::json!({})
    } else {
        serde_json::json!({ "dienste": rest.split_whitespace().collect::<Vec<_>>() })
    };

    match crate::rechner::fuer_maske("rechner-dienste", &args) {
        Ok(t) => println!("{t}"),
        Err(e) => eprintln!("  {e}"),
    }
}

/// `/rechner`
fn machine() {
    for tool in ["rechner-last", "rechner-datentraeger"] {
        match crate::rechner::fuer_maske(tool, &serde_json::json!({})) {
            Ok(t) => println!("{t}\n"),
            Err(e) => eprintln!("  {e}"),
        }
    }
}

/// `/konto` without a name: the current account and what there is to choose.
fn account_overview(env: &BTreeMap<String, String>) {
    println!("  Now:    {}", konto::aktuelles(env));
    println!("  Model:  {}", konto::modell(env));

    if !konto::angemeldet(env) {
        println!();
        for line in konto::anmeldehinweis(env).lines() {
            println!("  {line}");
        }
    }

    // **Two sources, both labelled.** imkr users keep their
    // accounts there; everyone else keeps them in AI Brain. Both
    // happen, and a chat screen that knows only one source has
    // nothing to offer on the other kind of machine.
    let mut found_any = false;

    if let Some(list) = konto::liste() {
        found_any = true;
        println!();
        println!("  \x1b[2mOn this machine (imkr)\x1b[0m");
        for l in list.lines() {
            println!("  {l}");
        }
    } else {
        println!();
        println!("  \x1b[2mOn this machine: no imkr\x1b[0m");
    }

    match konto::aus_ai_brain() {
        Ok(accounts) if !accounts.is_empty() => {
            found_any = true;
            println!();
            println!("  \x1b[2mIn AI Brain\x1b[0m");
            for a in &accounts {
                println!("{}", a.zeile());
            }
        }
        Ok(_) => {
            println!();
            println!("  \x1b[2mIn AI Brain: no model account set up\x1b[0m");
        }
        // An error here must not swallow the imkr list.
        Err(e) => {
            println!();
            println!("  \x1b[2mIn AI Brain: cannot be queried — {e}\x1b[0m");
        }
    }

    println!();

    if found_any {
        println!("  Switch:  /konto <name>   \x1b[2m(imkr accounts, e.g. claude:team)\x1b[0m");
    } else {
        println!("  No account to choose. The run uses what the machine has.");
    }
}

/// `/konto <name>`
fn switch_account(name: &str, env: &mut BTreeMap<String, String>, session: &mut Option<String>) {
    match konto::wechseln(name) {
        Ok(new) => {
            env.extend(new);
            // A conversation belongs to the account it started with,
            // so switching starts a new one.
            *session = None;
            println!(
                "  Account: {}  \x1b[2m(new conversation)\x1b[0m",
                konto::aktuelles(env)
            );
        }
        Err(e) => eprintln!("  {e}"),
    }
}

/// `/rechte [lesend|steuernd]`
fn set_rights(rest: &str, rights: &mut Rechte, dir: &Path) {
    match rest {
        "" => println!("  {}", rights_label(*rights)),
        "steuernd" => {
            if freigabe::ist_frei(dir) {
                *rights = Rechte::Vollzugriff;
                println!("  Rights: {}", rights_label(*rights));
            } else {
                eprintln!(
                    "  {} is not granted.\n  Grant it:  ai-brain-harness grant add {}",
                    dir.display(),
                    dir.display()
                );
            }
        }
        "lesend" => {
            *rights = Rechte::Fragend;
            println!("  Rights: {}", rights_label(*rights));
        }
        other => eprintln!(
            "  I do not know `/rechte {other}`. Allowed: lesend (read), steuernd (control)."
        ),
    }
}

fn report(result: Result<(), String>) {
    if let Err(e) = result {
        eprintln!("  {e}");
    }
}

fn help() {
    println!(
        "
  Just start typing — everything without `/` goes to the engine.

  \x1b[1mWithout a model\x1b[0m
    /aufgaben          open tasks of the project
    /auftraege         jobs queued for this machine
    /daueraufgaben     this machine's routines
    /erinnerungen      sync the memory with AI Brain
    /dienste [names]   state of services (without names: all failed ones)
    /rechner           load, memory, disks, graphics card

  \x1b[1mConversation\x1b[0m
    /neu               drop the history and start over
    /rechte [level]    lesend (read) | steuernd (control)
    /konto [name]      which account works — without a name: the list
    /quit              end (or Ctrl-D)"
    );
}

fn rights_label(rights: Rechte) -> &'static str {
    match rights {
        Rechte::Fragend => "read — look, but do not touch",
        Rechte::Schreibend => "write",
        Rechte::Vollzugriff => "control — services, commands, keyboard",
    }
}

/// Run one turn: question in, answer streamed out.
fn run_turn(
    text: &str,
    dir: &Path,
    rights: Rechte,
    session: Option<&str>,
    env: &BTreeMap<String, String>,
) -> Result<Turn, String> {
    let own = own_path()?;

    let mut cmd = Command::new("claude");
    cmd.current_dir(dir);
    cmd.args(engine_args(&own, rights, session));

    // The chosen account. Takes effect from THIS turn on — a switch mid
    // conversation is not retroactive; the history belongs to the account it
    // started with.
    for (k, v) in env {
        cmd.env(k, v);
    }

    // Rights reach the tool server through the environment — a model cannot
    // touch them there. See `rechner::Hoheit`.
    cmd.env(
        "AI_BRAIN_RECHNER_RECHTE",
        if rights == Rechte::Fragend {
            "lesend"
        } else {
            "steuernd"
        },
    );

    // **The question goes over stdin, not as an argument.** `--allowedTools`
    // and `--mcp-config` take multiple values; a trailing argument gets
    // swallowed by them, and the engine then says "Input must be provided
    // either through stdin or as a prompt argument" — a message pointing at
    // missing input, when the input merely landed in the wrong flag.
    cmd.stdin(Stdio::piped());
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("could not start the engine: {e}"))?;

    // The pipe is closed as soon as it goes out of scope — without that the
    // engine waits for more input and the turn never ends.
    {
        let mut pipe_in = child
            .stdin
            .take()
            .ok_or_else(|| "The engine does not take input.".to_string())?;

        pipe_in
            .write_all(text.as_bytes())
            .map_err(|e| format!("could not hand over the question: {e}"))?;
    }

    let Some(out) = child.stdout.take() else {
        return Err("The engine gives no output.".to_string());
    };

    let mut turn = Turn::new();

    // The painting thread. It is the only way to get a number that moves
    // while a tool works and nothing comes from the engine.
    let display = Anzeige::neu();
    let painter = Anzeige::takten(&display);

    display.taetigkeit(Some("thinking".to_string()));

    for line in BufReader::new(out).lines() {
        let Ok(line) = line else { break };

        let Ok(e) = serde_json::from_str::<serde_json::Value>(&line) else {
            continue;
        };

        render_event(&e, &mut turn, &display);
    }

    let status = child
        .wait()
        .map_err(|e| format!("cannot watch the turn: {e}"))?;

    display.beenden();
    let _ = painter.join();
    display.absatz();

    if !status.success() && turn.session.is_none() && turn.cost.is_none() {
        let mut message = String::new();

        if let Some(mut err) = child.stderr.take() {
            use std::io::Read;
            let _ = err.read_to_string(&mut message);
        }

        return Err(format!(
            "The engine ended with {}{}",
            status
                .code()
                .map_or_else(|| "a signal".into(), |c| c.to_string()),
            if message.trim().is_empty() {
                String::new()
            } else {
                format!(":\n{}", message.trim())
            }
        ));
    }

    Ok(turn)
}

/// Turn one engine event into screen output.
///
/// The shapes come from observing `claude -p --output-format stream-json
/// --include-partial-messages`, not from the documentation.
///
/// **The tool name comes from the BLOCK START, not from the finished
/// message.** That is the difference between "I see what it is doing" and
/// "I see afterwards what it did": `content_block_start` names the tool
/// before it runs, and `input_json_delta` delivers its arguments. The
/// finished message only arrives once the call is already over.
fn render_event(e: &serde_json::Value, turn: &mut Turn, display: &Anzeige) {
    let kind = e.get("type").and_then(|t| t.as_str()).unwrap_or("");

    match kind {
        "system" => render_system(e, turn, display),

        "stream_event" => render_stream(e, turn, display),

        // A tool result has arrived — from here on the engine thinks again.
        "user" => {
            let empty = Vec::new();
            let blocks = e
                .get("message")
                .and_then(|m| m.get("content"))
                .and_then(|c| c.as_array())
                .unwrap_or(&empty);

            if blocks
                .iter()
                .any(|b| b.get("type").and_then(|t| t.as_str()) == Some("tool_result"))
            {
                display.taetigkeit(Some("thinking".to_string()));
            }
        }

        "result" => {
            if let Some(id) = e.get("session_id").and_then(|s| s.as_str()) {
                turn.session = Some(id.to_string());
            }

            turn.cost = e.get("total_cost_usd").and_then(serde_json::Value::as_f64);

            if e.get("subtype").and_then(|s| s.as_str()) != Some("success") {
                turn.aborted = true;
            }
        }

        _ => {}
    }
}

/// A `system` event: session id, thinking, denied tool calls.
fn render_system(e: &serde_json::Value, turn: &mut Turn, display: &Anzeige) {
    match e.get("subtype").and_then(|s| s.as_str()) {
        Some("init") => {
            if let Some(id) = e.get("session_id").and_then(|s| s.as_str()) {
                turn.session = Some(id.to_string());
            }
        }
        // The engine is thinking. Without this line the wait before the
        // first character looks like a hang.
        Some("status") => {
            if e.get("status").and_then(|s| s.as_str()) == Some("requesting") {
                display.taetigkeit(Some("thinking".to_string()));
            }
        }
        // A denied tool call must be shown, not swallowed: otherwise the
        // turn ends with "I could not do it" and no reason.
        Some("permission_denied") => {
            let tool = e
                .get("tool_name")
                .and_then(|t| t.as_str())
                .unwrap_or("a tool");

            display.zeile(&format!(
                "  \x1b[33m⊘ {} denied\x1b[0m \x1b[2m(this run's rights)\x1b[0m",
                anzeige::werkzeugname(tool)
            ));
        }
        _ => {}
    }
}

/// A `stream_event`: tool calls as they start, text and arguments as they
/// stream in.
fn render_stream(e: &serde_json::Value, turn: &mut Turn, display: &Anzeige) {
    let event = e.get("event").unwrap_or(&serde_json::Value::Null);
    let event_type = event.get("type").and_then(|t| t.as_str()).unwrap_or("");

    match event_type {
        "content_block_start" => {
            let block = event
                .get("content_block")
                .unwrap_or(&serde_json::Value::Null);

            if block.get("type").and_then(|t| t.as_str()) == Some("tool_use") {
                let name = anzeige::werkzeugname(
                    block.get("name").and_then(|n| n.as_str()).unwrap_or("?"),
                );

                turn.open_tool = Some(name.clone());
                turn.open_args.clear();
                display.taetigkeit(Some(format!("{name} …")));
            }
        }

        "content_block_delta" => {
            let delta = event.get("delta").unwrap_or(&serde_json::Value::Null);

            match delta.get("type").and_then(|t| t.as_str()) {
                Some("text_delta") => {
                    if let Some(piece) = delta.get("text").and_then(|t| t.as_str()) {
                        display.taetigkeit(None);
                        display.text(piece);
                    }
                }
                // Arguments stream in as JSON fragments.
                Some("input_json_delta") => {
                    if let Some(piece) = delta.get("partial_json").and_then(|t| t.as_str()) {
                        turn.open_args.push_str(piece);

                        if let Some(name) = &turn.open_tool {
                            let args = anzeige::argumente_kurz(&turn.open_args, 60);
                            display.taetigkeit(Some(if args.is_empty() {
                                format!("{name} …")
                            } else {
                                format!("{name}  {args}")
                            }));
                        }
                    }
                }
                _ => {}
            }
        }

        // The arguments are complete: show the call and start counting
        // its run time from here — that is the stretch where nothing
        // else happens.
        "content_block_stop" => {
            if let Some(name) = turn.open_tool.take() {
                let args = anzeige::argumente_kurz(&turn.open_args, 72);
                turn.tool_calls += 1;

                display.zeile(&format!(
                    "  \x1b[2m⚒ {name}\x1b[0m{}",
                    if args.is_empty() {
                        String::new()
                    } else {
                        format!("  \x1b[2m{args}\x1b[0m")
                    }
                ));

                display.taetigkeit(Some(format!("{name} working")));
                turn.last_call = Some((name, args));
                turn.open_args.clear();
            }
        }

        _ => {}
    }
}

/// The flags for one turn.
///
/// **`--strict-mcp-config` is not decoration.** Without it the engine inherits
/// the tool servers from the user configuration — and a chat screen turn then
/// carries foreign servers nobody here attached.
fn engine_args(own: &Path, rights: Rechte, session: Option<&str>) -> Vec<String> {
    let own = own.display().to_string();

    let servers = serde_json::json!({
        "mcpServers": {
            "ai-brain": { "command": own, "args": ["mcp"] },
            "rechner": { "command": own, "args": ["rechner-mcp"] },
        }
    });

    let mut args: Vec<String> = vec![
        "-p".into(),
        "--output-format".into(),
        "stream-json".into(),
        "--include-partial-messages".into(),
        "--verbose".into(),
        "--strict-mcp-config".into(),
        "--mcp-config".into(),
        servers.to_string(),
    ];

    match rights {
        // Read-only: only tools that look. The changing tools of the machine
        // server are not in its list anyway (see `rechner::liste`) — the list
        // here additionally locks down the engine's own tools.
        Rechte::Fragend => {
            args.push("--permission-mode".into());
            args.push("dontAsk".into());
            args.push("--allowedTools".into());
            args.push("mcp__ai-brain mcp__rechner Read Grep Glob WebFetch".into());
        }
        Rechte::Schreibend | Rechte::Vollzugriff => {
            args.push("--permission-mode".into());
            args.push("bypassPermissions".into());
        }
    }

    if let Some(id) = session {
        args.push("--resume".into());
        args.push(id.to_string());
    }

    args
}

/// This program's own path — the tool servers are this program.
fn own_path() -> Result<PathBuf, String> {
    std::env::current_exe().map_err(|e| format!("cannot find this program's own path: {e}"))
}

/// Sync on startup, quietly.
///
/// A failed sync is no reason not to open the chat screen — but it must be
/// said. A silent failure is exactly the kind of bug that makes a watchdog
/// useless.
fn sync_on_start(project: Option<&str>) {
    let mut args: Vec<String> = Vec::new();

    if let Some(p) = project {
        args.push("--projekt".into());
        args.push(p.into());
    }

    args.push("--still".into());

    if let Err(e) = erinnerungen::abgleichen(&args) {
        eprintln!("  \x1b[33mMemory not synced:\x1b[0m {e}");
    }
}

/// Which account works, where it comes from, and what it is called.
///
/// The three belong together: the environment carries the token, the source
/// says which step of the chain matched, and the label is only needed for
/// step 3 (there `CLAUDE_CONFIG_DIR` points at an empty folder whose name is
/// not the account). Passed separately they made eight parameters for the
/// banner — three of them answering the same question.
struct AccountState<'a> {
    env: &'a BTreeMap<String, String>,
    source: konto::Quelle,
    label: Option<&'a str>,
}

impl AccountState<'_> {
    /// The name shown in the banner.
    fn name(&self) -> String {
        match (self.source, self.label) {
            (konto::Quelle::AiBrain, Some(label)) => label.to_string(),
            _ => konto::aktuelles(self.env),
        }
    }
}

/// The banner on startup.
///
/// **The engine belongs here.** Listing WHICH tools are available is not
/// enough; the question one asks on every turn is which model and which
/// account are doing the work.
fn banner(
    connection: &Connection,
    project: Option<&str>,
    dir: &Path,
    rights: Rechte,
    run: &str,
    account: AccountState<'_>,
) {
    // The instance name fresh rather than cached: a stored name can lag behind
    // a renamed instance.
    let instance = chat::instanzname(connection);
    let host = gethostname::gethostname().to_string_lossy().to_string();
    let home = std::env::var("HOME").unwrap_or_default();
    let location = dir.display().to_string();
    let location = match location.strip_prefix(&home) {
        Some(rest) if !home.is_empty() => format!("~{rest}"),
        _ => location,
    };

    let field = |name: &str, value: &str| println!("  \x1b[2m{name:<10}\x1b[0m {value}");

    println!();
    println!("  \x1b[1;36m▰\x1b[0m \x1b[1mAI Brain Harness\x1b[0m \x1b[2m·\x1b[0m {instance}");
    println!("  \x1b[2m{}\x1b[0m", "─".repeat(66));

    field(
        "Who",
        &format!(
            "{} \x1b[2mon\x1b[0m {host}  \x1b[2m·  account\x1b[0m {} \x1b[2m({})\x1b[0m",
            connection.owner,
            account.name(),
            account.source.lesbar()
        ),
    );

    let mut engine_line = match konto::anbieter(account.env) {
        Some(a) => format!(
            "claude \x1b[2m·\x1b[0m {}  \x1b[2m·\x1b[0m {a}",
            konto::modell(account.env)
        ),
        None => format!("claude \x1b[2m·\x1b[0m {}", konto::modell(account.env)),
    };

    // A missing login belongs in the engine line, not in the first error
    // message of a turn. Whoever sees it here does not try first.
    if !konto::angemeldet(account.env) {
        engine_line.push_str("  \x1b[33mnot signed in\x1b[0m");
    }

    field("Engine", &engine_line);

    field(
        "Here",
        &match project {
            Some(p) => format!("{p} \x1b[2m·\x1b[0m {location}"),
            None => format!("\x1b[2mno project ·\x1b[0m {location}"),
        },
    );

    field(
        "Reaches",
        &format!(
            "{instance} \x1b[2m·\x1b[0m this machine  \x1b[2m·\x1b[0m {}",
            rights_label(rights)
        ),
    );

    println!("  \x1b[2m{}\x1b[0m", "─".repeat(66));
    println!("  \x1b[2mRun {run}  ·  /help for commands without a model  ·  Ctrl-D ends\x1b[0m");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_rights_list_the_allowed_tools() {
        let args = engine_args(
            Path::new("/usr/bin/ai-brain-harness"),
            Rechte::Fragend,
            None,
        );

        assert!(args.iter().any(|a| a == "--allowedTools"));
        assert!(args.iter().any(|a| a.contains("mcp__rechner")));
        // Strict: read-only must never switch off the engine's lock.
        assert!(!args.iter().any(|a| a == "bypassPermissions"));
    }

    #[test]
    fn control_rights_list_nothing() {
        let args = engine_args(
            Path::new("/usr/bin/ai-brain-harness"),
            Rechte::Vollzugriff,
            None,
        );

        assert!(args.iter().any(|a| a == "bypassPermissions"));
        assert!(!args.iter().any(|a| a == "--allowedTools"));
    }

    #[test]
    fn both_tool_servers_and_only_they_are_attached() {
        let args = engine_args(Path::new("/opt/harness"), Rechte::Fragend, None);
        let i = args.iter().position(|a| a == "--mcp-config").unwrap();
        let config: serde_json::Value = serde_json::from_str(&args[i + 1]).unwrap();

        assert_eq!(config["mcpServers"]["ai-brain"]["command"], "/opt/harness");
        assert_eq!(config["mcpServers"]["rechner"]["args"][0], "rechner-mcp");
        assert_eq!(config["mcpServers"].as_object().unwrap().len(), 2);

        // Without this flag foreign servers from the user configuration would
        // come along — the chat screen would have tools it did not attach.
        assert!(args.iter().any(|a| a == "--strict-mcp-config"));
    }

    #[test]
    fn the_question_is_in_no_argument() {
        // Guards against regression: `--allowedTools` and `--mcp-config` take
        // multiple values and swallow a trailing argument. So the flags must
        // not contain anything that looks like a question.
        for rights in [Rechte::Fragend, Rechte::Vollzugriff] {
            let args = engine_args(Path::new("/x"), rights, None);

            assert!(
                args.last().is_some_and(|a| a.starts_with("--")
                    || a.starts_with("mcp__")
                    || a == "stream-json"
                    || a == "dontAsk"
                    || a == "bypassPermissions"
                    || a.starts_with('{')),
                "last argument looks like a question: {:?}",
                args.last()
            );
        }
    }

    #[test]
    fn a_session_is_resumed_instead_of_restarted() {
        let without = engine_args(Path::new("/x"), Rechte::Fragend, None);
        let with = engine_args(Path::new("/x"), Rechte::Fragend, Some("abc-123"));

        assert!(!without.iter().any(|a| a == "--resume"));

        let i = with.iter().position(|a| a == "--resume").unwrap();
        assert_eq!(with[i + 1], "abc-123");
    }

    #[test]
    fn the_session_id_is_read_from_init() {
        let mut turn = Turn::new();
        let display = Anzeige::neu();

        render_event(
            &serde_json::json!({ "type": "system", "subtype": "init", "session_id": "s-1" }),
            &mut turn,
            &display,
        );

        assert_eq!(turn.session.as_deref(), Some("s-1"));
    }

    #[test]
    fn an_aborted_turn_does_not_count_as_success() {
        let mut turn = Turn::new();
        let display = Anzeige::neu();

        render_event(
            &serde_json::json!({
                "type": "result",
                "subtype": "error_max_turns",
                "session_id": "s-2",
                "total_cost_usd": 0.5,
            }),
            &mut turn,
            &display,
        );

        assert!(turn.aborted);
        assert_eq!(turn.session.as_deref(), Some("s-2"));
    }

    #[test]
    fn the_tool_name_comes_from_the_block_start() {
        // That is the difference between "I see what it is doing" and "I see
        // afterwards what it did": the block start names the tool BEFORE it
        // runs.
        let mut turn = Turn::new();
        let display = Anzeige::neu();

        render_event(
            &serde_json::json!({
                "type": "stream_event",
                "event": {
                    "type": "content_block_start",
                    "content_block": { "type": "tool_use", "name": "mcp__rechner__rechner-dienste" }
                }
            }),
            &mut turn,
            &display,
        );

        // Neither the `mcp__` prefix nor the server name tells the person
        // anything new — the server is shown in the banner.
        assert_eq!(turn.open_tool.as_deref(), Some("rechner-dienste"));
    }

    #[test]
    fn arguments_are_assembled_from_fragments() {
        let mut turn = Turn::new();
        let display = Anzeige::neu();

        for piece in ["{\"befehl\": \"systemctl", " is-active rev", "erb\"}"] {
            render_event(
                &serde_json::json!({
                    "type": "stream_event",
                    "event": {
                        "type": "content_block_delta",
                        "delta": { "type": "input_json_delta", "partial_json": piece }
                    }
                }),
                &mut turn,
                &display,
            );
        }

        assert_eq!(
            turn.open_args,
            "{\"befehl\": \"systemctl is-active reverb\"}"
        );
    }

    #[test]
    fn real_event_sequence_of_a_bash_call_shows_the_command() {
        // The sequence was recorded from `claude -p`. Without this test there
        // was no telling whether the fragments do not arrive or the rendering
        // loses them (a call once printed "⚒ Bash" WITHOUT arguments).
        let mut turn = Turn::new();
        let display = Anzeige::neu();

        let sequence = vec![
            serde_json::json!({"type":"stream_event","event":{
                "type":"content_block_start",
                "content_block":{"type":"tool_use","id":"t1","name":"Bash","input":{}}}}),
            serde_json::json!({"type":"stream_event","event":{
                "type":"content_block_delta",
                "delta":{"type":"input_json_delta","partial_json":""}}}),
            serde_json::json!({"type":"stream_event","event":{
                "type":"content_block_delta",
                "delta":{"type":"input_json_delta","partial_json":"{\"command\": \"sleep 8 && echo FER"}}}),
            serde_json::json!({"type":"stream_event","event":{
                "type":"content_block_delta",
                "delta":{"type":"input_json_delta","partial_json":"TIG\", \"description\": \"Warten\"}"}}}),
            serde_json::json!({"type":"stream_event","event":{"type":"content_block_stop"}}),
        ];

        for e in &sequence {
            render_event(e, &mut turn, &display);
        }

        let (name, args) = turn
            .last_call
            .clone()
            .expect("a tool call must have been counted");

        assert_eq!(name, "Bash");
        assert_eq!(
            args, "sleep 8 && echo FERTIG",
            "the command belongs in the line"
        );
        assert_eq!(turn.tool_calls, 1);
    }

    #[test]
    fn block_stop_counts_the_call_and_cleans_up() {
        let mut turn = Turn::new();
        let display = Anzeige::neu();

        turn.open_tool = Some("rechner-befehl".into());
        turn.open_args = "{\"befehl\":\"true\"}".into();

        render_event(
            &serde_json::json!({
                "type": "stream_event",
                "event": { "type": "content_block_stop" }
            }),
            &mut turn,
            &display,
        );

        assert_eq!(turn.tool_calls, 1);
        // Cleaned up, otherwise the next call carries the old arguments.
        assert!(turn.open_tool.is_none());
        assert_eq!(turn.open_args, "");
    }

    #[test]
    fn a_successful_turn_counts_as_success() {
        let mut turn = Turn::new();
        let display = Anzeige::neu();

        render_event(
            &serde_json::json!({
                "type": "result",
                "subtype": "success",
                "session_id": "s-3",
                "total_cost_usd": 0.25,
            }),
            &mut turn,
            &display,
        );

        assert!(!turn.aborted);
        assert_eq!(turn.cost, Some(0.25));
    }
}
