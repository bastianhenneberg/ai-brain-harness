//! Report the usage of this machine's sessions.
//!
//! Claude Code and Codex write what they used into their log files. The
//! harness reads them, sums up each session and reports the **final total**
//! to AI Brain. The server computes the difference, not this code — two
//! counters drift apart sooner or later, and the server is the only one that
//! sees every machine.
//!
//! **Numbers only.** No conversation content leaves this machine. Only
//! `usage` objects, session ids, working directories and model names are read.
//!
//! ## Two measurements this would be wrong without
//!
//! **The accounts share one directory.** Under
//! `~/.local/state/imkr/accounts/claude/<account>/` almost every entry is a
//! symlink to `~/.claude` — `projects/` included. Walking "all
//! configurations" reads the same files several times, so the directories are
//! deduplicated by their resolved path. For the same reason a transcript
//! holds **no account**: it cannot be derived from the file, only a hook
//! inside the running conversation knows it.
//!
//! **Codex names its usage differently than expected.** There is no
//! `turn.completed` (0 of 20 files had one); the record is called
//! `token_usage_record`. Its `input_tokens` **include** the cached ones,
//! unlike Claude's.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::config;

/// What a session used — the final total, not an increment.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Session {
    pub tool: &'static str,
    pub id: String,
    pub input: u64,
    pub output: u64,
    pub cache: u64,
    pub input_fresh: Option<u64>,
    pub cache_write: Option<u64>,
    pub model: Option<String>,
    pub dir: Option<String>,
    pub duration_ms: Option<u64>,
    /// The single counts with their time, so the total can be split across
    /// the accounts the session ran under. Only filled when asked for
    /// (`with_entries`): across all logs of a machine these would be millions.
    pub entries: Vec<Entry>,
    /// The file the session was read from.
    pub file: Option<PathBuf>,
}

/// One count in the log: when, and how much.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Entry {
    /// `2026-11-02T09:12:00` — the first 19 characters of the timestamp, UTC.
    pub time: String,
    pub input: u64,
    pub output: u64,
    pub cache: u64,
    pub duration_ms: u64,
}

/// The first 19 characters of an ISO timestamp: this makes
/// `…T09:12:00.123Z` from a log and `…T09:12:00Z` from imkr compare right.
fn to_second(time: &str) -> String {
    time.chars().take(19).collect()
}

impl Session {
    /// A fingerprint of the final total.
    ///
    /// It decides whether to report. Only counters go in — a changed model
    /// name alone is no usage and must not trigger a report.
    fn fingerprint(&self) -> String {
        format!(
            "{}/{}/{}/{}",
            self.input,
            self.output,
            self.cache,
            self.duration_ms.unwrap_or(0)
        )
    }

    fn key(&self) -> String {
        format!("{}:{}", self.tool, self.id)
    }

    fn is_empty(&self) -> bool {
        self.input == 0 && self.output == 0 && self.cache == 0
    }
}

// ---------------------------------------------------------------------------
// Consent
// ---------------------------------------------------------------------------

fn off_switch_path() -> Result<PathBuf, String> {
    Ok(config::config_dir()?.join("verbrauch-aus"))
}

/// Is recording turned on on this machine?
///
/// Yes by default. It is turned off by a file, not by a config entry: a look
/// shows right away why, and `usage on` undoes it without editing JSON.
pub fn enabled() -> bool {
    off_switch_path().map_or(true, |p| !p.exists())
}

fn notice_path() -> Result<PathBuf, String> {
    Ok(config::config_dir()?.join("verbrauch-angesagt"))
}

/// Say visibly once, on the first run, that usage is recorded.
///
/// Recording that runs by default must show itself at least once. After that
/// it stays quiet — a notice on every run would be skipped over and so no
/// longer be a notice.
fn announce_once() {
    let Ok(path) = notice_path() else {
        return;
    };

    if path.exists() {
        return;
    }

    eprintln!();
    eprintln!("  ┌─ Usage is being recorded");
    eprintln!("  │");
    eprintln!("  │  This machine reports to AI Brain how many tokens and how much time");
    eprintln!("  │  your Claude and Codex sessions used. Only counters are sent —");
    eprintln!("  │  no conversation content, no file names.");
    eprintln!("  │");
    eprintln!("  │  Turn off:  ai-brain-harness usage off");
    eprintln!("  │");
    eprintln!("  └─ This notice appears only once.");
    eprintln!();

    let _ = std::fs::write(&path, "announced\n");
}

// ---------------------------------------------------------------------------
// Sync state
// ---------------------------------------------------------------------------

fn state_path() -> Result<PathBuf, String> {
    Ok(config::config_dir()?.join("verbrauch-stand.json"))
}

fn load_state() -> BTreeMap<String, String> {
    let Ok(path) = state_path() else {
        return BTreeMap::new();
    };

    let Ok(text) = std::fs::read_to_string(&path) else {
        return BTreeMap::new();
    };

    serde_json::from_str(&text).unwrap_or_default()
}

fn write_state(state: &BTreeMap<String, String>) -> Result<(), String> {
    let path = state_path()?;

    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("{} cannot be created: {e}", dir.display()))?;
    }

    let text = serde_json::to_string_pretty(state)
        .map_err(|e| format!("Sync state is not writable: {e}"))?;

    std::fs::write(&path, format!("{text}\n"))
        .map_err(|e| format!("{} is not writable: {e}", path.display()))
}

// ---------------------------------------------------------------------------
// Claude
// ---------------------------------------------------------------------------

/// All transcript directories — **deduplicated**.
///
/// `~/.claude/projects` and `…/accounts/claude/<account>/projects` are the
/// same place. Without resolving them, a run would read every file as many
/// times as there are accounts.
fn claude_dirs() -> Vec<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();

    if let Ok(home) = config::heimat() {
        candidates.push(home.join(".claude/projects"));

        let accounts = home.join(".local/state/imkr/accounts/claude");

        if let Ok(entries) = std::fs::read_dir(&accounts) {
            for entry in entries.flatten() {
                candidates.push(entry.path().join("projects"));
            }
        }
    }

    if let Ok(own) = std::env::var("CLAUDE_CONFIG_DIR") {
        if !own.trim().is_empty() {
            candidates.push(PathBuf::from(own).join("projects"));
        }
    }

    let mut seen = BTreeSet::new();
    let mut result = Vec::new();

    for path in candidates {
        let Ok(real) = std::fs::canonicalize(&path) else {
            continue;
        };

        if seen.insert(real.clone()) {
            result.push(real);
        }
    }

    result
}

fn jsonl_files(root: &Path, depth: usize, found: &mut Vec<PathBuf>) {
    if depth == 0 {
        return;
    }

    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };

    for entry in entries.flatten() {
        let path = entry.path();

        if path.is_dir() {
            jsonl_files(&path, depth - 1, found);
        } else if path.extension().and_then(|e| e.to_str()) == Some("jsonl") {
            found.push(path);
        }
    }
}

/// Sum up one Claude transcript file into a session.
///
/// The `usage` objects come **per message** and are added up. The field
/// meaning follows the channels: `input` is fresh input plus cache writes,
/// `cache` is the cache read.
fn claude_file(path: &Path) -> Option<Session> {
    read_claude(path, false)
}

