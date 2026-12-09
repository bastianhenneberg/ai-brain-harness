//! MCP servers from the repository — registered in Claude Code and Codex.
//!
//! A repository entry of type `mcp` is not a set of files but a server
//! definition: command, arguments, environment. `sync` writes it as
//! `mcpServers.<slug>` into every Claude configuration of the machine and
//! through `codex mcp add` into Codex.
//!
//! ## Why stricter than skills
//!
//! An MCP server is — like a hook — a command that runs on its own:
//! `npx -y @playwright/mcp@latest` loads code from npm and runs it as soon as
//! Claude Code starts. Therefore:
//!
//! * Only what is **explicitly** chosen on this machine is registered
//!   (`select`, list `slugs`). The "all" mode never takes MCP servers — the
//!   instance checks that for the manifest, and it is checked here again.
//! * A server of the same name that the harness did not write itself is not
//!   replaced silently — like a foreign skill.
//! * `--aufraeumen` only removes what the harness wrote itself and what is
//!   unchanged since.
//!
//! ## Where entries go
//!
//! Claude Code often has several configurations on one machine: the one in
//! the home directory, the one under `$CLAUDE_CONFIG_DIR` and one per imkr
//! account (`~/.local/state/imkr/accounts/claude/<account>/.claude.json`). A
//! server that is in only one of them is missing in every session of the
//! others — exactly what happened with `configure`, which only knew
//! `~/.claude.json`.
//!
//! ## How changes are detected
//!
//! As with files: per configuration file the harness keeps its own hash of
//! the entry as it wrote it. It only ever compares against this own value,
//! never against the server checksum.

use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

/// Key of the Codex entry in the sync state — next to the paths of the
/// Claude configurations.
pub const CODEX: &str = "codex";

/// What the instance delivers as the content of an `mcp` entry.
#[derive(Debug, Deserialize, Clone, PartialEq)]
pub struct Definition {
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Default: both. An entry meant only for Claude says so.
    #[serde(default = "all_targets")]
    pub targets: Vec<String>,
    /// If this holds e.g. `--executable-path`, the local browser is looked up
    /// and appended with this flag. Without a browser the flag is dropped.
    #[serde(default)]
    pub browser_flag: Option<String>,
}

fn all_targets() -> Vec<String> {
    vec!["claude".to_string(), "codex".to_string()]
}

impl Definition {
    pub fn fuer_claude(&self) -> bool {
        self.targets.iter().any(|t| t == "claude")
    }

    pub fn fuer_codex(&self) -> bool {
        self.targets.iter().any(|t| t == "codex")
    }

    /// The arguments as they apply on THIS machine.
    pub fn args_for(&self, browser: Option<&Path>) -> Vec<String> {
        let mut args = self.args.clone();

        if let (Some(flag), Some(path)) = (&self.browser_flag, browser) {
            if !flag.trim().is_empty() {
                args.push(flag.clone());
                args.push(path.to_string_lossy().to_string());
            }
        }

        args
    }

    /// The entry for `mcpServers.<slug>` in a Claude configuration.
    pub fn claude_eintrag(&self, browser: Option<&Path>) -> serde_json::Value {
        serde_json::json!({
            "type": "stdio",
            "command": self.command,
            "args": self.args_for(browser),
            "env": self.env,
        })
    }

    /// The same in the shape `codex mcp get --json` returns it — only the
    /// parts the harness sets itself.
    pub fn codex_eintrag(&self, browser: Option<&Path>) -> serde_json::Value {
        serde_json::json!({
            "command": self.command,
            "args": self.args_for(browser),
            "env": self.env,
        })
    }
}

/// Reads the content of an `mcp` entry.
///
/// The instance delivers the key `mcp` in the bundle: the definition, already
/// checked and filled with defaults. That one counts — the instance's rules
/// are not rebuilt here. Only when it is missing (older instance) is the file
/// `mcp.json` read from `files`. Without `command` it is no server, and
/// nothing is registered.
pub fn definition_lesen(bundle: &serde_json::Value) -> Result<Definition, String> {
    let raw =
        find_content(bundle).ok_or_else(|| "the entry holds no server definition".to_string())?;

    let value: serde_json::Value = match raw {
        serde_json::Value::String(text) => serde_json::from_str(text.trim())
            .map_err(|e| format!("the server definition is not valid JSON: {e}"))?,
        other => other.clone(),
    };

    let definition: Definition = serde_json::from_value(value)
        .map_err(|e| format!("the server definition is incomplete: {e}"))?;

    if definition.command.trim().is_empty() {
        return Err("the server definition names no command".to_string());
    }

    Ok(definition)
}

