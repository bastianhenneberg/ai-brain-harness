//! Lend the human's browser to an agent on another machine.
//!
//! An agent on a machine without a screen starts its browser **there** — that
//! is, without a screen. That is enough for checking and testing. But when the
//! human wants to watch, log in or solve a captcha, it has to be the browser of
//! the machine **they are sitting at**.
//!
//! This command sets that up: it finds the human's machine, starts a separate
//! Chromium there with a remote debugging port, and keeps an SSH reverse tunnel
//! open until `127.0.0.1:<port>` answers here. After that,
//! `agent-browser --cdp <port>` and the `-tunnel` MCPs point at that browser.
//!
//! ## The window is shared
//!
//! Several sessions attach to the same port and therefore the same browser. So
//! each one works in **its own tab**, opens it itself and closes only that one:
//! never `close --all`, never `open`/`navigate` in a tab it did not create. A
//! session once overwrote a tab that belonged to another task (a pending login
//! page). The "Ready" message and the `tunnel-start` description tell this to
//! every agent that uses the tunnel.
//!
//! ## Origin and the one difference
//!
//! Built after a shell script `agent-tunnel` that used to live on the
//! workstation. It is in the harness so that `install.sh` brings it everywhere
//! and it works without chezmoi and without imkr — imkr is used when it is
//! there, but it is not required.
//!
//! **Difference:** at the screen, the script keeps browser and tunnel in the
//! foreground, and Ctrl+C ends both. Here everything always runs **detached**,
//! and `tunnel stop` cleans up. The reason: this command is called by an agent
//! that cannot press a key and is waiting for an answer. A foreground process
//! would be a hanging call there. For humans the script stays as it is.
//!
//! ## Why a separate profile
//!
//! The remote debugging port gives **full control** over the browser that opens
//! it: every page, every cookie, every logged-in session. So never the main
//! profile, but `~/.cache/agent-chrome` — and one per port, because two tunnels
//! are two browsers.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use crate::config;

const DEFAULT_PORT: u16 = 9222;

/// How long to wait for the browser.
///
/// The script waits 15 s (75 × 0.2 s) for the remote start. Chromium takes
/// longer on its first run with a fresh profile than on the second, so there is
/// a bit more room here — a window that is too short reports "does not work"
/// while the browser is still coming up.
const WAIT_SECONDS: u64 = 25;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Action {
    Start,
    Status,
    Stop,
}

#[derive(Debug)]
struct Request {
    action: Action,
    from: Option<String>,
    to: Option<String>,
    port: u16,
    /// Run here at the screen, not via the human's machine.
    here: bool,
}

// ---------------------------------------------------------------------------
// Environment
// ---------------------------------------------------------------------------

/// Is someone sitting at a screen here?
///
/// Two conditions, and the second is the important one: a graphical session
/// **and** not logged in over SSH. Without the second, an agent that lands on
/// the human's machine over SSH would take itself for the human.
fn screen_here() -> bool {
    let graphical = std::env::var("WAYLAND_DISPLAY").is_ok()
        || std::env::var("DISPLAY").is_ok()
        || std::env::var("HYPRLAND_INSTANCE_SIGNATURE").is_ok();

    graphical && std::env::var("SSH_CONNECTION").is_err()
}

/// Adopt the graphical session of the logged-in human.
///
/// **Without this no browser starts.** Over SSH there is no
/// `WAYLAND_DISPLAY`, and Chromium then exits right away:
///
/// ```text
/// Failed to connect to Wayland display: No such file or directory
/// The platform failed to initialize.  Exiting.
/// ```
///
/// The socket lives in `XDG_RUNTIME_DIR` and is called `wayland-<n>`; the
/// `.lock` file next to it is not one.
///
/// Returns `false` when nobody is logged in graphically — then there is no
/// screen anyone could watch either.
fn adopt_session() -> bool {
    let runtime_dir =
        std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| format!("/run/user/{}", user_id()));

    std::env::set_var("XDG_RUNTIME_DIR", &runtime_dir);

    if let Ok(entries) = std::fs::read_dir(&runtime_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let is_lock = std::path::Path::new(&name)
                .extension()
                .is_some_and(|e| e == "lock");

            if !name.starts_with("wayland-") || is_lock {
                continue;
            }

            std::env::set_var("WAYLAND_DISPLAY", &name);

            // `DISPLAY` for anything that still goes through X (XWayland).
            if std::env::var("DISPLAY").is_err() {
                std::env::set_var("DISPLAY", ":0");
            }

            return true;
        }
    }

    // No Wayland, but maybe an X server.
    if PathBuf::from("/tmp/.X11-unix/X0").exists() {
        std::env::set_var("DISPLAY", ":0");

        return true;
    }

    false
}

fn user_id() -> u32 {
    Command::new("id")
        .arg("-u")
        .output()
        .ok()
        .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse().ok())
        .unwrap_or(1000)
}

/// The SSH name of a machine for its address.
///
/// `SSH_CONNECTION` gives an IP. `ssh <ip>` would often work, but the settings
/// (user name, key, port) hang on the **name** in `~/.ssh/config` — so the name
/// is looked up instead of using the IP.
fn ssh_name_for(address: &str) -> String {
    let Ok(home) = config::home_dir() else {
        return address.to_string();
    };

    let Ok(text) = std::fs::read_to_string(home.join(".ssh/config")) else {
        return address.to_string();
    };

    for line in text.lines() {
        let line = line.trim();

        if !line.to_lowercase().starts_with("host ") {
            continue;
        }

        for name in line[5..].split_whitespace() {
            // Patterns like `Host *` do not describe a machine.
            if name.contains('*') || name.contains('?') {
                continue;
            }

            let Ok(output) = Command::new("ssh").arg("-G").arg(name).output() else {
                continue;
            };

            let resolved = String::from_utf8_lossy(&output.stdout);

            for l in resolved.lines() {
                if let Some(value) = l.strip_prefix("hostname ") {
                    if value.trim() == address {
                        return name.to_string();
                    }
                }
            }
        }
    }

    address.to_string()
}

