//! Providers and their two forms.
//!
//! The harness does not only rent `claude`. It talks to language models
//! itself, in exactly two forms rather than one per provider:
//!
//! | Form        | Endpoint                  | Covers                            |
//! |-------------|---------------------------|-----------------------------------|
//! | `openai`    | `/v1/chat/completions`    | `OpenRouter`, Ollama, vLLM, Groq, … |
//! | `anthropic` | `/v1/messages`            | Anthropic with an API key         |
//!
//! Ollama has its **own** endpoint (`/api/chat`) with its own tool format.
//! Measured with a capable model, it gives the same result as the
//! OpenAI-compatible endpoint: a third contract with no benefit. So it stays
//! at two.

use std::collections::BTreeMap;

/// The form in which a provider is addressed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Form {
    OpenAi,
    Anthropic,
}

impl Form {
    pub fn lesen(text: &str) -> Result<Self, String> {
        match text {
            "openai" => Ok(Form::OpenAi),
            "anthropic" => Ok(Form::Anthropic),
            other => Err(format!(
                "I do not know the form '{other}'. There are 'openai' and 'anthropic'."
            )),
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Form::OpenAi => "openai",
            Form::Anthropic => "anthropic",
        }
    }
}

/// Whether a model can call tools.
///
/// Three states, not two. `Ungemessen` is not the same as `Nein`: measured on
/// the same Ollama, `llama3.1:8b` can call tools and `qwen2.5:14b` cannot.
/// Tool capability belongs to the **model**, not the provider, and cannot be
/// derived from the address. Guessing it builds a loop that offers tools the
/// model ignores, and that looks like a bug in the loop.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Werkzeugfaehig {
    Ja,
    Nein,
    Ungemessen,
}

impl Werkzeugfaehig {
    fn from_stored(value: Option<bool>) -> Self {
        match value {
            Some(true) => Werkzeugfaehig::Ja,
            Some(false) => Werkzeugfaehig::Nein,
            None => Werkzeugfaehig::Ungemessen,
        }
    }

    fn to_stored(self) -> Option<bool> {
        match self {
            Werkzeugfaehig::Ja => Some(true),
            Werkzeugfaehig::Nein => Some(false),
            Werkzeugfaehig::Ungemessen => None,
        }
    }

    pub fn zeichen(&self) -> &'static str {
        match self {
            Werkzeugfaehig::Ja => "Tools: yes",
            Werkzeugfaehig::Nein => "Tools: NO",
            Werkzeugfaehig::Ungemessen => "Tools: not measured",
        }
    }
}

/// A registered provider.
#[derive(Clone, Debug)]
pub struct Anbieter {
    pub name: String,
    pub form: Form,
    pub basis: String,
    pub modell: String,
    /// Environment variable the key comes from. The key itself is **not**
    /// kept in the store: a plain-text key in a config file is exactly the
    /// open door the credential proxy avoids.
    pub schluessel_variable: Option<String>,
    pub werkzeuge: Werkzeugfaehig,
    /// The context window the **server** really uses, as measured.
    ///
    /// **Why measured and not read from the model.** `llama3.1:8b` supports
    /// 131072 tokens. Ollama still caps at 4096 when `OLLAMA_CONTEXT_LENGTH`
    /// is not set, and **does not report it**: `prompt_eval_count` came back
    /// as exactly `4096` although the prompt was 4829 tokens long. Through
    /// the OpenAI-compatible endpoint it cannot be raised per request either;
    /// neither `options.num_ctx` nor a top-level field has any effect.
    ///
    /// In practice it looked like a dumb model: offered 188 tools, the model
    /// picked something unrelated and passed an **error message as
    /// arguments**. It had only seen half the catalogue.
    pub kontext: Option<u64>,
}

impl Anbieter {
    pub fn key(&self) -> Result<Option<String>, String> {
        match &self.schluessel_variable {
            None => Ok(None),
            Some(variable) => match std::env::var(variable) {
                Ok(value) if !value.trim().is_empty() => Ok(Some(value)),
                _ => Err(format!(
                    "Provider '{}' needs a key from ${variable} — the variable is empty or missing.",
                    self.name
                )),
            },
        }
    }

    fn from_json(name: &str, value: &serde_json::Value) -> Result<Self, String> {
        let field = |key: &str| -> Result<String, String> {
            value
                .get(key)
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| format!("Provider '{name}': field '{key}' is missing."))
        };

