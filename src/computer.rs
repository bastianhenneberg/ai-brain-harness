//! This machine as a tool.
//!
//! **Why this is an MCP server of its own.** AI Brain's tools come from AI
//! Brain — they know projects, tasks and servers. What they can NOT do is
//! touch this machine: services, disks, screen, keyboard. The harness takes
//! that role, so it ships its own tools, the same way it passes through AI
//! Brain's.
//!
//! **Two servers, one engine.** The console attaches both: `ai-brain` (access
//! to the instance) and `rechner` (this one). A conversation then holds both
//! in one hand — the instance's data and control over the machine.
//!
//! ## Rights come from the environment, not from the call
//!
//! A tool that takes its rights from its arguments has none. The console sets
//! `AI_BRAIN_RECHNER_RECHTE` before it starts the engine; this server reads it
//! **once** at startup. A model cannot change the variable in the running
//! process, so it cannot widen its rights either.

use std::fmt::Write as _;
use std::io::{BufRead, Write};
use std::process::Command;

/// What a conversation may do on this machine.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Authority {
    /// Only look: read state, change nothing.
    ReadOnly,
    /// Also act: control services, run commands, type.
    Control,
}

impl Authority {
    pub fn from_env() -> Self {
        match std::env::var("AI_BRAIN_RECHNER_RECHTE").as_deref() {
            Ok("steuernd") => Authority::Control,
            _ => Authority::ReadOnly,
        }
    }
}

/// A tool of this server.
struct Tool {
    name: &'static str,
    description: &'static str,
    /// Does it need `Authority::Control`?
    changes: bool,
    schema: fn() -> serde_json::Value,
}

fn no_arguments() -> serde_json::Value {
    serde_json::json!({ "type": "object", "properties": {} })
}

fn schema_service_state() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "properties": {
            "dienste": {
                "type": "array",
                "items": { "type": "string" },
                "description": "Unit names, e.g. [\"ai-brain.service\", \"reverb.service\"]. Without: all failed units."
            }
        }
    })
}

fn schema_service_control() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "properties": {
            "dienst": { "type": "string", "description": "Unit name, e.g. \"reverb.service\"." },
            "aktion": { "type": "string", "enum": ["start", "stop", "restart", "reload"] }
        },
        "required": ["dienst", "aktion"]
    })
}

fn schema_command() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "properties": {
            "befehl": { "type": "string", "description": "Shell command. Runs as the logged-in user." },
            "verzeichnis": { "type": "string", "description": "Working directory. Default: the home directory." },
            "frist": { "type": "integer", "description": "Stop after this many seconds. Default 60, at most 600." }
        },
        "required": ["befehl"]
    })
}

fn schema_screenshot() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "properties": {
        }
    })
}

fn schema_type_text() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "properties": {
            "text": { "type": "string", "description": "What is typed — character by character into the focused window." }
        },
        "required": ["text"]
    })
}

fn schema_key() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "properties": {
            "taste": { "type": "string", "description": "A key or combination in wtype notation, e.g. \"Return\", \"ctrl+c\"." }
        },
        "required": ["taste"]
    })
}

const TOOLS: &[Tool] = &[
    Tool {
        name: "rechner-dienste",
        description: "State of systemd units on this machine. Without an argument all failed \
                       units — the quickest look at \"is something not running here\".",
        changes: false,
        schema: schema_service_state,
    },
    Tool {
        name: "rechner-dienst-steuern",
        description: "Starts, stops or restarts a systemd unit. Needs control rights.",
        changes: true,
        schema: schema_service_control,
    },
    Tool {
        name: "rechner-datentraeger",
        description: "File system usage (df) and the state of mounted network drives. \
                       Full disks are the most common cause of silent failures.",
        changes: false,
        schema: no_arguments,
    },
    Tool {
        name: "rechner-last",
        description: "Uptime, load, memory and the biggest consumers. Plus the state of the \
                       graphics card, if there is one — several services share its VRAM here.",
        changes: false,
        schema: no_arguments,
    },
    Tool {
        name: "rechner-befehl",
        description: "Runs a shell command on this machine, as the logged-in user. \
                       Needs control rights. For everything that has no tool of its own.",
        changes: true,
        schema: schema_command,
    },
    Tool {
        name: "rechner-bildschirmfoto",
        description: "Captures the screen (grim) and returns the file's path. Needs a \
                       running graphical session — a text-only session has no screen.",
        changes: false,
        schema: schema_screenshot,
    },
    Tool {
        name: "rechner-fenster",
        description: "The open windows of the graphical session (hyprctl): title, application, workspace, focus.",
        changes: false,
        schema: no_arguments,
    },
    Tool {
        name: "rechner-tippen",
        description: "Types text into the focused window (wtype). Needs control rights and a \
                       graphical session.",
        changes: true,
        schema: schema_type_text,
    },
    Tool {
        name: "rechner-taste",
        description: "Presses a key or combination (wtype). Needs control rights and a \
                       graphical session.",
        changes: true,
        schema: schema_key,
    },
];