fn find_content(bundle: &serde_json::Value) -> Option<&serde_json::Value> {
    for field in ["mcp", "definition"] {
        if let Some(value) = bundle.get(field) {
            if !value.is_null() {
                return Some(value);
            }
        }
    }

    let files = bundle.get("files")?.as_array()?;

    files
        .iter()
        .find(|f| f.get("path").and_then(|p| p.as_str()) == Some("mcp.json"))
        .or_else(|| {
            files.iter().find(|f| {
                f.get("path")
                    .and_then(|p| p.as_str())
                    .is_some_and(|p| Path::new(p).extension().is_some_and(|e| e == "json"))
            })
        })
        .or_else(|| {
            if files.len() == 1 {
                files.first()
            } else {
                None
            }
        })
        .and_then(|f| f.get("content"))
}

// --------------------------------------------------------------- Browser ----

/// Looks for this machine's browser.
///
/// Same order as the chezmoi script this function comes from: Chromium
/// first, then Chrome. On macOS and Windows browsers are not on the PATH —
/// only the usual install locations help there.
pub fn browser_finden() -> Option<PathBuf> {
    find_browser_in(std::env::var_os("PATH"), &fixed_browser_locations())
}

pub fn find_browser_in(path: Option<OsString>, fixed_locations: &[PathBuf]) -> Option<PathBuf> {
    const NAMES: &[&str] = &[
        "chromium",
        "chromium-browser",
        "google-chrome-stable",
        "google-chrome",
        "chrome",
    ];

    if let Some(path) = path {
        for dir in std::env::split_paths(&path) {
            for name in NAMES {
                let candidate = dir.join(name);

                if candidate.is_file() {
                    return Some(candidate);
                }

                if cfg!(windows) {
                    let with_ext = dir.join(format!("{name}.exe"));

                    if with_ext.is_file() {
                        return Some(with_ext);
                    }
                }
            }
        }
    }

    fixed_locations.iter().find(|p| p.is_file()).cloned()
}

fn fixed_browser_locations() -> Vec<PathBuf> {
    let mut locations = vec![
        PathBuf::from("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"),
        PathBuf::from("/Applications/Chromium.app/Contents/MacOS/Chromium"),
    ];

    for variable in ["PROGRAMFILES", "PROGRAMFILES(X86)", "LOCALAPPDATA"] {
        if let Some(base) = std::env::var_os(variable) {
            locations.push(
                PathBuf::from(base)
                    .join("Google")
                    .join("Chrome")
                    .join("Application")
                    .join("chrome.exe"),
            );
        }
    }

    locations
}

// ------------------------------------------------- Claude configurations ----

/// All Claude configurations of this machine.
///
/// The one in the home directory always belongs — even if it does not exist
/// yet, since `configure` creates it too. The others only if they exist
/// already: an account that does not exist gets no invented configuration.
pub fn claude_konfigurationen(home: &Path, config_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = vec![home.join(".claude.json")];

    if let Some(dir) = config_dir {
        let path = dir.join(".claude.json");

        if path.is_file() {
            paths.push(path);
        }
    }

    let accounts = home
        .join(".local")
        .join("state")
        .join("imkr")
        .join("accounts")
        .join("claude");

    if let Ok(entries) = fs::read_dir(&accounts) {
        let mut found: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path().join(".claude.json"))
            .filter(|p| p.is_file())
            .collect();

        found.sort();
        paths.extend(found);
    }

    // The same place must not appear twice — in an imkr session
    // $CLAUDE_CONFIG_DIR points at exactly one of the accounts.
    let mut seen: BTreeSet<PathBuf> = BTreeSet::new();
    paths.retain(|p| seen.insert(fs::canonicalize(p).unwrap_or_else(|_| p.clone())));

    paths
}

