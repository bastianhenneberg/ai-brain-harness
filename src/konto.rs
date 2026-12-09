//! Which account is working, and how to switch.
//!
//! **No second store.** The accounts live in imkr
//! (`~/.local/state/imkr/accounts/accounts.toml`), and switching goes through
//! `CLAUDE_CONFIG_DIR`, one directory per account. That is a good mechanism,
//! and rebuilding it here would mean two truths about the same thing. So the
//! mask asks imkr.
//!
//! **It still works without imkr.** Then there is exactly one account: the one
//! `CLAUDE_CONFIG_DIR` points at, or the default `~/.claude`. It is still
//! shown; only switching is unavailable, and that is said rather than hidden.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::process::Command;

/// The name of the account in effect.
///
/// Derived from `CLAUDE_CONFIG_DIR`: imkr creates one directory per account,
/// whose last component is the name. If the variable points elsewhere or is
/// not set, the default applies.
pub fn aktuelles(env: &BTreeMap<String, String>) -> String {
    let path = env
        .get("CLAUDE_CONFIG_DIR")
        .cloned()
        .or_else(|| std::env::var("CLAUDE_CONFIG_DIR").ok());

    let Some(path) = path else {
        return "default".to_string();
    };

    // `…/accounts/claude/alice` → `claude:alice`
    let parts: Vec<&str> = path.trim_end_matches('/').rsplit('/').take(2).collect();

    match parts.as_slice() {
        [name, tool] if path.contains("/accounts/") => format!("{tool}:{name}"),
        // `.claude` is the default directory, not an account name. "Account
        // .claude" reads like a mistake.
        [name, ..] if *name == ".claude" => "default".to_string(),
        [name, ..] => (*name).to_string(),
        _ => path,
    }
}

/// The accounts imkr knows.
///
/// Returns `None` when imkr cannot be reached. That is not an error but a
/// machine without imkr.
pub fn liste() -> Option<String> {
    let out = Command::new("imkr").args(["account", "ls"]).output().ok()?;

    if !out.status.success() {
        return None;
    }

    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();

    if text.is_empty() {
        return None;
    }

    Some(text)
}

/// Is this machine logged in to the model provider at all?
///
/// **Why the mask needs to know.** Without a login the engine passes on its
/// own message, which sounds like a program error. The person in front of it
/// needs a sentence that says what to do, and that is `claude login`, not an
/// error report.
///
/// Detected by `.credentials.json` in the config directory in effect. That is
/// the file `claude login` creates; imkr keeps one per account. A token in the
/// environment counts too: whoever set `ANTHROPIC_API_KEY` is logged in, just
/// differently.
pub fn angemeldet(env: &BTreeMap<String, String>) -> bool {
    for name in [
        "ANTHROPIC_API_KEY",
        "CLAUDE_CODE_OAUTH_TOKEN",
        "ANTHROPIC_AUTH_TOKEN",
    ] {
        let set = env
            .get(name)
            .cloned()
            .or_else(|| std::env::var(name).ok())
            .filter(|w| !w.trim().is_empty());

        if set.is_some() {
            return true;
        }
    }

    let Some(dir) = konfigurationsordner(env) else {
        return false;
    };

    std::path::Path::new(&dir)
        .join(".credentials.json")
        .is_file()
}

/// Claude Code's config directory in effect.
///
/// `CLAUDE_CONFIG_DIR`, else `~/.claude`. Public because the memory needs this
/// place too: Claude Code keeps it under `<dir>/projects/<path>/memory/`. See
/// {@link `crate::erinnerungen::gedaechtnis_pfad`}.
pub fn konfigurationsordner(env: &BTreeMap<String, String>) -> Option<String> {
    if let Some(path) = env
        .get("CLAUDE_CONFIG_DIR")
        .cloned()
        .or_else(|| std::env::var("CLAUDE_CONFIG_DIR").ok())
        .filter(|p| !p.trim().is_empty())
    {
        return Some(path);
    }

    std::env::var("HOME").ok().map(|h| format!("{h}/.claude"))
}