/// `ai-brain-harness rechner-mcp` — the tool server for this machine.
pub fn serve() -> Result<(), String> {
    let rights = Authority::from_env();

    eprintln!(
        "ai-brain-harness: computer tools ready ({})",
        match rights {
            Authority::ReadOnly => "read only",
            Authority::Control => "control",
        }
    );

    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();

    for line in stdin.lock().lines() {
        let line = line.map_err(|e| format!("cannot read stdin: {e}"))?;
        let raw = line.trim();

        if raw.is_empty() {
            continue;
        }

        let Ok(message) = serde_json::from_str::<serde_json::Value>(raw) else {
            eprintln!("ai-brain-harness: invalid JSON skipped");
            continue;
        };

        // Without `id` it is a notification — those get no answer.
        let Some(id) = message.get("id").cloned() else {
            continue;
        };

        let method = message.get("method").and_then(|m| m.as_str()).unwrap_or("");
        let params = message
            .get("params")
            .cloned()
            .unwrap_or(serde_json::json!({}));

        let response = match method {
            "initialize" => success(
                &id,
                serde_json::json!({
                    "protocolVersion": "2024-11-05",
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "rechner", "version": env!("CARGO_PKG_VERSION") },
                }),
            ),
            "tools/list" => success(&id, serde_json::json!({ "tools": list(rights) })),
            "tools/call" => call(&id, &params, rights),
            "ping" => success(&id, serde_json::json!({})),
            other => error(
                &id,
                -32601,
                &format!("This server does not know the method '{other}'"),
            ),
        };

        writeln!(stdout, "{response}").map_err(|e| format!("cannot write stdout: {e}"))?;
        stdout
            .flush()
            .map_err(|e| format!("cannot flush stdout: {e}"))?;
    }

    Ok(())
}

/// The tool list — changing tools are missing when the rights are read only.
///
/// **Left out on purpose instead of refused in the call.** A tool that is
/// listed and then says "not allowed" invites trying and costs a turn every
/// time. What is not allowed does not exist.
pub fn list(rights: Authority) -> Vec<serde_json::Value> {
    TOOLS
        .iter()
        .filter(|w| !w.changes || rights == Authority::Control)
        .map(|w| {
            serde_json::json!({
                "name": w.name,
                "description": w.description,
                "inputSchema": (w.schema)(),
                "annotations": { "readOnlyHint": !w.changes },
            })
        })
        .collect()
}

fn call(id: &serde_json::Value, params: &serde_json::Value, rights: Authority) -> String {
    let name = params.get("name").and_then(|n| n.as_str()).unwrap_or("");
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or(serde_json::json!({}));

    let Some(tool) = TOOLS.iter().find(|w| w.name == name) else {
        return error(id, -32602, &format!("No tool named '{name}'"));
    };

    if tool.changes && rights != Authority::Control {
        return content(
            id,
            true,
            &format!(
                "'{name}' changes something and this conversation is read only. \
                 Start it with control rights:  brain --steuernd"
            ),
        );
    }

    match run_tool(name, &args) {
        Ok(text) => content(id, false, &text),
        Err(text) => content(id, true, &text),
    }
}

/// Call a tool directly, without MCP and without the engine.
///
/// **What for.** The console's commands (`/dienste`, `/rechner`) are lookups,
/// not reasoning. Sending them through a model costs money and time for an
/// answer that is fixed anyway. Same functions, same gate — just without the
/// detour.
pub fn for_chat_screen(name: &str, args: &serde_json::Value) -> Result<String, String> {
    for_console_with(name, args, Authority::from_env())
}