        Ok(Anbieter {
            name: name.to_string(),
            form: Form::lesen(&field("form")?)?,
            basis: field("basis")?.trim_end_matches('/').to_string(),
            modell: field("modell")?,
            schluessel_variable: value
                .get("schluessel_variable")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            werkzeuge: Werkzeugfaehig::from_stored(
                value.get("werkzeuge").and_then(serde_json::Value::as_bool),
            ),
            kontext: value.get("kontext").and_then(serde_json::Value::as_u64),
        })
    }

    fn to_json(&self) -> serde_json::Value {
        let mut entry = serde_json::json!({
            "form": self.form.name(),
            "basis": self.basis,
            "modell": self.modell,
        });

        if let Some(variable) = &self.schluessel_variable {
            entry["schluessel_variable"] = serde_json::json!(variable);
        }

        if let Some(value) = self.werkzeuge.to_stored() {
            entry["werkzeuge"] = serde_json::json!(value);
        }

        if let Some(value) = self.kontext {
            entry["kontext"] = serde_json::json!(value);
        }

        entry
    }
}

/// A tool call the model asks for.
#[derive(Clone, Debug, PartialEq)]
pub struct Griff {
    pub id: String,
    pub name: String,
    pub argumente: serde_json::Value,
}

/// A message in the conversation, provider-neutral.
///
/// Conversion into the provider's form happens only in the adapter. That
/// keeps the loop itself free of provider knowledge, and a third provider
/// costs an adapter instead of a rebuild.
#[derive(Clone, Debug)]
pub enum Nachricht {
    Nutzer(String),
    Modell {
        text: Option<String>,
        griffe: Vec<Griff>,
    },
    Ergebnis {
        id: String,
        inhalt: String,
        fehler: bool,
    },
}

/// What one model turn returned.
#[derive(Clone, Debug)]
pub struct Antwort {
    pub text: Option<String>,
    pub griffe: Vec<Griff>,
    pub marken: Option<(u64, u64)>,
}

/// Extracts the arguments of a tool call, in **both** shapes.
///
/// Ollama's OpenAI-compatible endpoint returns `arguments` as a **string**
/// containing JSON, the native endpoint as an **object**. Both are in the
/// wild, and code that accepts only one fails on a provider switch at a spot
/// that looks like a model error.
fn read_arguments(value: Option<&serde_json::Value>) -> serde_json::Value {
    match value {
        Some(serde_json::Value::String(text)) => {
            if text.trim().is_empty() {
                return serde_json::json!({});
            }

            serde_json::from_str(text).unwrap_or_else(|_| serde_json::json!({}))
        }
        Some(object @ serde_json::Value::Object(_)) => object.clone(),
        _ => serde_json::json!({}),
    }
}

/// Extracts a tool call from the **text** of the answer.
///
/// **Why this is needed.** Measured with `qwen2.5:14b` on Ollama: of three
/// identical requests without a system prompt, two came back as a proper
/// tool call and one as text:
///
/// ```text
/// ичество
/// {"name": "probe_laufzeit", "arguments": {}}
/// </tool_call>
/// ```
///
/// The leaked `</tool_call>` shows the cause: Ollama wraps tool calls in
/// tags and parses them back on receipt. If the model stumbles on the opening
/// part, the parse fails and the finished call lands unparsed in the text
/// field. The model did its job; the shape broke on the way.
///
/// A loop that gives up here loses a whole turn to an error that belongs to
/// neither the loop nor the model.
///
/// **The guard against phantom calls:** only a name from the **offered**
/// list is accepted. Otherwise a model talking about JSON ("you could send
/// `{"name": "delete"}`") would trigger a call by accident.
pub fn griff_aus_text(text: &str, known: &[&str]) -> Option<Griff> {
    let clean = text
        .replace("<tool_call>", " ")
        .replace("</tool_call>", " ");

    for start in clean
        .char_indices()
        .filter(|(_, c)| *c == '{')
        .map(|(i, _)| i)
    {
        let Some(end) = object_end(&clean, start) else {
            continue;
        };

        let Ok(value) = serde_json::from_str::<serde_json::Value>(&clean[start..end]) else {
            continue;
        };

        let Some(name) = value.get("name").and_then(|n| n.as_str()) else {
            continue;
        };

        if !known.contains(&name) {
            continue;
        }

        return Some(Griff {
            id: format!("aus_text_{name}"),
            name: name.to_string(),
            argumente: read_arguments(value.get("arguments").or_else(|| value.get("parameters"))),
        });
    }

    None
}