fn read_claude(path: &Path, with_entries: bool) -> Option<Session> {
    let text = std::fs::read_to_string(path).ok()?;

    // The working directory that marks the session is the MOST FREQUENT one,
    // not the first named. One measured session named the home directory
    // first and then worked 337 records long in another folder. In a normal
    // project session both agree (742× the same path), so counting costs
    // nothing and gets the wandering cases right.
    let mut dirs: BTreeMap<String, usize> = BTreeMap::new();

    let mut s = Session {
        tool: "claude",
        id: String::new(),
        input: 0,
        output: 0,
        cache: 0,
        input_fresh: Some(0),
        cache_write: Some(0),
        model: None,
        dir: None,
        duration_ms: Some(0),
        entries: Vec::new(),
        file: Some(path.to_path_buf()),
    };

    for line in text.lines() {
        let Ok(record) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };

        if s.id.is_empty() {
            if let Some(k) = record.get("sessionId").and_then(|v| v.as_str()) {
                s.id = k.to_string();
            }
        }

        if let Some(v) = record.get("cwd").and_then(|v| v.as_str()) {
            *dirs.entry(v.to_string()).or_insert(0) += 1;
        }

        let time = record
            .get("timestamp")
            .and_then(|v| v.as_str())
            .map_or_default(to_second);

        // The turn duration comes in records of its own, not with `usage`.
        if record.get("subtype").and_then(|v| v.as_str()) == Some("turn_duration") {
            if let Some(ms) = record.get("durationMs").and_then(serde_json::Value::as_u64) {
                s.duration_ms = Some(s.duration_ms.unwrap_or(0) + ms);
                if with_entries {
                    s.entries.push(Entry {
                        time: time.clone(),
                        duration_ms: ms,
                        ..Entry::default()
                    });
                }
            }
        }

        let Some(message) = record.get("message") else {
            continue;
        };

        if let Some(m) = message.get("model").and_then(|v| v.as_str()) {
            s.model = Some(m.to_string());
        }

        let Some(u) = message.get("usage") else {
            continue;
        };

        let number = |name: &str| u.get(name).and_then(serde_json::Value::as_u64).unwrap_or(0);

        let fresh = number("input_tokens");
        let write = number("cache_creation_input_tokens");

        s.input += fresh + write;
        s.output += number("output_tokens");
        s.cache += number("cache_read_input_tokens");
        s.input_fresh = Some(s.input_fresh.unwrap_or(0) + fresh);
        s.cache_write = Some(s.cache_write.unwrap_or(0) + write);
        if with_entries {
            s.entries.push(Entry {
                time,
                input: fresh + write,
                output: number("output_tokens"),
                cache: number("cache_read_input_tokens"),
                duration_ms: 0,
            });
        }
    }

    s.dir = dirs
        .into_iter()
        .max_by_key(|(path, count)| (*count, path.clone()))
        .map(|(path, _)| path);

    if s.id.is_empty() {
        // Without an id the server cannot compute an increment. For Claude
        // the file name is the session id — a fallback, but a grounded one:
        // that is how the files are named.
        s.id = path.file_stem()?.to_str()?.to_string();
    }

    if s.is_empty() {
        return None;
    }

    Some(s)
}

pub fn claude_sessions() -> Vec<Session> {
    claude_sessions_for(None)
}

/// With `id`, only the files whose path names it: Claude names the log after
/// the session (`<id>.jsonl`, subagents below it in `<id>/`). The hook means
/// exactly one session; reading all files instead took 5.9 GB in about 3000
/// files on the agent machine — longer than Claude gives a `SessionEnd` hook
/// ("Hook cancelled").
fn claude_sessions_for(id: Option<&str>) -> Vec<Session> {
    let mut files = Vec::new();

    for dir in claude_dirs() {
        jsonl_files(&dir, 3, &mut files);
    }

    files
        .iter()
        .filter(|p| id.is_none_or(|k| p.to_string_lossy().contains(k)))
        .filter_map(|p| claude_file(p))
        .collect()
}

// ---------------------------------------------------------------------------
// Codex
// ---------------------------------------------------------------------------

/// Sum up one Codex session file.
///
/// **An open question, named honestly.** A `token_usage_record` carries
/// `usage` AND `turn_token_usage`. Whether `usage` is the session total or
/// only this turn could not be decided: only **one** file here has such a
/// record, and it has exactly one — both fields are equal there.
///
/// So the larger of the two is taken: the sum of the turn values and the last
/// `usage` value. If `usage` is cumulative it wins; if it is a turn value the
/// sum wins. Both readings lead to the right result instead of one of them
/// being quietly off.
///
/// Once a multi-turn Codex session is at hand, measure again and simplify
/// this.
fn codex_file(path: &Path) -> Option<Session> {
    read_codex(path, false)
}

fn read_codex(path: &Path, with_entries: bool) -> Option<Session> {
    let text = std::fs::read_to_string(path).ok()?;

    let mut id = String::new();
    let mut dir = None;
    let mut model = None;

    let (mut sum_in, mut sum_out, mut sum_cache, mut sum_write) = (0, 0, 0, 0);
    let (mut last_in, mut last_out, mut last_cache, mut last_write) = (0, 0, 0, 0);
    let mut entries = Vec::new();

    for line in text.lines() {
        let Ok(record) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };

        match record.get("type").and_then(|v| v.as_str()) {
            Some("session_meta") => {
                let p = record.get("payload").cloned().unwrap_or_default();

                if let Some(k) = p.get("id").and_then(|v| v.as_str()) {
                    id = k.to_string();
                }
                if let Some(v) = p.get("cwd").and_then(|v| v.as_str()) {
                    dir = Some(v.to_string());
                }
                if let Some(m) = p.get("model_provider").and_then(|v| v.as_str()) {
                    model = Some(m.to_string());
                }
            }
            Some("token_usage_record") => {
                let p = record.get("payload").cloned().unwrap_or_default();

                if id.is_empty() {
                    if let Some(k) = p.get("session_id").and_then(|v| v.as_str()) {
                        id = k.to_string();
                    }
                }

                let read = |from: &serde_json::Value, name: &str| -> u64 {
                    from.get(name)
                        .and_then(serde_json::Value::as_u64)
                        .unwrap_or(0)
                };

                if let Some(turn) = p.get("turn_token_usage") {
                    // Codex's `input_tokens` include the cached ones — unlike
                    // Claude's. Subtract them, or the cache counts twice.
                    let raw = read(turn, "input_tokens");
                    let cached = read(turn, "cached_input_tokens");

                    sum_in += raw.saturating_sub(cached);
                    sum_cache += cached;
                    sum_write += read(turn, "cache_write_input_tokens");
                    sum_out += read(turn, "output_tokens");
                    if with_entries {
                        entries.push(Entry {
                            time: record
                                .get("timestamp")
                                .and_then(|v| v.as_str())
                                .map_or_default(to_second),
                            input: raw.saturating_sub(cached)
                                + read(turn, "cache_write_input_tokens"),
                            output: read(turn, "output_tokens"),
                            cache: cached,
                            duration_ms: 0,
                        });
                    }
                }

                if let Some(total) = p.get("usage") {
                    let raw = read(total, "input_tokens");
                    let cached = read(total, "cached_input_tokens");

                    last_in = raw.saturating_sub(cached);
                    last_cache = cached;
                    last_write = read(total, "cache_write_input_tokens");
                    last_out = read(total, "output_tokens");
                }
            }
            _ => {}
        }
    }

    if id.is_empty() {
        return None;
    }

    let fresh = sum_in.max(last_in);
    let write = sum_write.max(last_write);

    let s = Session {
        tool: "codex",
        id,
        input: fresh + write,
        output: sum_out.max(last_out),
        cache: sum_cache.max(last_cache),
        input_fresh: Some(fresh),
        cache_write: Some(write),
        model,
        dir,
        // Codex keeps a `duration_ms`, but not per turn and not reliably —
        // until that is measured, the field stays empty rather than filled
        // with something unchecked.
        duration_ms: None,
        entries,
        file: Some(path.to_path_buf()),
    };

    if s.is_empty() {
        return None;
    }

    Some(s)
}

