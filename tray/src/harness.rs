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
    let home = ai_brain_plattform::home_dir().ok();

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

/// How long an error from the harness stands before it is asked again.
///
/// An error is usually "harness not installed" or "harness too old"; neither
/// heals within two seconds, and asking at every tick would bring back the
/// process start per tick this module exists to avoid.
const RETRY_AFTER_ERROR: i64 = 30;

/// How long the `verbindung` part stands at most, even with unchanged files.
///
/// The device name in it can change on the instance (renamed under "My
/// devices"); the harness asks for it every six hours and writes the answer to
/// `geraet.json`, which is watched as well. This is the safety net for a name
/// only the harness would see, at 6 process starts an hour instead of 1800.
const REFRESH_AFTER: i64 = 10 * 60;

/// What decides whether the stored connection may have changed: size and
/// modification time of `connection.json` and `geraet.json`; `None` for a
/// file that does not exist.
type Fingerprint = [Option<(u64, Option<std::time::SystemTime>)>; 2];

fn fingerprint(dir: &Path) -> Fingerprint {
    use ai_brain_plattform::relay::{CONNECTION_FILE, DEVICE_FILE};

    [CONNECTION_FILE, DEVICE_FILE].map(|name| {
        std::fs::metadata(dir.join(name))
            .ok()
            .map(|m| (m.len(), m.modified().ok()))
    })
}

/// Reads the relay's state at every tick **without starting a process**.
///
/// ## Why not `leitung status --json` every two seconds
///
/// That was one process start per tick, all day, for files on this machine.
/// Now the switch, the PID with its liveness and the state file are read
/// here, through `ai-brain-plattform`, the same code the harness answers
/// with.
///
/// Only the `verbindung` part still comes from the harness: it needs the
/// harness's config loader and, now and then, the instance (device name). It
/// changes when `connection.json` or `geraet.json` does, so the harness is
/// asked once at the start, again when one of them changes, else every
/// [`REFRESH_AFTER`] seconds, and after an error at most every
/// [`RETRY_AFTER_ERROR`] seconds.
#[derive(Default)]
pub struct Reader {
    /// The `verbindung` value of the last answer, raw: a missing field
    /// (`None`) must stay distinguishable from an explicit `null`.
    connection: Option<serde_json::Value>,
    /// The fingerprint the stored `connection` belongs to, and when it was
    /// asked; `None` before the first answer.
    asked_for: Option<(Fingerprint, i64)>,
    /// The last error and when it came.
    error: Option<(String, i64)>,
}

impl Reader {
    /// Read the state.
    pub fn query(&mut self) -> Knowledge {
        let dir = match ai_brain_plattform::relay::store_dir() {
            Ok(d) => d,
            Err(reason) => return Knowledge::Error(reason),
        };

        self.query_with(&dir, ai_brain_plattform::now(), || {
            call(&["leitung".into(), "status".into(), "--json".into()])
        })
    }

    /// [`Reader::query`] with folder, clock and harness passed in, for the
    /// tests.
    pub fn query_with(
        &mut self,
        dir: &Path,
        now: i64,
        ask: impl FnOnce() -> Result<String, String>,
    ) -> Knowledge {
        let current = fingerprint(dir);

        let due = match &self.error {
            Some((_, at)) => now - at >= RETRY_AFTER_ERROR,
            None => self
                .asked_for
                .is_none_or(|(f, at)| f != current || now - at >= REFRESH_AFTER),
        };

        if due {
            self.ask(current, now, ask);
        }

        if let Some((reason, _)) = &self.error {
            return Knowledge::Error(reason.clone());
        }

        let local = ai_brain_plattform::relay::local_status(dir, now);

        match assemble(&local, self.connection.as_ref()) {
            Some(s) => Knowledge::Known(s),
            None => Knowledge::Error("Relay status unreadable".into()),
        }
    }

    fn ask(
        &mut self,
        current: Fingerprint,
        now: i64,
        ask: impl FnOnce() -> Result<String, String>,
    ) {
        let answer = ask().and_then(|text| {
            serde_json::from_str::<serde_json::Value>(text.trim())
                .ok()
                .filter(|v| v.get("an").is_some())
                .ok_or_else(|| "Harness too old: does not know `relay status --json`".to_string())
        });

        match answer {
            Ok(v) => {
                self.connection = v.get("verbindung").cloned();
                self.asked_for = Some((current, now));
                self.error = None;
            }
            Err(reason) => self.error = Some((reason, now)),
        }
    }
}

/// The local part and the harness's `verbindung`, read as ONE answer of
/// `leitung status --json`: through the same `Status` the harness's output
/// was always parsed into, so both ways read exactly alike.
fn assemble(
    local: &ai_brain_plattform::relay::LocalStatus,
    connection: Option<&serde_json::Value>,
) -> Option<Status> {
    let mut json = serde_json::to_value(local).ok()?;

    if let Some(c) = connection {
        json["verbindung"] = c.clone();
    }

    serde_json::from_value(json).ok()
}

