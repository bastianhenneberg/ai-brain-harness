//! MCP server over stdio.
//!
//! Claude Code starts this process and speaks JSON-RPC over stdin/stdout. We
//! pass every message on to the instance's MCP endpoint and return the
//! answer — with a valid token in front.
//!
//! This replaces the earlier special path, where this machine was attached to
//! the repository directory through `php artisan mcp:start brain`: no OAuth,
//! no device, not revocable and only runnable here. Now every machine takes
//! the same way over the domain.
//!
//! Two things are delicate here:
//!
//! * **stdout belongs to the protocol.** Any output that is not JSON-RPC
//!   breaks the connection, so all messages go to stderr.
//! * **Notifications have no answer.** JSON-RPC messages without an `id` are
//!   notifications; nothing may be written back for them, or the other side
//!   waits for an answer that never comes.

use crate::config::{self, Connection};
use serde::Deserialize;
use std::io::{BufRead, Read, Write};
use std::time::{Duration, Instant};

/// Timeout for one tool call to the instance.
///
/// **Without a timeout, one stuck connection stalls the whole session.** This
/// server handles stdin strictly in order: if one request hangs, everything
/// behind it waits. Seen exactly so — the MCP server of a 25-hour-old session
/// sat on four open sockets and every further tool call went nowhere, while
/// the same call through a fresh process answered in 0.4 s. From outside it
/// looked as if the instance were sick; it was not.
///
/// Chosen generously: `get-context-tool` returns six-figure character counts,
/// and aborting in the middle of a real answer would be worse than waiting.
/// What matters is not the value but that there is one.
const TOOL_TIMEOUT: Duration = Duration::from_secs(180);

/// Timeout for getting a token. Short: it is a small exchange, and without a
/// token nothing goes on anyway.
const TOKEN_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Deserialize)]
struct TokenResponse {
    access_token: String,
    #[serde(default = "default_expiry")]
    expires_in: u64,
}

fn default_expiry() -> u64 {
    3600
}

struct TokenCache {
    value: String,
    valid_until: Instant,
    /// Lifetime as the instance gave it, so the store on disk uses the same
    /// deadline as the memory cache — otherwise two rules run side by side.
    lifetime: u64,
}

pub fn serve() -> Result<(), String> {
    let connection = config::load()?;

    eprintln!(
        "ai-brain-harness: connected to {} as device \"{}\"",
        connection.base_url, connection.device_name
    );

    let mut cache: Option<TokenCache> = None;

    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();

    for line in stdin.lock().lines() {
        let line = line.map_err(|e| format!("cannot read stdin: {e}"))?;
        let trimmed = line.trim();

        if trimmed.is_empty() {
            continue;
        }

        let message: serde_json::Value = match serde_json::from_str(trimmed) {
            Ok(value) => value,
            Err(e) => {
                eprintln!("ai-brain-harness: skipped invalid JSON from Claude Code ({e})");
                continue;
            }
        };

        let is_notification = message.get("id").is_none();

        // **Own tools BEFORE the token.** The tunnel has nothing to do with
        // AI Brain: it opens the person's browser on their machine. Serving
        // it only after fetching a token makes it depend on something it
        // does not need — and useless while the instance is unreachable.
        if let Some(answer) = own_tool(&message) {
            if !is_notification {
                writeln!(stdout, "{answer}").map_err(|e| format!("cannot write stdout: {e}"))?;
                stdout
                    .flush()
                    .map_err(|e| format!("cannot flush stdout: {e}"))?;
            }

            continue;
        }

        let token = match token(&connection, &mut cache) {
            Ok(token) => token,
            Err(err) => {
                eprintln!("ai-brain-harness: {err}");

                if !is_notification {
                    respond_with_error(&mut stdout, &message, err.message())?;
                }

                continue;
            }
        };

        match forward(&connection, &token, trimmed) {
            Ok(Some(body)) => {
                if !is_notification {
                    let body = with_own_tools(&message, body);

                    writeln!(stdout, "{body}").map_err(|e| format!("cannot write stdout: {e}"))?;
                    stdout
                        .flush()
                        .map_err(|e| format!("cannot flush stdout: {e}"))?;
                }
            }
            Ok(None) => {
                // Empty answer — the normal case for notifications.
            }
            Err(err) => {
                eprintln!("ai-brain-harness: {err}");

                if !is_notification {
                    respond_with_error(&mut stdout, &message, &err)?;
                }
            }
        }
    }

    Ok(())
}

/// Margin before expiry, in seconds.
///
/// A token that expires in one second is already too old for a call that is
/// just starting — and the clocks of machine and server never agree exactly.
const TOKEN_MARGIN: i64 = 120;

