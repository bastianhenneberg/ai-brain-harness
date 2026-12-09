//! The run register.
//!
//! Several agent runs at the same time on one machine — and one place that
//! tells which are running, what they are doing and what they have done.
//!
//! **Files, not a database.** A run is a folder with `lauf.json` and
//! `protokoll.txt`. That keeps the CLI at few dependencies; pulling in SQLite
//! for this would be a bad trade. The list is built by reading the folders —
//! with a two-digit number of parallel runs that is not measurable.
//!
//! **The id is `<seconds>-<process>`, not "highest + 1".** Several runs start
//! at once, and "highest number plus one" is then a race: two processes read
//! the same number and write into the same folder.
//!
//! Seconds plus process id alone are not enough either: if **one** process
//! starts two runs in the same second, the ids are identical and the second
//! overwrites the first. So the file system arbitrates — the folder is
//! claimed with `create_dir`, which fails if it exists, and on a collision a
//! suffix counts up. That is atomic and holds across processes too.
//!
//! **How a vanished run is recognised: by its heartbeat, not by its
//! process.** Asking `kill -0` needs either another dependency or `/proc`,
//! which macOS does not have. Instead the supervisor stamps
//! `last_seen`; if the stamp stops moving, it is gone. That also covers
//! the case a process query misses: the process lives but does nothing
//! anymore.

use ai_brain_plattform::now;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// How long a heartbeat may be missing before a run counts as vanished.
/// Generous on purpose: an agent hanging on a tool call for a minute is not
/// dead. Wrongly reporting "vanished" would be worse than reporting a minute
/// later.
const HEARTBEAT_TOLERANCE: u64 = 180;

/// After how many days a finished run and its log are removed. Running runs
/// are never affected, however old.
const RETENTION_DAYS: u64 = 14;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RunState {
    /// Working.
    #[serde(rename = "laeuft")]
    Running,
    /// Waiting for an answer — a question from the agent.
    #[serde(rename = "wartet")]
    Waiting,
    /// Done, without error.
    #[serde(rename = "fertig")]
    Done,
    /// Cancelled, crashed or vanished. `reason` says which.
    #[serde(rename = "fehler")]
    Failed,
}

impl RunState {
    pub fn symbol(self) -> &'static str {
        match self {
            RunState::Running => "●",
            RunState::Waiting => "?",
            RunState::Done => "✓",
            RunState::Failed => "✗",
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            RunState::Running => "running",
            RunState::Waiting => "waiting",
            RunState::Done => "done",
            RunState::Failed => "failed",
        }
    }

    pub fn is_finished(self) -> bool {
        matches!(self, RunState::Done | RunState::Failed)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Run {
    pub id: String,
    #[serde(rename = "zustand")]
    pub state: RunState,

    /// What was started — for display and for finding it again.
    #[serde(rename = "modell")]
    pub model: String,
    #[serde(rename = "verzeichnis")]
    pub directory: String,
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "projekt")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "auftrag")]
    pub job: Option<String>,

    /// The supervised process. For `stop`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,

    /// Address of the imkr pane, if the run lives there. Kept here so `logs`
    /// and `stop` can serve both ways without guessing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane: Option<String>,

    /// Has imkr ever seen this pane working?
    ///
    /// Claude Code first asks for trust in an unknown directory. The pane
    /// then hangs on a dialog, imkr reports `done` — and that would become
    /// `fertig` although nothing ever ran. A silent false result, and the
    /// worst kind: it looks like success.
    ///
    /// So `ruht` only counts as "done" if it was `arbeitet` before.
    #[serde(default, rename = "jemals_gearbeitet")]
    pub ever_worked: bool,

    /// Id of the conversation this run can be continued with
    /// (`agent --sitzung <id>`). For Claude a given UUID, for codex empty —
    /// there the tool assigns it itself.
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "sitzung")]
    pub session: Option<String>,

    #[serde(rename = "gestartet")]
    pub started: u64,
    #[serde(rename = "zuletzt_gesehen")]
    pub last_seen: u64,
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "beendet")]
    pub ended: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "grund")]
    pub reason: Option<String>,
}