/// The entry `mcpServers.<name>` of a configuration, if there is one.
pub fn claude_lesen(path: &Path, name: &str) -> Result<Option<serde_json::Value>, String> {
    if !path.exists() {
        return Ok(None);
    }

    let root = read_json(path)?;

    Ok(root.get("mcpServers").and_then(|s| s.get(name)).cloned())
}

/// Sets or removes exactly `mcpServers.<name>` — everything else stays.
///
/// `~/.claude.json` belongs to Claude Code and holds far more than our
/// entries. Hence: one backup next to it per run, touch only the one key,
/// write through a temporary file. A half-written JSON there costs the user
/// their whole configuration.
pub fn claude_schreiben(
    path: &Path,
    name: &str,
    entry: Option<&serde_json::Value>,
    backed_up: &mut BTreeSet<PathBuf>,
) -> Result<(), String> {
    let mut root = if path.exists() {
        if backed_up.insert(path.to_path_buf()) {
            let backup = backup_path(path);
            fs::copy(path, &backup)
                .map_err(|e| format!("backup {} failed: {e}", backup.display()))?;
        }

        read_json(path)?
    } else {
        if entry.is_none() {
            return Ok(());
        }

        serde_json::json!({})
    };

    let object = root
        .as_object_mut()
        .ok_or_else(|| format!("{} is not a JSON object.", path.display()))?;

    match entry {
        Some(value) => {
            object
                .entry("mcpServers")
                .or_insert_with(|| serde_json::json!({}))
                .as_object_mut()
                .ok_or_else(|| format!("mcpServers in {} is not a JSON object.", path.display()))?
                .insert(name.to_string(), value.clone());
        }
        None => {
            if let Some(servers) = object.get_mut("mcpServers").and_then(|s| s.as_object_mut()) {
                servers.remove(name);
            }
        }
    }

    let json = serde_json::to_string_pretty(&root)
        .map_err(|e| format!("cannot write the configuration: {e}"))?;

    write_atomic(path, json.as_bytes())
}

pub fn backup_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().map_or_else(
        || OsString::from(".claude.json"),
        std::ffi::OsStr::to_os_string,
    );
    name.push(".vor-harness-sync");

    path.with_file_name(name)
}

fn read_json(path: &Path) -> Result<serde_json::Value, String> {
    let raw =
        fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;

    serde_json::from_str(&raw).map_err(|e| format!("{} holds no valid JSON: {e}", path.display()))
}

fn write_atomic(path: &Path, content: &[u8]) -> Result<(), String> {
    let mut name = path
        .file_name()
        .map_or_default(std::ffi::OsStr::to_os_string);
    name.push(format!(".harness-{}", std::process::id()));
    let temp = path.with_file_name(name);

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }

    fs::write(&temp, content).map_err(|e| format!("cannot write {}: {e}", temp.display()))?;

    // Keep the old file's permissions — `.claude.json` may hold credentials
    // and is often readable by its owner only.
    if let Ok(old) = fs::metadata(path) {
        let _ = fs::set_permissions(&temp, old.permissions());
    }

    fs::rename(&temp, path).map_err(|e| {
        let _ = fs::remove_file(&temp);
        format!("cannot replace {}: {e}", path.display())
    })
}

// ------------------------------------------------------------------ Codex ----

pub fn codex_vorhanden() -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };

    std::env::split_paths(&path).any(|v| v.join("codex").is_file() || v.join("codex.exe").is_file())
}

/// The Codex entry in the shape of [`Definition::codex_eintrag`].
///
/// `None` if there is none. An error only if Codex cannot be called — an
/// unknown name is the normal case.
pub fn codex_lesen(name: &str) -> Result<Option<serde_json::Value>, String> {
    let output = std::process::Command::new("codex")
        .args(["mcp", "get", name, "--json"])
        .output()
        .map_err(|e| format!("could not call codex: {e}"))?;

    if !output.status.success() {
        return Ok(None);
    }

    let value = json_ab_erster_klammer(&output.stdout)
        .map_err(|e| format!("codex mcp get {name} returned no JSON: {e}"))?;

    Ok(Some(normalize_codex(&value)))
}