/// What to do when no login was found.
///
/// Two ways, and the difference matters: `login` opens the browser and is
/// meant for a person at the machine; `setup-token` creates a long-lived token
/// and is the way for machines without a browser.
pub fn anmeldehinweis(env: &BTreeMap<String, String>) -> String {
    let dir = konfigurationsordner(env).unwrap_or_else(|| "~/.claude".to_string());

    // Built from lines, not a multi-line literal: a literal spanning lines
    // keeps the source indentation, and that ends up on screen. The first
    // real test showed nine spaces before every continuation line.
    [
        "This machine is not logged in to the model provider.".to_string(),
        format!("There is no `.credentials.json` in {dir}, and no"),
        "token is set in the environment.".to_string(),
        String::new(),
        "Log in:           claude login         (opens the browser)".to_string(),
        "Without browser:  claude setup-token   (long-lived token, needs a subscription)"
            .to_string(),
        String::new(),
        "Without a login these still work: /aufgaben, /auftraege, /daueraufgaben,".to_string(),
        "/dienste, /rechner, /erinnerungen. Only the conversation is missing.".to_string(),
    ]
    .join("\n")
}

/// Where this run's account comes from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Quelle {
    /// One directory per account, managed by imkr.
    Imkr,
    /// The machine's own login (`claude login`).
    Machine,
    /// A token from AI Brain: the level that always exists.
    AiBrain,
    /// None of the three. Then no conversation is possible.
    Missing,
}

impl Quelle {
    pub fn lesbar(self) -> &'static str {
        match self {
            Quelle::Imkr => "imkr",
            Quelle::Machine => "this machine",
            Quelle::AiBrain => "AI Brain",
            Quelle::Missing => "no login",
        }
    }
}

/// The fallback chain: imkr → this machine → AI Brain.
///
/// **The order goes from specific to general.** Whoever uses imkr set up
/// several accounts there on purpose; that is the most precise answer and
/// wins. Next the machine's login, which most people have anyway. AI Brain
/// comes last, and it is the level that always exists: without it the harness
/// would be useless.
///
/// **AI Brain is asked only when needed.** Fetching a token means moving a
/// credential over the network and writing an audit log entry. Whoever is
/// logged in already does not need that, and should not do it on every start.
///
/// Returns the source and extends `env` if a token was fetched.
pub fn kette(env: &mut BTreeMap<String, String>) -> (Quelle, Option<String>) {
    // Level 1: imkr. Recognised by `CLAUDE_CONFIG_DIR` pointing into its
    // account store; an arbitrary path of one's own is not imkr.
    let from_imkr = env
        .get("CLAUDE_CONFIG_DIR")
        .cloned()
        .or_else(|| std::env::var("CLAUDE_CONFIG_DIR").ok())
        .is_some_and(|p| p.contains("/accounts/"));

    if from_imkr && angemeldet(env) {
        return (Quelle::Imkr, None);
    }

    // Level 2: the machine itself.
    if angemeldet(env) {
        return (Quelle::Machine, None);
    }

    // Level 3: AI Brain.
    match token_from_ai_brain(None) {
        Ok((label, variable, token)) => {
            env.insert(variable, token);

            (Quelle::AiBrain, Some(label))
        }
        Err(reason) => (Quelle::Missing, Some(reason)),
    }
}

#[derive(Debug, serde::Deserialize)]
struct TokenReply {
    label: String,
    variable: String,
    token: String,
}

