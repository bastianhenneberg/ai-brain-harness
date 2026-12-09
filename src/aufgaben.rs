//! Open tasks to pick from instead of typing them in.
//!
//! **The answer is passed through, not rebuilt.** The imkr plugin
//! `plugins/ai-brain/start.sh` parses `--json` with `jq`. A second place that
//! describes the same shape is a second place that can drift from it, so the
//! instance's payload goes out unchanged.
//!
//! Counterpart to `auftrag`, and named differently on purpose: an **Auftrag**
//! (job) is something AI Brain has left for this machine; an **Aufgabe** (task)
//! is an entry from the project list that someone picks.

use serde::Deserialize;

use crate::config;
use crate::mcp;

#[derive(Debug, Deserialize)]
struct Task {
    id: u64,
    #[serde(rename = "titel")]
    title: String,
    #[serde(default, rename = "prioritaet")]
    priority: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default, rename = "typ")]
    kind: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TaskList {
    #[serde(default, rename = "projekt")]
    project: Option<String>,
    #[serde(default, rename = "aufgaben")]
    tasks: Vec<Task>,
}

/// How urgent something looks, in one mark.
///
/// Not a word, because the list sits in a picker and every column costs
/// space.
fn priority_mark(priority: Option<&str>) -> &'static str {
    match priority {
        Some("critical") => "!!",
        Some("high") => "! ",
        Some("low") => "  ",
        _ => "· ",
    }
}

/// `aufgaben [--projekt SLUG] [--json]`
pub fn anzeigen(args: &[String]) -> Result<(), String> {
    let project = args
        .iter()
        .position(|a| a == "--projekt" || a == "--project")
        .and_then(|i| args.get(i + 1))
        .filter(|w| !w.starts_with("--"))
        .cloned();

    let connection = config::load()?;
    let token = mcp::access_token(&connection)?;

    let mut payload = serde_json::json!({});

    if let Some(p) = &project {
        payload["project"] = serde_json::json!(p);
    }

    let raw = mcp::call_tool(&connection, &token, "list-tasks-bundle-tool", payload)?;

    if args.iter().any(|a| a == "--json") {
        println!(
            "{}",
            serde_json::to_string(&raw).map_err(|e| format!("{e}"))?
        );

        return Ok(());
    }

    let list: TaskList = serde_json::from_value(raw)
        .map_err(|e| format!("Cannot read the answer of list-tasks-bundle-tool: {e}"))?;

    if list.tasks.is_empty() {
        match &list.project {
            Some(p) => println!("No open tasks in {p}."),
            None => println!("No open tasks."),
        }

        return Ok(());
    }

    match &list.project {
        Some(p) => println!("{} open task(s) in {p}:", list.tasks.len()),
        None => println!("{} open task(s), across projects:", list.tasks.len()),
    }

    println!();

    for t in &list.tasks {
        println!(
            "  {} #{:<6} {:<12} {:<12} {}",
            priority_mark(t.priority.as_deref()),
            t.id,
            t.status.as_deref().unwrap_or("—"),
            t.kind.as_deref().unwrap_or("—"),
            t.title
        );
    }

    println!();
    println!("Start:  ai-brain-harness agent --task <number> --imkr");

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::priority_mark;

    #[test]
    fn marks_have_equal_width() {
        // A picker whose columns shift reads worse than one without marks.
        for p in [
            Some("critical"),
            Some("high"),
            Some("medium"),
            Some("low"),
            None,
        ] {
            // chars(), not len(): `·` is multi-byte, and the column counts
            // characters, not bytes.
            assert_eq!(
                priority_mark(p).chars().count(),
                2,
                "priority {p:?} breaks the column"
            );
        }
    }

    #[test]
    fn unknown_priority_falls_back_to_medium() {
        assert_eq!(
            priority_mark(Some("made-up")),
            priority_mark(Some("medium"))
        );
    }
}