/// `for_chat_screen` with explicit rights — so the gate can be tested without the
/// environment.
fn for_console_with(
    name: &str,
    args: &serde_json::Value,
    rights: Authority,
) -> Result<String, String> {
    let Some(tool) = TOOLS.iter().find(|w| w.name == name) else {
        return Err(format!("No tool named '{name}'"));
    };

    if tool.changes && rights != Authority::Control {
        return Err(format!(
            "'{name}' changes something and this run is read only."
        ));
    }

    run_tool(name, args)
}

/// Run a command from a routine.
///
/// **Why this does NOT go through `for_chat_screen`.** The rights gate there
/// belongs to the CONVERSATION: it decides whether a model may touch anything
/// in this run. A routine has nothing to do with that — its authority comes
/// from how it was created: a named person created it, with a reason, visible
/// in AI Brain, and only for a machine they own (enforced server-side by
/// `geraetAufloesen`). Running the command is not a decision of its own but
/// carrying out a documented instruction.
///
/// Going through `for_chat_screen` failed: the fetcher set no environment
/// variable, so `ReadOnly` applied and every routine reported "read only".
/// Setting the variable would have been worse: the path would then look like
/// a conversation with more rights, although it is something else.
pub fn for_routine(command: &str, deadline: u64, directory: &str) -> Result<String, String> {
    run_command(&serde_json::json!({
        "befehl": command,
        "frist": deadline,
        // **The directory comes from the caller, not from the environment.**
        // A scheduler run has no session that brings a sensible working
        // directory, and a command relying on relative paths would hit
        // something different depending on how it was started. Also, `HOME`
        // is process-wide: in this program's tests it points to made-up
        // paths, and the run failed on the directory instead of the command.
        "verzeichnis": directory,
    }))
}

// ─── The tools themselves ────────────────────────────────────────────────────

/// Name to function — in one place, so the MCP path and the console path do
/// not drift apart.
fn run_tool(name: &str, args: &serde_json::Value) -> Result<String, String> {
    match name {
        "rechner-dienste" => services(args),
        "rechner-dienst-steuern" => control_service(args),
        "rechner-datentraeger" => disks(),
        "rechner-last" => Ok(load()),
        "rechner-befehl" => run_command(args),
        "rechner-bildschirmfoto" => screenshot(),
        "rechner-fenster" => windows(),
        "rechner-tippen" => type_text(args),
        "rechner-taste" => press_key(args),
        other => Err(format!("'{other}' is listed but not mapped.")),
    }
}

fn services(args: &serde_json::Value) -> Result<String, String> {
    let names: Vec<String> = args
        .get("dienste")
        .and_then(|d| d.as_array())
        .map_or_default(|a| {
            a.iter()
                .filter_map(|w| w.as_str().map(str::to_string))
                .collect()
        });

    if names.is_empty() {
        let out = run(
            "systemctl",
            &["--failed", "--no-legend", "--no-pager"],
            None,
            20,
        )?;

        return Ok(if out.trim().is_empty() {
            "No failed unit.".to_string()
        } else {
            format!("Failed units:\n{out}")
        });
    }

    let mut lines = Vec::new();

    for name in &names {
        lines.push(unit_state(name));
    }

    Ok(lines.join("\n"))
}

/// The state of ONE unit, on one line.
///
/// **`show` on purpose, not `is-active`.** `is-active` reports the state
/// through its exit code: 3 means inactive, 4 means "unknown unit". Both are
/// answers, not errors — passing them through would say "'systemctl' exited
/// with 4", which looks like a broken tool instead of a service that does not
/// exist. `show` always exits with 0 and says it in the text.
fn unit_state(name: &str) -> String {
    let raw = run(
        "systemctl",
        &[
            "show",
            "-p",
            "LoadState",
            "-p",
            "ActiveState",
            "-p",
            "SubState",
            "-p",
            "ActiveEnterTimestamp",
            "--value",
            name,
        ],
        None,
        10,
    );

    let Ok(raw) = raw else {
        return format!("{name}: cannot be queried");
    };

    let values: Vec<&str> = raw.lines().map(str::trim).collect();
    let field = |i: usize| values.get(i).copied().unwrap_or("");

    let loaded = field(0);
    let state = field(1);
    let sub = field(2);
    let since = field(3);

    if loaded == "not-found" {
        return format!("{name}: does not exist on this machine");
    }

    if loaded == "masked" {
        return format!("{name}: masked");
    }

    let mut line = format!("{name}: {state}");

    // `failed (exit-code)` says more than `failed` — the sub-state is exactly
    // what one wants to know next.
    if !sub.is_empty() && sub != state {
        let _ = write!(line, " ({sub})");
    }

    if !since.is_empty() && since != "n/a" {
        let _ = write!(line, "  since {since}");
    }

    line
}

