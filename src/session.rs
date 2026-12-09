//! The loop's own session store.
//!
//! **Why.** A run of the own loop ends when the model is done. Without a store
//! the next run starts from zero, and every follow-up would have to bring the
//! whole context again. `claude` solves this with `--resume` and its own
//! store; this loop needs its own because it may not and should not read the
//! one of `claude`.
//!
//! **What does NOT happen here: trimming.** When a session grows past the
//! context window it is not cut down quietly: the guard in `agent_loop::run_loop`
//! stops before that and says so. Silent trimming is exactly the failure that
//! made Ollama's 4096-token cap so costly: the model sees half and nobody
//! learns of it.

use crate::provider::{Message, ToolCall};

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn sessions_dir() -> Result<std::path::PathBuf, String> {
    let path = crate::config::config_dir()?.join("sitzungen");

    std::fs::create_dir_all(&path).map_err(|e| format!("cannot create {}: {e}", path.display()))?;

    Ok(path)
}

/// A stored session.
pub struct Session {
    pub id: String,
    pub provider: String,
    pub created: u64,
    pub touched: u64,
    pub history: Vec<Message>,
}

impl Session {
    pub fn new(provider: &str) -> Self {
        let now = now();

        Session {
            // The id is the timestamp: short, sortable, and without a source
            // of randomness, which would need a dependency for nothing.
            id: format!("{now}"),
            provider: provider.to_string(),
            created: now,
            touched: now,
            history: Vec::new(),
        }
    }

    /// The first question, as the title in the list.
    pub fn title(&self) -> String {
        self.history
            .iter()
            .find_map(|n| match n {
                Message::User(text) => Some(text.clone()),
                _ => None,
            })
            .map_or_else(
                || "(no question)".to_string(),
                |t| {
                    let one_line = t.replace('\n', " ");

                    if one_line.chars().count() <= 60 {
                        one_line
                    } else {
                        one_line.chars().take(60).collect::<String>() + "…"
                    }
                },
            )
    }

    pub fn turns(&self) -> usize {
        self.history
            .iter()
            .filter(|n| matches!(n, Message::User(_)))
            .count()
    }
}

fn message_to_json(n: &Message) -> serde_json::Value {
    match n {
        Message::User(text) => serde_json::json!({ "rolle": "nutzer", "text": text }),
        Message::Model { text, tool_calls } => serde_json::json!({
            "rolle": "modell",
            "text": text,
            "griffe": tool_calls
                .iter()
                .map(|g| serde_json::json!({
                    "id": g.id,
                    "name": g.name,
                    "argumente": g.arguments,
                }))
                .collect::<Vec<_>>(),
        }),
        Message::ToolResult {
            id,
            content,
            is_error,
        } => serde_json::json!({
            "rolle": "ergebnis",
            "id": id,
            "inhalt": content,
            "fehler": is_error,
        }),
    }
}

fn message_from_json(value: &serde_json::Value) -> Option<Message> {
    match value.get("rolle").and_then(|r| r.as_str())? {
        "nutzer" => Some(Message::User(value.get("text")?.as_str()?.to_string())),
        "modell" => Some(Message::Model {
            text: value
                .get("text")
                .and_then(|t| t.as_str())
                .map(str::to_string),
            tool_calls: value
                .get("griffe")
                .and_then(|g| g.as_array())
                .map_or_default(|list| {
                    list.iter()
                        .filter_map(|g| {
                            Some(ToolCall {
                                id: g.get("id")?.as_str()?.to_string(),
                                name: g.get("name")?.as_str()?.to_string(),
                                arguments: g
                                    .get("argumente")
                                    .cloned()
                                    .unwrap_or_else(|| serde_json::json!({})),
                            })
                        })
                        .collect()
                }),
        }),
        "ergebnis" => Some(Message::ToolResult {
            id: value.get("id")?.as_str()?.to_string(),
            content: value.get("inhalt")?.as_str()?.to_string(),
            is_error: value
                .get("fehler")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
        }),
        // An unknown role is **skipped**, not guessed. A wrongly restored
        // history would be worse than a shorter one: it looks complete.
        _ => None,
    }
}

pub fn save(session: &Session) -> Result<std::path::PathBuf, String> {
    let path = sessions_dir()?.join(format!("{}.json", session.id));

    let raw = serde_json::json!({
        "kennung": session.id,
        "anbieter": session.provider,
        "angelegt": session.created,
        "beruehrt": now(),
        "verlauf": session.history.iter().map(message_to_json).collect::<Vec<_>>(),
    });

    let text = serde_json::to_string_pretty(&raw)
        .map_err(|e| format!("cannot serialize the session: {e}"))?;

    std::fs::write(&path, format!("{text}\n"))
        .map_err(|e| format!("cannot write {}: {e}", path.display()))?;

    Ok(path)
}