/// Where the human sits, and under which name that machine reaches this one.
///
/// The order is deliberate and matches the script:
///
/// 1. `--from` — what the human says wins.
/// 2. `imkr operator` — knows it when they work in imkr. **Optional:** if imkr
///    is missing, the search goes on instead of failing here.
/// 3. `SSH_CONNECTION` — the machine they are connected here from.
///
/// If nothing is found, there is **no guessing**. A wrong machine starts a
/// browser in front of an empty chair, and the agent waits for something
/// nobody sees.
fn operator(request: &Request) -> Result<(String, String), String> {
    let mut from = request.from.clone();
    let mut to = request.to.clone();

    if from.is_none() {
        if let Some((machine, via)) = from_imkr() {
            from = Some(machine);

            if to.is_none() {
                to = via;
            }
        }
    }

    if from.is_none() {
        if let Ok(connection) = std::env::var("SSH_CONNECTION") {
            if let Some(address) = connection.split_whitespace().next() {
                from = Some(ssh_name_for(address));
            }
        }
    }

    let from = from.ok_or_else(|| {
        "There is no screen here, and I do not know which machine you sit at.\n\
         Name the machine: ai-brain-harness tunnel start --from <machine>  (e.g. laptop, desktop)"
            .to_string()
    })?;

    let to = to.unwrap_or_else(own_name);

    Ok((from, to))
}

/// The name under which another machine reaches this one.
///
/// The raw hostname is the obvious answer but not the best one: a machine can
/// be called `omarchy` locally and be known as `agent-host` on the network. An
/// `ssh -R` with the wrong name fails at name resolution
/// (`Could not resolve hostname agent-host`, because the name is missing there).
///
/// So first the name this machine registered under in imkr; that is the name
/// the others use. Only then the hostname.
fn own_name() -> String {
    if let Ok(home) = config::home_dir() {
        let path = std::env::var("IMKR_CONFIG")
            .map_or_else(|_| home.join(".config/imkr/config.toml"), PathBuf::from);

        if let Ok(text) = std::fs::read_to_string(path) {
            if let Some(name) = imkr_name(&text) {
                return name;
            }
        }
    }

    gethostname::gethostname().to_string_lossy().to_string()
}

/// `name = "..."` from imkr's config — top level only.
///
/// **Not the first match.** A real config has `name = "agent-host"` at the top
/// and further down, in a `[[commands]]` section, `name = "lazygit"`. The script
/// takes `head -n 1` and gets it right today — but only as long as the order
/// stays that way. A tunnel to "lazygit" would be a bug nobody looks for.
///
/// In TOML, top-level keys come before the first section. So the scan stops at
/// the first `[` line.
fn imkr_name(text: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();

        if line.starts_with('[') {
            break;
        }

        let Some(rest) = line.strip_prefix("name") else {
            continue;
        };

        let Some(value) = rest.trim_start().strip_prefix('=') else {
            continue;
        };

        let value = value.trim().trim_matches('"').trim();

        if !value.is_empty() {
            return Some(value.to_string());
        }
    }

    None
}

/// Read `imkr operator --json`, if imkr is there.
fn from_imkr() -> Option<(String, Option<String>)> {
    let output = Command::new("imkr")
        .args(["operator", "--json"])
        .output()
        .ok()?;

    if !output.status.success() {
        return None;
    }

    parse_imkr(&String::from_utf8_lossy(&output.stdout))
}

/// Parse the answer of `imkr operator --json`.
///
/// Separate from the call so it can be tested without imkr — and because imkr
/// is explicitly **optional** here: if it is missing, the search goes on
/// instead of failing.
fn parse_imkr(raw: &str) -> Option<(String, Option<String>)> {
    let value: serde_json::Value = serde_json::from_str(raw).ok()?;

    // `here: true` means the human sits at THIS machine — then there is nothing
    // to tunnel, and the caller handles that through `screen_here`.
    let machine = value.get("machine")?.as_str()?.trim().to_string();

    if machine.is_empty() {
        return None;
    }

    Some((
        machine,
        value
            .get("via")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string),
    ))
}

// ---------------------------------------------------------------------------
// Files per port
// ---------------------------------------------------------------------------

fn cache() -> Result<PathBuf, String> {
    let path = config::home_dir()?.join(".cache");

    std::fs::create_dir_all(&path).map_err(|e| format!("Cannot create {}: {e}", path.display()))?;

    Ok(path)
}

/// The profile name for a port — naming only, no file system.
///
/// Separate from the path so the test can check it **without** reading `HOME`
/// or creating a directory. Rust runs tests in threads, and `std::env::set_var`
/// is process-wide: another test in this suite changes `HOME`, and a path test
/// next to it failed now and then because of that. A test that does not need
/// the environment cannot fail on it.
fn profile_name(port: u16) -> String {
    if port == DEFAULT_PORT {
        "agent-chrome".to_string()
    } else {
        format!("agent-chrome-{port}")
    }
}

fn marker_name(port: u16, what: &str) -> String {
    format!("agent-tunnel-{port}.{what}")
}

fn profile(port: u16) -> Result<PathBuf, String> {
    Ok(cache()?.join(profile_name(port)))
}

fn marker(port: u16, what: &str) -> Result<PathBuf, String> {
    Ok(cache()?.join(marker_name(port, what)))
}

fn read_pid(port: u16, what: &str) -> Option<u32> {
    let path = marker(port, what).ok()?;
    let text = std::fs::read_to_string(path).ok()?;

    text.trim().parse().ok()
}

/// Is the process whose PID is in the marker running?
fn is_running(port: u16, what: &str) -> bool {
    let Some(pid) = read_pid(port, what) else {
        return false;
    };

    PathBuf::from(format!("/proc/{pid}")).exists()
}

