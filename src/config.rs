//! Storage of the device credentials and registration in Claude Code.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Serialize, Deserialize)]
pub struct Connection {
    pub base_url: String,
    pub instance_name: String,
    pub device_name: String,
    pub client_id: String,
    pub client_secret: String,
    pub token_endpoint: String,
    pub mcp_url: String,
    pub scope: String,
    pub owner: String,
}

/// Written by hand instead of derived: a `{:?}` anywhere in the code or in an
/// error message must not carry the client secret into a log.
impl std::fmt::Debug for Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connection")
            .field("base_url", &self.base_url)
            .field("instance_name", &self.instance_name)
            .field("device_name", &self.device_name)
            .field("client_id", &self.client_id)
            .field("client_secret", &"<redacted>")
            .field("token_endpoint", &self.token_endpoint)
            .field("mcp_url", &self.mcp_url)
            .field("scope", &self.scope)
            .field("owner", &self.owner)
            .finish()
    }
}

/// The user's home directory.
///
/// Windows does not set `HOME`; there it is `USERPROFILE`. Without this
/// fallback the program aborts on Windows before doing anything, with a
/// message about a variable nobody there knows.
pub fn heimat() -> Result<PathBuf, String> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .ok_or_else(|| "Neither HOME nor USERPROFILE is set.".to_string())
}

pub fn config_dir() -> Result<PathBuf, String> {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        return Ok(PathBuf::from(xdg).join("ai-brain-cli"));
    }

    // On Windows this belongs in %APPDATA%, not in a hidden folder in the
    // home directory. XDG does not exist there.
    if cfg!(windows) {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            return Ok(PathBuf::from(appdata).join("ai-brain-cli"));
        }
    }

    Ok(heimat()?.join(".config").join("ai-brain-cli"))
}

pub fn config_path() -> Result<PathBuf, String> {
    Ok(config_dir()?.join("connection.json"))
}

/// The folder everything lived in before the first rename.
///
/// **The storage folder keeps its name `ai-brain-cli` even though the program
/// is now called `ai-brain-harness`.** This is deliberate: the folder is
/// invisible, and a second data migration would be risk without benefit.
/// `install.sh` writes `instanz` into it BEFORE the program first runs, so a
/// rename would have to be right on both sides at once, or the program looks
/// in a place the installer never filled. To clean this up, extend this
/// function to a LIST of old names instead of replacing the one.
fn old_config_dir() -> Result<PathBuf, String> {
    let new = config_dir()?;
    let name = new
        .file_name()
        .ok_or_else(|| format!("{} has no name.", new.display()))?;

    if name != "ai-brain-cli" {
        return Err("Unexpected name of the storage folder.".to_string());
    }

    Ok(new.with_file_name("ai-brain-companion"))
}

/// Moves the storage of the old name over, once, on the first run.
///
/// The condition depends on the **connection**, not on the folder. This
/// matters: `install.sh` creates the folder itself and writes `instanz` into
/// it before this program first runs. A check for "new folder does not exist"
/// would stay silent after every installer run, and the credentials would stay
/// under the old name while the program reports "This machine is not connected
/// yet".
///
/// The **whole content** moves, not only `connection.json`: next to it lie
/// `sync-state.json` (which entry is here in which version) and
/// `gesicherte-fassungen/`. If the sync state stayed behind, `sync` would then
/// report every entry as changed, and `--force` would push the user's work
/// aside as `.lokal` although nothing happened.
///
/// Whatever is already in the new folder stays: the `instanz` the installer
/// just wrote names the instance the user just installed from, which is newer
/// than the old one.
pub fn uebernimm_alte_ablage() {
    let (Ok(new), Ok(old)) = (config_dir(), old_config_dir()) else {
        return;
    };

    if new.join("connection.json").exists() || !old.join("connection.json").exists() {
        return;
    }

    if let Err(e) = fs::create_dir_all(&new) {
        eprintln!("ai-brain-harness: cannot create {} ({e}).", new.display());
        return;
    }

    let Ok(entries) = fs::read_dir(&old) else {
        eprintln!("ai-brain-harness: cannot read {}.", old.display());
        return;
    };

    let mut moved = 0usize;
    let mut left_behind = 0usize;

    for entry in entries.flatten() {
        let target = new.join(entry.file_name());

        if target.exists() {
            left_behind += 1;
            continue;
        }

        match fs::rename(entry.path(), &target) {
            Ok(()) => moved += 1,
            Err(e) => {
                left_behind += 1;
                eprintln!(
                    "ai-brain-harness: could not take over {} ({e}).",
                    entry.path().display()
                );
            }
        }
    }

    // Only if nothing stayed behind is the old folder really done.
    // `remove_dir` (not `_all`) is deliberate: only an EMPTY directory may
    // disappear; anything else would delete data we just failed to move.
    if left_behind == 0 {
        let _ = fs::remove_dir(&old);
    }

    eprintln!(
        "ai-brain-harness: storage taken over — {} entry/entries from {} to {}{}",
        moved,
        old.display(),
        new.display(),
        if left_behind > 0 {
            format!(", {left_behind} left behind")
        } else {
            String::new()
        }
    );
}

/// Writes a file holding a secret: on Unix 0600 from creation on, the folder
/// 0700. Writing first and restricting afterwards left the secret readable
/// with the umask's permissions (usually 0644) for a moment, and a failed
/// restriction went unnoticed.
pub fn geheim_schreiben(path: &Path, content: &[u8]) -> Result<(), String> {
    use std::io::Write;

    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);

    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        options.mode(0o600);
        if let Some(dir) = path.parent() {
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).map_err(|e| {
                format!("cannot restrict the permissions of {}: {e}", dir.display())
            })?;
        }
    }

    let mut file = options
        .open(path)
        .map_err(|e| format!("cannot write {}: {e}", path.display()))?;

    // An existing file keeps its old permissions when opened.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("cannot restrict the permissions of {}: {e}", path.display()))?;
    }

    file.write_all(content)
        .map_err(|e| format!("cannot write {}: {e}", path.display()))
}