pub fn load(id: &str) -> Result<Session, String> {
    // No path separators in the id: otherwise `--continue ../../something`
    // points out of the folder.
    if id.contains('/') || id.contains('\\') || id.contains("..") {
        return Err(format!("'{id}' is not a session id."));
    }

    let path = sessions_dir()?.join(format!("{id}.json"));

    if !path.exists() {
        return Err(format!(
            "There is no session '{id}'. See 'ai-brain-harness loop --sessions'."
        ));
    }

    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;

    let raw: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("{} is not JSON: {e}", path.display()))?;

    Ok(Session {
        id: id.to_string(),
        provider: raw
            .get("anbieter")
            .and_then(|a| a.as_str())
            .unwrap_or_default()
            .to_string(),
        created: raw
            .get("angelegt")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0),
        touched: raw
            .get("beruehrt")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0),
        history: raw
            .get("verlauf")
            .and_then(|v| v.as_array())
            .map_or_default(|list| list.iter().filter_map(message_from_json).collect()),
    })
}

/// All sessions, newest first.
pub fn all() -> Result<Vec<Session>, String> {
    let mut found = Vec::new();

    let entries =
        std::fs::read_dir(sessions_dir()?).map_err(|e| format!("cannot list the sessions: {e}"))?;

    for entry in entries.flatten() {
        let path = entry.path();

        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }

        let Some(id) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };

        // An unreadable session must not fail the list: otherwise one broken
        // file makes all the others unreachable.
        if let Ok(session) = load(id) {
            found.push(session);
        }
    }

    // Newest first, so the key is reversed.
    found.sort_by_key(|s| std::cmp::Reverse(s.touched));

    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_survives_the_round_trip_through_json() {
        let history = [
            Message::User("How is the machine doing?".to_string()),
            Message::Model {
                text: Some("Let me look.".to_string()),
                tool_calls: vec![ToolCall {
                    id: "a".to_string(),
                    name: "machine-load".to_string(),
                    arguments: serde_json::json!({ "path": "/" }),
                }],
            },
            Message::ToolResult {
                id: "a".to_string(),
                content: "up 21 days".to_string(),
                is_error: false,
            },
        ];

        let back: Vec<Message> = history
            .iter()
            .map(message_to_json)
            .filter_map(|w| message_from_json(&w))
            .collect();

        assert_eq!(back.len(), 3, "no message may get lost");

        match &back[1] {
            Message::Model { text, tool_calls } => {
                assert_eq!(text.as_deref(), Some("Let me look."));
                assert_eq!(tool_calls[0].name, "machine-load");
                assert_eq!(tool_calls[0].arguments, serde_json::json!({ "path": "/" }));
            }
            other => panic!("wrong role restored: {other:?}"),
        }

        match &back[2] {
            Message::ToolResult {
                id,
                content,
                is_error,
            } => {
                assert_eq!(id, "a");
                assert_eq!(content, "up 21 days");
                assert!(!is_error);
            }
            other => panic!("wrong role restored: {other:?}"),
        }
    }

    #[test]
    fn unknown_role_is_skipped_not_guessed() {
        let raw = serde_json::json!({ "rolle": "future", "text": "x" });
        assert!(message_from_json(&raw).is_none());
    }

    #[test]
    fn path_separators_in_the_id_are_rejected() {
        for evil in ["../../etc/passwd", "a/b", "..", "a\\b"] {
            assert!(load(evil).is_err(), "'{evil}' must not pass as an id");
        }
    }

    #[test]
    fn title_comes_from_the_first_question() {
        let mut s = Session::new("ollama");
        s.history.push(Message::Model {
            text: Some("whatever".to_string()),
            tool_calls: Vec::new(),
        });
        s.history
            .push(Message::User("How many tasks are open?".to_string()));

        assert_eq!(s.title(), "How many tasks are open?");
    }

    #[test]
    fn long_title_is_cut_on_chars() {
        let mut s = Session::new("ollama");
        s.history.push(Message::User("ä".repeat(100)));

        // Cut on bytes, this would panic.
        assert_eq!(s.title().chars().count(), 61);
    }

    #[test]
    fn turns_count_only_user_questions() {
        let mut s = Session::new("ollama");
        s.history.push(Message::User("one".to_string()));
        s.history.push(Message::Model {
            text: None,
            tool_calls: Vec::new(),
        });
        s.history.push(Message::ToolResult {
            id: "a".to_string(),
            content: "x".to_string(),
            is_error: false,
        });
        s.history.push(Message::User("two".to_string()));

        assert_eq!(s.turns(), 2);
    }

    #[test]
    fn title_without_question_stays_readable() {
        assert_eq!(Session::new("x").title(), "(no question)");
    }
}
