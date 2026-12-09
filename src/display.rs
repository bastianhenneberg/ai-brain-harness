//! Live feedback for the console.
//!
//! **The problem.** While a tool works, the engine sends nothing — no event,
//! no sign. A command with a 60-second limit then looks like a hang, and one
//! presses Ctrl-C on something that is running just fine.
//!
//! **Why a thread of its own.** Otherwise the clock would have to be advanced
//! by an event, and those are exactly what does not come during the work. A
//! thread that paints every 400 ms is the only way to a number that moves
//! while nothing happens.
//!
//! **One lock for state AND screen.** Two threads writing to the same line
//! overwrite each other mid-character. So EVERY output of the console goes
//! through this module: the painting thread and the main loop share the same
//! lock, and whoever writes clears the progress line first.

use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

struct Inner {
    /// What is running right now, and since when.
    activity: Option<(String, Instant)>,
    /// Is a progress line on the screen right now?
    painted: bool,
    /// Is model text flowing right now? Then no line break goes before it.
    in_text: bool,
}

pub struct LiveDisplay {
    inner: Mutex<Inner>,
    stop: AtomicBool,
}

/// Spinner frames. Plain on purpose: a flickering screen draws more attention
/// than the text that matters.
const SPINNER: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

impl LiveDisplay {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(Inner {
                activity: None,
                painted: false,
                in_text: false,
            }),
            stop: AtomicBool::new(false),
        })
    }

    /// Start the painting thread. Ends once `end` was called.
    pub fn spawn_painter(display: &Arc<Self>) -> std::thread::JoinHandle<()> {
        let a = Arc::clone(display);
        let mut step = 0usize;

        std::thread::spawn(move || {
            while !a.stop.load(Ordering::Relaxed) {
                a.paint(step);
                step = step.wrapping_add(1);
                std::thread::sleep(Duration::from_millis(400));
            }
        })
    }

    pub fn end(&self) {
        self.stop.store(true, Ordering::Relaxed);
        self.clear();
    }

    /// What is happening right now. `None` means: nothing to show.
    ///
    /// **The clock only restarts on a DIFFERENT activity.** The engine sends
    /// `status: requesting` several times per turn; resetting the clock each
    /// time would never show a number above zero.
    pub fn activity(&self, what: Option<String>) {
        let Ok(mut i) = self.inner.lock() else { return };

        match (what, i.activity.take()) {
            (Some(new), Some((old, since))) if new == old => {
                // Unchanged: keep the clock running.
                i.activity = Some((old, since));
            }
            (Some(new), _) => {
                i.activity = Some((new, Instant::now()));
            }
            (None, _) => {
                i.activity = None;
                Self::clear_line(&mut i);
            }
        }
    }

    /// A piece of model text.
    pub fn text(&self, piece: &str) {
        let Ok(mut i) = self.inner.lock() else { return };

        Self::clear_line(&mut i);

        if !i.in_text {
            println!();
            i.in_text = true;
        }

        print!("{piece}");
        let _ = std::io::stdout().flush();
    }

    /// A line of the console's own (tool call, hint, error).
    pub fn line(&self, text: &str) {
        let Ok(mut i) = self.inner.lock() else { return };

        Self::clear_line(&mut i);

        if i.in_text {
            println!();
            i.in_text = false;
        }

        println!("{text}");
        let _ = std::io::stdout().flush();
    }

    /// End the text flow without printing anything.
    pub fn paragraph(&self) {
        let Ok(mut i) = self.inner.lock() else { return };

        Self::clear_line(&mut i);

        if i.in_text {
            println!();
            i.in_text = false;
        }
    }

    fn clear(&self) {
        if let Ok(mut i) = self.inner.lock() {
            Self::clear_line(&mut i);
        }
    }

    fn clear_line(i: &mut Inner) {
        if i.painted {
            // Carriage return and clear to end of line — not `\n`, or the
            // progress lines pile up in the scrollback.
            print!("\r\x1b[K");
            let _ = std::io::stdout().flush();
            i.painted = false;
        }
    }

    fn paint(&self, step: usize) {
        let Ok(mut i) = self.inner.lock() else { return };

        let Some((what, since)) = i.activity.clone() else {
            return;
        };

        // Do not paint while text flows: the model's sentence would be cut by
        // a spinner that adds nothing.
        if i.in_text {
            return;
        }

        let seconds = since.elapsed().as_secs();
        let frame = SPINNER[step % SPINNER.len()];

        print!("\r\x1b[K  \x1b[2m{frame} {what}");

        // The number only from two seconds on: below that it is just jitter.
        if seconds >= 2 {
            print!(" · {}", duration(seconds));
        }

        print!("\x1b[0m");
        let _ = std::io::stdout().flush();
        i.painted = true;
    }
}