pub fn save(connection: &Connection) -> Result<PathBuf, String> {
    let dir = config_dir()?;
    fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;

    let path = config_path()?;
    let json = serde_json::to_string_pretty(connection)
        .map_err(|e| format!("cannot write the connection: {e}"))?;

    // The file holds a client secret.
    geheim_schreiben(&path, json.as_bytes())?;

    Ok(path)
}

pub fn load() -> Result<Connection, String> {
    let path = config_path()?;

    let raw = fs::read_to_string(&path).map_err(|_| {
        "This machine is not connected yet.\n\
         Run this first:  ai-brain-harness connect <domain>"
            .to_string()
    })?;

    serde_json::from_str(&raw).map_err(|e| format!("{} is damaged: {e}", path.display()))
}

// The status output lives in `stand::text`: the stored connection alone does
// not answer "is this machine connected?". Access the instance has revoked
// would look connected, so `status` checks against the instance.

pub fn disconnect() -> Result<(), String> {
    let path = config_path()?;

    if path.exists() {
        fs::remove_file(&path).map_err(|e| format!("cannot delete {}: {e}", path.display()))?;
        println!("Local connection removed.");
    } else {
        println!("There was no stored connection.");
    }

    println!();
    println!("Note: the device access still exists on the instance.");
    println!("You can revoke it for good under \"My devices\".");

    Ok(())
}

/// Where Claude Code's configuration lives, and why NOT `CLAUDE_CONFIG_DIR`.
///
/// Always `~/.claude.json`, even if `CLAUDE_CONFIG_DIR` is set.
///
/// `CLAUDE_CONFIG_DIR` is typically set only **inside imkr panes**, where it
/// points to the pane's account
/// (`~/.local/state/imkr/accounts/claude/<name>/`); no shell startup file
/// sets it.
///
/// If we followed it, we would write the MCP entry into an account directory,
/// and `imkr account sync` replaces the whole `mcpServers` structure there
/// with the one from `~/.claude.json`. The entry would be gone at the next
/// sync, silently. Full reasoning at {@link `imkr_konten_versorgen`}.
///
/// **"Fixing" this later introduces exactly that bug.** The way to the
/// accounts goes through imkr, not through this function.
pub fn claude_config_path() -> Result<PathBuf, String> {
    Ok(heimat()?.join(".claude.json"))
}

/// Names this program has run under.
///
/// Used to recognise old MCP entries. Entries pointing to an older name whose
/// binary no longer exists silently disconnect AI Brain from Claude Code: the
/// entry LOOKS right, only the path behind it is dead.
const OWN_NAMES: &[&str] = &["ai-brain-harness", "ai-brain-cli", "ai-brain-companion"];

/// Does this command point to one of our versions?
///
/// **Handle both separators ourselves, do not ask `Path`.** `Path` follows the
/// system it runs on: on Linux `C:\Programs\x.exe` is ONE file name with
/// backslashes in it, and the check fails. The same configuration may come
/// from a Windows machine and must be judged the same way here.
fn is_our_program(command: &str) -> bool {
    let last = command.rsplit(['/', '\\']).next().unwrap_or(command);

    // Strip the extension, but only a known one: a dot in the name itself
    // must not shorten it.
    let name = last.strip_suffix(".exe").unwrap_or(last);

    OWN_NAMES.contains(&name)
}

/// Removes MCP entries that point to one of our versions under a DIFFERENT
/// key.
///
/// **Why this is needed.** The entry under `ai-brain` is replaced on write
/// anyway. An entry under `ai-brain-companion` or `ai-brain-cli` stays,
/// though, and then two servers offering the same instance hang off the tool.
/// Duplicate tool names are no small thing: the model sees every tool twice
/// and has to guess which one counts.
///
/// NOT touched: foreign servers. An entry whose command does not point to one
/// of our programs belongs to someone else.
fn remove_old_entries(servers: &mut serde_json::Map<String, serde_json::Value>) -> Vec<String> {
    let to_remove: Vec<String> = servers
        .iter()
        .filter(|(key, _)| key.as_str() != "ai-brain")
        .filter(|(_, value)| {
            value
                .get("command")
                .and_then(|c| c.as_str())
                .is_some_and(is_our_program)
        })
        .map(|(key, _)| key.clone())
        .collect();

    for key in &to_remove {
        servers.remove(key);
    }

    to_remove
}