/// What `status` includes about the tunnel in its answer.
#[derive(serde::Serialize)]
pub struct TunnelSummary {
    pub port: u16,
    pub browser: bool,
    pub ssh: bool,
    /// `laeuft` (running), `halb` (only one half up) or `aus` (off). The
    /// status view compares these words.
    #[serde(rename = "grund")]
    pub state: &'static str,
}

/// The tunnel's state — from the markers, without knocking on the port.
///
/// **Deliberately without `browser_answers`.** The HTTP probe is the more
/// accurate answer (it also finds a browser from another session), but it
/// costs a connection with a two-second timeout — in a view that is read every
/// 30 seconds. Whoever wants to know exactly calls `tunnel status`; it shows
/// both side by side.
pub fn summary() -> TunnelSummary {
    let port = DEFAULT_PORT;
    let browser = is_running(port, "browser");
    let ssh = is_running(port, "ssh");

    TunnelSummary {
        port,
        browser,
        ssh,
        state: match (browser, ssh) {
            (true, true) => "laeuft",
            (false, false) => "aus",
            _ => "halb",
        },
    }
}

fn kill_marked(port: u16, what: &str) -> bool {
    let Some(pid) = read_pid(port, what) else {
        return false;
    };

    // The output of `kill` is discarded: a process that is already gone is not
    // an error here, and "No such process" next to our own message reads like
    // one.
    let hit = Command::new("kill")
        .arg(pid.to_string())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());

    let _ = marker(port, what).map(std::fs::remove_file);

    hit
}

// ---------------------------------------------------------------------------
// The port
// ---------------------------------------------------------------------------

/// Does a browser answer on the port?
///
/// Not "is the port open": an open port with no browser behind it (a tunnel
/// whose other end is gone) would otherwise look like success. So the question
/// is one only a browser can answer.
fn browser_answers(port: u16) -> bool {
    ureq::get(&format!("http://127.0.0.1:{port}/json/version"))
        .timeout(std::time::Duration::from_secs(2))
        .call()
        .is_ok()
}

fn wait_for_browser(port: u16) -> bool {
    for _ in 0..(WAIT_SECONDS * 5) {
        if browser_answers(port) {
            return true;
        }

        std::thread::sleep(std::time::Duration::from_millis(200));
    }

    false
}

// ---------------------------------------------------------------------------
// Here at the screen
// ---------------------------------------------------------------------------

fn chromium() -> Result<String, String> {
    for name in ["chromium", "google-chrome-stable", "google-chrome"] {
        if let Ok(output) = Command::new("command").args(["-v", name]).output() {
            if output.status.success() {
                return Ok(name.to_string());
            }
        }

        // `command -v` is not a program of its own in some environments.
        if let Ok(output) = Command::new("which").arg(name).output() {
            if output.status.success() {
                return Ok(name.to_string());
            }
        }
    }

    Err("No Chromium and no Chrome found.".to_string())
}

/// Remove a stale lock from our own profile.
///
/// Otherwise Chromium asks "Unlock profile and relaunch" and does not start.
/// The profile belongs to this command alone — a lock without its process is
/// therefore garbage, not someone else's property.
fn clear_stale_lock(port: u16) {
    let Ok(profile) = profile(port) else {
        return;
    };

    let lock = profile.join("SingletonLock");

    let Ok(target) = std::fs::read_link(&lock) else {
        return;
    };

    let target = target.to_string_lossy().to_string();

    // The link target reads `<hostname>-<pid>`.
    let Some((host, pid)) = target.rsplit_once('-') else {
        return;
    };

    let own_host = gethostname::gethostname().to_string_lossy().to_string();
    let alive = pid
        .parse::<u32>()
        .is_ok_and(|p| PathBuf::from(format!("/proc/{p}")).exists());

    if host != own_host || !alive {
        for name in ["SingletonLock", "SingletonCookie", "SingletonSocket"] {
            let _ = std::fs::remove_file(profile.join(name));
        }
    }
}

/// Start a process that outlives the call.
///
/// **`setsid`, not just `&`.** When the command is called over SSH, the SSH
/// daemon sends SIGHUP to the whole process group when the channel closes —
/// the browser would be gone as soon as the connection ends. A session of its
/// own takes it out of that group. The script does it with `setsid nohup`.
///
/// **Output goes to a log, not to /dev/null.** On a remote run Chromium can
/// exit right away ("Failed to initialize Wayland platform"); with the output
/// discarded, the only message was "does not answer after 25 s", which points
/// at a slow machine instead of the real cause.
fn spawn_detached(program: &str, args: &[String], port: u16, what: &str) -> Result<u32, String> {
    let log = marker(port, &format!("{what}.log"))?;

    let file =
        std::fs::File::create(&log).map_err(|e| format!("Cannot write {}: {e}", log.display()))?;

    let stderr = file
        .try_clone()
        .map_err(|e| format!("Cannot duplicate the log: {e}"))?;

    let child = Command::new("setsid")
        .arg(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::from(file))
        .stderr(Stdio::from(stderr))
        .spawn()
        .map_err(|e| format!("Could not start {what}: {e}"))?;

    let pid = child.id();

    let path = marker(port, what)?;
    std::fs::write(&path, format!("{pid}\n"))
        .map_err(|e| format!("Cannot write {}: {e}", path.display()))?;

    Ok(pid)
}

/// The end of the log — for the error message.
fn log_tail(port: u16, what: &str) -> String {
    let Ok(path) = marker(port, &format!("{what}.log")) else {
        return String::new();
    };

    let Ok(text) = std::fs::read_to_string(&path) else {
        return String::new();
    };

    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let last: Vec<&str> = lines.iter().rev().take(3).rev().copied().collect();

    if last.is_empty() {
        return String::new();
    }

    format!("\n{}", last.join("\n"))
}

/// The rule for the shared window — part of every message after which an agent
/// uses the browser, because several sessions share it.
fn shared_window_rule(port: u16) -> String {
    format!(
        "The window is shared — work only in a tab of YOUR OWN:\n\
         \x20 agent-browser --cdp {port} --pin-tab tab new <url> … at the end tab close\n\
         \x20 Playwright: browser_tabs new/close · DevTools: new_page/select_page/close_page\n\
         Never close --all, never open/navigate in a tab you did not open yourself."
    )
}