pub fn codex_sessions() -> Vec<Session> {
    codex_sessions_for(None)
}

/// Like `claude_sessions_for`: Codex names the session in the file name
/// (`rollout-<time>-<id>.jsonl`).
fn codex_sessions_for(id: Option<&str>) -> Vec<Session> {
    let Ok(home) = config::heimat() else {
        return Vec::new();
    };

    let mut files = Vec::new();
    // `~/.codex/sessions/YEAR/MONTH/DAY/file.jsonl` — four levels.
    jsonl_files(&home.join(".codex/sessions"), 4, &mut files);

    files
        .iter()
        .filter(|p| id.is_none_or(|k| p.to_string_lossy().contains(k)))
        .filter_map(|p| codex_file(p))
        .collect()
}

// ---------------------------------------------------------------------------
// Account notes
// ---------------------------------------------------------------------------

fn accounts_path() -> Result<PathBuf, String> {
    Ok(config::config_dir()?.join("verbrauch-konten.json"))
}

/// Which account belongs to which session?
///
/// ## Why these notes are needed
///
/// All imkr accounts share one transcript directory (`~/.claude/projects` is
/// linked into every account folder). A log file alone therefore cannot tell
/// which account the session ran under — and stamping the current account on
/// all of them was wrong once already: 2066 past sessions got one account
/// although part of them ran under another. See `account`.
///
/// The notes solve this without guessing: every line comes from a
/// MEASUREMENT — either from the hook (there `CLAUDE_CONFIG_DIR` is the truth
/// about THIS session) or from the account folders themselves
/// (`accounts_from_dirs`).
///
/// That the notes persist is half the point: `lastSessionId` knows only the
/// LATEST session per project. What is there today is overwritten tomorrow.
/// Every run adds today's state, so coverage grows instead of starting over
/// with each run.
fn load_accounts() -> BTreeMap<String, String> {
    let Ok(path) = accounts_path() else {
        return BTreeMap::new();
    };

    let Ok(text) = std::fs::read_to_string(&path) else {
        return BTreeMap::new();
    };

    serde_json::from_str(&text).unwrap_or_default()
}

fn write_accounts(accounts: &BTreeMap<String, String>) -> Result<(), String> {
    let path = accounts_path()?;

    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("{} cannot be created: {e}", dir.display()))?;
    }

    let text = serde_json::to_string_pretty(accounts)
        .map_err(|e| format!("Account notes are not writable: {e}"))?;

    std::fs::write(&path, format!("{text}\n"))
        .map_err(|e| format!("{} is not writable: {e}", path.display()))
}

/// Claude Code's account folders on this machine.
///
/// The default folder explicitly belongs to them. On the agent machine
/// `~/.claude` is not "no account" but a signed-in one — and it was the
/// biggest blind spot of the evaluation: 57 sessions with 28 M output tokens
/// in seven days, assigned to no person and no account.
fn account_dirs(home: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![home.join(".claude")];

    let imkr = home.join(".local/state/imkr/accounts/claude");

    if let Ok(entries) = std::fs::read_dir(&imkr) {
        let mut more: Vec<PathBuf> = entries
            .filter_map(std::result::Result::ok)
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        more.sort();
        dirs.extend(more);
    }

    dirs
}

/// The account name of a folder — from the sign-in, not from the path.
///
/// `oauthAccount.emailAddress` in `.claude.json` names who is signed in. The
/// part before the `@` is exactly the name `imkr` uses (`alice@…` → `alice`)
/// — and it is right for the default folder too, which has no account name in
/// its path.
///
/// Deliberately not the folder name: it matches by chance for imkr folders
/// and not at all for the default folder (`.claude` is no account).
fn account_of_dir(dir: &Path) -> Option<String> {
    let data = account_file(dir)?;

    let address = data
        .get("oauthAccount")?
        .get("emailAddress")?
        .as_str()?
        .trim()
        .to_lowercase();

    let name = address.split('@').next()?.trim().to_string();

    if name.is_empty() {
        None
    } else {
        Some(name)
    }
}

/// The `.claude.json` of an account folder — and it lives in TWO places.
///
/// For an imkr account folder (`CLAUDE_CONFIG_DIR` set) it is INSIDE the
/// folder: `…/accounts/claude/alice/.claude.json`. For the default folder
/// `~/.claude` it is NEXT TO it: `~/.claude.json`.
///
/// Looking only inside the folder missed the default account — the very one
/// with the biggest blind spot (on the agent machine 2798 usage rows without
/// an account). The function looked right because it was right for the imkr
/// folders.
fn account_file(dir: &Path) -> Option<serde_json::Value> {
    let mut places = vec![dir.join(".claude.json")];

    // `~/.claude` → `~/.claude.json`. Derived from the folder itself, not
    // from HOME: that way it is right for a test folder too.
    if let (Some(name), Some(parent)) = (dir.file_name().and_then(|n| n.to_str()), dir.parent()) {
        places.push(parent.join(format!("{name}.json")));
    }

    for place in places {
        if let Ok(text) = std::fs::read_to_string(&place) {
            if let Ok(data) = serde_json::from_str::<serde_json::Value>(&text) {
                return Some(data);
            }
        }
    }

    None
}