/// Registers the CLI as an MCP server in Claude Code and removes old versions.
///
/// Reads, adds exactly one key and writes back, with a backup first:
/// `~/.claude.json` belongs to Claude Code, holds far more than our entry,
/// and broken JSON there costs the user their whole configuration.
///
/// Returns the path and the keys that were removed: silently deleting
/// something from someone else's configuration would be exactly the kind of
/// helpfulness nobody can trace later.
pub fn write_claude_config_mit_bericht() -> Result<(PathBuf, Vec<String>), String> {
    let path = claude_config_path()?;

    let mut root: serde_json::Value = if path.exists() {
        let raw = fs::read_to_string(&path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;

        let backup = path.with_extension("json.vor-companion");
        fs::write(&backup, &raw).map_err(|e| format!("backup {} failed: {e}", backup.display()))?;

        serde_json::from_str(&raw)
            .map_err(|e| format!("{} holds no valid JSON: {e}", path.display()))?
    } else {
        serde_json::json!({})
    };

    let executable =
        std::env::current_exe().map_err(|e| format!("cannot find this program's own path: {e}"))?;

    let servers = root
        .as_object_mut()
        .ok_or_else(|| format!("{} is not a JSON object.", path.display()))?
        .entry("mcpServers")
        .or_insert_with(|| serde_json::json!({}))
        .as_object_mut()
        .ok_or_else(|| "mcpServers is not a JSON object.".to_string())?;

    let removed = remove_old_entries(servers);

    servers.insert(
        "ai-brain".to_string(),
        serde_json::json!({
            "type": "stdio",
            "command": executable.to_string_lossy(),
            "args": ["mcp"],
        }),
    );

    let json = serde_json::to_string_pretty(&root)
        .map_err(|e| format!("cannot write the configuration: {e}"))?;

    fs::write(&path, json).map_err(|e| format!("cannot write {}: {e}", path.display()))?;

    Ok((path, removed))
}

/// Like {@link `write_claude_config_mit_bericht`}, without the report.
pub fn write_claude_config() -> Result<PathBuf, String> {
    write_claude_config_mit_bericht().map(|(path, _)| path)
}

/// Is our MCP entry really in Claude Code's configuration?
///
/// **Read, not remembered.** The setup wizard reports at the end what is
/// registered, and a line that only repeats our intent ("we wrote it") is
/// technically right and answers nothing.
///
/// It also checks that the command points to OUR program: an entry pointing
/// to an earlier version at a path that no longer exists looks right in the
/// file and is dead (see {@link `OWN_NAMES`}).
pub fn claude_hat_eintrag() -> bool {
    claude_config_path().is_ok_and(|p| file_has_entry(&p.to_string_lossy()))
}

/// What a write attempt did to a tool.
///
/// **Why this distinction is needed.** Codex and `pi` both replace an
/// existing entry silently, so a line saying "entry added" on every run
/// (second, third, tenth) reported the intent instead of the result.
///
/// So we look first. If the entry is already exactly right, nothing is
/// written: a setup command run twice should do nothing the second time and
/// say so.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Eintragsstand {
    /// Already exactly right; nothing written.
    AlreadyThere,
    /// There was none; now there is.
    Added,
    /// There was one, but it pointed elsewhere.
    Renewed,
    /// The tool answered, and the entry is not there. That is a finding, not
    /// a success; the line says so instead of claiming "registered".
    Missing,
    /// Written, but reading it back was not possible.
    ///
    /// **This is not the same as {@link `Eintragsstand::Missing`}.** Mixing
    /// them up caused a bug: a mise wrapper printed a line before the output
    /// of `codex mcp list --json`, parsing failed, and "not found again" was
    /// reported although the entry was correct.
    ///
    /// "The answer says no" and "I have no answer" are two different results.
    /// The same mistake as the one {@link Eintragsstand} exists for, one level
    /// deeper.
    Unverified(String),
}

impl Eintragsstand {
    /// A whole sentence for the line at the step.
    pub fn wort(&self) -> String {
        match self {
            Eintragsstand::AlreadyThere => "entry \"ai-brain\" was there already".to_string(),
            Eintragsstand::Added => "entry \"ai-brain\" added".to_string(),
            Eintragsstand::Renewed => {
                "entry \"ai-brain\" renewed (it pointed elsewhere before)".to_string()
            }
            Eintragsstand::Missing => "written, but not found again — please check".to_string(),
            Eintragsstand::Unverified(reason) => {
                format!("entry \"ai-brain\" written, not read back ({reason})")
            }
        }
    }

    /// The same in short form, for a summary line.
    pub fn kurz(&self) -> String {
        match self {
            Eintragsstand::AlreadyThere => "there already".to_string(),
            Eintragsstand::Added => "registered".to_string(),
            Eintragsstand::Renewed => "renewed".to_string(),
            Eintragsstand::Missing => "written, but not found again".to_string(),
            Eintragsstand::Unverified(_) => "registered (not read back)".to_string(),
        }
    }
}

/// This program's own path, as it goes into an MCP entry.
fn own_path() -> Result<String, String> {
    std::env::current_exe()
        .map(|p| p.to_string_lossy().to_string())
        .map_err(|e| format!("cannot find this program's own path: {e}"))
}

/// Does the "ai-brain" entry in this `mcpServers` file point exactly to us?
///
/// `None` means "there is none". That differs from "there is one pointing
/// elsewhere", and only with both apart can "added" be told from "renewed".
///
/// The **whole** path is compared, not just the file name as in
/// {@link `is_our_program`}: the question here is not "is it ours" but "do I
/// have to write". An entry pointing to an earlier install at another place is
/// ours and still wrong.
fn mcp_json_points_to(path: &Path, ours: &str) -> Option<bool> {
    let raw = fs::read_to_string(path).ok()?;
    let value: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let entry = value.get("mcpServers")?.get("ai-brain")?;

    Some(command_points_to(entry, ours))
}

/// The same question for a single entry, wherever it comes from.
///
/// The arguments count too: an entry pointing to the right program without
/// `mcp` starts no server, but looks right in the file.
fn command_points_to(entry: &serde_json::Value, ours: &str) -> bool {
    let command = entry.get("command").and_then(|c| c.as_str());

    let args: Vec<&str> = entry
        .get("args")
        .and_then(|a| a.as_array())
        .map_or_default(|a| a.iter().filter_map(|w| w.as_str()).collect());

    command == Some(ours) && args == ["mcp"]
}