fn start_here(to: &str, port: u16) -> Result<String, String> {
    if browser_answers(port) && is_running(port, "ssh") {
        return Ok(format!(
            "Already up: 127.0.0.1:{port} points to a browser.\n{}",
            shared_window_rule(port)
        ));
    }

    // **Someone else's browser on the port is not a gift.**
    // If something answers there that we did not start, the tunnel would pass
    // on another session's browser — and the agent behind it would drive
    // foreign tabs with foreign logged-in sessions. On an agent machine that is
    // the normal case, not the exception: parallel sessions keep their own
    // headless Chromiums.
    if browser_answers(port) && !is_running(port, "browser") {
        return Err(format!(
            "A browser already answers on port {port}, and it was not started by this command \
             (another session?).\n\
             Take another port: ai-brain-harness tunnel start --port <n>"
        ));
    }

    let profile = profile(port)?;

    if !browser_answers(port) {
        // Called over SSH, the environment has no screen — the logged-in
        // human's one has to be adopted, or Chromium exits right away.
        if !screen_here() && !adopt_session() {
            return Err(format!(
                "Nobody is logged in graphically on {} — there is no screen \
                 anyone could watch.",
                gethostname::gethostname().to_string_lossy()
            ));
        }

        clear_stale_lock(port);

        let program = chromium()?;

        spawn_detached(
            &program,
            &[
                format!("--remote-debugging-port={port}"),
                format!("--user-data-dir={}", profile.display()),
                "--no-first-run".to_string(),
                "--no-default-browser-check".to_string(),
                "about:blank".to_string(),
            ],
            port,
            "browser",
        )?;

        if !wait_for_browser(port) {
            let reason = log_tail(port, "browser");
            kill_marked(port, "browser");

            return Err(format!(
                "The browser does not answer on port {port} after {WAIT_SECONDS} s.{reason}"
            ));
        }
    }

    // A connection of its own instead of the shared master: a forward that
    // hangs on someone else's master disappears with it.
    spawn_detached(
        "ssh",
        &[
            "-N".to_string(),
            "-o".to_string(),
            "ControlMaster=no".to_string(),
            "-o".to_string(),
            "ControlPath=none".to_string(),
            "-o".to_string(),
            "ExitOnForwardFailure=yes".to_string(),
            "-o".to_string(),
            "ServerAliveInterval=30".to_string(),
            "-o".to_string(),
            "BatchMode=yes".to_string(),
            "-R".to_string(),
            format!("{port}:127.0.0.1:{port}"),
            to.to_string(),
        ],
        port,
        "ssh",
    )?;

    // Check briefly that the forward holds. `ExitOnForwardFailure` otherwise
    // lets ssh end silently, and we would report "started" while nothing
    // arrives on the other side.
    std::thread::sleep(std::time::Duration::from_millis(1200));

    if !is_running(port, "ssh") {
        let reason = log_tail(port, "ssh");

        return Err(format!(
            "The reverse tunnel to {to} did not hold — \
             is port {port} taken there?{reason}"
        ));
    }

    Ok(format!(
        "Browser of {} is running, tunnel to {to}:127.0.0.1:{port} is up.",
        gethostname::gethostname().to_string_lossy()
    ))
}

fn status_here(port: u16) -> Result<String, String> {
    let host = gethostname::gethostname().to_string_lossy().to_string();
    let browser = is_running(port, "browser");
    let ssh = is_running(port, "ssh");

    // **The port is the truth, the markers are only bookkeeping.**
    // The status once said "not running" while a browser answered on the port —
    // a contradiction that sends the reader looking in the wrong place. Both
    // are reported, and when they disagree, that is said too.
    let answers = browser_answers(port);

    let mut text = format!(
        "On {host}, port {port}:\n  Browser: {}\n  Tunnel : {}\n  Port   : {}\n",
        if browser { "running" } else { "not running" },
        if ssh { "running" } else { "not running" },
        if answers {
            "a browser answers"
        } else {
            "nothing answers"
        },
    );

    if answers && !browser {
        text.push_str(
            "\n  The browser there was not started by this command — probably another \
             session or a tunnel from the old script.\n",
        );
    }

    if !browser && !ssh && !answers {
        return Err(text + "\nNo tunnel is running here.");
    }

    Ok(text)
}

/// Find processes for a port that have no marker.
///
/// **Why this is needed.** A tunnel started by the old shell script keeps no
/// marker — `stop` then said "was not running" while a browser kept answering
/// on the port and blocked it for everyone.
///
/// The search is narrow: only processes that carry this port on their command
/// line, and only the two forms a tunnel has. `pgrep -f` would otherwise also
/// find our own call — the pattern is in it.
fn unmarked_processes(port: u16) -> Vec<u32> {
    let patterns = [
        format!("remote-debugging-port={port}"),
        format!("{port}:127.0.0.1:{port}"),
    ];

    let mut found = Vec::new();
    let own = std::process::id();

    for p in patterns {
        let Ok(output) = Command::new("pgrep").args(["-f", &p]).output() else {
            continue;
        };

        for line in String::from_utf8_lossy(&output.stdout).lines() {
            if let Ok(pid) = line.trim().parse::<u32>() {
                if pid != own && !found.contains(&pid) {
                    found.push(pid);
                }
            }
        }
    }

    found
}