impl Run {
    /// Run time in seconds — until the end, or until now.
    pub fn duration(&self) -> u64 {
        self.ended
            .unwrap_or_else(|| now().unsigned_abs())
            .saturating_sub(self.started)
    }
}

/// What is known when a run is created. The register sets everything else.
#[derive(Debug, Clone, Default)]
pub struct NewRun {
    pub model: String,
    pub directory: String,
    pub project: Option<String>,
    pub task: Option<u64>,
    pub job: Option<String>,
    pub pid: Option<u32>,
    pub pane: Option<String>,
}

/// Where the runs live.
///
/// State does not belong in the config folder: that one is backed up and
/// moves along on a rename (see `config::adopt_old_store`). Logs of
/// running agents have no business there — hence `XDG_STATE_HOME`, and
/// `%LOCALAPPDATA%` on Windows.
pub fn root() -> Result<PathBuf, String> {
    if let Some(state) = std::env::var_os("XDG_STATE_HOME") {
        return Ok(PathBuf::from(state).join("ai-brain-cli").join("laeufe"));
    }

    if cfg!(windows) {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            return Ok(PathBuf::from(local).join("ai-brain-cli").join("laeufe"));
        }
    }

    Ok(crate::config::home_dir()?
        .join(".local")
        .join("state")
        .join("ai-brain-cli")
        .join("laeufe"))
}

fn run_dir(id: &str) -> Result<PathBuf, String> {
    // No id with path separators or `..` — otherwise `logs ../../x` would be
    // a way to print arbitrary files. The ids come from our own assignment,
    // but they come back over the command line.
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err(format!("\"{id}\" is not a valid run id."));
    }

    Ok(root()?.join(id))
}

pub fn log_path(id: &str) -> Result<PathBuf, String> {
    Ok(run_dir(id)?.join("protokoll.txt"))
}

fn run_file(id: &str) -> Result<PathBuf, String> {
    Ok(run_dir(id)?.join("lauf.json"))
}

pub fn create(new: NewRun) -> Result<Run, String> {
    let now = now().unsigned_abs();
    let (id, _dir) = claim_id(now)?;

    let run = Run {
        id: id.clone(),
        state: RunState::Running,
        model: new.model,
        directory: new.directory,
        project: new.project,
        task: new.task,
        job: new.job,
        pid: new.pid,
        pane: new.pane,
        started: now,
        last_seen: now,
        ended: None,
        exit_code: None,
        reason: None,
        ever_worked: false,
        session: None,
    };

    write(&run)?;

    Ok(run)
}

/// Claims a free id by creating its folder.
///
/// `create_dir` fails if the folder exists — so the claim is atomic, without
/// a lock file and without coordination between processes. On a collision a
/// suffix counts up: `1760440000-12345`, then `-2`, `-3`.
fn claim_id(now: u64) -> Result<(String, PathBuf), String> {
    let root = root()?;
    fs::create_dir_all(&root).map_err(|e| format!("cannot create {}: {e}", root.display()))?;

    let base = format!("{now}-{}", std::process::id());

    for attempt in 1..=1000 {
        let id = if attempt == 1 {
            base.clone()
        } else {
            format!("{base}-{attempt}")
        };

        let dir = run_dir(&id)?;

        match fs::create_dir(&dir) {
            Ok(()) => return Ok((id, dir)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("cannot create {}: {e}", dir.display())),
        }
    }

    Err("No free run id found in this second.".to_string())
}