/// Is our entry in Claude Code's configuration already exactly right?
///
/// For the setup wizard's wording: it writes in any case (writing also
/// removes old keys), but "registered" and "unchanged" are two different
/// results.
pub fn claude_eintrag_genau() -> bool {
    let Ok(path) = claude_config_path() else {
        return false;
    };

    let Ok(ours) = own_path() else {
        return false;
    };

    mcp_json_points_to(&path, &ours).unwrap_or(false)
}

// ----------------------------------------------------------------- codex ----

/// Registers the MCP server in Codex, through Codex's own tool.
///
/// Codex ships `codex mcp add` and knows its TOML format itself. Writing
/// `~/.codex/config.toml` by hand would be worse: it already holds
/// `[features]` and `[projects."…"]` sections, and a home-made writer would
/// have to keep all of them intact.
///
/// If Codex is not installed, that is not an error; there is nothing to
/// register.
pub fn write_codex_config() -> Result<Option<Eintragsstand>, String> {
    if which("codex").is_none() {
        return Ok(None);
    }

    let path = own_path()?;
    let before = codex_points_to(&path);

    // If it is already exactly right, nothing is written. Not just courtesy
    // to the file: `codex mcp remove` + `add` removes the entry briefly, and a
    // run that should change nothing should not open a window where it is
    // missing.
    if matches!(before, Ok(Some(true))) {
        return Ok(Some(Eintragsstand::AlreadyThere));
    }

    // An existing entry cannot be overwritten: remove first, then add. If
    // removing fails, there was none; that is the normal case.
    let _ = std::process::Command::new("codex")
        .args(["mcp", "remove", "ai-brain"])
        .output();

    let result = std::process::Command::new("codex")
        .args(["mcp", "add", "ai-brain", "--", &path, "mcp"])
        .output()
        .map_err(|e| format!("could not call codex: {e}"))?;

    if !result.status.success() {
        let error = String::from_utf8_lossy(&result.stderr);

        return Err(format!("codex mcp add failed: {}", error.trim()));
    }

    Ok(Some(read_back_if_possible(before, codex_points_to(&path))))
}

/// Does Codex's "ai-brain" entry point exactly to us? `None` = there is none.
///
/// **Codex itself is asked, not its `config.toml`.** The format there is its
/// own (`[mcp_servers.ai-brain]`, plus `[features]` and `[projects."…"]`), and
/// `codex mcp list --json` is the query it offers for this: read-only and
/// immediate.
fn codex_points_to(ours: &str) -> Result<Option<bool>, String> {
    let output = std::process::Command::new("codex")
        .args(["mcp", "list", "--json"])
        .output()
        .map_err(|e| format!("could not call codex: {e}"))?;

    if !output.status.success() {
        return Err("codex mcp list --json does not answer".to_string());
    }

    // Do NOT parse blindly: when `codex` is a mise wrapper, mise prints a line
    // like `mise ~/.config/mise/config.toml tools: codex@0.163.0` to stdout
    // BEFORE the answer.
    let value = crate::mcp_eintraege::json_ab_erster_klammer(&output.stdout)
        .map_err(|e| format!("codex mcp list --json returned no JSON: {e}"))?;

    let list = value
        .as_array()
        .ok_or_else(|| "codex mcp list --json returned no list".to_string())?;

    let Some(entry) = list
        .iter()
        .find(|e| e.get("name").and_then(|n| n.as_str()) == Some("ai-brain"))
    else {
        // Answered, and "ai-brain" is not there: a result, not a failure.
        return Ok(None);
    };

    // Codex puts the command under `transport`, not at the root.
    let Some(transport) = entry.get("transport") else {
        return Ok(Some(false));
    };

    Ok(Some(command_points_to(transport, ours)))
}

/// Turns before and after into a state, the same for every tool.
///
/// The order matters: first check whether it is right now. An "added" line
/// after a write that did not land is exactly the bug this is about.
fn read_back(before: Option<bool>, after: Option<bool>) -> Eintragsstand {
    if after != Some(true) {
        return Eintragsstand::Missing;
    }

    match before {
        None => Eintragsstand::Added,
        _ => Eintragsstand::Renewed,
    }
}

/// The same for a tool whose query can also fail.
///
/// The difference to {@link `read_back`} is the whole point: an `Err` means "I
/// have no answer" and becomes {@link `Eintragsstand::Unverified`}, not "not
/// found again". Merging both reports a false finding on a machine where
/// everything is right.
fn read_back_if_possible(
    before: Result<Option<bool>, String>,
    after: Result<Option<bool>, String>,
) -> Eintragsstand {
    match after {
        Ok(a) => read_back(before_value(&before), a),
        Err(reason) => Eintragsstand::Unverified(reason),
    }
}

/// The before value, if there is one. Without an answer it counts as
/// "don't know", which leads to "added", the more cautious of the two claims.
fn before_value(before: &Result<Option<bool>, String>) -> Option<bool> {
    match before {
        Ok(v) => *v,
        Err(_) => None,
    }
}

// -------------------------------------------------------------------- pi ----

/// Registers the MCP server in `pi`, through its own tool.
///
/// Same shape as for Codex, for the same reason: `pi mcp add <name> --
/// <command> <args>` knows its own file format (`~/.pi/agent/mcp.json`).
/// Writing it by hand means maintaining a format that is not ours.
///
/// If `pi` is missing, that is not an error but the normal case.
pub fn write_pi_config() -> Result<Option<Eintragsstand>, String> {
    if which("pi").is_none() {
        return Ok(None);
    }

    let path = own_path()?;
    let file = pi_mcp_path()?;
    let before = mcp_json_points_to(&file, &path);

    if before == Some(true) {
        return Ok(Some(Eintragsstand::AlreadyThere));
    }

    // According to its own help, `add` replaces an existing entry ("Add or
    // replace a server in mcp.json"), so no `remove` is needed first, unlike
    // with Codex.
    let result = std::process::Command::new("pi")
        .args(["mcp", "add", "ai-brain", "--", &path, "mcp"])
        .output()
        .map_err(|e| format!("could not call pi: {e}"))?;

    if !result.status.success() {
        let error = String::from_utf8_lossy(&result.stderr);

        return Err(format!("pi mcp add failed: {}", error.trim()));
    }

    Ok(Some(read_back(before, mcp_json_points_to(&file, &path))))
}