/// Finds the end of the JSON object that starts at `start`.
///
/// Counts braces and skips strings: a brace inside a value must not shift
/// the count.
fn object_end(text: &str, start: usize) -> Option<usize> {
    let mut depth = 0_i32;
    let mut in_string = false;
    let mut escaped = false;

    for (i, c) in text[start..].char_indices() {
        if escaped {
            escaped = false;
            continue;
        }

        match c {
            '\\' if in_string => escaped = true,
            '"' => in_string = !in_string,
            '{' if !in_string => depth += 1,
            '}' if !in_string => {
                depth -= 1;

                if depth == 0 {
                    return Some(start + i + c.len_utf8());
                }
            }
            _ => {}
        }
    }

    None
}

/// Builds the tool list in the provider's form.
pub fn tools_for(form: Form, tools: &[serde_json::Value]) -> Vec<serde_json::Value> {
    tools
        .iter()
        .filter_map(|w| {
            let name = w.get("name")?.as_str()?;
            let description = w
                .get("description")
                .and_then(|d| d.as_str())
                .unwrap_or("No description.");
            let schema = w
                .get("inputSchema")
                .cloned()
                .unwrap_or_else(|| serde_json::json!({ "type": "object", "properties": {} }));

            Some(match form {
                Form::OpenAi => serde_json::json!({
                    "type": "function",
                    "function": {
                        "name": name,
                        "description": description,
                        "parameters": schema,
                    },
                }),
                Form::Anthropic => serde_json::json!({
                    "name": name,
                    "description": description,
                    "input_schema": schema,
                }),
            })
        })
        .collect()
}

/// Converts the conversation history into the provider's form.
pub fn history_for(form: Form, history: &[Nachricht]) -> Vec<serde_json::Value> {
    match form {
        Form::OpenAi => history_openai(history),
        Form::Anthropic => history_anthropic(history),
    }
}

fn history_openai(history: &[Nachricht]) -> Vec<serde_json::Value> {
    history
        .iter()
        .map(|n| match n {
            Nachricht::Nutzer(text) => serde_json::json!({ "role": "user", "content": text }),
            Nachricht::Modell { text, griffe } => {
                let mut entry = serde_json::json!({
                    "role": "assistant",
                    "content": text.clone().unwrap_or_default(),
                });

                if !griffe.is_empty() {
                    entry["tool_calls"] = serde_json::json!(griffe
                        .iter()
                        .map(|g| serde_json::json!({
                            "id": g.id,
                            "type": "function",
                            "function": {
                                "name": g.name,
                                // OpenAI expects the arguments as a string,
                                // not as an object.
                                "arguments": g.argumente.to_string(),
                            },
                        }))
                        .collect::<Vec<_>>());
                }

                entry
            }
            Nachricht::Ergebnis { id, inhalt, .. } => serde_json::json!({
                "role": "tool",
                "tool_call_id": id,
                "content": inhalt,
            }),
        })
        .collect()
}

fn history_anthropic(history: &[Nachricht]) -> Vec<serde_json::Value> {
    let mut output: Vec<serde_json::Value> = Vec::new();

    for n in history {
        match n {
            Nachricht::Nutzer(text) => output.push(serde_json::json!({
                "role": "user",
                "content": [{ "type": "text", "text": text }],
            })),
            Nachricht::Modell { text, griffe } => {
                let mut content: Vec<serde_json::Value> = Vec::new();

                if let Some(t) = text.as_deref().filter(|t| !t.trim().is_empty()) {
                    content.push(serde_json::json!({ "type": "text", "text": t }));
                }

                for g in griffe {
                    content.push(serde_json::json!({
                        "type": "tool_use",
                        "id": g.id,
                        "name": g.name,
                        "input": g.argumente,
                    }));
                }

                output.push(serde_json::json!({ "role": "assistant", "content": content }));
            }
            Nachricht::Ergebnis { id, inhalt, fehler } => {
                // Anthropic expects tool results as a **user** message.
                // Consecutive results belong in the same message, otherwise
                // the roles alternate illegally.
                let block = serde_json::json!({
                    "type": "tool_result",
                    "tool_use_id": id,
                    "content": inhalt,
                    "is_error": fehler,
                });

                match output.last_mut() {
                    Some(last)
                        if last.get("role").and_then(|r| r.as_str()) == Some("user")
                            && last.get("content").and_then(|c| c.as_array()).is_some_and(
                                |c| {
                                    c.iter().all(|b| {
                                        b.get("type").and_then(|t| t.as_str())
                                            == Some("tool_result")
                                    })
                                },
                            ) =>
                    {
                        if let Some(blocks) = last.get_mut("content").and_then(|c| c.as_array_mut())
                        {
                            blocks.push(block);
                        }
                    }
                    _ => output.push(serde_json::json!({
                        "role": "user",
                        "content": [block],
                    })),
                }
            }
        }
    }

    output
}