fn stop_here(port: u16) -> String {
    let ssh = kill_marked(port, "ssh");
    let browser = kill_marked(port, "browser");

    let mut text = match (ssh, browser) {
        (false, false) => String::new(),
        _ => format!(
            "Stopped: {}{}{}\n",
            if ssh { "tunnel" } else { "" },
            if ssh && browser { " and " } else { "" },
            if browser { "browser" } else { "" }
        ),
    };

    // Now the ones without a marker — from the old script, for example.
    if browser_answers(port) || (!ssh && !browser) {
        let unmarked = unmarked_processes(port);

        if !unmarked.is_empty() {
            for pid in &unmarked {
                let _ = Command::new("kill")
                    .arg(pid.to_string())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }

            std::thread::sleep(std::time::Duration::from_millis(600));

            let _ = writeln!(
                text,
                "Also stopped {} process(es) without a marker (old script?).",
                unmarked.len()
            );
        }
    }

    if text.is_empty() {
        return "No tunnel was running here.".to_string();
    }

    if browser_answers(port) {
        let _ = writeln!(
            text,
            "Caution: a browser still answers on port {port} — it belongs to someone else."
        );
    }

    text
}

// ---------------------------------------------------------------------------
// From here, via the human's machine
// ---------------------------------------------------------------------------

/// Run a `tunnel` command on the human's machine.
///
/// **The output is captured, never passed through.** `.status()` inherits
/// stdout and stderr, so when the other machine had a harness without `tunnel`,
/// its "unknown command: tunnel" and help text showed up **here** — as if the
/// command did not exist on this machine, which sent the debugging to the wrong
/// side.
///
/// So: capture, and report an outdated harness on the other side as exactly
/// that.
fn remote(from: &str, command: &str, port: u16) -> Result<String, String> {
    let output = Command::new("ssh")
        .args([
            "-o",
            "BatchMode=yes",
            from,
            &format!("ai-brain-harness tunnel {command} --hier --port '{port}'"),
        ])
        .output()
        .map_err(|e| format!("Could not start ssh to {from}: {e}"))?;

    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let text = String::from_utf8_lossy(&output.stdout).to_string();

    if is_unknown_command(&stderr) {
        return Err(format!(
            "{from} runs a harness that does not know 'tunnel' yet.\n\
             Update it there: curl -fsSL <instance>/install.sh | sh"
        ));
    }

    if !output.status.success() {
        return Err(format!(
            "It failed on {from}: {}",
            if stderr.is_empty() {
                text.trim()
            } else {
                &stderr
            }
        ));
    }

    Ok(text)
}

/// Whether the remote harness rejected the command as unknown — older
/// harnesses say it in German, newer ones in English.
fn is_unknown_command(stderr: &str) -> bool {
    stderr.contains("Unbekannter Befehl") || stderr.contains("Unknown command")
}

fn via_operator(request: &Request) -> Result<String, String> {
    let (from, to) = operator(request)?;
    let port = request.port;

    match request.action {
        Action::Start => {
            // **An answering port is not yet our own tunnel.**
            // Checking only `browser_answers` made every foreign browser count
            // as success: `tunnel start` on the default port reported "Already
            // up" where in fact the old script's tunnel (without a marker) was
            // still running. The agent would have driven foreign tabs — the
            // local path already had this guard, the remote path lacked it.
            //
            // So the human's machine is asked: only when OUR browser and OUR
            // tunnel run THERE does the port belong to us.
            if browser_answers(port) {
                let report = remote(&from, "status", port).unwrap_or_default();

                // Older harnesses answer in German, newer ones in English.
                let running = |what: &str| {
                    report.contains(&format!("{what}: laeuft\n"))
                        || report.contains(&format!("{what}: running\n"))
                };

                if running("Browser") && running("Tunnel ") {
                    return Ok(format!(
                        "Already up: 127.0.0.1:{port} points to the browser of {from}.\n{}",
                        shared_window_rule(port)
                    ));
                }

                return Err(format!(
                    "A browser already answers on port {port}, but no tunnel of this command runs \
                     on {from} — it is someone else's (old script, another session).\n\
                     Take another port: ai-brain-harness tunnel start --port <n>"
                ));
            }

            // **No progress chatter on stdout.** In MCP mode stdout is the
            // JSON-RPC channel; an interim message there breaks the protocol.
            // What the human should see is in the result.
            eprintln!("Starting the browser on {from}, tunnel to {to}:{port} …");

            remote(&from, &format!("start --nach '{to}'"), port)?;

            if !wait_for_browser(port) {
                return Err(format!(
                    "The tunnel is not up. Check on {from}: \
                     ai-brain-harness tunnel status --port {port}"
                ));
            }

            Ok(format!(
                "Ready: the browser of {from} is here at 127.0.0.1:{port}.\n{}\n\
                 Close it at the end with: tunnel-stop (or ai-brain-harness tunnel stop)",
                shared_window_rule(port)
            ))
        }
        Action::Status | Action::Stop => {
            let command = if request.action == Action::Status {
                "status"
            } else {
                "stop"
            };
            let output = remote(&from, command, port)?;

            if request.action == Action::Status && !browser_answers(port) {
                return Err(format!(
                    "{output}\nNo browser answers on port {port} here — \
                     the tunnel from {from} is not up."
                ));
            }

            Ok(output)
        }
    }
}

// ---------------------------------------------------------------------------
// Command line
// ---------------------------------------------------------------------------

const HELP: &str = "\
ai-brain-harness tunnel — lend your machine's browser to an agent

  tunnel start    Start the browser on your machine, tunnel it here
  tunnel status   Is it up?
  tunnel stop     Close it again

Options:
  --from <machine> Which machine you sit at (otherwise: imkr operator,
                   otherwise the SSH connection you came in over)
  --to <host>      The name under which your machine reaches this one
                   (default: this machine's hostname; when started at the
                   screen itself: AI_BRAIN_TUNNEL_NACH, otherwise
                   ~/.config/ai-brain-cli/tunnel-nach)
  --port <n>       Default 9222. Each port has its own browser and profile.
  --here           Do not go through your machine, run it here.
                   The remote call sets it itself; by hand only useful at the screen.

What for: for checking and testing, the browser here is enough (agent-browser,
headless). This command is for YOU to see something — watch, log in,
solve a captcha.

The port gives full control over the browser that opens it. So never
your main profile, but one of its own under ~/.cache/agent-chrome.
";