/// Reads the JSON from the first line that starts with `{` or `[`.
///
/// On Omarchy machines `codex` is a wrapper that calls `mise use -g codex`
/// first — and mise writes a line like
/// `mise ~/.config/mise/config.toml tools: codex@0.160.1` to stdout, BEFORE
/// the JSON; `sync` broke on that. Whatever comes before is never part of the
/// answer.
///
/// **Arrays too**: `codex mcp get --json` answers with an object,
/// `codex mcp list --json` with an array. Accepting only `{` made the
/// read-back stumble over the same mise line and report "written, but not
/// found again" although the entry was right. A version that knows only half
/// the shape reads like one that covers the case.
pub(crate) fn json_ab_erster_klammer(
    stdout: &[u8],
) -> Result<serde_json::Value, serde_json::Error> {
    let text = String::from_utf8_lossy(stdout);
    let mut start = 0;

    for line in text.split_inclusive('\n') {
        let head = line.trim_start();

        if head.starts_with('{') || head.starts_with('[') {
            break;
        }

        start += line.len();
    }

    serde_json::from_str(&text[start..])
}

/// Reduces the output of `codex mcp get --json` to the parts the harness
/// sets. `env: null` and `env: {}` are the same.
pub fn normalize_codex(value: &serde_json::Value) -> serde_json::Value {
    let transport = value.get("transport").unwrap_or(value);

    let env = match transport.get("env") {
        Some(serde_json::Value::Object(o)) => serde_json::Value::Object(o.clone()),
        _ => serde_json::json!({}),
    };

    serde_json::json!({
        "command": transport.get("command").cloned().unwrap_or(serde_json::Value::Null),
        "args": transport.get("args").cloned().unwrap_or_else(|| serde_json::json!([])),
        "env": env,
    })
}

pub fn codex_schreiben(
    name: &str,
    definition: &Definition,
    browser: Option<&Path>,
) -> Result<(), String> {
    // Replacing in Codex means: remove first, then add. This is only called
    // once the decision to overwrite has been made.
    let _ = std::process::Command::new("codex")
        .args(["mcp", "remove", name])
        .output();

    let mut command = std::process::Command::new("codex");
    command.args(["mcp", "add", name]);

    for (k, v) in &definition.env {
        command.arg("--env").arg(format!("{k}={v}"));
    }

    command.arg("--").arg(&definition.command);
    command.args(definition.args_for(browser));

    let result = command
        .output()
        .map_err(|e| format!("could not call codex: {e}"))?;

    if !result.status.success() {
        return Err(format!(
            "codex mcp add {name} failed: {}",
            String::from_utf8_lossy(&result.stderr).trim()
        ));
    }

    Ok(())
}

pub fn codex_entfernen(name: &str) -> Result<(), String> {
    let result = std::process::Command::new("codex")
        .args(["mcp", "remove", name])
        .output()
        .map_err(|e| format!("could not call codex: {e}"))?;

    if !result.status.success() {
        return Err(format!(
            "codex mcp remove {name} failed: {}",
            String::from_utf8_lossy(&result.stderr).trim()
        ));
    }

    Ok(())
}

// ------------------------------------------------------------------- Hash ----

/// The harness' own hash of an entry.
///
/// `serde_json` sorts object keys (without `preserve_order`) — so the same
/// entry always gives the same text, whatever order it had in the file.
pub fn eintrag_hash(value: &serde_json::Value) -> String {
    let text = serde_json::to_string(value).unwrap_or_default();
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

// ---------------------------------------------------------------- Judging ----

/// How a server stands at ONE place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lage {
    /// Not there yet.
    Neu,
    /// The instance has a newer version, nothing was touched here.
    Aktualisiert,
    /// Changed here, instance unchanged — stays.
    LokalGeaendert,
    /// Both sides have moved.
    Konflikt,
    /// There, not written by the harness, and different.
    Fremd,
    /// There, not written by the harness — but exactly what is wanted.
    Uebernommen,
    /// The same.
    Unveraendert,
}