/// The token as stored on disk. The field names are the file format.
#[derive(serde::Serialize, serde::Deserialize)]
struct StoredToken {
    access_token: String,
    #[serde(rename = "gueltig_bis")]
    valid_until: i64,
}

fn token_path() -> Option<std::path::PathBuf> {
    config::config_dir().ok().map(|d| d.join("token.json"))
}

/// Until when a token should count as valid.
///
/// A function of its own so the rule can be tested without setting a clock.
fn expiry(now: i64, lifetime: i64) -> i64 {
    now.saturating_add((lifetime - TOKEN_MARGIN).max(0))
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

fn stored_token() -> Option<String> {
    let raw = std::fs::read_to_string(token_path()?).ok()?;
    let stored: StoredToken = serde_json::from_str(&raw).ok()?;

    (stored.valid_until > now()).then_some(stored.access_token)
}

fn store_token(token: &str, lifetime: u64) -> Option<()> {
    let path = token_path()?;

    let content = serde_json::to_string(&StoredToken {
        access_token: token.to_string(),
        valid_until: expiry(now(), i64::try_from(lifetime).unwrap_or(i64::MAX)),
    })
    .ok()?;

    // The file holds a bearer token with an hour's lifetime.
    crate::config::geheim_schreiben(&path, content.as_bytes()).ok()?;

    Some(())
}

/// Throws a refused token out of the store.
///
/// Without this, a token the server had invalidated stayed for up to an hour
/// and EVERY call failed — with a message that looks like an error of the
/// instance.
pub fn token_verwerfen() {
    if let Some(path) = token_path() {
        let _ = std::fs::remove_file(path);
    }
}

/// Why no access token could be had.
///
/// **The two cases are not the same finding, and a person reads them
/// differently.** "The access is gone" means: pair again. "The instance does
/// not answer" means: wait or check the network. While both were a string,
/// every caller had to search it for words to tell them apart — and a
/// reworded message would have silently broken the distinction.
pub enum TokenFehler {
    /// The instance refuses the device access (401 at the token endpoint).
    /// Revoked under "My devices", or the secret no longer matches.
    Abgewiesen(String),
    /// Everything else: no network, timeout, unreadable answer.
    Sonst(String),
}

impl TokenFehler {
    pub fn message(&self) -> &str {
        match self {
            TokenFehler::Abgewiesen(m) | TokenFehler::Sonst(m) => m,
        }
    }
}

impl std::fmt::Display for TokenFehler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

/// An access token for a single command.
///
/// **Cached across processes, not only in memory.** The cache in [`serve`]
/// only helps the long-lived proxy; a short call starts, mints and ends. A
/// poller calling every 30 seconds would mint 120 tokens an hour — measured
/// on one machine: 600 to 760 an hour, because several pollers ran. Every
/// mint costs the instance almost half a second.
pub fn access_token(connection: &Connection) -> Result<String, String> {
    access_token_typisiert(connection).map_err(|e| e.message().to_string())
}

/// The same, with the reason as a type instead of a sentence.
///
/// For callers that must tell "signed out" from "unreachable" — `status`
/// does.
pub fn access_token_typisiert(connection: &Connection) -> Result<String, TokenFehler> {
    if let Some(token) = stored_token() {
        return Ok(token);
    }

    let mut cache = None;
    let value = token(connection, &mut cache)?;

    // Failing to store is no reason to abort the call — it only costs the
    // next call a mint.
    store_token(&value, cache.as_ref().map_or(3600, |c| c.lifetime));

    Ok(value)
}

/// Gets a token and keeps it until it has almost expired.
///
/// The 60-second buffer is not decoration: without it a token expires
/// between the check and its arrival at the server, and the call fails with a
/// 401 that has no visible cause.
fn token(connection: &Connection, cache: &mut Option<TokenCache>) -> Result<String, TokenFehler> {
    if let Some(cached) = cache {
        if Instant::now() < cached.valid_until {
            return Ok(cached.value.clone());
        }
    }

    let response = ureq::post(&connection.token_endpoint)
        .timeout(TOKEN_TIMEOUT)
        .set("Accept", "application/json")
        .send_form(&[
            ("grant_type", "client_credentials"),
            ("client_id", &connection.client_id),
            ("client_secret", &connection.client_secret),
            ("scope", &connection.scope),
        ])
        .map_err(|e| match e {
            ureq::Error::Status(401, _) => TokenFehler::Abgewiesen(format!(
                "The device access was refused. Was it revoked under \"My devices\"? \
                 Then pair again: ai-brain-harness connect {}",
                connection.base_url
            )),
            other => TokenFehler::Sonst(format!("Cannot get a token: {other}")),
        })?;

    let token: TokenResponse = response
        .into_json()
        .map_err(|e| TokenFehler::Sonst(format!("The token answer cannot be read: {e}")))?;

    let lifetime = Duration::from_secs(token.expires_in.saturating_sub(60).max(30));

    *cache = Some(TokenCache {
        value: token.access_token.clone(),
        valid_until: Instant::now() + lifetime,
        lifetime: token.expires_in,
    });

    Ok(token.access_token)
}

/// Calls a tool of the instance and returns its payload as JSON.
///
/// The `mcp` subcommand only passes other clients' requests through; here the
/// harness builds one itself. Both use the same channel and the same sign-in
/// — there is exactly one way to the instance, and that is MCP.
///
/// No `initialize` is needed: the HTTP transport is stateless, every request
/// carries its own sign-in.
pub fn call_tool(
    connection: &Connection,
    token: &str,
    name: &str,
    arguments: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let payload = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": name, "arguments": arguments },
    })
    .to_string();

    let body = forward(connection, token, &payload)?
        .ok_or_else(|| format!("The instance gave no answer to {name}."))?;

    let answer: serde_json::Value = serde_json::from_str(&payload_of(&body))
        .map_err(|e| format!("The answer to {name} cannot be read: {e}"))?;

    if let Some(error) = answer.get("error") {
        let reason = error
            .get("message")
            .and_then(|m| m.as_str())
            .unwrap_or("no reason given");

        return Err(format!("The instance refuses {name}: {reason}"));
    }

    let text = answer
        .pointer("/result/content/0/text")
        .and_then(|t| t.as_str())
        .ok_or_else(|| format!("The answer to {name} has no content."))?;

    // A refused call comes as an ordinary answer with `isError` — the text is
    // then a message, not JSON. Without this branch it failed as "unreadable
    // JSON" and the actual reason (say: the device belongs to someone else)
    // was lost.
    if answer
        .pointer("/result/isError")
        .and_then(serde_json::Value::as_bool)
        == Some(true)
    {
        return Err(text.to_string());
    }

    serde_json::from_str(text)
        .map_err(|e| format!("The content of {name} is not JSON: {e} — {text}"))
}