pub fn write(run: &Run) -> Result<(), String> {
    let path = run_file(&run.id)?;
    let json = serde_json::to_string_pretty(run).map_err(|e| format!("{e}"))?;

    fs::write(&path, json).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

pub fn read(id: &str) -> Result<Run, String> {
    let path = run_file(id)?;
    let raw = fs::read_to_string(&path).map_err(|_| format!("There is no run \"{id}\" here."))?;

    serde_json::from_str(&raw).map_err(|e| format!("{} is damaged: {e}", path.display()))
}

/// Record the child process id afterwards.
///
/// It does not exist yet at creation: the run is registered BEFORE anything
/// starts — otherwise a crash in between would stay invisible.
pub fn set_pid(id: &str, pid: u32) -> Result<(), String> {
    let mut run = read(id)?;
    run.pid = Some(pid);
    run.last_seen = now().unsigned_abs();

    write(&run)
}

/// The supervisor's sign of life. Without it a run counts as vanished after
/// `HEARTBEAT_TOLERANCE`. Callers: `agent` and `chat`.
pub fn heartbeat(id: &str) -> Result<(), String> {
    let mut run = read(id)?;
    run.last_seen = now().unsigned_abs();
    write(&run)
}

pub fn set_state(id: &str, state: RunState) -> Result<(), String> {
    let mut run = read(id)?;
    run.state = state;
    run.last_seen = now().unsigned_abs();

    if state.is_finished() && run.ended.is_none() {
        run.ended = Some(now().unsigned_abs());
    }

    write(&run)
}

pub fn finish(id: &str, exit_code: Option<i32>, reason: Option<String>) -> Result<(), String> {
    let mut run = read(id)?;
    let now = now().unsigned_abs();

    run.state = if exit_code == Some(0) {
        RunState::Done
    } else {
        RunState::Failed
    };
    run.exit_code = exit_code;
    run.reason = reason;
    run.ended = Some(now);
    run.last_seen = now;

    write(&run)
}

/// All runs on this machine, newest first.
///
/// Cleans up two things along the way, and does so **by writing**: vanished
/// runs are set to `fehler`, finished runs that are too old are deleted. A
/// read command that writes is deliberate — if the list only derived the
/// state for display, the file would say "laeuft" forever, and every other
/// reader (the imkr plugin, AI Brain) would have to rebuild the same
/// derivation. A state only one path knows is not a state.
pub fn list() -> Result<Vec<Run>, String> {
    let root = root()?;

    if !root.exists() {
        return Ok(Vec::new());
    }

    let entries =
        fs::read_dir(&root).map_err(|e| format!("cannot read {}: {e}", root.display()))?;

    let now = now().unsigned_abs();
    let mut runs = Vec::new();

    for entry in entries.flatten() {
        let path = entry.path();

        if !path.is_dir() {
            continue;
        }

        let Some(id) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };

        let Ok(mut run) = read(id) else {
            continue;
        };

        if !run.state.is_finished() {
            // A run in an imkr pane has no supervisor, so no heartbeat
            // either. If the vanished rule applied here, every pane run
            // would be "fehler" after three minutes although it is working.
            // So we ask the one who knows.
            if let Some(address) = run.pane.clone() {
                let (state, reason) =
                    from_pane_state(crate::imkr::state(&address), run.ever_worked, &address);

                if state == RunState::Running {
                    run.ever_worked = true;
                }

                if state.is_finished() && run.ended.is_none() {
                    run.ended = Some(now);
                }

                run.state = state;
                run.reason = reason;

                run.last_seen = now;
                let _ = write(&run);
            } else if now.saturating_sub(run.last_seen) > HEARTBEAT_TOLERANCE {
                run.state = RunState::Failed;
                run.ended = Some(run.last_seen);
                run.reason = Some(format!(
                    "Supervisor gone — no sign of life for {} s",
                    now.saturating_sub(run.last_seen)
                ));
                let _ = write(&run);
            }
        }

        let too_old = run
            .ended
            .is_some_and(|b| now.saturating_sub(b) > RETENTION_DAYS * 86_400);

        if run.state.is_finished() && too_old {
            let _ = fs::remove_dir_all(&path);
            continue;
        }

        runs.push(run);
    }

    // Newest first: descending, hence Reverse instead of sort_by_key alone.
    runs.sort_by_key(|l| std::cmp::Reverse(l.started));

    Ok(runs)
}