/// The verdict for one place.
///
/// * `present` — what is there now
/// * `wanted` — what the harness would write today
/// * `known` — own hash from the last write, if there was one
/// * `remote_same` — has the instance NOT moved since the last write?
pub fn urteilen(
    present: Option<&serde_json::Value>,
    wanted: &serde_json::Value,
    known: Option<&str>,
    remote_same: bool,
) -> Lage {
    let Some(present) = present else {
        return Lage::Neu;
    };

    let exactly = present == wanted;

    match known {
        None if exactly => Lage::Uebernommen,
        None => Lage::Fremd,
        Some(hash) => {
            let local_same = eintrag_hash(present) == hash;

            match (remote_same, local_same) {
                (true, true) => Lage::Unveraendert,
                // Whatever moved, if the result is exactly what is wanted,
                // only the state is caught up — otherwise every run compares
                // again. Even without the instance moving, what is wanted can
                // change here, say because the browser was only now installed.
                _ if exactly => Lage::Uebernommen,
                (true, false) => Lage::LokalGeaendert,
                (false, true) => Lage::Aktualisiert,
                (false, false) => Lage::Konflikt,
            }
        }
    }
}

/// May an entry that is no longer chosen go away at this place?
///
/// Only if it still stands exactly as the harness wrote it.
pub fn entfernbar(present: Option<&serde_json::Value>, known: &str) -> bool {
    present.is_some_and(|v| eintrag_hash(v) == known)
}

#[cfg(test)]
mod tests {
    #[test]
    fn codex_json_after_mise_line() {
        let stdout =
            b"mise ~/.config/mise/config.toml tools: codex@0.160.1\n{\n  \"name\": \"x\"\n}\n";
        let value = json_ab_erster_klammer(stdout).unwrap();
        assert_eq!(value["name"], "x");
    }

    #[test]
    fn codex_json_without_preamble() {
        let value = json_ab_erster_klammer(b"{\"name\": \"y\"}").unwrap();
        assert_eq!(value["name"], "y");
    }

    /// `codex mcp list --json` answers with an ARRAY. Knowing only `{`
    /// reported "written, but not found again" although the entry was right.
    #[test]
    fn codex_array_after_mise_line() {
        let stdout = b"mise ~/.config/mise/config.toml tools: codex@0.160.1\n[\n  {\"name\": \"ai-brain\"}\n]\n";
        let value = json_ab_erster_klammer(stdout).unwrap();

        assert_eq!(value[0]["name"], "ai-brain");
    }

    #[test]
    fn codex_array_without_preamble() {
        let value = json_ab_erster_klammer(b"[{\"name\": \"z\"}]").unwrap();

        assert_eq!(value[0]["name"], "z");
    }

    use super::*;

    fn scratch_dir(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "harness-mcp-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn playwright() -> Definition {
        Definition {
            command: "npx".to_string(),
            args: vec!["-y".to_string(), "@playwright/mcp@latest".to_string()],
            env: BTreeMap::new(),
            targets: all_targets(),
            browser_flag: Some("--executable-path".to_string()),
        }
    }

    #[test]
    fn appends_the_browser_only_if_there_is_one() {
        let d = playwright();

        assert_eq!(
            d.args_for(Some(Path::new("/usr/bin/chromium"))),
            vec![
                "-y",
                "@playwright/mcp@latest",
                "--executable-path",
                "/usr/bin/chromium"
            ]
        );
        assert_eq!(d.args_for(None), vec!["-y", "@playwright/mcp@latest"]);

        // Without a flag in the definition the browser stays out, even if
        // there is one.
        let without = Definition {
            browser_flag: None,
            ..playwright()
        };
        assert_eq!(
            without.args_for(Some(Path::new("/usr/bin/chromium"))),
            vec!["-y", "@playwright/mcp@latest"]
        );
    }