/// Where `pi` keeps its MCP servers.
///
/// From its own help: "Reads ~/.pi/agent/mcp.json and, in trusted
/// projects, .pi/mcp.json." Only the global file counts here: the project one
/// belongs to the project, and we set up the machine.
///
/// The file has the same shape as `~/.claude.json`
/// (`{"mcpServers": {"<name>": {"command", "args"}}}`), so the same helper
/// reads it.
fn pi_mcp_path() -> Result<PathBuf, String> {
    Ok(heimat()?.join(".pi").join("agent").join("mcp.json"))
}

// ---------------------------------------------------------- imkr accounts ----

/// Carries the MCP entries into the imkr accounts, through imkr itself.
///
/// ## Why we do NOT write into the account directories
///
/// `imkr account` keeps a separate `.claude.json` per account (under
/// `~/.local/state/imkr/accounts/claude/<name>/`), because the identity of
/// the signed-in account is stored in it. An MCP entry in `~/.claude.json`
/// therefore does not reach these accounts by itself.
///
/// The obvious way would be to write into every account directory. That is
/// **wrong**, demonstrably: `imkr account sync` calls `share_claude_json` for
/// every account, and for an existing account file that does
///
/// ```text
/// own.insert("mcpServers".into(), servers.clone());
/// ```
///
/// It REPLACES the whole structure with the one from `~/.claude.json`. An
/// entry only the account knows is gone at the next `sync`. Silently, and on
/// an account that worked before.
///
/// So: one source of truth (`~/.claude.json`) and one distributor
/// (`imkr account sync`). We are not a second writer.
///
/// This also holds when this program itself runs in an imkr pane: there
/// `CLAUDE_CONFIG_DIR` points to the pane's account, and
/// {@link `claude_config_path`} must not take that path. It does not; see
/// there.
///
/// Without imkr there are no accounts to supply.
pub fn imkr_konten_versorgen() -> Result<Option<String>, String> {
    if which("imkr").is_none() {
        return Ok(None);
    }

    let result = std::process::Command::new("imkr")
        .args(["account", "sync"])
        .output()
        .map_err(|e| format!("could not call imkr: {e}"))?;

    if !result.status.success() {
        let error = String::from_utf8_lossy(&result.stderr);

        return Err(format!("imkr account sync failed: {}", error.trim()));
    }

    Ok(Some(
        String::from_utf8_lossy(&result.stdout).trim().to_string(),
    ))
}

/// Is a program from the build directory running right now?
///
/// ## Why this guard exists
///
/// Running the setup wizard from the build directory with the real `HOME`
/// rewrites `~/.claude.json`, `~/.codex/config.toml` and every imkr account
/// to point to `target/debug/ai-brain-harness` instead of the installed
/// program, and creates `~/.pi/agent/mcp.json` where there was none.
///
/// That is not bad luck while testing. It follows directly from the MCP entry
/// taking {@link `std::env::current_exe`}, which is right: the entry should
/// point to **this** program. Only, "this program" is a different one while
/// developing than while using it.
///
/// The damage is silent: the file looks right, the path even exists, until
/// `cargo clean` runs or the branch changes. Then AI Brain is gone from
/// Claude Code, and nobody connects that with a test run days earlier. The
/// same shape as the stale entries {@link `OWN_NAMES`} exists for: an entry
/// that looks right and points nowhere.
///
/// So writing from the build directory must be explicitly wanted.
///
/// `AI_BRAIN_HARNESS_AUS_DEM_BAUM=1` lifts the guard, for the legitimate case:
/// a run in a separate `HOME` where nothing real is hit.
pub fn running_from_build_dir() -> Option<PathBuf> {
    if std::env::var_os("AI_BRAIN_HARNESS_AUS_DEM_BAUM").is_some() {
        return None;
    }

    let own = std::env::current_exe().ok()?;

    is_build_dir(&own).then_some(own)
}

/// Is this path inside `target/debug` or `target/release`?
///
/// Pure, so the detection can be tested without a real process. It checks the
/// PARENT PAIR, not a path prefix: a fixed prefix would only hold for this
/// working directory, and `CARGO_TARGET_DIR` can be anywhere.
fn is_build_dir(path: &std::path::Path) -> bool {
    let Some(parent) = path.parent() else {
        return false;
    };

    let Some(name) = parent.file_name() else {
        return false;
    };

    if !matches!(name.to_string_lossy().as_ref(), "debug" | "release") {
        return false;
    }

    // One level higher must be `target`; otherwise every directory named
    // "release" would match.
    parent
        .parent()
        .and_then(|g| g.file_name())
        .is_some_and(|n| n.to_string_lossy() == "target")
}