/// Like `call_tool`, but returns the text instead of reading it as JSON.
///
/// For tools that deliberately return prose (`get-task-tool` and relatives).
/// This does **not** break the rule "a program reads no prose": the text is
/// not taken apart here but handed to a language model — which is what it is
/// made for. Whoever wants fields out of such an answer needs a bundle tool,
/// not this function.
pub fn call_tool_text(
    connection: &Connection,
    token: &str,
    name: &str,
    arguments: serde_json::Value,
) -> Result<String, String> {
    let payload = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": name, "arguments": arguments },
    })
    .to_string();

    let body = forward(connection, token, &payload)?
        .ok_or_else(|| format!("The instance gave no answer to {name}."))?;

    let answer: serde_json::Value = serde_json::from_str(&payload_of(&body))
        .map_err(|e| format!("The answer to {name} cannot be read: {e}"))?;

    if let Some(error) = answer.get("error") {
        let reason = error
            .get("message")
            .and_then(|m| m.as_str())
            .unwrap_or("no reason given");

        return Err(format!("The instance refuses {name}: {reason}"));
    }

    let text = answer
        .pointer("/result/content/0/text")
        .and_then(|t| t.as_str())
        .ok_or_else(|| format!("The answer to {name} has no content."))?;

    if answer
        .pointer("/result/isError")
        .and_then(serde_json::Value::as_bool)
        == Some(true)
    {
        return Err(text.to_string());
    }

    Ok(text.to_string())
}

/// Pulls the JSON out of the answer.
///
/// By the protocol the instance may also answer as an event stream
/// (`text/event-stream`). Then the payload follows `data:`, and the rest are
/// framing lines a JSON parser fails on.
fn payload_of(body: &str) -> String {
    if !body.lines().any(|l| l.starts_with("data:")) {
        return body.trim().to_string();
    }

    body.lines()
        .filter_map(|l| l.strip_prefix("data:"))
        .map(str::trim)
        .rfind(|l| !l.is_empty())
        .unwrap_or("")
        .to_string()
}