fn control_service(args: &serde_json::Value) -> Result<String, String> {
    let service = required(args, "dienst")?;
    let action = required(args, "aktion")?;

    if !["start", "stop", "restart", "reload"].contains(&action.as_str()) {
        return Err(format!(
            "Unknown action '{action}'. Allowed: start, stop, restart, reload."
        ));
    }

    // Note the state before acting — otherwise all that is left is "ok" and
    // nobody knows what changed.
    let before = run("systemctl", &["is-active", "--", &service], None, 10)
        .unwrap_or_else(|e| e)
        .trim()
        .to_string();

    let out = run("systemctl", &[&action, "--", &service], None, 120)?;

    let after = run("systemctl", &["is-active", "--", &service], None, 15)
        .unwrap_or_else(|e| e)
        .trim()
        .to_string();

    Ok(format!(
        "{service}: {action} done.\nBefore: {before}\nAfter: {after}{}",
        if out.trim().is_empty() {
            String::new()
        } else {
            format!("\n{out}")
        }
    ))
}

fn disks() -> Result<String, String> {
    let usage = run("df", &["-h", "-x", "tmpfs", "-x", "devtmpfs"], None, 20)?;

    // Network drives hang more often than one thinks — a hanging mount looks
    // normal in `df` until it is touched.
    let mounts = run(
        "findmnt",
        &[
            "-t",
            "cifs,nfs,nfs4,fuse.sshfs",
            "-o",
            "TARGET,SOURCE,FSTYPE",
            "-n",
        ],
        None,
        15,
    )
    .unwrap_or_default();

    Ok(format!(
        "{usage}\nNetwork drives:\n{}",
        if mounts.trim().is_empty() {
            "  none".to_string()
        } else {
            mounts
        }
    ))
}

fn load() -> String {
    let mut parts = vec![
        format!(
            "Uptime: {}",
            run("uptime", &["-p"], None, 10).unwrap_or_default().trim()
        ),
        format!(
            "Load: {}",
            run("cat", &["/proc/loadavg"], None, 10)
                .unwrap_or_default()
                .trim()
        ),
        run("free", &["-h"], None, 10).unwrap_or_default(),
    ];

    if let Ok(gpu) = run(
        "nvidia-smi",
        &[
            "--query-gpu=name,memory.used,memory.total,utilization.gpu",
            "--format=csv,noheader",
        ],
        None,
        20,
    ) {
        parts.push(format!("Graphics card: {}", gpu.trim()));
    }

    parts.join("\n")
}

fn run_command(args: &serde_json::Value) -> Result<String, String> {
    let command = required(args, "befehl")?;

    let limit = args
        .get("frist")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(60)
        .clamp(1, 600);

    let dir = args
        .get("verzeichnis")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .or_else(|| std::env::var("HOME").ok());

    run("bash", &["-lc", &command], dir.as_deref(), limit)
}

fn screenshot() -> Result<String, String> {
    graphical()?;

    let target = screenshot_target(&screenshot_dir()?)?;
    let target = target.to_string_lossy().into_owned();

    run("grim", &[&target], None, 30)?;

    let size = std::fs::metadata(&target).map_or(0, |m| m.len());

    if size == 0 {
        return Err(format!(
            "grim created {target}, but the file is empty — usually this means \
             the capture could not be tied to a graphical session."
        ));
    }

    Ok(format!("Screenshot: {target} ({size} bytes)"))
}

