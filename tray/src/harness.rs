//! Find the harness and ask it.
//!
//! The tray decides nothing: maximum duration, expiry and hanging up live in
//! the harness, and the tray calls them. So every rule exists exactly once.
//!
//! ## Why the search is more than `PATH`
//!
//! The tray starts at login, from a `.desktop` entry, a `LaunchAgent` or the
//! Windows Run key. All three start it **without** the user's shell:
//! `~/.local/bin` is often missing from `PATH` there although the terminal has
//! it. The tray would then sit in the bar without finding its own program, and
//! show "harness does not answer", an error that looks like a broken harness.
//!
//! So the directory of our own program comes first: both are installed into
//! the same directory.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::view::{Knowledge, Status};

#[cfg(windows)]
pub const BIN_NAME: &str = "ai-brain-harness.exe";
#[cfg(not(windows))]
pub const BIN_NAME: &str = "ai-brain-harness";

/// Where to look, in this order.
///
/// Pure, so the order can be tested without a file system.
pub fn candidates(
    configured: Option<&str>,
    own: Option<&Path>,
    home: Option<&Path>,
) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = Vec::new();

    // Explicitly set always wins: the way out for every case the search below
    // does not cover.
    if let Some(p) = configured.map(str::trim).filter(|p| !p.is_empty()) {
        paths.push(PathBuf::from(p));
    }

    if let Some(dir) = own.and_then(Path::parent) {
        paths.push(dir.join(BIN_NAME));
    }

    if let Some(h) = home {
        paths.push(h.join(".local").join("bin").join(BIN_NAME));

        if cfg!(windows) {
            paths.push(
                h.join("AppData")
                    .join("Local")
                    .join("Programs")
                    .join("ai-brain-harness")
                    .join(BIN_NAME),
            );
        }
    }

    // Last the bare name: the operating system resolves it through PATH.
    paths.push(PathBuf::from(BIN_NAME));

    paths
}

fn found() -> PathBuf {
    let configured = std::env::var("AI_BRAIN_HARNESS").ok();
    let own = std::env::current_exe().ok();
    let home = home_dir();

    let paths = candidates(configured.as_deref(), own.as_deref(), home.as_deref());

    // The last path is the bare name and does not exist as a file, so it is
    // taken when nothing else fits, without checking.
    let last = paths.len() - 1;

    for (i, path) in paths.iter().enumerate() {
        if i == last || path.is_file() {
            return path.clone();
        }
    }

    PathBuf::from(BIN_NAME)
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

/// Calls the harness and returns its output.
pub fn call(args: &[String]) -> Result<String, String> {
    let path = found();

    let output = Command::new(&path)
        .args(args)
        .output()
        .map_err(|e| format!("{} could not be started: {e}", path.display()))?;

    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }

    let text = String::from_utf8_lossy(&output.stderr);

    Err(text
        .lines()
        .last()
        .unwrap_or("unknown error")
        .trim()
        .to_string())
}

/// Read the state.
pub fn query() -> Knowledge {
    match call(&["leitung".into(), "status".into(), "--json".into()]) {
        Ok(text) => match serde_json::from_str::<Status>(text.trim()) {
            Ok(s) => Knowledge::Known(s),
            Err(_) => {
                Knowledge::Error("Harness too old: does not know `relay status --json`".into())
            }
        },
        Err(reason) => Knowledge::Error(reason),
    }
}

/// Open a file or folder in the file manager or editor.
///
/// The platform switch lives in `ai-brain-plattform`, shared with the
/// harness. What stays here is that a failed call does not matter to the
/// tray: a log that does not open is annoying and nothing more.
pub fn open(path: &str) {
    let _ = ai_brain_plattform::open::now(path);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configured_path_comes_first() {
        let paths = candidates(
            Some("/opt/brain/ai-brain-harness"),
            Some(Path::new("/home/x/.local/bin/ai-brain-tray")),
            Some(Path::new("/home/x")),
        );

        assert_eq!(paths[0], PathBuf::from("/opt/brain/ai-brain-harness"));
    }

    /// The program next to our own comes BEFORE PATH.
    #[test]
    fn next_to_own_program_before_path() {
        let paths = candidates(
            None,
            Some(Path::new("/home/x/.local/bin/ai-brain-tray")),
            Some(Path::new("/home/x")),
        );

        assert_eq!(paths[0], PathBuf::from("/home/x/.local/bin").join(BIN_NAME));
        assert_eq!(paths.last().unwrap(), &PathBuf::from(BIN_NAME));
    }

    #[test]
    fn blank_environment_value_does_not_count() {
        let paths = candidates(Some("  "), None, None);
        assert_eq!(paths, vec![PathBuf::from(BIN_NAME)]);
    }

    #[test]
    fn without_anything_the_bare_name_remains() {
        assert_eq!(candidates(None, None, None), vec![PathBuf::from(BIN_NAME)]);
    }
}