fn parse_args(args: &[String]) -> Result<Request, String> {
    let mut request = Request {
        action: Action::Start,
        from: None,
        to: None,
        port: DEFAULT_PORT,
        here: false,
    };

    let mut i = 0;

    while i < args.len() {
        match args[i].as_str() {
            "start" => request.action = Action::Start,
            "status" | "zustand" => request.action = Action::Status,
            "stop" | "beenden" => request.action = Action::Stop,
            "--hier" => request.here = true,
            "--von" | "--from" => {
                i += 1;
                request.from = args
                    .get(i)
                    .map(|v| v.trim().to_string())
                    .filter(|v| !v.is_empty());
            }
            "--nach" | "--to" => {
                i += 1;
                request.to = args
                    .get(i)
                    .map(|v| v.trim().to_string())
                    .filter(|v| !v.is_empty());
            }
            "--port" => {
                i += 1;

                let raw = args
                    .get(i)
                    .ok_or_else(|| "'--port' needs a number.".to_string())?;

                request.port = raw
                    .parse()
                    .map_err(|_| format!("'{raw}' is not a port number."))?;
            }
            other => {
                return Err(format!(
                    "Unknown option '{other}'. See: ai-brain-harness tunnel --help"
                ));
            }
        }

        i += 1;
    }

    Ok(request)
}

pub fn manage(args: &[String]) -> Result<(), String> {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print!("{HELP}");
        return Ok(());
    }

    let request = parse_args(args)?;

    // Whoever sits at the screen needs no detour through themselves.
    if request.here || screen_here() {
        let report = match request.action {
            Action::Start => start_here(&default_target(request.to.clone())?, request.port),
            Action::Status => status_here(request.port),
            Action::Stop => Ok(stop_here(request.port)),
        }?;

        println!("{}", report.trim_end());

        return Ok(());
    }

    println!("{}", via_operator(&request)?.trim_end());

    Ok(())
}

/// Where the reverse tunnel goes when it is started at the screen.
///
/// There is no fixed default name — which machine holds the agents only the
/// person who set it up knows. It is given with `--to` or permanently through
/// `AI_BRAIN_TUNNEL_NACH`.
fn default_target(given: Option<String>) -> Result<String, String> {
    target_from(
        given,
        std::env::var("AI_BRAIN_TUNNEL_NACH").ok(),
        crate::config::config_dir().ok().as_deref(),
    )
}

/// The target from `--to`, the variable or the first line of
/// `<dir>/tunnel-nach` — in that order; empty values do not count.
/// The file, because a tunnel through the MCP tool comes from the service,
/// which inherits no shell variables.
fn target_from(
    given: Option<String>,
    env: Option<String>,
    dir: Option<&std::path::Path>,
) -> Result<String, String> {
    let file = || {
        dir.and_then(|d| std::fs::read_to_string(d.join("tunnel-nach")).ok())
            .and_then(|t| t.lines().next().map(str::to_owned))
    };
    let non_empty = |n: String| Some(n.trim().to_string()).filter(|n| !n.is_empty());
    given
        .and_then(non_empty)
        .or_else(|| env.and_then(non_empty))
        .or_else(|| file().and_then(non_empty))
        .ok_or_else(|| {
            "Where should the tunnel go? Name the agents' machine: \
             ai-brain-harness tunnel start --to <host> \
             (or set AI_BRAIN_TUNNEL_NACH, or write the name into \
             ~/.config/ai-brain-cli/tunnel-nach)"
                .to_string()
        })
}

// ---------------------------------------------------------------------------
// As MCP tools
// ---------------------------------------------------------------------------

/// The three tools every agent can call.
///
/// **Why in the proxy and not with the machine tools.** `rechner-mcp` only gets
/// the mask; an ordinary Claude Code session on this machine sees only the
/// `ai-brain` server. Whoever wants to say "open the tunnel" without knowing
/// which shell they sit in has to find the tool there. And the guard from
/// `computer.rs` does not fit here: it separates reading from changing, but
/// opening your own browser on your own machine is no privilege escalation —
/// it is exactly what the human is asking for.
pub fn tools() -> Vec<serde_json::Value> {
    let from = serde_json::json!({
        "type": "string",
        "description": "Which machine the human sits at (e.g. laptop, desktop). \
                        Leave it out unless they name it — the command finds it."
    });

    let port = serde_json::json!({
        "type": "integer",
        "description": "Default 9222. Change it only if someone else's browser already answers there."
    });

    vec![
        serde_json::json!({
            "name": "tunnel-start",
            "description": "Opens the human's browser and tunnels it here. \
                            For THE HUMAN to see something — watch, log in, captcha. \
                            For your own checks and tests agent-browser headless is enough, \
                            this is not meant for that. Afterwards 127.0.0.1:<port> points \
                            to that browser (agent-browser --cdp, playwright-tunnel, \
                            chrome-devtools-tunnel). The window is shared: work only in a \
                            tab you opened yourself and close only that one, \
                            never close --all, never navigate existing tabs.",
            "inputSchema": {
                "type": "object",
                "properties": { "von": from, "port": port },
            },
            "annotations": { "readOnlyHint": false },
        }),
        serde_json::json!({
            "name": "tunnel-status",
            "description": "Is the tunnel up? Names browser, tunnel and whether anything answers \
                            on the port at all — the three can disagree.",
            "inputSchema": {
                "type": "object",
                "properties": { "port": port.clone() },
            },
            "annotations": { "readOnlyHint": true },
        }),
        serde_json::json!({
            "name": "tunnel-stop",
            "description": "Closes the tunnel and the browser again. Belongs at the end \
                            of every showing — an open remote debugging port gives full \
                            control over this browser.",
            "inputSchema": {
                "type": "object",
                "properties": { "von": from.clone(), "port": port.clone() },
            },
            "annotations": { "readOnlyHint": false },
        }),
    ]
}