/// Translates the pane state into a run state.
///
/// A pure function so the **rule** can be tested without a running imkr —
/// and the rule is the point: `ruht` only means "done" if the pane worked
/// before.
///
/// Claude Code first asks for trust in an unknown directory. The pane hangs
/// on that dialog, imkr reports `done`, and the register would say `fertig`
/// — a silent false result, and the worst of all, because it looks like
/// success.
pub fn from_pane_state(
    pane: crate::imkr::PaneState,
    ever_worked: bool,
    address: &str,
) -> (RunState, Option<String>) {
    use crate::imkr::PaneState;

    match pane {
        PaneState::Working => (RunState::Running, None),
        PaneState::Waiting => (RunState::Waiting, None),
        PaneState::Idle if ever_worked => (RunState::Done, None),
        PaneState::Idle => (
            RunState::Waiting,
            Some(format!(
                "Pane {address} never worked — check whether something is asking there: imkr read {address}"
            )),
        ),
        PaneState::Gone => (
            RunState::Failed,
            Some(format!("Pane {address} no longer exists")),
        ),
    }
}

/// Ends the process of a run.
///
/// Through `kill` or `taskkill` instead of a library: the CLI gets by with
/// few dependencies, and one call per `stop` is not worth another one.
/// TERM first, not KILL — an agent should still be able to close its session.
pub fn terminate(id: &str) -> Result<String, String> {
    let run = read(id)?;

    if run.state.is_finished() {
        return Ok(format!(
            "Run {id} is already {} — nothing to stop.",
            run.state.word()
        ));
    }

    let Some(pid) = run.pid else {
        // No known process (say, a run in an imkr pane): set the state and
        // say so honestly instead of reporting success.
        set_state(id, RunState::Failed)?;

        return Ok(format!(
            "Run {id} has no known process{} — marked as failed, you have to stop it there.",
            run.pane.map_or_default(|p| format!(" (it is in pane {p})"))
        ));
    };

    let outcome = if cfg!(windows) {
        std::process::Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T"])
            .output()
    } else {
        std::process::Command::new("kill")
            .args(["-TERM", &pid.to_string()])
            .output()
    };

    match outcome {
        Ok(a) if a.status.success() => {
            finish(id, None, Some("stopped by hand".to_string()))?;
            Ok(format!("Run {id} (process {pid}) stopped."))
        }
        Ok(a) => {
            // The process was already gone. Not a failure — the result is
            // exactly the one wanted, so record it that way.
            finish(id, None, Some("process had already ended".to_string()))?;
            Ok(format!(
                "Process {pid} no longer existed ({}) — run {id} marked as ended.",
                String::from_utf8_lossy(&a.stderr).trim()
            ))
        }
        Err(e) => Err(format!("could not stop process {pid}: {e}")),
    }
}

/// `agents` — what is running here.
pub fn show(args: &[String]) -> Result<(), String> {
    let runs = list()?;

    if args.iter().any(|a| a == "--json") {
        let json = serde_json::to_string_pretty(&runs).map_err(|e| format!("{e}"))?;
        println!("{json}");

        return Ok(());
    }

    if runs.is_empty() {
        println!("No runs on this machine.");
        println!();
        println!("Start one:  ai-brain-harness agent --project <slug> \"<instruction>\"");

        return Ok(());
    }

    for run in &runs {
        let target = run
            .task
            .map(|t| format!("#{t}"))
            .or_else(|| run.project.clone())
            .unwrap_or_else(|| "—".to_string());

        println!(
            "{} {:<9} {:<18} {:<10} {:<8} {}",
            run.state.symbol(),
            run.state.word(),
            run.id,
            run.model,
            target,
            readable_duration(run.duration())
        );

        if let Some(reason) = &run.reason {
            println!("              {reason}");
        }
    }

    Ok(())
}