/// The own folder for captures: `$XDG_RUNTIME_DIR/ai-brain-harness`, else
/// `~/.cache/ai-brain-harness/bildschirm`, always 0700.
///
/// **No target path from the model.** The tool counts as read only and is
/// open to a read-only conversation too. If the model could name the target
/// file, it could overwrite any of the user's files with a PNG
/// (`~/.ssh/authorized_keys`) using read rights. And a fixed name in `/tmp`
/// could be redirected through a symlink on a shared machine.
fn screenshot_dir() -> Result<std::path::PathBuf, String> {
    let base = match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(dir) if !dir.is_empty() => std::path::PathBuf::from(dir).join("ai-brain-harness"),
        _ => crate::config::home_dir()?.join(".cache/ai-brain-harness/bildschirm"),
    };
    std::fs::create_dir_all(&base).map_err(|e| format!("{}: {e}", base.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| format!("{}: {e}", base.display()))?;
    }
    Ok(base)
}

/// A new file in `dir` that did not exist before. `create_new` creates it and
/// fails on anything already there — a symlink included.
fn screenshot_target(dir: &std::path::Path) -> Result<std::path::PathBuf, String> {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    for number in 0..1000 {
        let target = dir.join(format!(
            "bildschirm-{seconds}-{}-{number}.png",
            std::process::id()
        ));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
        {
            Ok(_) => return Ok(target),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("{}: {e}", target.display())),
        }
    }
    Err(format!("No free file name in {}.", dir.display()))
}

fn windows() -> Result<String, String> {
    graphical()?;

    let raw = run("hyprctl", &["-j", "clients"], None, 15)?;

    let Ok(list) = serde_json::from_str::<Vec<serde_json::Value>>(&raw) else {
        return Ok(raw);
    };

    let mut lines = Vec::new();

    for f in &list {
        let title = f.get("title").and_then(|t| t.as_str()).unwrap_or("");
        let class = f.get("class").and_then(|k| k.as_str()).unwrap_or("");
        let workspace = f
            .get("workspace")
            .and_then(|w| w.get("name"))
            .and_then(|n| n.as_str())
            .unwrap_or("");

        lines.push(format!("[{workspace}] {class}: {title}"));
    }

    Ok(if lines.is_empty() {
        "No open window.".to_string()
    } else {
        lines.join("\n")
    })
}

fn type_text(args: &serde_json::Value) -> Result<String, String> {
    graphical()?;

    let text = required(args, "text")?;

    // `--`: text starting with `-` is text, not an option.
    run("wtype", &["--", &text], None, 60)?;

    Ok(format!("{} characters typed.", text.chars().count()))
}

fn press_key(args: &serde_json::Value) -> Result<String, String> {
    graphical()?;

    let key = required(args, "taste")?;

    // wtype separates modifiers with `-M`; a combination like "ctrl+c" is
    // split into its parts here.
    let mut wtype_args: Vec<String> = Vec::new();
    let parts: Vec<&str> = key.split('+').map(str::trim).collect();

    if let Some((last, modifiers)) = parts.split_last() {
        for m in modifiers {
            wtype_args.push("-M".into());
            wtype_args.push((*m).to_string());
        }

        wtype_args.push("-k".into());
        wtype_args.push((*last).to_string());

        for m in modifiers.iter().rev() {
            wtype_args.push("-m".into());
            wtype_args.push((*m).to_string());
        }
    }

    let refs: Vec<&str> = wtype_args.iter().map(String::as_str).collect();

    run("wtype", &refs, None, 30)?;

    Ok(format!("'{key}' pressed."))
}

// ─── Helpers ─────────────────────────────────────────────────────────────────

/// Is there a graphical session to touch at all?
///
/// **The check belongs before the call, not after.** Without it `grim` says
/// "failed to retrieve wayland globals" and `wtype` "Compositor does not
/// support the virtual keyboard protocol" — two messages that sound like a
/// missing program, although only the session is missing. That is the normal
/// case when the harness runs from a text session.
fn graphical() -> Result<(), String> {
    if std::env::var("WAYLAND_DISPLAY").is_ok()
        || std::env::var("HYPRLAND_INSTANCE_SIGNATURE").is_ok()
    {
        return Ok(());
    }

    Err(
        "No graphical session reachable: neither WAYLAND_DISPLAY nor HYPRLAND_INSTANCE_SIGNATURE \
         is set. This run is attached to a text session — screen, keyboard and windows \
         belong to a Wayland session that cannot be seen from here."
            .to_string(),
    )
}