/// Seconds, readable. Past a minute nobody counts in seconds.
pub fn duration(seconds: u64) -> String {
    if seconds < 60 {
        return format!("{seconds}s");
    }

    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// A tool's name the way a person would say it.
///
/// `mcp__rechner__rechner-dienste` is the address, not the name. The middle
/// part is the server, which is already on screen. Cutting only `mcp__` would
/// show the same word twice (`rechner__rechner-datentraeger`).
pub fn tool_name(raw: &str) -> String {
    let bare = raw.strip_prefix("mcp__").unwrap_or(raw);

    // The real name follows the server. Without `__` it is a built-in tool
    // (Bash, Read), which keeps its name.
    match bare.split_once("__") {
        Some((_server, name)) => name.to_string(),
        None => bare.to_string(),
    }
}

/// A tool's arguments on one line.
///
/// **Why at all.** `⚒ rechner-befehl` says that something happens, not what.
/// `⚒ rechner-befehl  systemctl is-active reverb` says it. Whoever gives a
/// program control over their machine should see what it does with it.
pub fn short_arguments(raw: &str, limit: usize) -> String {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(raw) else {
        // Incomplete JSON is the normal case while the arguments still
        // stream: then the raw text, without the leading brace.
        return flatten_and_shorten(raw.trim_start_matches('{').trim(), limit);
    };

    let Some(object) = value.as_object() else {
        return flatten_and_shorten(&value.to_string(), limit);
    };

    // The most telling value first: a command or a path says more than a
    // list of all keys.
    for name in [
        "befehl",
        "inhalt",
        "text",
        "query",
        "pfad",
        "file_path",
        "command",
    ] {
        if let Some(v) = object.get(name).and_then(|v| v.as_str()) {
            return flatten_and_shorten(v, limit);
        }
    }

    let parts: Vec<String> = object
        .iter()
        .map(|(k, v)| match v.as_str() {
            Some(s) => format!("{k}={s}"),
            None => format!("{k}={v}"),
        })
        .collect();

    flatten_and_shorten(&parts.join(" "), limit)
}

fn flatten_and_shorten(text: &str, limit: usize) -> String {
    let one_line: String = text
        .chars()
        .map(|c| {
            if c == '\n' || c == '\r' || c == '\t' {
                ' '
            } else {
                c
            }
        })
        .collect();
    let squeezed = one_line.split_whitespace().collect::<Vec<_>>().join(" ");
    let chars: Vec<char> = squeezed.chars().collect();

    if chars.len() <= limit {
        return squeezed;
    }

    format!(
        "{}…",
        chars[..limit.saturating_sub(1)].iter().collect::<String>()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tool_name_keeps_only_the_name() {
        assert_eq!(
            tool_name("mcp__rechner__rechner-dienste"),
            "rechner-dienste"
        );
        assert_eq!(
            tool_name("mcp__ai-brain__list-tasks-tool"),
            "list-tasks-tool"
        );
        // Built-in tools keep their names.
        assert_eq!(tool_name("Bash"), "Bash");
        assert_eq!(tool_name("Read"), "Read");
    }

    #[test]
    fn the_clock_keeps_running_for_the_same_activity() {
        // The engine sends `status: requesting` several times per turn.
        // Resetting the clock each time would never show a number above zero.
        let a = LiveDisplay::new();

        a.activity(Some("denkt".into()));
        let first = a.inner.lock().unwrap().activity.as_ref().unwrap().1;

        std::thread::sleep(Duration::from_millis(20));
        a.activity(Some("denkt".into()));
        let second = a.inner.lock().unwrap().activity.as_ref().unwrap().1;

        assert_eq!(first, second, "the same activity must not reset the clock");
    }

    #[test]
    fn another_activity_resets_the_clock() {
        let a = LiveDisplay::new();

        a.activity(Some("denkt".into()));
        let first = a.inner.lock().unwrap().activity.as_ref().unwrap().1;

        std::thread::sleep(Duration::from_millis(20));
        a.activity(Some("rechner-befehl arbeitet".into()));
        let second = a.inner.lock().unwrap().activity.as_ref().unwrap().1;

        assert!(second > first, "a new activity needs a new clock");
    }

    #[test]
    fn duration_counts_in_minutes_from_one_minute() {
        assert_eq!(duration(5), "5s");
        assert_eq!(duration(59), "59s");
        assert_eq!(duration(60), "1:00");
        assert_eq!(duration(125), "2:05");
    }

    #[test]
    fn the_most_telling_value_comes_first() {
        let raw = r#"{"frist":60,"befehl":"systemctl is-active reverb"}"#;

        assert_eq!(short_arguments(raw, 60), "systemctl is-active reverb");
    }

    #[test]
    fn otherwise_the_keys_are_listed() {
        let raw = r#"{"dienste":["reverb.service"]}"#;

        assert_eq!(short_arguments(raw, 60), r#"dienste=["reverb.service"]"#);
    }

    #[test]
    fn incomplete_json_still_gives_something() {
        // The normal case while the arguments still stream.
        let out = short_arguments("{\"query\": \"select:mc", 60);

        assert!(out.contains("query"), "{out}");
        assert!(!out.starts_with('{'), "{out}");
    }

    #[test]
    fn multiple_lines_become_one() {
        let raw = r#"{"befehl":"zeile eins\nzeile zwei"}"#;
        let out = short_arguments(raw, 60);

        assert!(!out.contains('\n'), "{out}");
        assert_eq!(out, "zeile eins zeile zwei");
    }

    #[test]
    fn shortening_counts_chars_not_bytes() {
        // `len()` counts bytes: a cut inside an umlaut would give invalid
        // UTF-8.
        let raw = format!(r#"{{"befehl":"{}"}}"#, "ä".repeat(50));
        let out = short_arguments(&raw, 10);

        assert_eq!(out.chars().count(), 10);
        assert!(out.ends_with('…'));
    }
}