/// `logs <id>` — what a run has written.
pub fn show_log(args: &[String]) -> Result<(), String> {
    let Some(id) = args.first() else {
        return Err("Which run? `ai-brain-harness logs <id>` (list: `agents`)".to_string());
    };

    let run = read(id)?;
    let path = log_path(id)?;

    let lines: usize = args
        .windows(2)
        .find(|f| f[0] == "--zeilen")
        .and_then(|f| f[1].parse().ok())
        .unwrap_or(200);

    println!(
        "{} {} · {} · {} · {}",
        run.state.symbol(),
        run.id,
        run.model,
        run.directory,
        readable_duration(run.duration())
    );

    if let Some(instruction) = &run.job {
        println!("Instruction: {instruction}");
    }

    if let Some(session) = &run.session {
        println!(
            "Session: {session}   (continue with: ai-brain-harness agent --session {session} \"…\")"
        );
    }

    println!();

    // A pane run writes no log — its screen IS the log.
    if let Some(address) = &run.pane {
        println!("Pane: {address}");
        println!();

        match crate::imkr::screen(address, lines) {
            Ok(content) => print!("{content}"),
            Err(e) => println!("(cannot read the screen: {e})"),
        }

        return Ok(());
    }

    match fs::read_to_string(&path) {
        Ok(content) => {
            let all: Vec<&str> = content.lines().collect();
            let skipped = all.len().saturating_sub(lines);

            if skipped > 0 {
                let word = if skipped == 1 { "line" } else { "lines" };
                println!(
                    "… {skipped} earlier {word} left out — all of it with `--lines {}`",
                    all.len()
                );
            }

            for line in &all[skipped..] {
                println!("{line}");
            }
        }
        Err(_) => println!("(no log yet)"),
    }

    Ok(())
}

/// `stop <id>`
pub fn stop(args: &[String]) -> Result<(), String> {
    let Some(id) = args.first() else {
        return Err("Which run? `ai-brain-harness stop <id>` (list: `agents`)".to_string());
    };

    println!("{}", terminate(id)?);

    Ok(())
}