/// Session → account, read from the account folders.
///
/// Claude Code keeps the latest session per project in
/// `projects.<path>.lastSessionId` — in the folder of the account it ran
/// under. That is the only place where the mapping is still on record after
/// the run.
///
/// **A session that shows up under TWO accounts is left out.** That should
/// not happen; if it does, the mapping is unclear, and an unclear one does
/// not belong in an evaluation. A gap is visible, a wrong mapping is not.
fn accounts_from_dirs(home: &Path) -> BTreeMap<String, String> {
    let mut found: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

    for dir in account_dirs(home) {
        let Some(account) = account_of_dir(&dir) else {
            continue;
        };

        let Some(data) = account_file(&dir) else {
            continue;
        };

        let Some(projects) = data.get("projects").and_then(|p| p.as_object()) else {
            continue;
        };

        for (_path, entry) in projects {
            if let Some(session) = entry.get("lastSessionId").and_then(|s| s.as_str()) {
                if !session.trim().is_empty() {
                    found
                        .entry(format!("claude:{}", session.trim()))
                        .or_default()
                        .insert(account.clone());
                }
            }
        }
    }

    found
        .into_iter()
        .filter_map(|(key, accounts)| {
            if accounts.len() == 1 {
                accounts.into_iter().next().map(|k| (key, k))
            } else {
                None
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Reporting
// ---------------------------------------------------------------------------

pub fn all_sessions() -> Vec<Session> {
    let mut all = claude_sessions();
    all.extend(codex_sessions());
    all
}

/// The sessions with id `id` — only their files are read.
pub fn sessions_for(id: &str) -> Vec<Session> {
    let mut all = claude_sessions_for(Some(id));
    all.extend(codex_sessions_for(Some(id)));
    all.retain(|s| s.id == id);
    all
}

/// Which sessions changed since the last report?
pub fn pending(all: &[Session], state: &BTreeMap<String, String>) -> Vec<Session> {
    all.iter()
        .filter(|s| state.get(&s.key()) != Some(&s.fingerprint()))
        .cloned()
        .collect()
}

/// What imkr knows about a session that is not in the log: which imkr session
/// it ran in, who started it, whether it is a keeper — and under which account
/// it ran from when to when, across an account switch in the same
/// conversation too. imkr writes this per session to
/// `~/.local/state/imkr/agent-sessions/<id>.json`.
#[derive(Debug, Clone, PartialEq, Default, serde::Deserialize)]
pub struct ImkrSession {
    #[serde(default)]
    pub agent: String,
    #[serde(default)]
    pub by: Option<String>,
    #[serde(default)]
    pub keeper: bool,
    #[serde(default)]
    pub started: String,
    #[serde(default)]
    pub accounts: Vec<ImkrSpan>,
}

#[derive(Debug, Clone, PartialEq, Default, serde::Deserialize)]
pub struct ImkrSpan {
    pub account: String,
    pub from: String,
    #[serde(default)]
    pub until: Option<String>,
}

/// imkr's record of session `id`, if there is one.
fn imkr_session(id: &str) -> Option<ImkrSession> {
    let valid = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
    if id.is_empty() || id.starts_with('.') || !id.chars().all(valid) {
        return None;
    }
    let base = match std::env::var_os("XDG_STATE_HOME") {
        Some(d) => PathBuf::from(d),
        None => config::heimat().ok()?.join(".local/state"),
    };
    let text = std::fs::read_to_string(base.join("imkr/agent-sessions").join(format!("{id}.json")))
        .ok()?;
    serde_json::from_str(&text).ok()
}

/// The total per account: each count belongs to the span its time falls
/// into. What lies before the first span (imkr only saw the session at the
/// first hook) counts toward the first; what lies after the last, toward the
/// last. So the sum of the segments is exactly that of the entries.
fn segments(s: &Session, imkr: &ImkrSession) -> Vec<serde_json::Value> {
    if imkr.accounts.is_empty() {
        return Vec::new();
    }
    let mut sums = vec![Entry::default(); imkr.accounts.len()];
    for p in &s.entries {
        let index = imkr
            .accounts
            .iter()
            .rposition(|span| to_second(&span.from) <= p.time)
            .unwrap_or(0);
        let sum = &mut sums[index];
        sum.input += p.input;
        sum.output += p.output;
        sum.cache += p.cache;
        sum.duration_ms += p.duration_ms;
    }
    imkr.accounts
        .iter()
        .zip(sums)
        .map(|(span, sum)| {
            let mut a = serde_json::json!({
                "konto": span.account.to_lowercase(),
                "ab": span.from,
                "ein": sum.input,
                "aus": sum.output,
                "cache": sum.cache,
            });
            if let Some(until) = &span.until {
                a["bis"] = until.clone().into();
            }
            if sum.duration_ms > 0 {
                a["dauer_ms"] = sum.duration_ms.into();
            }
            a
        })
        .collect()
}

fn payload(s: &Session, account: Option<&str>) -> serde_json::Value {
    payload_with(s, account, imkr_session(&s.id).as_ref())
}

/// The report, with what imkr knows about the session. With segments, the
/// total at the top is the sum of the segments (rule 3 of the contract) and
/// `konto` is dropped: the segments name it per span.
fn payload_with(
    s: &Session,
    account: Option<&str>,
    imkr: Option<&ImkrSession>,
) -> serde_json::Value {
    let mut arguments = serde_json::json!({
        "werkzeug": s.tool,
        "sitzung": s.id,
        "ein": s.input,
        "aus": s.output,
        "cache": s.cache,
    });

    let mut set = |name: &str, value: serde_json::Value| {
        if !value.is_null() {
            arguments[name] = value;
        }
    };

    set("ein_frisch", s.input_fresh.into());
    set("cache_schreiben", s.cache_write.into());
    set("dauer_ms", s.duration_ms.filter(|d| *d > 0).into());
    set("modell", s.model.clone().into());
    set("verzeichnis", s.dir.clone().into());
    // The entries are read only here, and only for sessions imkr knows about.
    let with_entries = match (imkr, &s.file) {
        (Some(_), Some(file)) if s.entries.is_empty() => match s.tool {
            "claude" => read_claude(file, true),
            "codex" => read_codex(file, true),
            _ => None,
        },
        _ => None,
    };
    let s = with_entries.as_ref().unwrap_or(s);
    let parts = imkr.map_or_default(|i| segments(s, i));
    if parts.is_empty() {
        set("konto", account.map(str::to_string).into());
    } else {
        let sum = |field: &str| {
            parts
                .iter()
                .map(|t| t[field].as_u64().unwrap_or(0))
                .sum::<u64>()
        };
        set("ein", sum("ein").into());
        set("aus", sum("aus").into());
        set("cache", sum("cache").into());
        set("abschnitte", parts.into());
    }

    if let Some(i) = imkr {
        set(
            "agent",
            Some(i.agent.clone()).filter(|a| !a.is_empty()).into(),
        );
        set("auftraggeber", i.by.clone().into());
        set("keeper", i.keeper.into());
        set(
            "aktiv_ab",
            Some(i.started.clone()).filter(|a| !a.is_empty()).into(),
        );
    }

    arguments
}

/// Marker our hook is recognised by.
///
/// Without a marker, removal could not tell which entry is ours — and a
/// remover that clears everything takes other hooks with it. imkr already
/// hangs on `SessionEnd` here.
const HOOK_MARKER: &str = "verbrauch melden --vom-hook";

fn hook_command() -> String {
    format!("ai-brain-harness {HOOK_MARKER} --still --grenze 5")
}

fn settings_path() -> Result<PathBuf, String> {
    Ok(config::heimat()?.join(".claude/settings.json"))
}

/// Registers the `SessionEnd` hook — **next to** the existing ones.
///
/// **Why explicitly and not through `sync`.** A hook runs at every session
/// end; such a thing must not be set up quietly. Hence a command of its own
/// that one calls, and a notice of what it does.
fn install_hook() -> Result<(), String> {
    let path = settings_path()?;

    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("{} is not readable: {e}", path.display()))?;

    let mut value: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("{} is not JSON: {e}", path.display()))?;

    let list = value
        .as_object_mut()
        .ok_or_else(|| "The settings are not an object.".to_string())?
        .entry("hooks")
        .or_insert_with(|| serde_json::json!({}))
        .as_object_mut()
        .ok_or_else(|| "`hooks` is not an object.".to_string())?
        .entry("SessionEnd")
        .or_insert_with(|| serde_json::json!([]))
        .as_array_mut()
        .ok_or_else(|| "`SessionEnd` is not a list.".to_string())?;

    if text.contains(HOOK_MARKER) {
        println!("The hook is already registered.");
        return Ok(());
    }

    let existing = list.len();

    list.push(serde_json::json!({
        "matcher": "*",
        "hooks": [{
            "type": "command",
            "command": hook_command(),
            // Keep it short: a hook that hangs at session end holds the
            // person up. What it does not finish, the next catch-up run
            // picks up.
            "timeout": 20
        }]
    }));

    // Back up first. This file carries other hooks; a broken write would
    // disable imkr's status report, and that is noticed only much later.
    let backup = path.with_extension("json.vor-verbrauch");
    std::fs::write(&backup, &text)
        .map_err(|e| format!("{} is not writable: {e}", backup.display()))?;

    let new = serde_json::to_string_pretty(&value)
        .map_err(|e| format!("Settings are not writable: {e}"))?;

    std::fs::write(&path, format!("{new}\n"))
        .map_err(|e| format!("{} is not writable: {e}", path.display()))?;

    println!("SessionEnd hook registered.");
    println!("  Command  : {}", hook_command());
    println!("  Alongside: {existing} existing entries were kept");
    println!("  Backup   : {}", backup.display());
    println!();
    println!("At session end the hook reports ONLY the ending session — and it is");
    println!("the only way that knows the account it ran under.");

    Ok(())
}

fn remove_hook() -> Result<(), String> {
    let path = settings_path()?;

    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("{} is not readable: {e}", path.display()))?;

    let mut value: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("{} is not JSON: {e}", path.display()))?;

    let Some(list) = value
        .pointer_mut("/hooks/SessionEnd")
        .and_then(|v| v.as_array_mut())
    else {
        println!("No SessionEnd hook registered.");
        return Ok(());
    };

    let before = list.len();

    // Only ours. It is recognised by the marker, not by position.
    list.retain(|entry| !entry.to_string().contains(HOOK_MARKER));

    if list.len() == before {
        println!("Our hook was not registered — nothing changed.");
        return Ok(());
    }

    let kept = list.len();

    let new = serde_json::to_string_pretty(&value)
        .map_err(|e| format!("Settings are not writable: {e}"))?;

    std::fs::write(&path, format!("{new}\n"))
        .map_err(|e| format!("{} is not writable: {e}", path.display()))?;

    println!("Hook removed. {kept} other entries were kept.");

    Ok(())
}