fn required(args: &serde_json::Value, name: &str) -> Result<String, String> {
    args.get(name)
        .and_then(|w| w.as_str())
        .map(str::to_string)
        .filter(|w| !w.trim().is_empty())
        .ok_or_else(|| format!("'{name}' is missing."))
}

/// Run a program and collect its output.
///
/// The limit runs through `timeout`, not a timer of our own: a child process
/// that never ends would otherwise hang the whole tool server — and with it
/// the conversation.
fn run(program: &str, args: &[&str], dir: Option<&str>, limit: u64) -> Result<String, String> {
    let mut command = Command::new("timeout");
    command.arg(format!("{limit}s"));
    command.arg(program);
    command.args(args);

    if let Some(dir) = dir {
        // Check first, then set. A missing working directory makes `spawn`
        // fail with "No such file or directory" — and the message then points
        // at the program, which was never even looked up.
        if !std::path::Path::new(dir).is_dir() {
            return Err(format!("Working directory '{dir}' does not exist."));
        }

        command.current_dir(dir);
    }

    let output = command
        .output()
        .map_err(|e| format!("Could not start '{program}': {e}"))?;

    let out = String::from_utf8_lossy(&output.stdout).to_string();
    let err = String::from_utf8_lossy(&output.stderr).to_string();

    if output.status.success() {
        return Ok(if out.trim().is_empty() && !err.trim().is_empty() {
            err
        } else {
            out
        });
    }

    // 124 is `timeout`'s mark — it needs a name, or one looks for the error
    // in the program instead of the limit.
    if output.status.code() == Some(124) {
        return Err(format!(
            "'{program}' ran longer than {limit}s and was stopped."
        ));
    }

    Err(format!(
        "'{program}' exited with {}{}{}",
        output
            .status
            .code()
            .map_or_else(|| "signal".to_string(), |c| c.to_string()),
        if err.trim().is_empty() { "" } else { ":\n" },
        err.trim()
    ))
}

// ─── JSON-RPC ────────────────────────────────────────────────────────────────

fn success(id: &serde_json::Value, result: serde_json::Value) -> String {
    serde_json::json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string()
}

fn content(id: &serde_json::Value, is_error: bool, text: &str) -> String {
    success(
        id,
        serde_json::json!({
            "content": [{ "type": "text", "text": text }],
            "isError": is_error,
        }),
    )
}

