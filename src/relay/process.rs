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
/// foreground by hand counts too. The reading and the liveness check live in
/// `ai-brain-plattform`, shared with the tray.
pub(super) fn running_pid() -> Option<u32> {
    ai_brain_plattform::relay::running_pid(&crate::config::config_dir().ok()?)
}

/// Is `pid` alive, and is it still a relay of this program?
///
/// "Alive" alone was not enough: after a reboot or crash the PID file holds a
/// number that a foreign process carries by now, and `leitung aus` would have
/// sent it SIGTERM. So we ask for the program behind the number, without
/// starting a process for it.
pub(super) fn relay_alive(pid: u32) -> bool {
    ai_brain_plattform::process::harness_alive(pid)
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