/// The guard as an error, with the way out.
pub fn riegel_bauverzeichnis() -> Result<(), String> {
    let Some(own) = running_from_build_dir() else {
        return Ok(());
    };

    // Built line by line rather than as one long string with `\` line
    // continuations: those eat the newline, but the source indentation still
    // ends up in the text.
    let lines = [
        "This program runs from the build directory:".to_string(),
        format!("  {}", own.display()),
        String::new(),
        "An MCP entry would point to this path. It goes away with the next".to_string(),
        "`cargo clean` or branch switch — and then AI Brain is silently gone".to_string(),
        "from your tools while the entry looks right.".to_string(),
        String::new(),
        "Use the installed program:".to_string(),
        "  ai-brain-harness setup".to_string(),
        String::new(),
        "To test in a HOME of its own:".to_string(),
        "  AI_BRAIN_HARNESS_AUS_DEM_BAUM=1 …".to_string(),
    ];

    Err(lines.join("\n"))
}

/// Per imkr account: does its `.claude.json` carry our entry?
///
/// `None` means **no answer**: no imkr, or one older than v0.21.76 that does
/// not know `account ls --json` yet. That differs from an empty list ("there
/// are no accounts"), and the summary must tell them apart, or it claims "no
/// accounts" where it simply did not look.
///
/// **The account's own `.claude.json` is checked, not our `~/.claude.json`.**
/// The entry being in the source of truth does not mean `imkr account sync`
/// has carried it into the accounts yet, and that is exactly what this
/// answers.
///
/// The path comes from imkr's own output (`claude_json`), not from a
/// reconstructed path: where imkr keeps its accounts is imkr's business. For
/// the default account it points to `~/.claude.json`, the same file we write,
/// and that is correct.
///
/// @return (account name, entry present) per claude account
pub fn imkr_konten_stand() -> Option<Vec<(String, bool)>> {
    which("imkr")?;

    let output = std::process::Command::new("imkr")
        .args(["account", "ls", "--json"])
        .output()
        .ok()?;

    if !output.status.success() {
        return None;
    }

    let list: Vec<serde_json::Value> = serde_json::from_slice(&output.stdout).ok()?;

    let mut state = Vec::new();

    for account in list {
        // Only claude: Codex keeps no `.claude.json`, and `claude_json` is
        // `null` there.
        if account.get("tool").and_then(|t| t.as_str()) != Some("claude") {
            continue;
        }

        let name = account
            .get("name")
            .and_then(|n| n.as_str())
            .unwrap_or("(no name)")
            .to_string();

        let present = account
            .get("claude_json")
            .and_then(|p| p.as_str())
            .is_some_and(file_has_entry);

        state.push((name, present));
    }

    Some(state)
}

/// Does this `.claude.json` carry our MCP entry, and does it point to us?
fn file_has_entry(path: &str) -> bool {
    let Ok(raw) = fs::read_to_string(path) else {
        return false;
    };

    let Ok(value) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return false;
    };

    value
        .get("mcpServers")
        .and_then(|s| s.get("ai-brain"))
        .and_then(|e| e.get("command"))
        .and_then(|c| c.as_str())
        .is_some_and(is_our_program)
}

/// Is this program on the PATH?
fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;

    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

#[cfg(test)]
mod tests {

    #[test]
    #[cfg(unix)]
    fn a_secret_is_restricted_from_the_start() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("harness-geheim-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("connection.json");
        fs::write(&file, "alt").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();

        geheim_schreiben(&file, b"neu").unwrap();

        let file_mode = fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        let dir_mode = fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        let content = fs::read_to_string(&file).unwrap();
        let _ = fs::remove_dir_all(&dir);

        assert_eq!(file_mode, 0o600);
        assert_eq!(dir_mode, 0o700);
        assert_eq!(content, "neu");
    }

    #[test]
    fn debug_hides_the_client_secret() {
        let connection = Connection {
            base_url: "https://brain.example.com".into(),
            instance_name: "x".into(),
            device_name: "x".into(),
            client_id: "id".into(),
            client_secret: "streng-geheim".into(),
            token_endpoint: "x".into(),
            mcp_url: "x".into(),
            scope: "x".into(),
            owner: "x".into(),
        };

        assert!(!format!("{connection:?}").contains("streng-geheim"));
    }
    use super::*;

    /// The setup wizard's guard, tested on paths, not on the running process.
    ///
    /// It checks the detection, not `current_exe`: that depends on how the
    /// test itself was built, and a test whose result depends on the build
    /// location tests the build location.
    #[test]
    fn the_build_dir_is_recognised_by_target() {
        let cases: [(&str, bool); 7] = [
            ("/pfad/target/debug/ai-brain-harness", true),
            ("/pfad/target/release/ai-brain-harness", true),
            // Custom CARGO_TARGET_DIR: the parent pair counts, not the start
            // of the path.
            ("/woanders/ganz/target/debug/ai-brain-harness", true),
            ("/home/x/.local/bin/ai-brain-harness", false),
            ("/usr/local/bin/ai-brain-harness", false),
            // "release" alone is NOT enough, or every directory with that
            // name would match.
            ("/opt/release/ai-brain-harness", false),
            ("/opt/debug/ai-brain-harness", false),
        ];

        for (path, expected) in cases {
            assert_eq!(is_build_dir(std::path::Path::new(path)), expected, "{path}");
        }
    }