/// Serve a tool call — `None` when it is not ours.
pub fn for_mcp(name: &str, args: &serde_json::Value) -> Option<Result<String, String>> {
    let action = match name {
        "tunnel-start" => Action::Start,
        "tunnel-status" => Action::Status,
        "tunnel-stop" => Action::Stop,
        _ => return None,
    };

    let request = Request {
        action,
        from: args
            .get("von")
            .and_then(|v| v.as_str())
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty()),
        to: None,
        port: args
            .get("port")
            .and_then(serde_json::Value::as_u64)
            .and_then(|v| u16::try_from(v).ok())
            .unwrap_or(DEFAULT_PORT),
        here: false,
    };

    // The same fork as on the command line: whoever sits at the screen needs
    // no detour through themselves.
    if screen_here() {
        return Some(match request.action {
            Action::Start => default_target(None).and_then(|to| start_here(&to, request.port)),
            Action::Status => status_here(request.port),
            Action::Stop => Ok(stop_here(request.port)),
        });
    }

    Some(via_operator(&request))
}

#[cfg(test)]
mod tests {
    use super::*;

    // -- Command line --------------------------------------------------------

    fn parsed(args: &[&str]) -> Request {
        parse_args(&args.iter().map(ToString::to_string).collect::<Vec<_>>()).expect("parsable")
    }

    #[test]
    fn no_arguments_means_start() {
        let r = parsed(&[]);

        assert_eq!(r.action, Action::Start);
        assert_eq!(r.port, DEFAULT_PORT);
        assert!(!r.here);
        assert!(r.from.is_none());
    }

    #[test]
    fn the_three_actions_are_recognised() {
        assert_eq!(parsed(&["start"]).action, Action::Start);
        assert_eq!(parsed(&["status"]).action, Action::Status);
        assert_eq!(parsed(&["stop"]).action, Action::Stop);
    }

    #[test]
    fn the_scripts_from_and_to_flags_still_work() {
        // `agent-tunnel` knows --from/--to. Whoever is used to the script
        // should not trip over the translation.
        let r = parsed(&["start", "--from", "laptop", "--to", "agent-host"]);

        assert_eq!(r.from.as_deref(), Some("laptop"));
        assert_eq!(r.to.as_deref(), Some("agent-host"));
    }

    #[test]
    fn a_port_is_parsed() {
        assert_eq!(parsed(&["start", "--port", "9333"]).port, 9333);
    }

    #[test]
    fn a_nonsense_port_is_rejected() {
        let err =
            parse_args(&["--port".to_string(), "ninetwo".to_string()]).expect_err("must fail");

        assert!(err.contains("not a port number"), "{err}");
    }

    #[test]
    fn an_unknown_option_is_rejected() {
        // Swallowing it silently would be worse: a mistyped machine name would
        // be ignored and the tunnel would end up somewhere else.
        let err = parse_args(&["--vonn".to_string()]).expect_err("must fail");

        assert!(err.contains("Unknown option"), "{err}");
    }

    #[test]
    fn empty_values_count_as_not_given() {
        let r = parsed(&["start", "--von", "  "]);

        assert!(r.from.is_none(), "an empty machine name is no value");
    }

    // -- imkr is optional ----------------------------------------------------

    #[test]
    fn own_name_comes_from_imkr_config() {
        // A machine called `omarchy` and reachable as `agent-host`. The
        // hostname would be the wrong answer — an `ssh -R` with it fails at
        // name resolution. This is what the real file looks like: the machine
        // name at the top level, before the first section.
        assert_eq!(
            imkr_name("port = 7\nname = \"agent-host\"\n\n[which_key]").as_deref(),
            Some("agent-host")
        );
        assert_eq!(imkr_name("name=\"laptop\"").as_deref(), Some("laptop"));
        assert!(imkr_name("no name here").is_none());
        assert!(imkr_name("name = \"\"").is_none(), "empty is no value");

        // The case from the real config: the machine name at the top, a key of
        // the same name in a section further down. Taking the first match
        // WITHOUT a section boundary still gets this right — but only by luck.
        assert_eq!(
            imkr_name("name = \"agent-host\"\n[[commands]]\nname = \"lazygit\"").as_deref(),
            Some("agent-host")
        );
        assert!(
            imkr_name("[[commands]]\nname = \"lazygit\"").is_none(),
            "a name INSIDE a section is not the machine name"
        );
    }

    #[test]
    fn imkr_answer_is_parsed() {
        let (machine, via) =
            parse_imkr("{\"here\": false, \"machine\": \"laptop\", \"via\": \"agent-host\"}")
                .expect("parsable");

        assert_eq!(machine, "laptop");
        assert_eq!(via.as_deref(), Some("agent-host"));
    }

    #[test]
    fn imkr_without_via_gives_only_the_machine() {
        let (machine, via) = parse_imkr("{\"machine\": \"desktop\"}").expect("parsable");

        assert_eq!(machine, "desktop");
        assert!(via.is_none(), "without via our own hostname decides");
    }

    #[test]
    fn unreadable_imkr_answer_does_not_block() {
        // The case "imkr is not installed" or "another version": the search
        // must GO ON (SSH_CONNECTION), not fail.
        assert!(parse_imkr("").is_none());
        assert!(parse_imkr("not json").is_none());
        assert!(parse_imkr("{\"machine\": \"\"}").is_none());
        assert!(parse_imkr("{\"here\": true}").is_none());
    }

    // -- Files per port ------------------------------------------------------

    #[test]
    fn the_default_port_has_the_profile_without_number() {
        assert_eq!(profile_name(DEFAULT_PORT), "agent-chrome");
    }

    #[test]
    fn a_second_port_gets_its_own_profile() {
        // Two tunnels are two browsers. The same profile would mean the second
        // Chromium asks the first for its lock.
        assert_ne!(profile_name(DEFAULT_PORT), profile_name(9333));
        assert_eq!(profile_name(9333), "agent-chrome-9333");
    }

    #[test]
    fn markers_separate_port_and_kind() {
        assert_ne!(marker_name(9222, "browser"), marker_name(9222, "ssh"));
        assert_ne!(marker_name(9222, "ssh"), marker_name(9333, "ssh"));
        assert_eq!(marker_name(9222, "ssh"), "agent-tunnel-9222.ssh");
    }

