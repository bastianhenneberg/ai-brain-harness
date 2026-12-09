//! The loop's own session store.
//!
//! **Why.** A run of the own loop ends when the model is done. Without a store
//! the next run starts from zero, and every follow-up would have to bring the
//! whole context again. `claude` solves this with `--resume` and its own
//! store; this loop needs its own because it may not and should not read the
//! one of `claude`.
//!
//! **What does NOT happen here: trimming.** When a session grows past the
//! context window it is not cut down quietly: the guard in `schleife::run_loop`
//! stops before that and says so. Silent trimming is exactly the failure that
//! made Ollama's 4096-token cap so costly: the model sees half and nobody
//! learns of it.

use crate::anbieter::{Griff, Nachricht};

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
pub struct Sitzung {
    pub kennung: String,
    pub anbieter: String,
    pub created: u64,
    pub touched: u64,
    pub verlauf: Vec<Nachricht>,
}

impl Sitzung {
    pub fn neu(anbieter: &str) -> Self {
        let now = now();

        Sitzung {
            // The id is the timestamp: short, sortable, and without a source
            // of randomness, which would need a dependency for nothing.
            kennung: format!("{now}"),
            anbieter: anbieter.to_string(),
            created: now,
            touched: now,
            verlauf: Vec::new(),
        }
    }