fn forward(connection: &Connection, token: &str, payload: &str) -> Result<Option<String>, String> {
    // NOT `into_string()`: that caps at 10 MB and fails with "response too
    // big". An entry with a binary attachment is above that — `kami` brings a
    // 9 MB ZIP that grows to about 12 MB as Base64. The cap would hit exactly
    // the case Base64 encoding was introduced for.
    //
    // The limit stays, but generous: without any limit a misdirected answer
    // could fill the memory.
    const MAX_BODY: u64 = 256 * 1024 * 1024;

    let response = ureq::post(&connection.mcp_url)
        .timeout(TOOL_TIMEOUT)
        .set("Authorization", &format!("Bearer {token}"))
        .set("Content-Type", "application/json")
        .set("Accept", "application/json, text/event-stream")
        .send_string(payload)
        .map_err(|e| match e {
            ureq::Error::Status(code, resp) => {
                // A refused token does not belong in the store. Otherwise
                // every further call fails on the same token until it
                // expires, and the message points at the instance.
                if code == 401 {
                    token_verwerfen();
                }

                let body = resp.into_string().unwrap_or_default();
                format!("The instance answers with HTTP {code}: {}", body.trim())
            }
            other @ ureq::Error::Transport(_) => format!("Cannot reach the instance: {other}"),
        })?;

    let mut body = String::new();
    response
        .into_reader()
        .take(MAX_BODY)
        .read_to_string(&mut body)
        .map_err(|e| format!("The instance's answer cannot be read: {e}"))?;

    let trimmed = body.trim();

    if trimmed.is_empty() {
        return Ok(None);
    }

    Ok(Some(trimmed.to_string()))
}

/// Does this call belong to a tool the harness serves ITSELF?
///
/// Only `tools/call`, and only for the names `tunnel::fuer_mcp` knows.
/// Everything else goes to the instance unchanged — this server is a proxy
/// and should stay one.
fn own_tool(message: &serde_json::Value) -> Option<String> {
    if message.get("method").and_then(|m| m.as_str()) != Some("tools/call") {
        return None;
    }

    let name = message.pointer("/params/name")?.as_str()?;

    let arguments = message
        .pointer("/params/arguments")
        .cloned()
        .unwrap_or_else(|| serde_json::json!({}));

    let result = crate::tunnel::fuer_mcp(name, &arguments)?;
    let id = message
        .get("id")
        .cloned()
        .unwrap_or(serde_json::Value::Null);

    let (text, is_error) = match result {
        Ok(text) => (text, false),
        Err(reason) => (reason, true),
    };

    Some(
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "content": [{ "type": "text", "text": text }],
                "isError": is_error,
            },
        })
        .to_string(),
    )
}

/// Adds the own tools to a `tools/list` answer.
///
/// If that fails — unexpected answer shape, broken JSON — the instance's
/// answer goes through **unchanged**. Replacing half a tool list would be
/// worse than one without our three.
fn with_own_tools(message: &serde_json::Value, body: String) -> String {
    if message.get("method").and_then(|m| m.as_str()) != Some("tools/list") {
        return body;
    }

    // The event stream (`data:` lines) is left alone: the framing would have
    // to be rewritten too, and that is not worth it here.
    if body.lines().any(|l| l.starts_with("data:")) {
        return body;
    }

    let Ok(mut answer) = serde_json::from_str::<serde_json::Value>(&body) else {
        return body;
    };

    let Some(list) = answer
        .pointer_mut("/result/tools")
        .and_then(|t| t.as_array_mut())
    else {
        return body;
    };

    list.extend(crate::tunnel::werkzeuge());

    answer.to_string()
}

fn respond_with_error(
    stdout: &mut std::io::Stdout,
    request: &serde_json::Value,
    message: &str,
) -> Result<(), String> {
    let error = serde_json::json!({
        "jsonrpc": "2.0",
        "id": request.get("id").cloned().unwrap_or(serde_json::Value::Null),
        "error": {
            "code": -32000,
            "message": message,
        }
    });

    writeln!(stdout, "{error}").map_err(|e| format!("cannot write stdout: {e}"))?;
    stdout
        .flush()
        .map_err(|e| format!("cannot flush stdout: {e}"))?;

    Ok(())
}