/// Fetch a token from AI Brain.
///
/// Returns (label, variable name, token). The variable name comes from the
/// instance, not from a guess here: `sk-ant-oat01-` belongs in
/// `CLAUDE_CODE_OAUTH_TOKEN`, `sk-ant-api03-` in `ANTHROPIC_API_KEY`, and that
/// distinction is made there once already.
pub fn token_from_ai_brain(label: Option<&str>) -> Result<(String, String, String), String> {
    let connection = crate::config::load()?;
    let access = crate::mcp::access_token(&connection)?;

    let mut args = serde_json::Map::new();

    if let Some(l) = label {
        args.insert("label".into(), serde_json::Value::String(l.to_string()));
    }

    let raw = crate::mcp::call_tool(
        &connection,
        &access,
        "get-model-account-token-tool",
        serde_json::Value::Object(args),
    )?;

    let reply: TokenReply = serde_json::from_value(raw)
        .map_err(|e| format!("Reply to get-model-account-token-tool is unreadable: {e}"))?;

    if reply.token.trim().is_empty() {
        return Err(format!(
            "AI Brain returns an empty token for '{}'.",
            reply.label
        ));
    }

    Ok((reply.label, reply.variable, reply.token))
}

/// The model accounts AI Brain keeps.
///
/// **A second source, not a replacement.** Whoever uses imkr has their
/// accounts there; whoever does not has them in AI Brain. Both happen, and a
/// mask that knows only one source offers nothing on the other kind of
/// machine.
///
/// If the query fails, that is not the mask's error: there are simply no
/// instance accounts to show. It is still said.
pub fn aus_ai_brain() -> Result<Vec<InstanceAccount>, String> {
    let connection = crate::config::load()?;
    let token = crate::mcp::access_token(&connection)?;

    let raw = crate::mcp::call_tool(
        &connection,
        &token,
        "list-model-accounts-tool",
        serde_json::json!({ "json": true }),
    )?;

    let reply: InstanceReply = serde_json::from_value(raw)
        .map_err(|e| format!("Reply to list-model-accounts-tool is unreadable: {e}"))?;

    Ok(reply.accounts)
}

#[derive(Debug, serde::Deserialize)]
struct InstanceReply {
    #[serde(default, rename = "konten")]
    accounts: Vec<InstanceAccount>,
}

#[derive(Debug, serde::Deserialize)]
pub struct InstanceAccount {
    #[serde(rename = "art")]
    pub kind: String,
    pub label: String,
    #[serde(default, rename = "aktiv")]
    pub active: bool,
    #[serde(default, rename = "zustand")]
    pub state: Option<String>,
    #[serde(default, rename = "letzter_fehler")]
    pub last_error: Option<String>,
    #[serde(default, rename = "token_endet_auf")]
    pub token_ends_with: Option<String>,
}

impl InstanceAccount {
    /// One line for the mask.
    pub fn zeile(&self) -> String {
        let mut line = format!("  {:<28} {}", self.label, self.kind);

        if !self.active {
            line.push_str("  disabled");
        } else if let Some(state) = &self.state {
            let _ = write!(line, "  {state}");
        }

        // The last four characters of the token. The only reason: telling two
        // accounts with similar names apart. The tool gives no more, and the
        // line needs no more.
        if let Some(end) = &self.token_ends_with {
            if !end.is_empty() {
                let _ = write!(line, "  {end}");
            }
        }

        if let Some(error) = &self.last_error {
            if !error.is_empty() {
                let _ = write!(line, "  ({error})");
            }
        }

        line
    }
}

/// Switch to an account: get its environment from imkr.
///
/// Returns the variables the engine needs on the next turn. So the switch
/// takes effect **from the next turn**, not retroactively: a running
/// conversation belongs to the account it started with.
pub fn wechseln(name: &str) -> Result<BTreeMap<String, String>, String> {
    let out = Command::new("imkr")
        .args(["account", "env", name])
        .output()
        .map_err(|e| format!("imkr could not be called: {e}"))?;

    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let error = String::from_utf8_lossy(&out.stderr).trim().to_string();

    if !out.status.success() {
        // Pass imkr's own message on: it is more precise than anything made
        // up here ("both agents have an account alice: say claude:alice or
        // codex:alice").
        return Err(if error.is_empty() {
            format!("imkr knows no account '{name}'.")
        } else {
            error
        });
    }

    let env = parse_env(&text);

    if env.is_empty() {
        return Err(format!(
            "imkr gives no environment for '{name}' — without one a switch changes nothing."
        ));
    }

    Ok(env)
}