    /// Deliberately ONE test instead of several: environment variables belong
    /// to the whole process, and Rust runs tests concurrently. Separate tests
    /// would pull the variables out from under each other and pass or fail at
    /// random.
    #[test]
    fn paths_resolve_without_home() {
        let saved: Vec<(&str, Option<std::ffi::OsString>)> =
            ["HOME", "USERPROFILE", "XDG_CONFIG_HOME", "APPDATA"]
                .iter()
                .map(|k| (*k, std::env::var_os(k)))
                .collect();

        for (k, _) in &saved {
            std::env::remove_var(k);
        }

        // With nothing set there must be no guessing.
        assert!(
            heimat().is_err(),
            "without HOME and USERPROFILE there must be no result"
        );

        // The Windows case: only USERPROFILE set. This is where the program
        // used to abort before it could do anything.
        std::env::set_var("USERPROFILE", "/tmp/nutzer");
        assert_eq!(heimat().unwrap(), PathBuf::from("/tmp/nutzer"));

        // HOME takes precedence, so nothing changes on Unix.
        std::env::set_var("HOME", "/tmp/zuhause");
        assert_eq!(heimat().unwrap(), PathBuf::from("/tmp/zuhause"));

        // XDG beats everything.
        std::env::set_var("XDG_CONFIG_HOME", "/tmp/xdg");
        assert_eq!(
            config_dir().unwrap(),
            PathBuf::from("/tmp/xdg/ai-brain-cli")
        );

        std::env::remove_var("XDG_CONFIG_HOME");
        assert_eq!(
            config_dir().unwrap(),
            PathBuf::from("/tmp/zuhause/.config/ai-brain-cli")
        );

        // Taking over from the old name. Lives in THIS test, not its own, for
        // the same reason as everything else here: the move depends on
        // XDG_CONFIG_HOME, and two tests would pull the variable from each
        // other.
        let sandbox =
            std::env::temp_dir().join(format!("ai-brain-cli-uebernahme-{}", std::process::id()));
        let _ = fs::remove_dir_all(&sandbox);
        std::env::set_var("XDG_CONFIG_HOME", &sandbox);

        let old = sandbox.join("ai-brain-companion");
        let new = sandbox.join("ai-brain-cli");

        let create_old = || {
            fs::create_dir_all(&old).unwrap();
            fs::write(old.join("connection.json"), "{}").unwrap();
            // The sync state MUST come along; if it stays behind, `sync`
            // reports every entry as changed afterwards.
            fs::write(old.join("sync-state.json"), "ABGLEICH").unwrap();
        };

        // Case 1: the machine only has the old storage.
        create_old();
        uebernimm_alte_ablage();

        assert!(!old.exists(), "the empty old folder must go away");
        assert_eq!(
            fs::read_to_string(new.join("connection.json")).unwrap(),
            "{}"
        );
        assert_eq!(
            fs::read_to_string(new.join("sync-state.json")).unwrap(),
            "ABGLEICH",
            "the sync state must move along"
        );

        // Case 2, the easy one to miss: `install.sh` creates the new storage
        // itself and writes `instanz` into it BEFORE this program first runs.
        // A check for "folder does not exist" would stay silent here and
        // leave the credentials behind.
        let _ = fs::remove_dir_all(&new);
        fs::create_dir_all(&new).unwrap();
        fs::write(new.join("instanz"), "https://neue-instanz.example").unwrap();
        create_old();
        fs::write(old.join("instanz"), "https://alte-instanz.example").unwrap();

        uebernimm_alte_ablage();

        assert_eq!(
            fs::read_to_string(new.join("connection.json")).unwrap(),
            "{}",
            "the connection must come over despite the existing folder"
        );
        assert_eq!(
            fs::read_to_string(new.join("instanz")).unwrap(),
            "https://neue-instanz.example",
            "the instance the installer wrote is newer and stays"
        );
        assert!(
            old.exists(),
            "if something was left behind, the old folder stays too — no way to delete"
        );

        // Case 3: once the connection is over, nothing is touched anymore.
        let _ = fs::remove_dir_all(&old);
        create_old();
        fs::write(old.join("connection.json"), "FREMD").unwrap();
        uebernimm_alte_ablage();
        assert_eq!(
            fs::read_to_string(new.join("connection.json")).unwrap(),
            "{}",
            "an existing connection must not be overwritten"
        );

        let _ = fs::remove_dir_all(&sandbox);

        for (k, value) in saved {
            match value {
                Some(v) => std::env::set_var(k, v),
                None => std::env::remove_var(k),
            }
        }
    }
}

#[cfg(test)]
mod rename_tests {
    use super::*;

    fn servers(json: serde_json::Value) -> serde_json::Map<String, serde_json::Value> {
        json.as_object().unwrap().clone()
    }

    #[test]
    fn recognises_all_own_names_with_path_and_extension() {
        assert!(is_our_program("/home/x/.local/bin/ai-brain-harness"));
        assert!(is_our_program("/usr/local/bin/ai-brain-cli"));
        assert!(is_our_program("~/.local/bin/ai-brain-companion"));
        // Windows: with extension.
        assert!(is_our_program("C:\\Programs\\ai-brain-cli.exe"));
        // Without a path.
        assert!(is_our_program("ai-brain-harness"));
    }

    #[test]
    fn treats_foreign_programs_as_foreign() {
        assert!(!is_our_program("/usr/bin/npx"));
        assert!(!is_our_program("/home/x/.hermes/hermes-agent"));
        // Strict: a name that CONTAINS ours is not ours.
        assert!(!is_our_program("/usr/bin/ai-brain-cli-wrapper"));
    }

    #[test]
    fn removes_entries_of_earlier_versions() {
        let mut s = servers(serde_json::json!({
            "ai-brain-companion": { "command": "/home/x/.local/bin/ai-brain-companion", "args": ["mcp"] },
            "ai-brain-cli": { "command": "/usr/local/bin/ai-brain-cli", "args": ["mcp"] },
        }));

        let removed = remove_old_entries(&mut s);

        assert_eq!(removed.len(), 2);
        assert!(s.is_empty());
    }

    #[test]
    fn keeps_our_own_key() {
        // It is replaced on write anyway; deleting it here would be redundant
        // and would wrongly be reported as "cleaned up".
        let mut s = servers(serde_json::json!({
            "ai-brain": { "command": "/alt/ai-brain-cli", "args": ["mcp"] },
        }));

        assert_eq!(remove_old_entries(&mut s), Vec::<String>::new());
        assert_eq!(s.len(), 1);
    }