const HELP: &str = "\
ai-brain-harness usage — report tokens and time of this machine's sessions

  usage report [--show]   Send sessions not yet reported to AI Brain
  usage show              Only show what would be reported
  usage off               Turn recording off on this machine
  usage on                Turn it back on
  usage state             What was reported last
  usage hook install|remove Register or remove the SessionEnd hook

Options:
  --account <name>  Account the sessions ran under. It can NOT be derived from
                    the logs (all accounts share one directory), so the
                    SessionEnd hook sets it.
  --limit <n>       Report at most n sessions in one run (default 50).
  --session <id>    Report only this one session.
  --from-hook       Read the session id from the hook input on stdin.
  --quiet           Only speak up when something goes wrong.
";

pub fn verwalten(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("melden") => report(args),
        Some("zeigen") => {
            show(args);
            Ok(())
        }
        Some("aus") => turn_off(),
        Some("an") => turn_on(),
        Some("stand") => {
            show_state();
            Ok(())
        }
        Some("hook") => match args.get(1).map(String::as_str) {
            Some("ein" | "einrichten") => install_hook(),
            Some("aus" | "entfernen") => remove_hook(),
            _ => {
                println!("usage hook install — register the SessionEnd hook");
                println!("usage hook remove  — remove it again");
                Ok(())
            }
        },
        _ => {
            print!("{HELP}");
            Ok(())
        }
    }
}

fn turn_off() -> Result<(), String> {
    let path = off_switch_path()?;

    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }

    std::fs::write(&path, "Usage is not recorded on this machine.\n")
        .map_err(|e| format!("{} is not writable: {e}", path.display()))?;

    println!("Usage recording is OFF on this machine.");
    println!("Nothing is read or reported any more.");
    println!("Back on: ai-brain-harness usage on");

    Ok(())
}

fn turn_on() -> Result<(), String> {
    let path = off_switch_path()?;

    if path.exists() {
        std::fs::remove_file(&path)
            .map_err(|e| format!("{} cannot be removed: {e}", path.display()))?;
    }

    println!("Usage recording is ON on this machine.");

    Ok(())
}

fn show_state() {
    let state = load_state();

    if state.is_empty() {
        println!("Nothing reported yet.");
        return;
    }

    println!("Last reported ({} sessions):", state.len());
    println!();

    for (key, fingerprint) in state.iter().take(30) {
        println!("  {key}  →  {fingerprint}");
    }

    if state.len() > 30 {
        println!();
        println!("… and {} more.", state.len() - 30);
    }
}

fn limit(args: &[String]) -> usize {
    args.iter()
        .position(|a| a == "--grenze")
        .and_then(|i| args.get(i + 1))
        .and_then(|w| w.parse().ok())
        .unwrap_or(50)
}

/// The account the reported session ran under.
///
/// **Only for the session in question.** `CLAUDE_CONFIG_DIR` says which
/// account THIS run is in — not which one a session from two days ago ran
/// in. A catch-up run reports many sessions from different accounts; stamping
/// the current one on all of them is worse than the gap, because it looks
/// like a measurement. That happened once: a catch-up run wrote one account
/// on 2066 past sessions, part of which ran under another. So the account now
/// depends on a SPECIFIC session being meant — and that is only the case in
/// the hook.
///
/// This does not mean a catch-up run never has an account: the report fetches
/// each session's account from the notes (`load_accounts`). `None` here is
/// not the end of the mapping but its start — the notes decide after this,
/// and they do not guess either.
fn account(args: &[String], meant: Option<&str>) -> Option<String> {
    if let Some(named) = args
        .iter()
        .position(|a| a == "--konto")
        .and_then(|i| args.get(i + 1))
        .map(|k| k.trim().to_string())
        .filter(|k| !k.is_empty())
    {
        return Some(named);
    }

    // Without a named session this is a catch-up run — then the account stays
    // empty. It cannot be derived from the logs, because all accounts use the
    // same transcript directory.
    meant?;

    let name = crate::konto::aktuelles(&BTreeMap::new());

    if name == "default" {
        // "Default" only means no account folder is in the path — not that
        // nobody is signed in. On the agent machine `~/.claude` is a
        // signed-in account, and it was the biggest blind spot of the
        // evaluation: 57 sessions with 28 M output tokens in seven days
        // without any mapping. The sign-in itself says who it is.
        let dir = crate::konto::konfigurationsordner(&BTreeMap::new())?;

        return account_of_dir(Path::new(&dir));
    }

    // `claude:alice` → `alice`. The tool has a field of its own already;
    // repeating it here made the evaluation hard to read.
    Some(name.rsplit(':').next().unwrap_or(&name).to_string())
}

/// The session in question — named, or from the hook input.
///
/// Claude passes a hook its JSON on stdin. It holds the id of the session
/// that is ending. Without it the hook would report ALL open sessions at
/// every session end — 2047 on the first run here.
///
/// If the field is missing, nothing is guessed: the run then reports like a
/// catch-up run, only with a small limit.
fn named_session(args: &[String]) -> Option<String> {
    if let Some(named) = args
        .iter()
        .position(|a| a == "--sitzung")
        .and_then(|i| args.get(i + 1))
        .map(|k| k.trim().to_string())
        .filter(|k| !k.is_empty())
    {
        return Some(named);
    }

    if !args.iter().any(|a| a == "--vom-hook") {
        return None;
    }

    use std::io::Read;

    let mut raw = String::new();

    if std::io::stdin().read_to_string(&mut raw).is_err() || raw.trim().is_empty() {
        return None;
    }

    let value: serde_json::Value = serde_json::from_str(&raw).ok()?;

    // Both spellings: the hook JSON has `session_id`, the transcripts
    // `sessionId`. Which one arrives depends on the Claude Code version.
    for name in ["session_id", "sessionId"] {
        if let Some(k) = value.get(name).and_then(|v| v.as_str()) {
            if !k.trim().is_empty() {
                return Some(k.to_string());
            }
        }
    }

    None
}

fn show(args: &[String]) {
    if !enabled() {
        println!("Usage recording is OFF on this machine.");
        return;
    }

    let all = all_sessions();
    let state = load_state();
    let open = pending(&all, &state);

    println!(
        "{} sessions found, {} of them new or grown.",
        all.len(),
        open.len()
    );
    println!();

    for s in open.iter().take(limit(args)) {
        println!(
            "  {:<6} {:<38} in {:>10}  out {:>9}  cache {:>12}{}",
            s.tool,
            shorten(&s.id, 36),
            s.input,
            s.output,
            s.cache,
            s.duration_ms.filter(|d| *d > 0).map_or_default(|d| format!(
                "  {:.1} h",
                std::time::Duration::from_millis(d).as_secs_f64() / 3600.0
            ))
        );
    }
}

fn shorten(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }

    text.chars().take(limit - 1).collect::<String>() + "…"
}