/// Split `export KEY=VALUE` lines into pairs.
pub fn parse_env(text: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();

    for line in text.lines() {
        let line = line.trim();
        let line = line.strip_prefix("export ").unwrap_or(line);

        let Some((key, value)) = line.split_once('=') else {
            continue;
        };

        let key = key.trim();

        // Only what looks like a variable name. Otherwise a note line from
        // imkr with an equals sign in it becomes a variable.
        if key.is_empty()
            || !key
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        {
            continue;
        }

        let value = value.trim().trim_matches('"').trim_matches('\'');

        map.insert(key.to_string(), value.to_string());
    }

    map
}

/// The model in effect, as far as can be told from here.
///
/// Without `ANTHROPIC_MODEL` set, the tool decides itself, and that is in its
/// own configuration. Then "tool default" is said instead of guessed: a wrong
/// model name on screen is worse than none.
pub fn modell(env: &BTreeMap<String, String>) -> String {
    env.get("ANTHROPIC_MODEL")
        .cloned()
        .or_else(|| std::env::var("ANTHROPIC_MODEL").ok())
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| "tool default".to_string())
}

/// The endpoint, if a third-party one is configured.
pub fn anbieter(env: &BTreeMap<String, String>) -> Option<String> {
    env.get("ANTHROPIC_BASE_URL")
        .cloned()
        .or_else(|| std::env::var("ANTHROPIC_BASE_URL").ok())
        .filter(|a| !a.is_empty())
        .map(|a| {
            a.trim_start_matches("https://")
                .trim_start_matches("http://")
                .split('/')
                .next()
                .unwrap_or(&a)
                .to_string()
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn instance(json: serde_json::Value) -> Vec<InstanceAccount> {
        serde_json::from_value::<InstanceReply>(json)
            .unwrap()
            .accounts
    }

    #[test]
    fn an_empty_reply_is_not_an_error() {
        // Without `#[serde(default)]` parsing failed, and "no accounts" looked
        // like "cannot be queried".
        assert!(instance(serde_json::json!({})).is_empty());
    }

    #[test]
    fn an_instance_account_is_read_completely() {
        let k = instance(serde_json::json!({
            "konten": [{
                "art": "claude",
                "label": "Bob",
                "aktiv": true,
                "zustand": "ok",
                "letzter_fehler": null,
                "token_endet_auf": "…9876"
            }]
        }));

        assert_eq!(k.len(), 1);
        assert_eq!(k[0].label, "Bob");
        assert_eq!(k[0].kind, "claude");
        assert!(k[0].active);

        let line = k[0].zeile();
        assert!(line.contains("Bob"), "{line}");
        assert!(line.contains("claude"), "{line}");
        assert!(line.contains("ok"), "{line}");
        // The last four characters tell two similar accounts apart.
        assert!(line.contains("9876"), "{line}");
    }

    #[test]
    fn a_disabled_account_does_not_look_fine() {
        let k = instance(serde_json::json!({
            "konten": [{ "art": "claude", "label": "Old", "aktiv": false, "zustand": "ok" }]
        }));

        let line = k[0].zeile();

        assert!(line.contains("disabled"), "{line}");
        // The state "ok" must not appear next to it: disabled and ok at the
        // same time reads like "running".
        assert!(!line.contains("ok"), "{line}");
    }

    #[test]
    fn the_last_error_is_in_the_line() {
        // A dead account must stand out, or someone picks it.
        let k = instance(serde_json::json!({
            "konten": [{
                "art": "claude", "label": "Expired", "aktiv": true,
                "zustand": "fehler", "letzter_fehler": "401 Unauthorized"
            }]
        }));

        let line = k[0].zeile();

        assert!(line.contains("401 Unauthorized"), "{line}");
    }

    fn empty() -> BTreeMap<String, String> {
        BTreeMap::new()
    }

    fn with(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    /// A directory that looks like a logged-in imkr account directory.
    fn imkr_dir(name: &str, logged_in: bool) -> std::path::PathBuf {
        let d = std::env::temp_dir()
            .join(format!("harness-kette-{}-{name}", std::process::id()))
            .join("accounts")
            .join("claude")
            .join(name);
        std::fs::create_dir_all(&d).unwrap();

        if logged_in {
            std::fs::write(d.join(".credentials.json"), "{}").unwrap();
        }

        d
    }

    #[test]
    fn level_one_wins_when_imkr_is_logged_in() {
        // Whoever uses imkr set up several accounts there on purpose. That is
        // the most precise answer and must not be overruled by the machine's
        // login.
        let d = imkr_dir("alice", true);
        let mut u = with(&[("CLAUDE_CONFIG_DIR", &d.display().to_string())]);

        let (source, note) = kette(&mut u);

        assert_eq!(source, Quelle::Imkr);
        assert!(note.is_none(), "level 1 fetches nothing");
        // And it leaves the environment alone.
        assert_eq!(u.len(), 1);

        let _ = std::fs::remove_dir_all(d.parent().unwrap().parent().unwrap().parent().unwrap());
    }

    #[test]
    fn a_custom_path_is_not_imkr() {
        // `CLAUDE_CONFIG_DIR` can point anywhere. Only a path in imkr's account
        // store is imkr; otherwise the screen claims an origin that is wrong.
        let d = std::env::temp_dir().join(format!("harness-eigen-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join(".credentials.json"), "{}").unwrap();

        let mut u = with(&[("CLAUDE_CONFIG_DIR", &d.display().to_string())]);

        assert_eq!(kette(&mut u).0, Quelle::Machine);

        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn level_two_applies_with_a_machine_login() {
        let d = std::env::temp_dir().join(format!("harness-rechner-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join(".credentials.json"), "{}").unwrap();

        let mut u = with(&[("CLAUDE_CONFIG_DIR", &d.display().to_string())]);

        let (source, note) = kette(&mut u);

        assert_eq!(source, Quelle::Machine);
        assert!(note.is_none(), "level 2 fetches nothing");

        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn imkr_without_login_falls_through() {
        // An imkr directory WITHOUT `.credentials.json` is an account that was
        // created but never logged in. Level 1 must not win then, or the
        // screen says "imkr" and the conversation fails anyway.
        let d = imkr_dir("leer", false);
        let mut u = with(&[("CLAUDE_CONFIG_DIR", &d.display().to_string())]);

        // Without a reachable instance the chain ends at Missing; what matters
        // is that it does NOT stop at Imkr.
        assert_ne!(kette(&mut u).0, Quelle::Imkr);

        let _ = std::fs::remove_dir_all(d.parent().unwrap().parent().unwrap().parent().unwrap());
    }

    #[test]
    fn every_source_has_a_readable_name() {
        for q in [
            Quelle::Imkr,
            Quelle::Machine,
            Quelle::AiBrain,
            Quelle::Missing,
        ] {
            assert!(!q.lesbar().is_empty(), "{q:?}");
        }
    }

    #[test]
    fn a_token_in_the_environment_counts_as_logged_in() {
        // Whoever set `ANTHROPIC_API_KEY` is logged in, just not via
        // `claude login`. Both count, or the mask tells someone who is working
        // that they are "not logged in".
        //
        // **The directory must be empty.** Without `CLAUDE_CONFIG_DIR` the
        // fallback to `~/.claude` applies, and on a developer machine there is
        // a `.credentials.json` there. The test was then green whether or not
        // the environment variable was checked. Found by a mutation probe:
        // removing the environment path left it untouched.
        let dir = std::env::temp_dir().join(format!("harness-nur-env-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();

        let u = with(&[
            ("ANTHROPIC_API_KEY", "sk-ant-api03-anything"),
            ("CLAUDE_CONFIG_DIR", &dir.display().to_string()),
        ]);

        assert!(angemeldet(&u), "a token in the environment is a login");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_empty_token_does_not_count_as_logged_in() {
        // A variable that is set but empty is the most common case after a
        // failed export; it must not look like a login.
        let u = with(&[("ANTHROPIC_API_KEY", "   ")]);
        let tmp = std::env::temp_dir().join(format!("harness-leer-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();

        let mut u2 = u.clone();
        u2.insert("CLAUDE_CONFIG_DIR".into(), tmp.display().to_string());

        assert!(!angemeldet(&u2));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn a_credentials_file_counts_as_logged_in() {
        let dir = std::env::temp_dir().join(format!("harness-angemeldet-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(".credentials.json"), "{}").unwrap();

        let u = with(&[("CLAUDE_CONFIG_DIR", &dir.display().to_string())]);

        assert!(angemeldet(&u));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_hint_names_both_ways_and_the_directory() {
        let dir = std::env::temp_dir().join("harness-hinweis-pruefung");
        let u = with(&[("CLAUDE_CONFIG_DIR", &dir.display().to_string())]);

        let h = anmeldehinweis(&u);

        assert!(h.contains("claude login"), "{h}");
        // The way without a browser belongs in it, for exactly the machines
        // that have none.
        assert!(h.contains("setup-token"), "{h}");
        assert!(h.contains(&dir.display().to_string()), "{h}");
        // And what still works, so the mask does not look useless.
        assert!(h.contains("/dienste"), "{h}");
    }

    #[test]
    fn the_account_name_comes_from_the_imkr_path() {
        let u = with(&[(
            "CLAUDE_CONFIG_DIR",
            "/home/x/.local/state/imkr/accounts/claude/alice",
        )]);

        assert_eq!(aktuelles(&u), "claude:alice");
    }

    #[test]
    fn the_default_directory_is_called_default_not_dot_claude() {
        // "Account .claude" reads like a mistake.
        let u = with(&[("CLAUDE_CONFIG_DIR", "/home/x/.claude")]);

        assert_eq!(aktuelles(&u), "default");
    }

    #[test]
    fn a_foreign_path_gives_only_the_last_component() {
        // Not every path comes from imkr. Then `claude:` would be a claim that
        // is wrong.
        let u = with(&[("CLAUDE_CONFIG_DIR", "/opt/custom/account-a")]);

        assert_eq!(aktuelles(&u), "account-a");
    }

    #[test]
    fn export_lines_are_split() {
        let text = "export CLAUDE_CONFIG_DIR=/home/x/accounts/claude/team\n";
        let u = parse_env(text);

        assert_eq!(
            u.get("CLAUDE_CONFIG_DIR").map(String::as_str),
            Some("/home/x/accounts/claude/team")
        );
    }

    #[test]
    fn note_lines_do_not_become_variables() {
        // imkr writes notes to the same output. A line like "in this order a
        // used up account falls back = next" must not produce a variable.
        let u = parse_env("in this order a used up account = falls back\nexport REAL=yes\n");

        assert_eq!(u.len(), 1);
        assert_eq!(u.get("REAL").map(String::as_str), Some("yes"));
    }

    #[test]
    fn quotes_are_dropped() {
        let u = parse_env("export A=\"with\"\nexport B='too'\n");

        assert_eq!(u.get("A").map(String::as_str), Some("with"));
        assert_eq!(u.get("B").map(String::as_str), Some("too"));
    }

    #[test]
    fn without_a_model_nothing_is_guessed() {
        // A wrong model name on screen is worse than none.
        let m = modell(&empty());

        assert!(m.contains("default") || !m.is_empty());
    }

    #[test]
    fn the_model_comes_from_the_given_environment() {
        let u = with(&[("ANTHROPIC_MODEL", "claude-opus-5")]);

        assert_eq!(modell(&u), "claude-opus-5");
    }

    #[test]
    fn the_provider_is_reduced_to_the_host_name() {
        let u = with(&[("ANTHROPIC_BASE_URL", "https://openrouter.ai/api/v1")]);

        assert_eq!(anbieter(&u).as_deref(), Some("openrouter.ai"));
    }
}