/// Open a file or folder in the file manager or editor.
///
/// The platform switch lives in `ai-brain-plattform`, shared with the
/// harness. What stays here is that a failed call does not matter to the
/// tray: a log that does not open is annoying and nothing more.
pub fn open(path: &str) {
    let _ = ai_brain_plattform::open::launch(path);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh, empty folder per test.
    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ai-brain-tray-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    const ANSWER: &str = r#"{"an":false,"bis":null,"grund":"aus","prozess":null,"lage":null,
        "protokoll":"/x/leitung.log","verbindung":{"instanz":"Brain","geraet":"laptop","basis":"https://b"}}"#;

    /// The point of the whole thing: a minute of ticks starts the harness
    /// ONCE, not thirty times. The old `query()` called it at every tick.
    #[test]
    fn a_minute_of_ticks_asks_the_harness_once() {
        let dir = folder("once");
        std::fs::write(dir.join("connection.json"), "{}").unwrap();
        let mut reader = Reader::default();
        let mut calls = 0;

        for tick in 0..30 {
            let k = reader.query_with(&dir, 1_000_000 + tick * 2, || {
                calls += 1;
                Ok(ANSWER.into())
            });
            let Knowledge::Known(s) = k else {
                panic!("tick {tick}: {k:?}")
            };
            assert_eq!(s.connection.unwrap().unwrap().instance, "Brain");
        }

        assert_eq!(calls, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The switch is read from the file at every tick, without the harness:
    /// a `leitung an` shows at the next tick.
    #[test]
    fn switch_change_shows_without_asking_again() {
        let dir = folder("switch");
        let mut reader = Reader::default();
        let mut calls = 0;
        let mut ask = || {
            calls += 1;
            Ok(ANSWER.to_string())
        };

        let before = reader.query_with(&dir, 1_000_000, &mut ask);
        assert!(matches!(before, Knowledge::Known(ref s) if !s.on));

        std::fs::write(
            dir.join("leitung.json"),
            r#"{"bis":1001800,"auto":false,"veto":false}"#,
        )
        .unwrap();

        let after = reader.query_with(&dir, 1_000_002, &mut ask);
        let Knowledge::Known(s) = after else {
            panic!("{after:?}")
        };
        assert!(s.on);
        assert_eq!(s.until, Some(1_001_800));
        assert_eq!(s.reason.as_deref(), Some("von Hand"));
        assert_eq!(s.log, Some(dir.join("leitung.log").display().to_string()));
        assert_eq!(calls, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Unchanged files: asked again after [`REFRESH_AFTER`], not before.
    #[test]
    fn unchanged_files_refresh_slowly() {
        let dir = folder("refresh");
        let mut reader = Reader::default();
        let mut calls = 0;

        for now in [0, 2, REFRESH_AFTER - 1, REFRESH_AFTER, REFRESH_AFTER + 2] {
            reader.query_with(&dir, 1_000_000 + now, || {
                calls += 1;
                Ok(ANSWER.into())
            });
        }

        assert_eq!(calls, 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A new `connection.json` (connected, signed out) asks again.
    #[test]
    fn changed_connection_asks_again() {
        let dir = folder("connection");
        let mut reader = Reader::default();
        let mut calls = 0;

        reader.query_with(&dir, 1_000_000, || {
            calls += 1;
            Ok(ANSWER.into())
        });
        std::fs::write(dir.join("connection.json"), r#"{"neu":true}"#).unwrap();
        reader.query_with(&dir, 1_000_002, || {
            calls += 1;
            Ok(ANSWER.into())
        });

        assert_eq!(calls, 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// No harness: the error stands, and it is asked again only after
    /// [`RETRY_AFTER_ERROR`] seconds, not at every tick.
    #[test]
    fn error_is_retried_slowly() {
        let dir = folder("error");
        let mut reader = Reader::default();
        let mut calls = 0;

        for tick in 0..15 {
            let k = reader.query_with(&dir, 1_000_000 + tick * 2, || {
                calls += 1;
                Err("not installed".into())
            });
            assert!(matches!(k, Knowledge::Error(ref r) if r == "not installed"));
        }
        assert_eq!(calls, 1, "within 30 s");

        let k = reader.query_with(&dir, 1_000_000 + RETRY_AFTER_ERROR, || {
            calls += 1;
            Ok(ANSWER.into())
        });
        assert!(matches!(k, Knowledge::Known(_)));
        assert_eq!(calls, 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `verbindung: null` (no access stored) stays distinguishable from a
    /// harness that does not know the field.
    #[test]
    fn null_connection_is_not_unknown() {
        let dir = folder("null");
        let mut reader = Reader::default();

        let none = r#"{"an":false,"verbindung":null}"#;
        let Knowledge::Known(s) = reader.query_with(&dir, 1, || Ok(none.into())) else {
            panic!()
        };
        assert_eq!(s.connection, Some(None));

        let mut reader = Reader::default();
        let old = r#"{"an":false}"#;
        let Knowledge::Known(s) = reader.query_with(&dir, 1, || Ok(old.into())) else {
            panic!()
        };
        assert_eq!(s.connection, None);

        let mut reader = Reader::default();
        let k = reader.query_with(&dir, 1, || Ok("Usage: …".into()));
        assert!(matches!(k, Knowledge::Error(ref r) if r.contains("too old")));
        let _ = std::fs::remove_dir_all(&dir);
    }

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
