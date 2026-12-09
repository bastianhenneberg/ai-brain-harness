//! The relay process: detached start, PID file, liveness.

use std::path::PathBuf;
use std::process::{Command, Stdio};

use super::switch::store_path;
use super::LOG_ROTATE_SIZE;

/// Starts `leitung laufen` detached from the terminal.
///
/// Its own process group instead of `setsid`: macOS has no such command, but
/// `process_group(0)` works everywhere on Unix. Ctrl+C in the terminal that
/// ran `leitung an` does not hit the relay.
pub(super) fn spawn_detached() -> Result<u32, String> {
    let program = std::env::current_exe().map_err(|e| format!("Own path unknown: {e}"))?;
    let log_path = store_path("leitung.log")?;

    // Append instead of truncate: the last lines before a restart are exactly
    // the ones you look for after a drop. Once too big, the file moves to `.1`
    // once.
    if std::fs::metadata(&log_path).is_ok_and(|m| m.len() > LOG_ROTATE_SIZE) {
        let _ = std::fs::rename(&log_path, log_path.with_extension("log.1"));
    }

    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .map_err(|e| format!("Cannot write {}: {e}", log_path.display()))?;
    let err = file
        .try_clone()
        .map_err(|e| format!("Cannot duplicate the log: {e}"))?;

    let mut command = Command::new(program);
    command
        .args(["leitung", "laufen"])
        .stdin(Stdio::null())
        .stdout(Stdio::from(file))
        .stderr(Stdio::from(err));

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        command.creation_flags(DETACHED_PROCESS);
    }

    let child = command
        .spawn()
        .map_err(|e| format!("Could not start the relay: {e}"))?;

    Ok(child.id())
}

/// The PID of the running relay, if one runs.
///
/// `laufen` writes the marker itself, so a relay someone holds in the
/// foreground by hand counts too.
pub(super) fn running_pid() -> Option<u32> {
    let text = std::fs::read_to_string(store_path("leitung.pid").ok()?).ok()?;
    let pid: u32 = text.trim().parse().ok()?;

    relay_alive(pid).then_some(pid)
}

/// Is `pid` alive, and is it still a relay of this program?
///
/// "Alive" alone was not enough: after a reboot or crash the PID file holds a
/// number that a foreign process carries by now, and `leitung aus` would have
/// sent it SIGTERM. So we ask for the program behind the number.
pub(super) fn relay_alive(pid: u32) -> bool {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_link(format!("/proc/{pid}/exe"))
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .is_some_and(|name| is_harness_name(&name))
    }

    #[cfg(all(unix, not(target_os = "linux")))]
    {
        Command::new("ps")
            .args(["-p", &pid.to_string(), "-o", "comm="])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .is_some_and(|o| {
                let path = String::from_utf8_lossy(&o.stdout).trim().to_string();
                let name = path.rsplit('/').next().unwrap_or("").to_string();
                is_harness_name(&name)
            })
    }

    #[cfg(not(unix))]
    {
        Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
            .output()
            .is_ok_and(|o| tasklist_matches(&String::from_utf8_lossy(&o.stdout), pid))
    }
}

/// The relay's program name, also after an update, when Linux appends
/// " (deleted)" to the replaced file's name.
pub(super) fn is_harness_name(name: &str) -> bool {
    name.starts_with("ai-brain-harness")
}

/// A line of `tasklist /FO CSV /NH`: `"ai-brain-harness.exe","1234",…`.
/// The PID is compared as a whole field; as a substring PID 12 would match
/// 123.
#[cfg_attr(
    all(unix, not(test)),
    expect(
        dead_code,
        reason = "only Windows asks tasklist; the tests run everywhere"
    )
)]
pub(super) fn tasklist_matches(output: &str, pid: u32) -> bool {
    output.lines().any(|line| {
        let mut fields = line.split(',').map(|f| f.trim().trim_matches('"'));
        let name = fields.next().unwrap_or("");
        let number = fields.next().unwrap_or("");
        number == pid.to_string() && is_harness_name(name)
    })
}

/// SIGTERM, not SIGKILL: `Child::kill` sends KILL on Unix, and then imkr does
/// not clean up the tap.
pub(super) fn terminate(pid: u32) {
    #[cfg(unix)]
    let _ = Command::new("kill")
        .args(["-TERM", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();

    #[cfg(not(unix))]
    let _ = Command::new("taskkill")
        .args(["/PID", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Removes the marker when `laufen` ends, also on an error.
pub(super) struct PidGuard(pub(super) PathBuf);

impl Drop for PidGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

pub(super) enum Abort {
    /// Reconnecting is pointless (403: ownership or permission missing).
    Fatal(String),
    /// Reconnect after a pause.
    Retry(String),
}

#[cfg(test)]
mod tests {

    #[test]
    fn foreign_pid_is_not_a_relay() {
        assert!(super::is_harness_name("ai-brain-harness"));
        assert!(super::is_harness_name("ai-brain-harness (deleted)"));
        assert!(!super::is_harness_name("firefox"));
        // This test process is alive but is no relay.
        assert!(!super::relay_alive(std::process::id()));
    }

    #[test]
    fn tasklist_compares_the_whole_pid() {
        let line = "\"ai-brain-harness.exe\",\"123\",\"Console\",\"1\",\"9.000 K\"";
        assert!(super::tasklist_matches(line, 123));
        assert!(!super::tasklist_matches(line, 12));
        assert!(!super::tasklist_matches("\"notepad.exe\",\"123\"", 123));
    }
}