fn error(id: &serde_json::Value, code: i32, message: &str) -> String {
    serde_json::json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message },
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_console_refuses_changing_tools_without_rights() {
        let response = super::for_console_with(
            "rechner-befehl",
            &serde_json::json!({ "befehl": "true" }),
            super::Authority::ReadOnly,
        );
        assert!(response.unwrap_err().contains("read only"));
    }

    #[test]
    fn the_screenshot_takes_no_target_path() {
        let schema = super::schema_screenshot();
        assert!(schema["properties"].as_object().unwrap().is_empty());
    }

    #[test]
    fn a_screenshot_target_is_new_and_overwrites_no_symlink() {
        let dir = std::env::temp_dir().join(format!("harness-ziel-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let first = super::screenshot_target(&dir).unwrap();
        let second = super::screenshot_target(&dir).unwrap();
        let _ = std::fs::remove_dir_all(&dir);

        assert!(first.starts_with(&dir));
        assert_ne!(first, second);
    }

    use super::*;

    #[test]
    fn read_only_rights_hide_the_changing_tools() {
        let read_only = list(Authority::ReadOnly);
        let control = list(Authority::Control);

        let names: Vec<&str> = read_only
            .iter()
            .map(|w| w["name"].as_str().unwrap())
            .collect();

        assert!(!names.contains(&"rechner-befehl"));
        assert!(!names.contains(&"rechner-tippen"));
        assert!(!names.contains(&"rechner-dienst-steuern"));
        assert!(names.contains(&"rechner-dienste"));

        // The counter-check: control is really more, not just different.
        assert!(control.len() > read_only.len());
    }

    #[test]
    fn every_tool_carries_the_matching_read_only_hint() {
        for w in list(Authority::Control) {
            let name = w["name"].as_str().unwrap();
            let read_only = w["annotations"]["readOnlyHint"].as_bool().unwrap();
            let changes = TOOLS.iter().find(|x| x.name == name).unwrap().changes;

            assert_eq!(read_only, !changes, "{name} carries the wrong hint");
        }
    }

    #[test]
    fn a_changing_tool_is_refused_without_rights() {
        let response = call(
            &serde_json::json!(1),
            &serde_json::json!({ "name": "rechner-befehl", "arguments": { "befehl": "echo hallo" } }),
            Authority::ReadOnly,
        );

        let v: serde_json::Value = serde_json::from_str(&response).unwrap();

        assert_eq!(v["result"]["isError"], serde_json::json!(true));
        assert!(v["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("read only"));
    }

    #[test]
    fn an_unknown_tool_is_named() {
        let response = call(
            &serde_json::json!(7),
            &serde_json::json!({ "name": "rechner-zaubern" }),
            Authority::Control,
        );

        assert!(response.contains("rechner-zaubern"));
        assert!(response.contains("error"));
    }

    #[test]
    fn rights_come_only_from_the_environment_and_default_to_read_only() {
        // Without the variable the narrower level applies — a typo must not
        // lead to more rights.
        assert_eq!(Authority::from_env(), Authority::ReadOnly);
    }

    #[test]
    fn an_exceeded_limit_is_reported_as_such() {
        let error = run("sleep", &["5"], None, 1).unwrap_err();

        assert!(error.contains("longer than 1s"), "{error}");
    }

    #[test]
    fn a_routine_runs_even_when_the_conversation_is_read_only() {
        // The fetcher once went through the conversation gate, set no
        // environment variable, and every routine reported "read only". A
        // routine's authority comes from how it was created, not from the run.
        assert_eq!(Authority::from_env(), Authority::ReadOnly, "precondition");

        let out = for_routine("echo dauerauftrag-laeuft", 10, "/tmp").unwrap();

        assert!(out.contains("dauerauftrag-laeuft"), "{out}");
    }

    #[test]
    fn a_routine_reports_its_exit_code_as_an_error() {
        // A non-zero exit code is a check's NORMAL way of saying "not ok" —
        // it must arrive as an error and not be swallowed.
        let error = for_routine("exit 3", 10, "/tmp").unwrap_err();

        assert!(error.contains("exited with 3"), "{error}");
    }

    #[test]
    fn a_command_returns_its_output() {
        // Pass the directory explicitly: `HOME` is process-wide, and
        // neighbouring tests in this program set it to made-up paths.
        let out = run_command(&serde_json::json!({
            "befehl": "echo hallo-harness",
            "verzeichnis": "/tmp",
        }))
        .unwrap();

        assert!(out.contains("hallo-harness"), "{out}");
    }

    #[test]
    fn an_unknown_unit_is_named_instead_of_reported_as_a_program_error() {
        let line = unit_state("gibt-es-garantiert-nicht-7805.service");

        assert!(line.contains("does not exist on this machine"), "{line}");
        // Strict: no exit code, no program name.
        assert!(!line.contains("exited with"), "{line}");
        assert!(!line.contains("systemctl"), "{line}");
    }

    #[test]
    fn a_running_unit_is_reported_as_active_with_a_time() {
        // `init.scope` exists on every systemd machine and always runs.
        let line = unit_state("init.scope");

        assert!(line.contains("active"), "{line}");
        assert!(line.contains("since"), "{line}");
    }

    #[test]
    fn a_missing_working_directory_is_named_instead_of_the_program() {
        let error = run_command(&serde_json::json!({
            "befehl": "echo egal",
            "verzeichnis": "/gibt/es/nicht",
        }))
        .unwrap_err();

        assert!(error.contains("Working directory"), "{error}");
        assert!(error.contains("/gibt/es/nicht"), "{error}");
    }

    #[test]
    fn a_missing_required_field_is_named() {
        assert!(run_command(&serde_json::json!({}))
            .unwrap_err()
            .contains("befehl"));
    }
}