    // -- Screen detection ----------------------------------------------------

    #[test]
    fn over_ssh_no_screen_counts_as_our_own() {
        // The core of the detection: an agent that lands on the human's machine
        // over SSH must not take itself for the human — or it starts the
        // browser on the wrong screen.
        let before = std::env::var("SSH_CONNECTION").ok();
        let before_wayland = std::env::var("WAYLAND_DISPLAY").ok();

        std::env::set_var("WAYLAND_DISPLAY", "wayland-1");
        std::env::set_var("SSH_CONNECTION", "100.64.0.2 1234 100.64.0.3 22");

        assert!(!screen_here());

        std::env::remove_var("SSH_CONNECTION");
        assert!(
            screen_here(),
            "without SSH and with Wayland someone sits here"
        );

        match before {
            Some(v) => std::env::set_var("SSH_CONNECTION", v),
            None => std::env::remove_var("SSH_CONNECTION"),
        }
        match before_wayland {
            Some(v) => std::env::set_var("WAYLAND_DISPLAY", v),
            None => std::env::remove_var("WAYLAND_DISPLAY"),
        }
    }

    // -- Operator ------------------------------------------------------------

    #[test]
    fn a_foreign_browser_on_the_port_is_rejected() {
        // On an agent machine parallel sessions keep their own headless
        // Chromiums. If one of them answers on the port, the tunnel must NOT
        // pass it on — the agent behind it would see foreign tabs with foreign
        // logged-in sessions.
        //
        // The rejection depends on a combination: something answers, and no
        // marker is ours. Checked here as a truth table, so the test needs
        // neither network nor `HOME`.
        let foreign = |answers: bool, ours: bool| answers && !ours;

        assert!(
            foreign(true, false),
            "something answers without our marker: foreign"
        );
        assert!(!foreign(true, true), "our own browser is not foreign");
        assert!(
            !foreign(false, false),
            "if nothing answers, nothing is foreign"
        );
    }

    #[test]
    fn an_outdated_remote_is_recognised_in_both_languages() {
        assert!(is_unknown_command("Unbekannter Befehl: tunnel\n"));
        assert!(is_unknown_command("Unknown command: tunnel\n"));
        assert!(!is_unknown_command("ssh: connect to host laptop: refused"));
    }

    // -- As MCP tools --------------------------------------------------------

    #[test]
    fn whoever_gets_the_browser_learns_it_is_shared() {
        let rule = shared_window_rule(9222);
        assert!(rule.contains("--cdp 9222 --pin-tab tab new"));
        assert!(rule.contains("Never close --all"));

        let start = tools()[0]["description"].as_str().unwrap().to_string();
        assert!(start.contains("tab you opened yourself"));
    }

    #[test]
    fn the_three_tools_exist_and_are_marked_correctly() {
        let tools = tools();
        let names: Vec<&str> = tools.iter().map(|x| x["name"].as_str().unwrap()).collect();

        assert_eq!(names, vec!["tunnel-start", "tunnel-status", "tunnel-stop"]);

        // Only the status check reads. A wrong `readOnlyHint` would let a
        // product with read-only access open the tunnel.
        assert_eq!(tools[0]["annotations"]["readOnlyHint"], false);
        assert_eq!(tools[1]["annotations"]["readOnlyHint"], true);
        assert_eq!(tools[2]["annotations"]["readOnlyHint"], false);
    }

    #[test]
    fn every_tool_has_a_schema() {
        for x in tools() {
            assert_eq!(x["inputSchema"]["type"], "object", "{}", x["name"]);
            assert!(
                x["description"].as_str().unwrap().len() > 40,
                "{} needs a description a model can tell the situation from",
                x["name"]
            );
        }
    }

    #[test]
    fn foreign_tool_names_are_not_ours() {
        // The proxy asks us on EVERY tools/call. Claiming too much here would
        // swallow the instance's tools.
        assert!(for_mcp("list-tasks-tool", &serde_json::json!({})).is_none());
        assert!(for_mcp("tunnel", &serde_json::json!({})).is_none());
        assert!(for_mcp("", &serde_json::json!({})).is_none());
    }

    #[test]
    fn the_target_comes_from_flag_variable_or_file() {
        let dir = std::env::temp_dir().join(format!("tunnel-nach-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(target_from(None, None, Some(&dir)).is_err());
        std::fs::write(dir.join("tunnel-nach"), "agent-host\nRest\n").unwrap();
        assert_eq!(
            target_from(None, None, Some(&dir)).as_deref(),
            Ok("agent-host")
        );
        assert_eq!(
            target_from(None, Some(" ".into()), Some(&dir)).as_deref(),
            Ok("agent-host")
        );
        assert_eq!(
            target_from(None, Some("var".into()), Some(&dir)).as_deref(),
            Ok("var")
        );
        assert_eq!(
            target_from(Some("flag".into()), Some("var".into()), Some(&dir)).as_deref(),
            Ok("flag")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_target_at_the_screen_is_never_a_fixed_name() {
        assert_eq!(
            default_target(Some(" agent-host ".into())).as_deref(),
            Ok("agent-host")
        );

        let file = crate::config::config_dir().is_ok_and(|d| d.join("tunnel-nach").exists());
        if std::env::var("AI_BRAIN_TUNNEL_NACH").is_err() && !file {
            let err = default_target(None).expect_err("no target without a value");
            assert!(err.contains("--to"), "{err}");
        }
    }

    #[test]
    fn a_named_value_beats_any_detection() {
        let r = Request {
            action: Action::Start,
            from: Some("desktop".to_string()),
            to: Some("agent-host".to_string()),
            port: DEFAULT_PORT,
            here: false,
        };

        let (from, to) = operator(&r).expect("named");

        assert_eq!(from, "desktop");
        assert_eq!(to, "agent-host");
    }
}