fn readable_duration(seconds: u64) -> String {
    match seconds {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m", s / 60),
        s => format!("{}h{:02}", s / 3600, (s % 3600) / 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As in `config`: ONE test, because everything here hangs on
    /// `XDG_STATE_HOME` and Rust runs tests concurrently. Separate tests would
    /// pull the variable away from each other.
    #[test]
    fn runs_keep_state_and_detect_vanished_runs() {
        let backup = std::env::var_os("XDG_STATE_HOME");
        let sandbox =
            std::env::temp_dir().join(format!("ai-brain-harness-register-{}", std::process::id()));
        let _ = fs::remove_dir_all(&sandbox);
        std::env::set_var("XDG_STATE_HOME", &sandbox);

        // An empty register is not an error.
        assert!(list().unwrap().is_empty());

        a_state_survives_and_a_silent_run_fails();
        let (second, third) = finishing_decides_done_or_failed();
        old_finished_runs_vanish_running_ones_never(&second, &third);
        two_runs_in_one_second_get_two_ids();
        an_idle_pane_is_done_only_after_work();

        // Path injection through the id must fail, not read.
        assert!(read("../../etc/passwd").is_err());
        assert!(read("").is_err());

        let _ = fs::remove_dir_all(&sandbox);
        match backup {
            Some(v) => std::env::set_var("XDG_STATE_HOME", v),
            None => std::env::remove_var("XDG_STATE_HOME"),
        }
    }

    fn new_run(model: &str) -> Run {
        create(NewRun {
            model: model.to_string(),
            directory: "/tmp".to_string(),
            ..Default::default()
        })
        .unwrap()
    }

    fn a_state_survives_and_a_silent_run_fails() {
        let run = create(NewRun {
            model: "claude".to_string(),
            directory: "/tmp".to_string(),
            project: Some("ai-brain".to_string()),
            task: Some(7665),
            pid: Some(std::process::id()),
            ..Default::default()
        })
        .unwrap();

        assert_eq!(run.state, RunState::Running);
        assert_eq!(list().unwrap().len(), 1);

        // A state change survives writing.
        set_state(&run.id, RunState::Waiting).unwrap();
        assert_eq!(read(&run.id).unwrap().state, RunState::Waiting);

        // A run without a sign of life counts as vanished — and the list
        // writes that into the file instead of only showing it.
        let mut stale = read(&run.id).unwrap();
        stale.last_seen = now().unsigned_abs() - (HEARTBEAT_TOLERANCE + 10);
        write(&stale).unwrap();

        let after_list = &list().unwrap()[0];
        assert_eq!(after_list.state, RunState::Failed);
        assert!(after_list
            .reason
            .as_deref()
            .unwrap()
            .contains("Supervisor gone"));
        assert_eq!(
            read(&run.id).unwrap().state,
            RunState::Failed,
            "the result must be in the file, not only in the display"
        );

        // A heartbeat does not bring a run back — finished stays finished,
        // otherwise a zombie would show up as "laeuft" again.
        heartbeat(&run.id).unwrap();
        assert_eq!(read(&run.id).unwrap().state, RunState::Failed);
    }

    /// Finishing with exit code 0 means done, anything else failed.
    fn finishing_decides_done_or_failed() -> (Run, Run) {
        let second = new_run("codex");
        finish(&second.id, Some(0), None).unwrap();
        assert_eq!(read(&second.id).unwrap().state, RunState::Done);

        let third = new_run("codex");
        finish(&third.id, Some(2), Some("Zeitgrenze".to_string())).unwrap();
        assert_eq!(read(&third.id).unwrap().state, RunState::Failed);

        (second, third)
    }

    /// Finished runs that are too old disappear, running ones NEVER.
    fn old_finished_runs_vanish_running_ones_never(second: &Run, third: &Run) {
        let mut ancient = read(&second.id).unwrap();
        ancient.ended = Some(now().unsigned_abs() - (RETENTION_DAYS * 86_400 + 60));
        write(&ancient).unwrap();

        let mut ancient_but_running = read(&third.id).unwrap();
        ancient_but_running.state = RunState::Running;
        ancient_but_running.ended = None;
        ancient_but_running.started = now().unsigned_abs() - (RETENTION_DAYS * 86_400 + 60);
        ancient_but_running.last_seen = now().unsigned_abs();
        write(&ancient_but_running).unwrap();

        let ids: Vec<String> = list().unwrap().into_iter().map(|l| l.id).collect();
        assert!(
            !ids.contains(&second.id),
            "an old finished run must be gone"
        );
        assert!(
            ids.contains(&third.id),
            "a running run must never vanish because of its age"
        );
    }

    /// Two runs in the SAME second from the SAME process need different
    /// ids. Otherwise the second overwrites the first — which showed up
    /// because the steps above create three runs in a row and the oldest
    /// did not disappear.
    fn two_runs_in_one_second_get_two_ids() {
        let a = new_run("claude");
        let b = new_run("claude");

        assert_ne!(a.id, b.id, "two runs in one second need two ids");
        assert!(read(&a.id).is_ok(), "the first run must not be overwritten");
        assert!(read(&b.id).is_ok());
    }

    /// The rule for pane runs: `ruht` only means done if there was work
    /// before. Otherwise the pane hung on a dialog and the register
    /// reported a success that never happened.
    fn an_idle_pane_is_done_only_after_work() {
        use crate::imkr::PaneState;

        assert_eq!(
            from_pane_state(PaneState::Idle, true, "s/1").0,
            RunState::Done
        );

        let (state, reason) = from_pane_state(PaneState::Idle, false, "s/1");
        assert_eq!(
            state,
            RunState::Waiting,
            "without prior work `ruht` must not count as done"
        );
        assert!(reason.unwrap().contains("never worked"));

        assert_eq!(
            from_pane_state(PaneState::Working, false, "s/1").0,
            RunState::Running
        );
        assert_eq!(
            from_pane_state(PaneState::Waiting, true, "s/1").0,
            RunState::Waiting
        );

        let (state, reason) = from_pane_state(PaneState::Gone, true, "s/1");
        assert_eq!(state, RunState::Failed);
        assert!(reason.unwrap().contains("no longer exists"));
    }
}