fn report(args: &[String]) -> Result<(), String> {
    if !enabled() {
        // Off means nothing is read. A run that reads first and then throws
        // away would be something other than what was promised.
        if !args.iter().any(|a| a == "--still") {
            println!("Usage recording is OFF on this machine — nothing read.");
        }

        return Ok(());
    }

    if args.iter().any(|a| a == "--zeigen") {
        show(args);
        return Ok(());
    }

    announce_once();

    let connection = config::load()?;
    let token = crate::mcp::access_token(&connection)?;

    let meant = named_session(args);

    let all: Vec<Session> = match &meant {
        // From the hook only the session that is ending counts.
        Some(k) => sessions_for(k),
        None => all_sessions(),
    };

    let mut state = load_state();
    let open = pending(&all, &state);
    let cap = limit(args);
    let account = account(args, meant.as_deref());

    // The notes are topped up from the account folders on EVERY run — even
    // when there is nothing to report. `lastSessionId` knows only the latest
    // session per project; what is there today is overwritten tomorrow.
    // Looking only when reporting loses exactly the mappings made between two
    // reports.
    let mut accounts = load_accounts();
    let before = accounts.len();

    if let Ok(home) = std::env::var("HOME") {
        for (key, name) in accounts_from_dirs(Path::new(&home)) {
            // An entry noted from the hook stays: there `CLAUDE_CONFIG_DIR`
            // was the truth about THIS session, while `lastSessionId` only
            // says which session ran last.
            accounts.entry(key).or_insert(name);
        }
    }

    // What the hook knows goes into the notes — otherwise it is gone after
    // the run, and a later update of the same session would again have no
    // account.
    if let (Some(id), Some(name)) = (meant.as_deref(), account.as_deref()) {
        for s in all.iter().filter(|s| s.id == id) {
            accounts.insert(s.key(), name.to_string());
        }
    }

    if accounts.len() != before {
        let _ = write_accounts(&accounts);
    }

    if open.is_empty() {
        if !args.iter().any(|a| a == "--still") {
            println!(
                "Nothing new — {} sessions, all reported already.",
                all.len()
            );
        }

        return Ok(());
    }

    let mut reported = 0_usize;
    let mut unchanged = 0_usize;
    let mut errors: Vec<String> = Vec::new();

    for s in open.iter().take(cap) {
        // The account of THIS session, not that of the run. A catch-up run
        // reports many sessions from different accounts; `account` is only
        // set when a specific one is meant (hook). Otherwise the notes count
        // — and if they do not know it, it stays empty. A gap is visible, a
        // wrong mapping is not.
        let session_account = account.clone().or_else(|| accounts.get(&s.key()).cloned());

        let answer = crate::mcp::call_tool_text(
            &connection,
            &token,
            "report-usage-tool",
            payload(s, session_account.as_deref()),
        );

        match answer {
            Ok(text) => {
                // Note it only after the confirmation. Writing first loses
                // the usage for good on a failure — the next run then takes
                // it as reported.
                state.insert(s.key(), s.fingerprint());

                if text.contains("unveraendert") {
                    unchanged += 1;
                } else {
                    reported += 1;
                }
            }
            Err(reason) => errors.push(format!("{}: {reason}", shorten(&s.id, 20))),
        }
    }

    write_state(&state)?;

    let quiet = args.iter().any(|a| a == "--still");

    if !quiet || !errors.is_empty() {
        println!(
            "{reported} reported, {unchanged} unchanged, {} left open.",
            open.len().saturating_sub(cap.min(open.len()))
        );
    }

    if !errors.is_empty() {
        println!();
        println!("Not reported:");

        for f in errors.iter().take(5) {
            println!("  {f}");
        }

        // A failure is no abort: the next run catches up. But it must not
        // pass as success either.
        return Err(format!("{} sessions could not be reported.", errors.len()));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_file(name: &str, content: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("verbrauch-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("test dir");

        let path = dir.join(name);
        std::fs::write(&path, content).expect("test file");

        path
    }

    /// An account folder as Claude Code leaves it behind.
    fn build_account_dir(home: &Path, path: &str, address: &str, sessions: &[(&str, &str)]) {
        let dir = home.join(path);
        std::fs::create_dir_all(&dir).expect("account dir");

        let projects: serde_json::Map<String, serde_json::Value> = sessions
            .iter()
            .map(|(project, session)| {
                (
                    (*project).to_string(),
                    serde_json::json!({ "lastSessionId": session }),
                )
            })
            .collect();

        let content = serde_json::json!({
            "oauthAccount": { "emailAddress": address },
            "projects": projects,
        });

        // For the default folder the file lives NEXT TO it (`~/.claude.json`),
        // for an imkr account folder INSIDE it. The helper does the same, or
        // the test checks a world that does not exist.
        let target = if path == ".claude" {
            home.join(".claude.json")
        } else {
            dir.join(".claude.json")
        };

        std::fs::write(target, serde_json::to_string(&content).expect("JSON"))
            .expect("claude.json");
    }

    fn scratch_home(name: &str) -> PathBuf {
        let home =
            std::env::temp_dir().join(format!("verbrauch-heim-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).expect("home dir");

        home
    }

    // -- Account notes -------------------------------------------------------

    #[test]
    fn the_account_comes_from_the_sign_in_not_the_folder_name() {
        // The folder is called `.claude` and is still an account. That was the
        // biggest blind spot: on the agent machine the default folder is
        // signed in, and 57 sessions with 28 M output tokens sat in the
        // evaluation without any mapping.
        let home = scratch_home("anmeldung");
        build_account_dir(&home, ".claude", "bob@example.com", &[]);

        assert_eq!(
            account_of_dir(&home.join(".claude")).as_deref(),
            Some("bob")
        );
    }

    #[test]
    fn the_default_account_file_lives_next_to_the_folder() {
        // Looking only in `~/.claude/.claude.json` finds nothing — the default
        // account's file is `~/.claude.json`. That missed the very account
        // with the most unmapped rows (2798).
        let home = scratch_home("daneben");
        std::fs::create_dir_all(home.join(".claude")).expect("dir");
        std::fs::write(
            home.join(".claude.json"),
            serde_json::to_string(&serde_json::json!({
                "oauthAccount": { "emailAddress": "bob@example.com" },
                "projects": { "-home-x-a": { "lastSessionId": "sitzung-standard" } },
            }))
            .expect("JSON"),
        )
        .expect("file");

        assert_eq!(
            account_of_dir(&home.join(".claude")).as_deref(),
            Some("bob"),
            "the file next to the folder is not read"
        );
        assert_eq!(
            accounts_from_dirs(&home)
                .get("claude:sitzung-standard")
                .map(String::as_str),
            Some("bob")
        );
    }

    #[test]
    fn the_default_folder_counts_too() {
        let home = scratch_home("standardordner");
        build_account_dir(&home, ".claude", "bob@example.com", &[]);
        build_account_dir(
            &home,
            ".local/state/imkr/accounts/claude/team",
            "team@example.com",
            &[],
        );

        let dirs = account_dirs(&home);

        assert!(
            dirs.contains(&home.join(".claude")),
            "default folder missing"
        );
        assert!(dirs.contains(&home.join(".local/state/imkr/accounts/claude/team")));
    }

    #[test]
    fn sessions_are_mapped_to_their_account() {
        let home = scratch_home("zuordnung");
        build_account_dir(
            &home,
            ".local/state/imkr/accounts/claude/team",
            "team@example.com",
            &[("-home-x-verwaltung", "sitzung-dep")],
        );
        build_account_dir(
            &home,
            ".local/state/imkr/accounts/claude/alice",
            "alice@example.com",
            &[("-home-x-ai-brain", "sitzung-hen")],
        );

        let accounts = accounts_from_dirs(&home);

        assert_eq!(
            accounts.get("claude:sitzung-dep").map(String::as_str),
            Some("team")
        );
        assert_eq!(
            accounts.get("claude:sitzung-hen").map(String::as_str),
            Some("alice")
        );
    }

    #[test]
    fn a_session_under_two_accounts_is_left_out() {
        // The core of the caution. An unclear mapping does not belong in an
        // evaluation: a gap is visible, a wrong mapping is not. Once 2066
        // sessions got a guessed account, and nobody could tell afterwards.
        let home = scratch_home("mehrdeutig");
        build_account_dir(
            &home,
            ".local/state/imkr/accounts/claude/team",
            "team@example.com",
            &[("-home-x-a", "dieselbe")],
        );
        build_account_dir(
            &home,
            ".local/state/imkr/accounts/claude/alice",
            "alice@example.com",
            &[("-home-x-b", "dieselbe")],
        );

        assert!(
            !accounts_from_dirs(&home).contains_key("claude:dieselbe"),
            "an ambiguous session must not be mapped"
        );
    }

    #[test]
    fn a_folder_without_sign_in_yields_nothing() {
        let home = scratch_home("ohne-anmeldung");
        let dir = home.join(".claude");
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::write(dir.join(".claude.json"), r#"{"projects":{}}"#).expect("file");

        assert_eq!(account_of_dir(&dir), None);
        assert!(accounts_from_dirs(&home).is_empty());
    }

    // -- Claude --------------------------------------------------------------

    /// The field names come from a real transcript.
    const CLAUDE: &str = r#"{"sessionId":"abc-123","cwd":"/home/x/Development/ai-brain","type":"assistant","message":{"model":"claude-opus-5","usage":{"input_tokens":2,"cache_creation_input_tokens":500,"cache_read_input_tokens":30000,"output_tokens":196}}}
{"sessionId":"abc-123","type":"system","subtype":"turn_duration","durationMs":145908}
{"sessionId":"abc-123","type":"assistant","message":{"model":"claude-opus-5","usage":{"input_tokens":3,"cache_creation_input_tokens":100,"cache_read_input_tokens":40000,"output_tokens":50}}}
{"sessionId":"abc-123","type":"system","subtype":"turn_duration","durationMs":54092}
"#;

    #[test]
    fn claude_sums_per_message_and_follows_the_field_meaning() {
        let path = scratch_file("claude.jsonl", CLAUDE);
        let s = claude_file(&path).expect("readable");

        assert_eq!(s.tool, "claude");
        assert_eq!(s.id, "abc-123");
        // `input` is fresh input PLUS cache writes — as with the channels.
        assert_eq!(s.input, 2 + 500 + 3 + 100);
        assert_eq!(s.output, 196 + 50);
        assert_eq!(s.cache, 30_000 + 40_000);
        assert_eq!(s.input_fresh, Some(5));
        assert_eq!(s.cache_write, Some(600));
        assert_eq!(s.model.as_deref(), Some("claude-opus-5"));
        assert_eq!(s.dir.as_deref(), Some("/home/x/Development/ai-brain"));
    }

    #[test]
    fn the_most_frequent_working_dir_wins_not_the_first() {
        // The measured case: home first, then the actual work elsewhere.
        // Taking the first one maps the session to the wrong project — or to
        // none.
        let content = concat!(
            r#"{"sessionId":"wandert","cwd":"/home/x","type":"assistant","message":{"usage":{"output_tokens":1}}}"#,
            "\n",
            r#"{"sessionId":"wandert","cwd":"/home/x/Development/ai-brain","type":"assistant","message":{"usage":{"output_tokens":1}}}"#,
            "\n",
            r#"{"sessionId":"wandert","cwd":"/home/x/Development/ai-brain","type":"assistant","message":{"usage":{"output_tokens":1}}}"#,
            "\n",
        );

        let path = scratch_file("claude-wandert.jsonl", content);
        let s = claude_file(&path).expect("readable");

        assert_eq!(s.dir.as_deref(), Some("/home/x/Development/ai-brain"));
    }

    #[test]
    fn claude_sums_the_turn_duration_from_its_own_records() {
        let path = scratch_file("claude-dauer.jsonl", CLAUDE);
        let s = claude_file(&path).expect("readable");

        // The duration is NOT on `usage` but in `subtype=turn_duration`.
        assert_eq!(s.duration_ms, Some(145_908 + 54_092));
    }

    #[test]
    fn claude_without_usage_yields_no_session() {
        let path = scratch_file(
            "claude-leer.jsonl",
            "{\"sessionId\":\"leer\",\"type\":\"user\"}\n",
        );

        assert!(claude_file(&path).is_none());
    }

    #[test]
    fn claude_takes_the_file_name_as_id_when_none_is_given() {
        let path = scratch_file(
            "0f9f4642-aus-dem-namen.jsonl",
            "{\"type\":\"assistant\",\"message\":{\"usage\":{\"output_tokens\":5}}}\n",
        );

        let s = claude_file(&path).expect("readable");
        assert_eq!(s.id, "0f9f4642-aus-dem-namen");
    }

    #[test]
    fn broken_lines_do_not_discard_the_file() {
        let mut content = String::from("das ist kein JSON\n");
        content.push_str(CLAUDE);

        let path = scratch_file("claude-kaputt.jsonl", &content);
        let s = claude_file(&path).expect("readable despite a broken line");

        assert_eq!(s.output, 246);
    }

    // -- Codex ---------------------------------------------------------------

    /// Field names from a real Codex session. There is no `turn.completed` —
    /// the record is called `token_usage_record`.
    const CODEX: &str = r#"{"type":"session_meta","payload":{"id":"01a1-codex","cwd":"/home/x/Development/ai-brain-harness","model_provider":"openai"}}
{"type":"token_usage_record","payload":{"session_id":"01a1-codex","usage":{"input_tokens":16051,"cached_input_tokens":12160,"cache_write_input_tokens":0,"output_tokens":5},"turn_token_usage":{"input_tokens":16051,"cached_input_tokens":12160,"cache_write_input_tokens":0,"output_tokens":5}}}
"#;

    #[test]
    fn codex_subtracts_the_cached_from_the_input() {
        let path = scratch_file("codex.jsonl", CODEX);
        let s = codex_file(&path).expect("readable");

        assert_eq!(s.tool, "codex");
        assert_eq!(s.id, "01a1-codex");
        // Codex's `input_tokens` INCLUDE the cached ones — unlike Claude's.
        // Without subtracting them the cache would count twice.
        assert_eq!(s.input_fresh, Some(16_051 - 12_160));
        assert_eq!(s.cache, 12_160);
        assert_eq!(s.output, 5);
        assert_eq!(
            s.dir.as_deref(),
            Some("/home/x/Development/ai-brain-harness")
        );
    }

    #[test]
    fn codex_takes_the_larger_of_sum_and_last_value() {
        // Two turns. If `usage` is cumulative it reads 300 at the end; if it is
        // a turn value, the sum of the turns is 300. Both readings must reach
        // the same number — that is what the maximum is for.
        let content = concat!(
            r#"{"type":"session_meta","payload":{"id":"zwei-zuege","cwd":"/tmp"}}"#,
            "\n",
            r#"{"type":"token_usage_record","payload":{"usage":{"input_tokens":100,"output_tokens":10},"turn_token_usage":{"input_tokens":100,"output_tokens":10}}}"#,
            "\n",
            r#"{"type":"token_usage_record","payload":{"usage":{"input_tokens":300,"output_tokens":30},"turn_token_usage":{"input_tokens":200,"output_tokens":20}}}"#,
            "\n",
        );

        let path = scratch_file("codex-zwei.jsonl", content);
        let s = codex_file(&path).expect("readable");

        assert_eq!(s.input, 300, "sum of turns and last value are both 300");
        assert_eq!(s.output, 30);
    }

    #[test]
    fn codex_without_id_is_dropped() {
        let path = scratch_file(
            "codex-ohne.jsonl",
            "{\"type\":\"token_usage_record\",\"payload\":{\"usage\":{\"output_tokens\":5}}}\n",
        );

        // Without an id the server cannot compute an increment — every run
        // would report a new row.
        assert!(codex_file(&path).is_none());
    }

    // -- Sync state ----------------------------------------------------------

    fn session(id: &str, input: u64, output: u64) -> Session {
        Session {
            tool: "claude",
            id: id.to_string(),
            input,
            output,
            cache: 0,
            input_fresh: None,
            cache_write: None,
            model: None,
            dir: None,
            duration_ms: None,
            entries: Vec::new(),
            file: None,
        }
    }

    #[test]
    fn what_was_reported_stays_put() {
        let a = session("s1", 100, 10);
        let mut state = BTreeMap::new();
        state.insert(a.key(), a.fingerprint());

        assert_eq!(pending(&[a], &state), Vec::<Session>::new());
    }

    #[test]
    fn a_grown_session_is_due_again() {
        let old = session("s1", 100, 10);
        let mut state = BTreeMap::new();
        state.insert(old.key(), old.fingerprint());

        let new = session("s1", 150, 20);

        assert_eq!(pending(&[new], &state).len(), 1);
    }

    #[test]
    fn a_new_model_name_alone_triggers_no_report() {
        let mut old = session("s1", 100, 10);
        let mut state = BTreeMap::new();
        state.insert(old.key(), old.fingerprint());

        old.model = Some("ein-anderes-modell".to_string());

        // The fingerprint holds only counters. Otherwise every run would
        // report the same session again as soon as any side field changes.
        assert_eq!(pending(&[old], &state), Vec::<Session>::new());
    }

    #[test]
    fn the_same_id_for_different_tools_is_not_the_same() {
        let claude = session("gleich", 100, 10);
        let mut codex = session("gleich", 100, 10);
        codex.tool = "codex";

        assert_ne!(claude.key(), codex.key());
    }

    // -- Payload -------------------------------------------------------------

    #[test]
    fn an_account_switch_splits_the_total_across_the_accounts() {
        let dir = std::env::temp_dir().join(format!("harness-split-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("518e05aa.jsonl");
        let line = |time: &str, input: u64, output: u64, cache: u64| {
            format!(
                "{{\"sessionId\":\"518e05aa\",\"timestamp\":\"{time}\",\"message\":{{\"usage\":{{\"input_tokens\":{input},\"output_tokens\":{output},\"cache_read_input_tokens\":{cache}}}}}}}\n"
            )
        };
        let text = [
            line("2026-11-02T09:00:00.500Z", 7, 1, 0),
            line("2026-11-02T09:30:00.000Z", 93, 29, 500),
            "{\"subtype\":\"turn_duration\",\"durationMs\":8000,\"timestamp\":\"2026-11-02T09:31:00Z\"}\n".to_string(),
            line("2026-11-02T10:40:00.000Z", 23, 15, 178),
        ]
        .concat();
        std::fs::write(&file, text).unwrap();
        let s = read_claude(&file, true).unwrap();
        assert!(
            claude_file(&file).unwrap().entries.is_empty(),
            "no entries unless asked for"
        );
        let _ = std::fs::remove_dir_all(&dir);
        let imkr = ImkrSession {
            agent: "verbrauch-sitzungen".into(),
            by: Some("laptop:imker/0".into()),
            keeper: false,
            started: "2026-11-02T09:12:00Z".into(),
            accounts: vec![
                ImkrSpan {
                    account: "Team".into(),
                    from: "2026-11-02T09:12:00Z".into(),
                    until: Some("2026-11-02T10:40:00Z".into()),
                },
                ImkrSpan {
                    account: "acme".into(),
                    from: "2026-11-02T10:40:00Z".into(),
                    until: None,
                },
            ],
        };
        let n = payload_with(&s, Some("alice"), Some(&imkr));
        // What lies before the first span counts toward it; a switch in the
        // same second goes to the new account.
        assert_eq!(
            n["abschnitte"],
            serde_json::json!([
                {"konto": "team", "ab": "2026-11-02T09:12:00Z", "bis": "2026-11-02T10:40:00Z",
                 "ein": 100, "aus": 30, "cache": 500, "dauer_ms": 8000},
                {"konto": "acme", "ab": "2026-11-02T10:40:00Z", "ein": 23, "aus": 15, "cache": 178},
            ])
        );
        assert_eq!(
            (n["ein"].as_u64(), n["aus"].as_u64(), n["cache"].as_u64()),
            (Some(123), Some(45), Some(678))
        );
        assert!(
            n.get("konto").is_none(),
            "with segments there is no single account"
        );
        assert_eq!(n["agent"], "verbrauch-sitzungen");
        assert_eq!(n["auftraggeber"], "laptop:imker/0");
        assert_eq!(n["keeper"], false);
        assert_eq!(n["aktiv_ab"], "2026-11-02T09:12:00Z");

        // Without imkr: exactly the previous behaviour.
        let without = payload_with(&s, Some("alice"), None);
        assert_eq!(without["konto"], "alice");
        assert!(without.get("abschnitte").is_none() && without.get("agent").is_none());
    }

    #[test]
    fn an_id_that_is_no_file_name_reads_nothing() {
        assert!(imkr_session("../x").is_none());
        assert!(imkr_session("").is_none());
    }

    #[test]
    fn empty_fields_are_left_out_of_the_payload() {
        let n = payload(&session("s1", 100, 10), None);

        // A `null` in the call would be something else than "left out": the
        // tool checks for presence.
        assert!(n.get("modell").is_none());
        assert!(n.get("konto").is_none());
        assert!(n.get("dauer_ms").is_none());
        assert_eq!(n["ein"], 100);
    }

    #[test]
    fn a_duration_of_zero_is_left_out() {
        let mut s = session("s1", 100, 10);
        s.duration_ms = Some(0);

        assert!(payload(&s, None).get("dauer_ms").is_none());
    }

    #[test]
    fn without_a_named_session_the_account_stays_empty() {
        // A catch-up run once stamped the CURRENT account on 2066 past
        // sessions from different accounts. A gap is better than a number
        // that looks like a measurement.
        std::env::set_var(
            "CLAUDE_CONFIG_DIR",
            "/home/x/.local/state/imkr/accounts/claude/alice",
        );

        assert_eq!(account(&[], None), None, "catch-up: no account");
        assert_eq!(
            account(&[], Some("eine-sitzung")).as_deref(),
            Some("alice"),
            "named session: this run's account"
        );

        std::env::remove_var("CLAUDE_CONFIG_DIR");
    }

    #[test]
    fn a_given_account_applies_to_catch_up_runs_too() {
        let args = vec!["--konto".to_string(), "team".to_string()];

        assert_eq!(account(&args, None).as_deref(), Some("team"));
    }

    #[test]
    fn the_account_comes_into_the_payload_from_outside() {
        // It cannot be derived from the logs — only the hook knows it.
        let n = payload(&session("s1", 100, 10), Some("alice"));

        assert_eq!(n["konto"], "alice");
    }

    // -- Small things --------------------------------------------------------

    #[test]
    fn shorten_does_not_cut_inside_a_character() {
        assert_eq!(shorten(&"ä".repeat(50), 10).chars().count(), 10);
    }

    #[test]
    fn short_text_stays_untouched() {
        assert_eq!(shorten("abc", 10), "abc");
    }
}