/// Asks the instance which tools it offers.
///
/// **What for.** The harness' own loop must describe the tools to the model,
/// and the descriptions belong to the instance — not to a list here in the
/// harness. Such a list would be wrong from the next new tool in AI Brain on,
/// and silently so: the model would know nothing about it.
pub fn tools_list(connection: &Connection, token: &str) -> Result<Vec<serde_json::Value>, String> {
    let payload = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/list",
    })
    .to_string();

    let body = forward(connection, token, &payload)?
        .ok_or_else(|| "The instance gave no answer to tools/list.".to_string())?;

    let answer: serde_json::Value = serde_json::from_str(&payload_of(&body))
        .map_err(|e| format!("The answer to tools/list cannot be read: {e}"))?;

    if let Some(error) = answer.get("error") {
        let reason = error
            .get("message")
            .and_then(|m| m.as_str())
            .unwrap_or("no reason given");

        return Err(format!("The instance refuses tools/list: {reason}"));
    }

    Ok(answer
        .pointer("/result/tools")
        .and_then(|t| t.as_array())
        .cloned()
        .unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::{expiry, TOKEN_MARGIN};

    #[test]
    fn expiry_subtracts_the_margin_and_never_goes_negative() {
        // One hour lifetime, two minutes margin: valid for 58 minutes.
        assert_eq!(expiry(1_000, 3600), 1_000 + 3600 - TOKEN_MARGIN);

        // A lifetime SHORTER than the margin must not point into the past —
        // otherwise the token never counts and every call mints anew, exactly
        // the state the store fixes.
        assert_eq!(expiry(1_000, 60), 1_000);
        assert_eq!(expiry(1_000, 0), 1_000);

        // And the edge itself: exactly the margin means expiring now, not
        // negative.
        assert_eq!(expiry(1_000, TOKEN_MARGIN), 1_000);
    }

    use super::payload_of;

    /// Guards the `filter(..).last()` → `rfind` rewrite: changing a parse
    /// function without a test is a bet.
    #[test]
    fn payload_takes_the_last_data_field() {
        // The normal case: a plain JSON answer without SSE framing.
        assert_eq!(payload_of("  {\"ok\":true}  "), "{\"ok\":true}");

        // SSE: the LAST non-empty `data:` counts — MCP over HTTP answers as
        // an event stream, and comment and blank lines may come first.
        let stream = ": ping\n\
                     event: message\n\
                     data: {\"erste\":1}\n\
                     \n\
                     data:\n\
                     data: {\"letzte\":2}\n\
                     \n";
        assert_eq!(payload_of(stream), "{\"letzte\":2}");

        // Only empty data fields: empty string, no crash.
        assert_eq!(payload_of("data:\ndata:   \n"), "");

        // A single field without a space after the colon.
        assert_eq!(payload_of("data:{\"a\":1}"), "{\"a\":1}");
    }
}

#[cfg(test)]
mod proxy_tests {
    use super::*;

    #[test]
    fn only_tools_call_is_intercepted() {
        // Everything else is the instance's business. This server is a proxy.
        for method in ["tools/list", "initialize", "ping"] {
            let m = serde_json::json!({"jsonrpc":"2.0","id":1,"method":method});

            assert!(own_tool(&m).is_none(), "{method}");
        }
    }

    #[test]
    fn a_foreign_tool_goes_to_the_instance() {
        let m = serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": "list-tasks-tool", "arguments": {} },
        });

        assert!(own_tool(&m).is_none());
    }

    #[test]
    fn the_tool_list_is_extended() {
        let m = serde_json::json!({"jsonrpc":"2.0","id":1,"method":"tools/list"});
        let body = serde_json::json!({
            "jsonrpc": "2.0", "id": 1,
            "result": { "tools": [{ "name": "list-tasks-tool" }] },
        })
        .to_string();

        let extended = with_own_tools(&m, body);
        let value: serde_json::Value = serde_json::from_str(&extended).expect("readable");
        let names: Vec<&str> = value["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();

        assert!(
            names.contains(&"list-tasks-tool"),
            "the instance's tools stay"
        );
        assert!(names.contains(&"tunnel-start"));
        assert_eq!(names.len(), 4);
    }

    #[test]
    fn an_unexpected_answer_passes_unchanged() {
        // **Replacing half is worse than not extending.** Returning something
        // for an unknown shape here can swallow a whole tool list.
        let m = serde_json::json!({"jsonrpc":"2.0","id":1,"method":"tools/list"});

        for body in [
            "not json".to_string(),
            serde_json::json!({"result": {}}).to_string(),
            serde_json::json!({"error": {"message":"nein"}}).to_string(),
            "data: {\"result\":{\"tools\":[]}}\n".to_string(),
        ] {
            assert_eq!(
                with_own_tools(&m, body.clone()),
                body,
                "pass through unchanged"
            );
        }
    }

    #[test]
    fn another_method_is_not_extended() {
        let m = serde_json::json!({"jsonrpc":"2.0","id":1,"method":"tools/call"});
        let body = serde_json::json!({"result": {"tools": []}}).to_string();

        assert_eq!(with_own_tools(&m, body.clone()), body);
    }
}