/// Reads the provider's answer.
pub fn antwort_lesen(form: Form, raw: &serde_json::Value) -> Result<Antwort, String> {
    if let Some(error) = raw.get("error") {
        let reason = error
            .get("message")
            .and_then(|m| m.as_str())
            .unwrap_or("no reason given");

        return Err(format!("The provider refuses: {reason}"));
    }

    match form {
        Form::OpenAi => answer_openai(raw),
        Form::Anthropic => answer_anthropic(raw),
    }
}

fn answer_openai(raw: &serde_json::Value) -> Result<Antwort, String> {
    let message = raw
        .pointer("/choices/0/message")
        .ok_or_else(|| "The answer has no message (/choices/0/message is missing).".to_string())?;

    let text = message
        .get("content")
        .and_then(|c| c.as_str())
        .map(str::to_string)
        .filter(|t| !t.trim().is_empty());

    let calls = message
        .get("tool_calls")
        .and_then(|g| g.as_array())
        .map_or_default(|list| {
            list.iter()
                .enumerate()
                .filter_map(|(nr, g)| {
                    let name = g.pointer("/function/name")?.as_str()?.to_string();

                    Some(Griff {
                        id: g
                            .get("id")
                            .and_then(|i| i.as_str())
                            .map_or_else(|| format!("griff_{nr}"), str::to_string),
                        name,
                        argumente: read_arguments(g.pointer("/function/arguments")),
                    })
                })
                .collect()
        });

    Ok(Antwort {
        text,
        griffe: calls,
        marken: token_counts(raw, "/usage/prompt_tokens", "/usage/completion_tokens"),
    })
}

fn answer_anthropic(raw: &serde_json::Value) -> Result<Antwort, String> {
    let content = raw
        .get("content")
        .and_then(|c| c.as_array())
        .ok_or_else(|| "The answer has no content (content is missing).".to_string())?;

    let mut texts: Vec<String> = Vec::new();
    let mut calls: Vec<Griff> = Vec::new();

    for block in content {
        match block.get("type").and_then(|t| t.as_str()) {
            Some("text") => {
                if let Some(t) = block.get("text").and_then(|t| t.as_str()) {
                    texts.push(t.to_string());
                }
            }
            Some("tool_use") => {
                if let (Some(id), Some(name)) = (
                    block.get("id").and_then(|i| i.as_str()),
                    block.get("name").and_then(|n| n.as_str()),
                ) {
                    calls.push(Griff {
                        id: id.to_string(),
                        name: name.to_string(),
                        argumente: block
                            .get("input")
                            .cloned()
                            .unwrap_or_else(|| serde_json::json!({})),
                    });
                }
            }
            _ => {}
        }
    }

    let joined = texts.join("\n");

    Ok(Antwort {
        text: Some(joined).filter(|t| !t.trim().is_empty()),
        griffe: calls,
        marken: token_counts(raw, "/usage/input_tokens", "/usage/output_tokens"),
    })
}

fn token_counts(raw: &serde_json::Value, input: &str, output: &str) -> Option<(u64, u64)> {
    Some((
        raw.pointer(input)?.as_u64()?,
        raw.pointer(output)?.as_u64().unwrap_or(0),
    ))
}

/// The URL the turn is sent to.
pub fn adresse(provider: &Anbieter) -> String {
    match provider.form {
        Form::OpenAi => format!("{}/chat/completions", provider.basis),
        Form::Anthropic => format!("{}/v1/messages", provider.basis),
    }
}

/// The request body for one turn.
pub fn nutzlast(
    provider: &Anbieter,
    history: &[Nachricht],
    tools: &[serde_json::Value],
    instructions: &str,
) -> serde_json::Value {
    let messages = history_for(provider.form, history);
    let offered = tools_for(provider.form, tools);

    match provider.form {
        Form::OpenAi => {
            // With OpenAI the instructions go in as the first message of the
            // history, not in a separate field.
            let mut all = vec![serde_json::json!({ "role": "system", "content": instructions })];
            all.extend(messages);

            let mut payload = serde_json::json!({
                "model": provider.modell,
                "messages": all,
            });

            if !offered.is_empty() {
                payload["tools"] = serde_json::json!(offered);
            }

            payload
        }
        Form::Anthropic => {
            let mut payload = serde_json::json!({
                "model": provider.modell,
                "max_tokens": 8192,
                "system": instructions,
                "messages": messages,
            });

            if !offered.is_empty() {
                payload["tools"] = serde_json::json!(offered);
            }

            payload
        }
    }
}