    #[test]
    fn finds_the_browser_on_path_and_in_fixed_locations() {
        let dir = scratch_dir("browser");
        let bin = dir.join("bin");
        fs::create_dir_all(&bin).unwrap();

        // Empty PATH, no fixed location: nothing.
        assert_eq!(
            find_browser_in(Some(bin.clone().into_os_string()), &[]),
            None
        );

        // Chrome in a fixed location.
        let mac = dir.join("Google Chrome");
        fs::write(&mac, "").unwrap();
        assert_eq!(
            find_browser_in(
                Some(bin.clone().into_os_string()),
                std::slice::from_ref(&mac)
            ),
            Some(mac.clone())
        );

        // Chromium on the PATH beats the fixed location.
        fs::write(bin.join("chromium"), "").unwrap();
        assert_eq!(
            find_browser_in(Some(bin.clone().into_os_string()), &[mac]),
            Some(bin.join("chromium"))
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_the_definition_from_every_wrapping() {
        // How the instance delivers: `mcp` checked and filled, the file next
        // to it.
        let bundle = serde_json::json!({
            "checksum": "x",
            "files": [{ "path": "mcp.json", "content": "{\"command\":\"FALSCH\"}", "encoding": "utf-8" }],
            "mcp": {
                "command": "npx",
                "args": ["-y", "chrome-devtools-mcp@latest"],
                "env": {},
                "targets": ["claude", "codex"],
                "browser_flag": "--executablePath",
            },
        });
        let d = definition_lesen(&bundle).unwrap();
        assert_eq!(d.command, "npx", "the key `mcp` wins over the file");
        assert_eq!(d.browser_flag.as_deref(), Some("--executablePath"));

        // browser_flag: null from the instance means: no browser.
        let without = serde_json::json!({ "mcp": { "command": "npx", "args": [], "env": {}, "targets": ["claude"], "browser_flag": null } });
        assert_eq!(definition_lesen(&without).unwrap().browser_flag, None);

        // Older instance without `mcp`: the file, defaults applied here.
        let file_only = serde_json::json!({
            "files": [{ "path": "mcp.json", "content": "{\"command\":\"npx\"}" }],
        });
        let d = definition_lesen(&file_only).unwrap();
        assert_eq!(d.targets, all_targets(), "without a value both apply");

        let as_file = serde_json::json!({
            "checksum": "x",
            "files": [{ "path": "server.json", "content": "{\"command\":\"npx\",\"targets\":[\"claude\"]}" }],
        });
        let d = definition_lesen(&as_file).unwrap();
        assert!(d.fuer_claude());
        assert!(!d.fuer_codex());

        // No command, no server.
        assert!(definition_lesen(&serde_json::json!({ "mcp": { "args": [] } })).is_err());
        assert!(definition_lesen(
            &serde_json::json!({ "files": [{ "path": "mcp.json", "content": "not json" }] })
        )
        .is_err());
        assert!(definition_lesen(&serde_json::json!({ "files": [] })).is_err());
    }

    #[test]
    fn finds_all_claude_configurations() {
        let home = scratch_dir("konfigurationen");
        let accounts = home.join(".local/state/imkr/accounts/claude");

        for account in ["alice", "team", "leer"] {
            fs::create_dir_all(accounts.join(account)).unwrap();
        }
        fs::write(accounts.join("alice/.claude.json"), "{}").unwrap();
        fs::write(accounts.join("team/.claude.json"), "{}").unwrap();

        // $CLAUDE_CONFIG_DIR points at an account — must not count twice.
        let paths = claude_konfigurationen(&home, Some(&accounts.join("alice")));

        // Home first (even while it is missing), then $CLAUDE_CONFIG_DIR,
        // then the other accounts. The empty account gets nothing invented.
        assert_eq!(
            paths,
            vec![
                home.join(".claude.json"),
                accounts.join("alice/.claude.json"),
                accounts.join("team/.claude.json"),
            ]
        );

        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn writes_into_several_configurations_without_changing_foreign_keys() {
        let dir = scratch_dir("schreiben");
        let a = dir.join("a.json");
        let b = dir.join("b.json");

        let foreign_a = serde_json::json!({
            "numStartups": 42,
            "projects": { "/x": { "allowedTools": ["Bash"] } },
            "mcpServers": { "hermes": { "command": "/opt/hermes", "args": ["mcp"] } },
        });
        fs::write(&a, serde_json::to_string_pretty(&foreign_a).unwrap()).unwrap();
        fs::write(&b, "{\"oauthAccount\":{\"emailAddress\":\"x@y\"}}").unwrap();

        let entry = playwright().claude_eintrag(Some(Path::new("/usr/bin/chromium")));
        let mut backed_up = BTreeSet::new();

        for path in [&a, &b] {
            claude_schreiben(path, "playwright", Some(&entry), &mut backed_up).unwrap();
        }

        let after_a: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&a).unwrap()).unwrap();
        assert_eq!(after_a["numStartups"], 42);
        assert_eq!(after_a["projects"], foreign_a["projects"]);
        assert_eq!(
            after_a["mcpServers"]["hermes"],
            foreign_a["mcpServers"]["hermes"]
        );
        assert_eq!(after_a["mcpServers"]["playwright"], entry);

        let after_b: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&b).unwrap()).unwrap();
        assert_eq!(after_b["oauthAccount"]["emailAddress"], "x@y");
        assert_eq!(after_b["mcpServers"]["playwright"], entry);