    #[test]
    fn leaves_foreign_servers_alone() {
        let mut s = servers(serde_json::json!({
            "hermes": { "command": "/home/x/.hermes/hermes-agent", "args": ["mcp"] },
            "playwright": { "command": "npx", "args": ["-y", "@playwright/mcp"] },
        }));

        assert_eq!(remove_old_entries(&mut s), Vec::<String>::new());
        assert_eq!(s.len(), 2, "foreign servers belong to someone else");
    }

    #[test]
    fn survives_an_entry_without_command() {
        // A hand-written configuration can contain anything. An entry without
        // `command` must not crash, and must not be deleted either, since we
        // do not know whose it is.
        let mut s = servers(serde_json::json!({
            "kaputt": { "args": ["mcp"] },
            "auch-kaputt": "not an object at all",
        }));

        assert_eq!(remove_old_entries(&mut s), Vec::<String>::new());
        assert_eq!(s.len(), 2);
    }
}

/// Tests around {@link Eintragsstand}, without the real tools.
///
/// Deliberately on the pure functions and a dummy file: what needs testing is
/// the DECISION ("already there" vs "added"), not that `codex` or `pi` run. A
/// test that calls the real tools writes into the configuration of the
/// machine it runs on.
#[cfg(test)]
mod entries {
    use super::*;

    #[test]
    fn only_path_and_arguments_together_point_to_us() {
        let ours = "/home/x/.local/bin/ai-brain-harness";

        let right = serde_json::json!({"command": ours, "args": ["mcp"]});
        assert!(command_points_to(&right, ours));

        // Right program, but without `mcp`: starts no server and still looks
        // right in the file.
        let without = serde_json::json!({"command": ours, "args": []});
        assert!(!command_points_to(&without, ours));

        // An earlier install at another place is ours and still wrong, hence
        // the whole path, not the name.
        let elsewhere =
            serde_json::json!({"command": "/usr/local/bin/ai-brain-cli", "args": ["mcp"]});
        assert!(!command_points_to(&elsewhere, ours));

        let foreign = serde_json::json!({"command": "npx", "args": ["mcp"]});
        assert!(!command_points_to(&foreign, ours));
    }

    /// "The answer says no" is not "I have no answer".
    ///
    /// A mise wrapper printed a line before the output of
    /// `codex mcp list --json`. Parsing failed, and "written, but not found
    /// again" was reported on a machine where the entry was correct. The
    /// parsing is fixed; this test pins down that a failed query never again
    /// comes out as a false finding.
    #[test]
    fn no_answer_claims_nothing() {
        use Eintragsstand::*;

        let state = read_back_if_possible(
            Err("codex mcp list --json does not answer".to_string()),
            Err("codex mcp list --json does not answer".to_string()),
        );

        assert!(matches!(state, Unverified(_)), "{state:?}");
        // And the line says so too.
        assert!(state.wort().contains("not read back"), "{}", state.wort());
        assert!(
            !state.wort().contains("not found again"),
            "{}",
            state.wort()
        );

        // No answer BEFORE, but one after: the one after counts. Without a
        // before value, "added" is the more cautious of the two claims.
        assert_eq!(
            read_back_if_possible(Err("no answer".to_string()), Ok(Some(true))),
            Added
        );

        // Answered and the entry is really missing: THAT is a finding.
        assert_eq!(read_back_if_possible(Ok(None), Ok(None)), Missing);
        assert_eq!(
            read_back_if_possible(Ok(Some(false)), Ok(Some(true))),
            Renewed
        );
    }

    #[test]
    fn before_and_after_make_the_state() {
        use Eintragsstand::*;

        // There was none -> added.
        assert_eq!(read_back(None, Some(true)), Added);
        // There was one pointing elsewhere -> renewed.
        assert_eq!(read_back(Some(false), Some(true)), Renewed);
        // Written and not found again is no success. That is the core:
        // rather "please check" than "added".
        assert_eq!(read_back(None, None), Missing);
        assert_eq!(read_back(Some(false), Some(false)), Missing);
    }

    /// `None` and `Some(false)` are two different results: "there is none"
    /// vs "there is one pointing elsewhere". Without that difference there
    /// would be no "renewed".
    #[test]
    fn an_mcp_json_is_told_apart_three_ways() {
        let ours = "/home/x/.local/bin/ai-brain-harness";
        let dir = std::env::temp_dir().join(format!(
            "ai-brain-harness-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));

        fs::create_dir_all(&dir).unwrap();

        let file = dir.join("mcp.json");

        // No file at all.
        assert_eq!(mcp_json_points_to(&file, ours), None);

        // File without our entry.
        fs::write(&file, r#"{"mcpServers":{"playwright":{"command":"npx"}}}"#).unwrap();
        assert_eq!(mcp_json_points_to(&file, ours), None);

        // Our entry, but for another version.
        fs::write(
            &file,
            r#"{"mcpServers":{"ai-brain":{"command":"/alt/ai-brain-cli","args":["mcp"]}}}"#,
        )
        .unwrap();
        assert_eq!(mcp_json_points_to(&file, ours), Some(false));

        // Exactly as we write it; this is the shape `pi` creates.
        fs::write(
            &file,
            format!(r#"{{"mcpServers":{{"ai-brain":{{"command":"{ours}","args":["mcp"]}}}}}}"#),
        )
        .unwrap();
        assert_eq!(mcp_json_points_to(&file, ours), Some(true));

        let _ = fs::remove_dir_all(&dir);
    }
}