/// The HTTP headers the provider needs.
pub fn kopfzeilen(provider: &Anbieter) -> Result<BTreeMap<String, String>, String> {
    let mut headers = BTreeMap::new();
    headers.insert("Content-Type".to_string(), "application/json".to_string());

    if let Some(key) = provider.key()? {
        match provider.form {
            Form::OpenAi => {
                headers.insert("Authorization".to_string(), format!("Bearer {key}"));
            }
            Form::Anthropic => {
                headers.insert("x-api-key".to_string(), key);
                headers.insert("anthropic-version".to_string(), "2023-06-01".to_string());
            }
        }
    }

    Ok(headers)
}

// ---------------------------------------------------------------------------
// Store
// ---------------------------------------------------------------------------

fn store_path() -> Result<std::path::PathBuf, String> {
    Ok(crate::config::config_dir()?.join("anbieter.json"))
}

#[derive(Debug, Default)]
pub struct Ablage {
    pub anbieter: Vec<Anbieter>,
    pub standard: Option<String>,
}

impl Ablage {
    pub fn finden(&self, name: &str) -> Option<&Anbieter> {
        self.anbieter.iter().find(|a| a.name == name)
    }

    /// The provider for this run: the named one or the default.
    pub fn waehlen(&self, wanted: Option<&str>) -> Result<&Anbieter, String> {
        if let Some(name) = wanted {
            self.finden(name).ok_or_else(|| {
                format!(
                    "Provider '{name}' is not registered. Registered: {}",
                    self.names()
                )
            })
        } else {
            let default = self.standard.as_deref().ok_or_else(|| {
                "No default provider set. Set one with 'ai-brain-harness loop --default <name>'."
                    .to_string()
            })?;

            self.finden(default).ok_or_else(|| {
                format!(
                    "The default provider '{default}' is not registered. Registered: {}",
                    self.names()
                )
            })
        }
    }