        // Backed up first — and it is the version from BEFORE the run.
        let backup: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(backup_path(&a)).unwrap()).unwrap();
        assert_eq!(backup, foreign_a);

        // A second write in the same run does not overwrite the backup.
        claude_schreiben(&a, "zweiter", Some(&entry), &mut backed_up).unwrap();
        let backup: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(backup_path(&a)).unwrap()).unwrap();
        assert_eq!(backup, foreign_a);

        // Removing takes exactly the one key.
        claude_schreiben(&a, "playwright", None, &mut backed_up).unwrap();
        assert_eq!(claude_lesen(&a, "playwright").unwrap(), None);
        assert_eq!(
            claude_lesen(&a, "hermes").unwrap(),
            Some(foreign_a["mcpServers"]["hermes"].clone())
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn never_overwrites_a_foreign_server_of_the_same_name() {
        let wanted = playwright().claude_eintrag(None);
        let foreign = serde_json::json!({ "type": "stdio", "command": "npx", "args": ["-y", "@playwright/mcp", "--headless"] });

        // Never written by us, different: foreign — not replaced silently.
        assert_eq!(urteilen(Some(&foreign), &wanted, None, true), Lage::Fremd);

        // Never written by us, but exactly what is wanted: adopt.
        assert_eq!(
            urteilen(Some(&wanted), &wanted, None, true),
            Lage::Uebernommen
        );

        // Written by us, changed here, instance still: stays.
        let own = eintrag_hash(&wanted);
        assert_eq!(
            urteilen(Some(&foreign), &wanted, Some(&own), true),
            Lage::LokalGeaendert
        );

        // Written by us, changed here, instance moved: conflict.
        let newer = playwright().claude_eintrag(Some(Path::new("/usr/bin/chromium")));
        assert_eq!(
            urteilen(Some(&foreign), &newer, Some(&own), false),
            Lage::Konflikt
        );

        // Written by us, unchanged, instance moved: update.
        assert_eq!(
            urteilen(Some(&wanted), &newer, Some(&own), false),
            Lage::Aktualisiert
        );

        assert_eq!(urteilen(None, &wanted, Some(&own), true), Lage::Neu);
        assert_eq!(
            urteilen(Some(&wanted), &wanted, Some(&own), true),
            Lage::Unveraendert
        );
    }

    #[test]
    fn removes_only_own_unchanged_entries() {
        let own = playwright().claude_eintrag(None);
        let hash = eintrag_hash(&own);

        assert!(entfernbar(Some(&own), &hash));

        let changed =
            serde_json::json!({ "type": "stdio", "command": "npx", "args": ["--headless"] });
        assert!(!entfernbar(Some(&changed), &hash), "changed here — stays");
        assert!(!entfernbar(None, &hash), "gone already — nothing to do");
    }

    #[test]
    fn codex_null_and_empty_are_the_same() {
        let codex = serde_json::json!({
            "name": "playwright",
            "transport": {
                "type": "stdio",
                "command": "npx",
                "args": ["-y", "@playwright/mcp@latest"],
                "env": null,
                "env_vars": [],
                "cwd": null,
            },
        });

        assert_eq!(normalize_codex(&codex), playwright().codex_eintrag(None));
    }
}