    /// The first question, as the title in the list.
    pub fn titel(&self) -> String {
        self.verlauf
            .iter()
            .find_map(|n| match n {
                Nachricht::Nutzer(text) => Some(text.clone()),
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

    pub fn zuege(&self) -> usize {
        self.verlauf
            .iter()
            .filter(|n| matches!(n, Nachricht::Nutzer(_)))
            .count()
    }
}

fn message_to_json(n: &Nachricht) -> serde_json::Value {
    match n {
        Nachricht::Nutzer(text) => serde_json::json!({ "rolle": "nutzer", "text": text }),
        Nachricht::Modell { text, griffe } => serde_json::json!({
            "rolle": "modell",
            "text": text,
            "griffe": griffe
                .iter()
                .map(|g| serde_json::json!({
                    "id": g.id,
                    "name": g.name,
                    "argumente": g.argumente,
                }))
                .collect::<Vec<_>>(),
        }),
        Nachricht::Ergebnis { id, inhalt, fehler } => serde_json::json!({
            "rolle": "ergebnis",
            "id": id,
            "inhalt": inhalt,
            "fehler": fehler,
        }),
    }
}

fn message_from_json(value: &serde_json::Value) -> Option<Nachricht> {
    match value.get("rolle").and_then(|r| r.as_str())? {
        "nutzer" => Some(Nachricht::Nutzer(value.get("text")?.as_str()?.to_string())),
        "modell" => Some(Nachricht::Modell {
            text: value
                .get("text")
                .and_then(|t| t.as_str())
                .map(str::to_string),
            griffe: value
                .get("griffe")
                .and_then(|g| g.as_array())
                .map_or_default(|list| {
                    list.iter()
                        .filter_map(|g| {
                            Some(Griff {
                                id: g.get("id")?.as_str()?.to_string(),
                                name: g.get("name")?.as_str()?.to_string(),
                                argumente: g
                                    .get("argumente")
                                    .cloned()
                                    .unwrap_or_else(|| serde_json::json!({})),
                            })
                        })
                        .collect()
                }),
        }),
        "ergebnis" => Some(Nachricht::Ergebnis {
            id: value.get("id")?.as_str()?.to_string(),
            inhalt: value.get("inhalt")?.as_str()?.to_string(),
            fehler: value
                .get("fehler")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
        }),
        // An unknown role is **skipped**, not guessed. A wrongly restored
        // history would be worse than a shorter one: it looks complete.
        _ => None,
    }
}

pub fn sichern(sitzung: &Sitzung) -> Result<std::path::PathBuf, String> {
    let path = sessions_dir()?.join(format!("{}.json", sitzung.kennung));

    let raw = serde_json::json!({
        "kennung": sitzung.kennung,
        "anbieter": sitzung.anbieter,
        "angelegt": sitzung.created,
        "beruehrt": now(),
        "verlauf": sitzung.verlauf.iter().map(message_to_json).collect::<Vec<_>>(),
    });

    let text = serde_json::to_string_pretty(&raw)
        .map_err(|e| format!("cannot serialize the session: {e}"))?;

    std::fs::write(&path, format!("{text}\n"))
        .map_err(|e| format!("cannot write {}: {e}", path.display()))?;

    Ok(path)
}

pub fn laden(kennung: &str) -> Result<Sitzung, String> {
    // No path separators in the id: otherwise `--continue ../../something`
    // points out of the folder.
    if kennung.contains('/') || kennung.contains('\\') || kennung.contains("..") {
        return Err(format!("'{kennung}' is not a session id."));
    }

    let path = sessions_dir()?.join(format!("{kennung}.json"));

    if !path.exists() {
        return Err(format!(
            "There is no session '{kennung}'. See 'ai-brain-harness loop --sessions'."
        ));
    }

    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;

    let raw: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("{} is not JSON: {e}", path.display()))?;

    Ok(Sitzung {
        kennung: kennung.to_string(),
        anbieter: raw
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
        verlauf: raw
            .get("verlauf")
            .and_then(|v| v.as_array())
            .map_or_default(|list| list.iter().filter_map(message_from_json).collect()),
    })
}

/// All sessions, newest first.
pub fn alle() -> Result<Vec<Sitzung>, String> {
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
        if let Ok(session) = laden(id) {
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
            Nachricht::Nutzer("How is the machine doing?".to_string()),
            Nachricht::Modell {
                text: Some("Let me look.".to_string()),
                griffe: vec![Griff {
                    id: "a".to_string(),
                    name: "machine-load".to_string(),
                    argumente: serde_json::json!({ "path": "/" }),
                }],
            },
            Nachricht::Ergebnis {
                id: "a".to_string(),
                inhalt: "up 21 days".to_string(),
                fehler: false,
            },
        ];

        let back: Vec<Nachricht> = history
            .iter()
            .map(message_to_json)
            .filter_map(|w| message_from_json(&w))
            .collect();

        assert_eq!(back.len(), 3, "no message may get lost");

        match &back[1] {
            Nachricht::Modell { text, griffe } => {
                assert_eq!(text.as_deref(), Some("Let me look."));
                assert_eq!(griffe[0].name, "machine-load");
                assert_eq!(griffe[0].argumente, serde_json::json!({ "path": "/" }));
            }
            other => panic!("wrong role restored: {other:?}"),
        }

        match &back[2] {
            Nachricht::Ergebnis { id, inhalt, fehler } => {
                assert_eq!(id, "a");
                assert_eq!(inhalt, "up 21 days");
                assert!(!fehler);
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
            assert!(laden(evil).is_err(), "'{evil}' must not pass as an id");
        }
    }

    #[test]
    fn title_comes_from_the_first_question() {
        let mut s = Sitzung::neu("ollama");
        s.verlauf.push(Nachricht::Modell {
            text: Some("whatever".to_string()),
            griffe: Vec::new(),
        });
        s.verlauf
            .push(Nachricht::Nutzer("How many tasks are open?".to_string()));

        assert_eq!(s.titel(), "How many tasks are open?");
    }

    #[test]
    fn long_title_is_cut_on_chars() {
        let mut s = Sitzung::neu("ollama");
        s.verlauf.push(Nachricht::Nutzer("ä".repeat(100)));

        // Cut on bytes, this would panic.
        assert_eq!(s.titel().chars().count(), 61);
    }

    #[test]
    fn turns_count_only_user_questions() {
        let mut s = Sitzung::neu("ollama");
        s.verlauf.push(Nachricht::Nutzer("one".to_string()));
        s.verlauf.push(Nachricht::Modell {
            text: None,
            griffe: Vec::new(),
        });
        s.verlauf.push(Nachricht::Ergebnis {
            id: "a".to_string(),
            inhalt: "x".to_string(),
            fehler: false,
        });
        s.verlauf.push(Nachricht::Nutzer("two".to_string()));

        assert_eq!(s.zuege(), 2);
    }

    #[test]
    fn title_without_question_stays_readable() {
        assert_eq!(Sitzung::neu("x").titel(), "(no question)");
    }
}