    fn names(&self) -> String {
        if self.anbieter.is_empty() {
            return "none".to_string();
        }

        self.anbieter
            .iter()
            .map(|a| a.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

pub fn laden() -> Result<Ablage, String> {
    let path = store_path()?;

    if !path.exists() {
        return Ok(Ablage::default());
    }

    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;

    let raw: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("{} is not JSON: {e}", path.display()))?;

    let mut providers = Vec::new();

    if let Some(entries) = raw.get("anbieter").and_then(|a| a.as_object()) {
        for (name, value) in entries {
            providers.push(Anbieter::from_json(name, value)?);
        }
    }

    Ok(Ablage {
        anbieter: providers,
        standard: raw
            .get("standard")
            .and_then(|s| s.as_str())
            .map(str::to_string),
    })
}

pub fn sichern(store: &Ablage) -> Result<std::path::PathBuf, String> {
    let path = store_path()?;

    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }

    let mut entries = serde_json::Map::new();

    for a in &store.anbieter {
        entries.insert(a.name.clone(), a.to_json());
    }

    let mut raw = serde_json::json!({ "anbieter": entries });

    if let Some(default) = &store.standard {
        raw["standard"] = serde_json::json!(default);
    }

    let text = serde_json::to_string_pretty(&raw)
        .map_err(|e| format!("cannot serialize the providers: {e}"))?;

    std::fs::write(&path, format!("{text}\n"))
        .map_err(|e| format!("cannot write {}: {e}", path.display()))?;

    Ok(path)
}

pub fn befund_merken(name: &str, capable: bool, context: Option<u64>) -> Result<(), String> {
    let mut store = laden()?;

    let entry = store
        .anbieter
        .iter_mut()
        .find(|a| a.name == name)
        .ok_or_else(|| format!("Provider '{name}' is not registered."))?;

    entry.werkzeuge = if capable {
        Werkzeugfaehig::Ja
    } else {
        Werkzeugfaehig::Nein
    };

    // A context window that was not measured does **not** erase the last
    // measured one. Otherwise a failed measurement run would be worse than
    // none.
    if context.is_some() {
        entry.kontext = context;
    }

    sichern(&store)?;

    Ok(())
}

/// Estimates how many tokens a request body takes.
///
/// Rough rule: four characters per token. That is inaccurate and good
/// enough: the question is not an exact count but "does this fit at all,
/// roughly". A catalogue that blows the window three times over is caught
/// by any estimate.
pub fn marken_schaetzen(payload: &serde_json::Value) -> u64 {
    (payload.to_string().len() / 4) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    // -- Arguments in both shapes ---------------------------------------------

    #[test]
    fn arguments_as_string_are_read() {
        // This is what Ollama's OpenAI-compatible endpoint returns.
        let value = serde_json::json!("{\"pfad\":\"/tmp\"}");
        assert_eq!(
            read_arguments(Some(&value)),
            serde_json::json!({ "pfad": "/tmp" })
        );
    }

    #[test]
    fn arguments_as_object_are_read() {
        // This is what Ollama's native endpoint returns.
        let value = serde_json::json!({ "pfad": "/tmp" });
        assert_eq!(read_arguments(Some(&value)), value);
    }

    #[test]
    fn broken_arguments_give_empty_object() {
        let value = serde_json::json!("{das ist kein json");
        assert_eq!(read_arguments(Some(&value)), serde_json::json!({}));
    }

    // -- Tool call from text --------------------------------------------------

    /// Exactly the answer `qwen2.5:14b` returned: noise characters, the call
    /// and a leaked closing tag.
    const REAL_BROKEN_ANSWER: &str =
        "ичество\n{\"name\": \"probe_laufzeit\", \"arguments\": {}}\n</tool_call>";

    #[test]
    fn call_is_rescued_from_the_real_broken_answer() {
        let call = griff_aus_text(REAL_BROKEN_ANSWER, &["probe_laufzeit"])
            .expect("the call is in the text and must be found");

        assert_eq!(call.name, "probe_laufzeit");
        assert_eq!(call.argumente, serde_json::json!({}));
    }

    #[test]
    fn unknown_name_does_not_become_a_call() {
        // The guard against phantom calls: a model talking about JSON must
        // not trigger anything.
        assert!(griff_aus_text(
            "Du koenntest {\"name\": \"alles-loeschen\", \"arguments\": {}} schicken.",
            &["rechner-last"],
        )
        .is_none());
    }

    #[test]
    fn brace_in_string_does_not_shift_the_count() {
        // The brace in the value must be **unbalanced**, otherwise the test
        // checks nothing: with "echo }{" the two cancel out, and a count
        // without string handling happens to come out right.
        let call = griff_aus_text(
            "{\"name\": \"rechner-befehl\", \"arguments\": {\"befehl\": \"echo }\"}}",
            &["rechner-befehl"],
        )
        .expect("a brace in the value must not shift the end");

        assert_eq!(call.argumente, serde_json::json!({ "befehl": "echo }" }));
    }

    #[test]
    fn text_without_call_stays_without_call() {
        assert!(
            griff_aus_text("Der Rechner laeuft seit drei Wochen.", &["rechner-last"]).is_none()
        );
    }

    #[test]
    fn first_object_without_name_does_not_block_the_second() {
        let call = griff_aus_text(
            "{\"unfug\": 1} dann {\"name\": \"rechner-last\", \"arguments\": {}}",
            &["rechner-last"],
        )
        .expect("an object without a name must not end the search");

        assert_eq!(call.name, "rechner-last");
    }

    // -- Tool forms -----------------------------------------------------------

    fn one_tool() -> serde_json::Value {
        serde_json::json!({
            "name": "rechner-last",
            "description": "Laufzeit und Last.",
            "inputSchema": { "type": "object", "properties": {} },
        })
    }

    #[test]
    fn openai_form_wraps_in_function() {
        let built = tools_for(Form::OpenAi, &[one_tool()]);
        assert_eq!(built[0]["type"], "function");
        assert_eq!(built[0]["function"]["name"], "rechner-last");
        assert!(built[0]["function"]["parameters"].is_object());
    }

    #[test]
    fn anthropic_form_uses_input_schema() {
        let built = tools_for(Form::Anthropic, &[one_tool()]);
        assert_eq!(built[0]["name"], "rechner-last");
        assert!(built[0]["input_schema"].is_object());
        assert!(built[0].get("function").is_none());
    }

    // -- History --------------------------------------------------------------

    fn history_with_two_results() -> Vec<Nachricht> {
        vec![
            Nachricht::Nutzer("Wie geht es dem Rechner?".to_string()),
            Nachricht::Modell {
                text: None,
                griffe: vec![
                    Griff {
                        id: "a".to_string(),
                        name: "rechner-last".to_string(),
                        argumente: serde_json::json!({}),
                    },
                    Griff {
                        id: "b".to_string(),
                        name: "rechner-platte".to_string(),
                        argumente: serde_json::json!({}),
                    },
                ],
            },
            Nachricht::Ergebnis {
                id: "a".to_string(),
                inhalt: "up 3 weeks".to_string(),
                fehler: false,
            },
            Nachricht::Ergebnis {
                id: "b".to_string(),
                inhalt: "42% belegt".to_string(),
                fehler: false,
            },
        ]
    }

    #[test]
    fn openai_arguments_go_out_as_string() {
        let built = history_for(Form::OpenAi, &history_with_two_results());

        // OpenAI expects a string. An object is rejected with 400.
        assert!(built[1]["tool_calls"][0]["function"]["arguments"].is_string());
        assert_eq!(built[2]["role"], "tool");
        assert_eq!(built[2]["tool_call_id"], "a");
    }

    #[test]
    fn anthropic_merges_several_results_into_one_message() {
        let built = history_for(Form::Anthropic, &history_with_two_results());

        // User, model, ONE result block, not two. Anthropic rejects two user
        // messages in a row.
        assert_eq!(built.len(), 3, "two results belong in one message");
        assert_eq!(built[2]["role"], "user");
        assert_eq!(
            built[2]["content"].as_array().map(Vec::len),
            Some(2),
            "both results must be in the same message"
        );
        assert_eq!(built[2]["content"][0]["type"], "tool_result");
    }

    #[test]
    fn anthropic_arguments_stay_an_object() {
        let history = vec![Nachricht::Modell {
            text: None,
            griffe: vec![Griff {
                id: "a".to_string(),
                name: "rechner-befehl".to_string(),
                argumente: serde_json::json!({ "befehl": "uptime" }),
            }],
        }];

        let built = history_for(Form::Anthropic, &history);
        assert!(built[0]["content"][0]["input"].is_object());
    }

    #[test]
    fn message_after_result_starts_a_new_message() {
        let mut history = history_with_two_results();
        history.push(Nachricht::Nutzer("Und die Platte?".to_string()));

        let built = history_for(Form::Anthropic, &history);

        // The user question must NOT slip into the result block.
        assert_eq!(built.len(), 4);
        assert_eq!(built[3]["content"][0]["type"], "text");
    }

    // -- Reading answers ------------------------------------------------------

    #[test]
    fn openai_answer_is_read() {
        let raw = serde_json::json!({
            "choices": [{ "message": {
                "content": null,
                "tool_calls": [{
                    "id": "call_1",
                    "function": { "name": "rechner-last", "arguments": "{}" },
                }],
            }}],
            "usage": { "prompt_tokens": 100, "completion_tokens": 20 },
        });

        let answer = antwort_lesen(Form::OpenAi, &raw).expect("readable");
        assert_eq!(answer.griffe.len(), 1);
        assert_eq!(answer.griffe[0].name, "rechner-last");
        assert_eq!(answer.marken, Some((100, 20)));
    }

    #[test]
    fn openai_answer_without_id_gets_one() {
        // Measured: Ollama's native endpoint returns `index` instead of `id`.
        let raw = serde_json::json!({
            "choices": [{ "message": {
                "tool_calls": [{ "function": { "name": "rechner-last", "arguments": {} } }],
            }}],
        });

        let answer = antwort_lesen(Form::OpenAi, &raw).expect("readable");
        assert!(
            !answer.griffe[0].id.is_empty(),
            "without an id the result cannot be matched to its call"
        );
    }

    #[test]
    fn anthropic_answer_is_read() {
        let raw = serde_json::json!({
            "content": [
                { "type": "text", "text": "Ich sehe nach." },
                { "type": "tool_use", "id": "toolu_1", "name": "rechner-last", "input": {} },
            ],
            "usage": { "input_tokens": 50, "output_tokens": 10 },
        });

        let answer = antwort_lesen(Form::Anthropic, &raw).expect("readable");
        assert_eq!(answer.text.as_deref(), Some("Ich sehe nach."));
        assert_eq!(answer.griffe[0].id, "toolu_1");
        assert_eq!(answer.marken, Some((50, 10)));
    }

    #[test]
    fn provider_error_becomes_error() {
        let raw = serde_json::json!({ "error": { "message": "model not found" } });
        let error = antwort_lesen(Form::OpenAi, &raw).expect_err("must fail");
        assert!(error.contains("model not found"), "{error}");
    }

    // -- Capability -----------------------------------------------------------

    #[test]
    fn missing_value_is_unmeasured_not_incapable() {
        // The difference is the whole point: `Ungemessen` asks for a
        // measurement, `Nein` claims a result.
        assert_eq!(
            Werkzeugfaehig::from_stored(None),
            Werkzeugfaehig::Ungemessen
        );
        assert_eq!(
            Werkzeugfaehig::from_stored(Some(false)),
            Werkzeugfaehig::Nein
        );
        assert_eq!(Werkzeugfaehig::from_stored(Some(true)), Werkzeugfaehig::Ja);
    }

    #[test]
    fn unmeasured_is_not_written_to_the_store() {
        let a = Anbieter {
            name: "x".to_string(),
            form: Form::OpenAi,
            basis: "http://x".to_string(),
            modell: "m".to_string(),
            schluessel_variable: None,
            werkzeuge: Werkzeugfaehig::Ungemessen,
            kontext: None,
        };

        assert!(
            a.to_json().get("werkzeuge").is_none(),
            "unmeasured means: no entry, not 'false'"
        );
    }

    #[test]
    fn form_rejects_unknown() {
        assert!(Form::lesen("ollama").is_err());
        assert_eq!(Form::lesen("openai").unwrap(), Form::OpenAi);
    }

    #[test]
    fn missing_key_names_the_variable() {
        let a = Anbieter {
            name: "openrouter".to_string(),
            form: Form::OpenAi,
            basis: "http://x".to_string(),
            modell: "m".to_string(),
            schluessel_variable: Some("GIBT_ES_NICHT_12345".to_string()),
            werkzeuge: Werkzeugfaehig::Ja,
            kontext: None,
        };

        let error = a.key().expect_err("must fail");
        assert!(error.contains("GIBT_ES_NICHT_12345"), "{error}");
    }

    #[test]
    fn anthropic_headers_use_x_api_key() {
        std::env::set_var("TEST_SCHLUESSEL_ANBIETER", "sk-test");

        let a = Anbieter {
            name: "anthropic".to_string(),
            form: Form::Anthropic,
            basis: "https://api.anthropic.com".to_string(),
            modell: "claude-opus-5".to_string(),
            schluessel_variable: Some("TEST_SCHLUESSEL_ANBIETER".to_string()),
            werkzeuge: Werkzeugfaehig::Ja,
            kontext: None,
        };

        let headers = kopfzeilen(&a).expect("key is set");
        assert_eq!(
            headers.get("x-api-key").map(String::as_str),
            Some("sk-test")
        );
        assert!(
            headers.contains_key("anthropic-version"),
            "Anthropic rejects requests without a version"
        );
        assert!(!headers.contains_key("Authorization"));

        std::env::remove_var("TEST_SCHLUESSEL_ANBIETER");
    }

    #[test]
    fn urls_differ_per_form() {
        let build = |form| Anbieter {
            name: "x".to_string(),
            form,
            basis: "https://h".to_string(),
            modell: "m".to_string(),
            schluessel_variable: None,
            werkzeuge: Werkzeugfaehig::Ja,
            kontext: None,
        };

        assert_eq!(adresse(&build(Form::OpenAi)), "https://h/chat/completions");
        assert_eq!(adresse(&build(Form::Anthropic)), "https://h/v1/messages");
    }

    #[test]
    fn openai_payload_puts_instructions_first() {
        let a = Anbieter {
            name: "x".to_string(),
            form: Form::OpenAi,
            basis: "https://h".to_string(),
            modell: "m".to_string(),
            schluessel_variable: None,
            werkzeuge: Werkzeugfaehig::Ja,
            kontext: None,
        };

        let built = nutzlast(
            &a,
            &[Nachricht::Nutzer("hallo".to_string())],
            &[],
            "sei knapp",
        );
        assert_eq!(built["messages"][0]["role"], "system");
        assert_eq!(built["messages"][0]["content"], "sei knapp");
        assert!(
            built.get("system").is_none(),
            "OpenAI has no separate system field"
        );
    }

    #[test]
    fn anthropic_payload_puts_instructions_in_own_field() {
        let a = Anbieter {
            name: "x".to_string(),
            form: Form::Anthropic,
            basis: "https://h".to_string(),
            modell: "m".to_string(),
            schluessel_variable: None,
            werkzeuge: Werkzeugfaehig::Ja,
            kontext: None,
        };

        let built = nutzlast(
            &a,
            &[Nachricht::Nutzer("hallo".to_string())],
            &[],
            "sei knapp",
        );
        assert_eq!(built["system"], "sei knapp");
        assert_eq!(built["messages"][0]["role"], "user");
        assert!(
            built["max_tokens"].is_number(),
            "Anthropic requires max_tokens"
        );
    }

    #[test]
    fn empty_tool_list_gives_no_tools_field() {
        let a = Anbieter {
            name: "x".to_string(),
            form: Form::OpenAi,
            basis: "https://h".to_string(),
            modell: "m".to_string(),
            schluessel_variable: None,
            werkzeuge: Werkzeugfaehig::Ja,
            kontext: None,
        };

        let built = nutzlast(&a, &[], &[], "x");
        assert!(
            built.get("tools").is_none(),
            "some providers reject an empty tools field"
        );
    }
}
