//! The harness memory, between this machine and AI Brain.
//!
//! **The problem.** Claude Code keeps its memory under
//! `~/.claude/projects/<path>/memory/` — per machine and per directory path.
//! One machine held 194 entries in 21 projects, the laptop none of them.
//! Exactly the dead end AI Brain exists for: what an agent learns would
//! otherwise end at the machine.
//!
//! **The solution is the same as for skills.** AI Brain is the home, the
//! local files are a working copy. Fetching brings entries here, giving back
//! sends them there — the same words and the same caution as `sync`, so
//! nobody has to learn a second model.
//!
//! **The file is transferred verbatim.** The key is the file name; kind and
//! description are read from the front matter ONLY FOR DISPLAY — the whole
//! text is what gets stored. Mapping fields one by one would mean silently
//! losing something with every new field.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::config::{self, Connection};
use crate::mcp;

#[derive(Debug, Deserialize)]
struct Memory {
    name: String,
    #[serde(default, rename = "art")]
    kind: String,
    #[serde(default, rename = "inhalt")]
    content: String,
    #[serde(default, rename = "projekt")]
    project: String,
    #[serde(default, rename = "pruefsumme")]
    checksum: String,
}

#[derive(Debug, Deserialize)]
struct Answer {
    #[serde(default, rename = "erinnerungen")]
    memories: Vec<Memory>,
}

/// Where Claude Code keeps the memory of a directory.
///
/// The rule is Claude Code's, not ours: the absolute path with `/` turned
/// into `-`. Rebuilding it here is not pretty, but the alternative would be
/// asking Claude Code to tell us its location — and it cannot.
///
/// ## Why `CLAUDE_CONFIG_DIR` applies here — and not for the MCP file
///
/// The difference looks inconsistent and is not:
/// {@link `crate::config::claude_config_path`} deliberately **always** takes
/// `~/.claude.json`, because `imkr account sync` REPLACES an account's
/// `mcpServers` structure with the one from `~/.claude.json` on every sync —
/// an entry only the account knows would silently be gone again. That
/// distributor does not touch the memory; for it, what counts is simply where
/// Claude Code looks, and that is `CLAUDE_CONFIG_DIR`, otherwise `~/.claude`.
///
/// ## And why both are the same files with imkr
///
/// A bug report suspected that the "real" memories lived in the imkr account
/// folders and not in the default folder. Measured on a machine with imkr:
///
/// ```text
/// ~/.local/state/imkr/accounts/claude/alice/projects
///   -> ~/.claude/projects
/// ```
///
/// When creating an account, imkr links **everything** from `~/.claude` into
/// the account folder and keeps only the account's own files (`.claude.json`,
/// `.credentials.json`) — `link_shared` in `imkr/src/account.rs`, and its own
/// test checks `dir.join("projects").is_symlink()`. The accounts' entries ARE
/// therefore the same files, equal in number (177/177).
///
/// So the default folder was never wrong. Honouring `CLAUDE_CONFIG_DIR` is
/// still right: on a machine without imkr the variable can point to a truly
/// separate folder, and then the memory lives there.
pub fn gedaechtnis_pfad(dir: &Path) -> Option<PathBuf> {
    let folder = crate::konto::konfigurationsordner(&BTreeMap::new())?;

    Some(memory_path_in(Path::new(&folder), dir))
}

/// The pure part of {@link `gedaechtnis_pfad`}: folder plus Claude's rule.
///
/// A separate function so the rule can be tested without environment
/// variables. Rust runs tests in the same process concurrently, and `HOME` or
/// `CLAUDE_CONFIG_DIR` belong to the whole process — a test that sets them
/// pulls them out from under another one (`verbrauch` sets
/// `CLAUDE_CONFIG_DIR` in its tests).
fn memory_path_in(folder: &Path, dir: &Path) -> PathBuf {
    let key = dir.to_string_lossy().replace('/', "-");

    folder.join("projects").join(key).join("memory")
}

/// Kind and description from the front matter — for display only.
pub fn front_matter(text: &str) -> (String, String) {
    let mut kind = String::new();
    let mut description = String::new();
    let mut in_front_matter = false;

    for (i, line) in text.lines().enumerate() {
        if line.trim() == "---" {
            if i == 0 {
                in_front_matter = true;
                continue;
            }

            if in_front_matter {
                break;
            }
        }

        if !in_front_matter {
            continue;
        }

        let raw = line.trim();

        if let Some(w) = raw.strip_prefix("type:") {
            kind = w.trim().to_string();
        } else if let Some(w) = raw.strip_prefix("description:") {
            description = w.trim().to_string();
        }
    }

    (kind, description)
}

/// What both sides held at the last sync.
///
/// **Without this state every difference is a conflict.** Comparing only
/// here against there makes a file that grew locally look like "changed on
/// both sides", and the entry could never be given back again.
fn state_path() -> Result<PathBuf, String> {
    Ok(config::config_dir()?.join("erinnerungen-stand.json"))
}

fn load_state() -> BTreeMap<String, String> {
    state_path()
        .ok()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn write_state(state: &BTreeMap<String, String>) {
    if let Ok(p) = state_path() {
        if let Ok(text) = serde_json::to_string_pretty(state) {
            let _ = std::fs::write(p, text);
        }
    }
}

fn checksum(content: &str) -> String {
    use sha2::{Digest, Sha256};

    format!("{:x}", Sha256::digest(content.as_bytes()))
}

/// What is here locally: key → content.
fn local(path: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();

    let Ok(entries) = std::fs::read_dir(path) else {
        return out;
    };

    for e in entries.filter_map(Result::ok) {
        let p = e.path();

        if p.extension().and_then(|x| x.to_str()) != Some("md") {
            continue;
        }

        let Some(name) = p.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };

        if let Ok(text) = std::fs::read_to_string(&p) {
            out.insert(name.to_string(), text);
        }
    }

    out
}

fn fetch(connection: &Connection, project: Option<&str>) -> Result<Vec<Memory>, String> {
    let token = mcp::access_token(connection)?;
    let mut payload = serde_json::json!({});

    if let Some(p) = project {
        payload["projekt"] = serde_json::json!(p);
    }

    let raw = mcp::call_tool(connection, &token, "list-harness-memories-tool", payload)?;

    let answer: Answer = serde_json::from_value(raw)
        .map_err(|e| format!("Reply to list-harness-memories-tool is unreadable: {e}"))?;

    Ok(answer.memories)
}

fn push(
    connection: &Connection,
    name: &str,
    content: &str,
    project: Option<&str>,
) -> Result<String, String> {
    let token = mcp::access_token(connection)?;
    let (kind, description) = front_matter(content);

    let mut payload = serde_json::json!({
        "name": name,
        "inhalt": content,
        "art": if kind.is_empty() { "reference".to_string() } else { kind },
    });

    if !description.is_empty() {
        payload["beschreibung"] = serde_json::json!(description);
    }

    if let Some(p) = project {
        payload["projekt"] = serde_json::json!(p);
    }

    let raw = mcp::call_tool(connection, &token, "sync-harness-memory-tool", payload)?;

    Ok(raw
        .get("status")
        .and_then(|s| s.as_str())
        .unwrap_or("sent")
        .to_string())
}

/// `erinnerungen [--projekt X] [--verzeichnis P] [--apply] [--still]`
///
/// **`--still`** holds back the report and only speaks when something was
/// moved. Meant for running the sync when the mask opens: a ten-line report
/// on every start is overlooked after three days — and what is overlooked
/// need not be printed. Quiet applies only to the normal case; conflicts and
/// failures are still shown.
pub fn abgleichen(args: &[String]) -> Result<(), String> {
    let (summary, _) = abgleichen_mit_bilanz(args)?;

    if summary.failed > 0 {
        return Err(format!(
            "{} of {} entries did not arrive — see above.",
            summary.failed,
            summary.failed + summary.given_back
        ));
    }

    Ok(())
}

/// What a sync moved — measured, not intended.
///
/// **Why this struct exists.** `Ok(())` means "ran without error", not
/// "moved something". A setup summary built from `Ok(())` alone said
/// "synced" after a dry run that had just printed "Nothing written" — a
/// summary that repeats its intention instead of a result.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Summary {
    /// Was something really written (`--apply`) or only looked at?
    pub applied: bool,
    /// Written here from AI Brain.
    pub fetched: usize,
    /// Handed from here to AI Brain.
    pub given_back: usize,
    /// What would come from AI Brain — counted in a dry run too.
    pub pending_here: usize,
    /// What would go there — counted in a dry run too.
    pub pending_there: usize,
    /// Changed on both sides, so left alone.
    pub conflicts: usize,
    /// Entries that did not get through.
    pub failed: usize,
}

/// The summary as one line for an overview.
///
/// Every variant gives numbers, and the "only looked" variant names the
/// command that applies it — a hint without a command leaves someone
/// searching for what they just read.
pub fn bilanz_wort(b: &Summary, dir: &Path) -> String {
    if !b.applied {
        return format!(
            "dry run: {} would come from AI Brain, {} would go there — \
             `ai-brain-harness memories --apply --dir {}`",
            b.pending_here,
            b.pending_there,
            dir.display()
        );
    }

    let mut line = if b.fetched + b.given_back == 0 {
        "nothing to transfer, both sides equal".to_string()
    } else {
        format!("{} fetched, {} given back", b.fetched, b.given_back)
    };

    if b.failed > 0 {
        let _ = write!(line, ", {} did not arrive (see above)", b.failed);
    }

    if b.conflicts > 0 {
        let _ = write!(
            line,
            ", {} changed on both sides and left alone",
            b.conflicts
        );
    }

    line
}

/// Like {@link abgleichen}, but returns the summary and the directory.
///
/// For the setup assistant: it needs numbers for its summary, and it should
/// report a failure of single entries instead of aborting on it — the other
/// steps are not affected.
pub fn abgleichen_mit_bilanz(args: &[String]) -> Result<(Summary, PathBuf), String> {
    let options = read_options(args)?;

    let path = gedaechtnis_pfad(&options.dir)
        .ok_or_else(|| "HOME is not set — the location of the memory is unknown.".to_string())?;

    let connection = config::load()?;

    // ------------------------------------------------------- collect ----
    let (here, there) = collect(&connection, &path, options.project.as_deref())?;
    let state = load_state();

    // ------------------------------------------------------- compare ----
    let mut comparison = compare(&here, &there, &state);
    report(&options, &path, &there, &comparison);

    if !options.apply {
        if !options.quiet {
            println!();
            // With the directory, not just the switch: the memory location
            // depends on the working directory, and a command to copy that
            // silently means another place is a trap.
            println!("Nothing written. To apply:");
            println!(
                "  ai-brain-harness memories --apply --dir {}",
                options.dir.display()
            );
        }

        return Ok((
            Summary {
                applied: false,
                pending_here: comparison.new_here.len(),
                pending_there: comparison.new_there.len(),
                conflicts: comparison.conflict.len(),
                ..Summary::default()
            },
            options.dir,
        ));
    }

    // --------------------------------------------------------- write ----
    let failed = write(
        &connection,
        &options,
        &path,
        &here,
        &there,
        &state,
        &mut comparison,
    )?;

    let Comparison {
        new_here,
        new_there,
        conflict,
        ..
    } = comparison;

    let given_back = new_there.len() - failed.len();

    if !options.quiet || new_here.len() + given_back > 0 {
        if !options.quiet {
            println!();
        }

        println!("{} fetched, {given_back} given back.", new_here.len());
    }

    if !failed.is_empty() {
        println!();
        println!("Not transferred ({}):", failed.len());

        for (name, reason) in &failed {
            println!("  - {name}: {reason}");
        }
    }

    Ok((
        Summary {
            applied: true,
            fetched: new_here.len(),
            given_back,
            pending_here: new_here.len(),
            pending_there: new_there.len(),
            // With `--hier-gewinnt`/`--dort-gewinnt` they are decided and
            // counted above; only the untouched ones belong in the line.
            conflicts: if options.here_wins || options.there_wins {
                0
            } else {
                conflict.len()
            },
            failed: failed.len(),
        },
        options.dir,
    ))
}

/// What `memories` was asked to do.
struct Options {
    apply: bool,
    quiet: bool,
    here_wins: bool,
    there_wins: bool,
    dir: PathBuf,
    project: Option<String>,
}

fn read_options(args: &[String]) -> Result<Options, String> {
    let value = |n: &str| -> Option<String> {
        args.iter()
            .position(|a| a == n)
            .and_then(|i| args.get(i + 1))
            .filter(|w| !w.starts_with("--"))
            .cloned()
    };

    let apply = args.iter().any(|a| a == "--apply");
    let quiet = args.iter().any(|a| a == "--still");

    // Two explicit directions instead of an ambiguous `--force`: in a
    // conflict someone has to SAY which side wins. A switch called
    // "overwrite" leaves open what overwrites what — and that is exactly
    // where the loss it should prevent comes from.
    let here_wins = args.iter().any(|a| a == "--hier-gewinnt");
    let there_wins = args.iter().any(|a| a == "--dort-gewinnt");

    if here_wins && there_wins {
        return Err("`--here-wins` and `--there-wins` together is not possible.".to_string());
    }

    let dir = match value("--verzeichnis") {
        Some(p) => crate::freigabe::aufloesen(&p)?,
        None => {
            std::env::current_dir().map_err(|e| format!("Working directory unreadable: {e}"))?
        }
    };

    let project = value("--projekt").or_else(|| crate::chat::projekt_aus_claude_md(&dir));

    Ok(Options {
        apply,
        quiet,
        here_wins,
        there_wins,
        dir,
        project,
    })
}

/// The local entries: content by name.
type Here = BTreeMap<String, String>;
/// AI Brain's entries by name.
type There = BTreeMap<String, Memory>;

/// Both sides: the local files by name, and AI Brain's entries by name.
fn collect(
    connection: &Connection,
    path: &Path,
    project: Option<&str>,
) -> Result<(Here, There), String> {
    let here = local(path);
    let there: BTreeMap<String, Memory> = fetch(connection, project)?
        .into_iter()
        .map(|e| (e.name.clone(), e))
        .collect();

    Ok((here, there))
}

/// Which entry goes where.
struct Comparison {
    /// To be written here, from AI Brain.
    new_here: Vec<String>,
    /// To be given back to AI Brain.
    new_there: Vec<String>,
    /// Changed on both sides.
    conflict: Vec<String>,
    equal: Vec<String>,
}

/// Three sides, not two: here, there, and what held last time. Only that
/// tells "I changed it" apart from "the other side is older".
fn compare(
    here: &BTreeMap<String, String>,
    there: &BTreeMap<String, Memory>,
    state: &BTreeMap<String, String>,
) -> Comparison {
    let mut new_here: Vec<String> = Vec::new();
    let mut new_there: Vec<String> = Vec::new();
    let mut conflict = Vec::new();
    let mut equal: Vec<String> = Vec::new();

    for (name, content) in here {
        let mine = checksum(content);

        match there.get(name) {
            None => new_there.push(name.clone()),
            Some(d) if d.checksum == mine => equal.push(name.clone()),
            Some(d) => match state.get(name) {
                // There still holds the old state, here no longer: changed
                // here.
                Some(old) if *old == d.checksum => new_there.push(name.clone()),
                // Here holds the old state, there no longer: changed there.
                Some(old) if *old == mine => new_here.push(name.clone()),
                // Both differ from the last state — or there is none.
                _ => conflict.push(name.clone()),
            },
        }
    }

    for name in there.keys() {
        if !here.contains_key(name) {
            new_here.push(name.clone());
        }
    }

    Comparison {
        new_here,
        new_there,
        conflict,
        equal,
    }
}

fn report(
    options: &Options,
    path: &Path,
    there: &BTreeMap<String, Memory>,
    comparison: &Comparison,
) {
    let Comparison {
        new_here,
        new_there,
        conflict,
        equal,
    } = comparison;

    if !options.quiet {
        println!(
            "Memory {} · {}",
            options.project.as_deref().unwrap_or("(no project)"),
            path.display()
        );
        println!();
        println!("  here, not yet there   : {}", new_there.len());
        println!("  there, not yet here   : {}", new_here.len());
        println!("  changed on both sides : {}", conflict.len());
        println!("  equal                 : {}", equal.len());
    }

    if !new_here.is_empty() && !options.quiet {
        println!();
        println!("Comes from AI Brain:");

        for n in new_here {
            let Some(e) = there.get(n) else { continue };
            let scope = if e.project.is_empty() {
                "everywhere"
            } else {
                &e.project
            };

            println!("  + {n}  \x1b[2m{} · {scope}\x1b[0m", e.kind);
        }
    }

    if !conflict.is_empty() {
        println!();

        if options.here_wins {
            println!("Changed on both sides — this side wins, goes to AI Brain:");
        } else if options.there_wins {
            println!("Changed on both sides — AI Brain wins, overwritten here:");
        } else {
            println!("Changed on both sides — left alone:");
        }

        for n in conflict {
            println!("  - {n}");
        }

        if !options.here_wins && !options.there_wins {
            println!();
            println!("  Decide with --here-wins or --there-wins.");
        }
    }
}

/// Writes both ways and advances the state. A decided conflict is moved
/// into `new_here` or `new_there`. Returns what did not reach AI Brain,
/// with the reason.
fn write(
    connection: &Connection,
    options: &Options,
    path: &Path,
    here: &BTreeMap<String, String>,
    there: &BTreeMap<String, Memory>,
    state: &BTreeMap<String, String>,
    comparison: &mut Comparison,
) -> Result<Vec<(String, String)>, String> {
    let Comparison {
        new_here,
        new_there,
        conflict,
        equal,
    } = comparison;

    let mut failed: Vec<(String, String)> = Vec::new();

    if options.there_wins {
        // The local version is backed up before it gives way — the same
        // caution as with `sync --force`.
        for n in conflict.iter() {
            if let Some(content) = here.get(n) {
                let backup = path.join(format!("{n}.vorher.md"));
                let _ = std::fs::write(backup, content);
            }
        }

        new_here.extend(conflict.iter().cloned());
    }

    if options.here_wins {
        new_there.extend(conflict.iter().cloned());
    }

    std::fs::create_dir_all(path)
        .map_err(|e| format!("{} cannot be created: {e}", path.display()))?;

    for name in new_here.iter() {
        let Some(e) = there.get(name) else { continue };
        let target = path.join(format!("{name}.md"));

        std::fs::write(&target, &e.content)
            .map_err(|err| format!("{} not writable: {err}", target.display()))?;
    }

    for name in new_there.iter() {
        let Some(content) = here.get(name) else {
            continue;
        };
        // An entry WITHOUT a project belongs where it applies everywhere —
        // the kind decides that, not the directory. `user` and `feedback`
        // apply to the person, not to a project.
        let (kind, _) = front_matter(content);
        let target_project = match kind.as_str() {
            "user" | "feedback" => None,
            _ => options.project.as_deref(),
        };

        // One entry that does not get through must not take the others with
        // it. An oversized MEMORY.md sorts first alphabetically and would
        // otherwise abort the whole sync before any entry arrived.
        if let Err(e) = push(connection, name, content, target_project) {
            failed.push((name.clone(), e));
        }
    }

    // Advance the state only AFTER writing, and only for what really got
    // through — otherwise the machine remembers a sync that never happened
    // and mistakes the next difference for a conflict.
    let mut new_state = state.clone();

    // ALSO what was already equal. Remembering only what was transferred
    // leaves most entries without a state, and the next local change looks
    // like a conflict again.
    for name in equal.iter() {
        if let Some(content) = here.get(name) {
            new_state.insert(name.clone(), checksum(content));
        }
    }

    for name in new_here.iter() {
        if let Some(e) = there.get(name) {
            new_state.insert(name.clone(), e.checksum.clone());
        }
    }

    let failed_names: Vec<&String> = failed.iter().map(|(n, _)| n).collect();

    for name in new_there.iter() {
        if failed_names.contains(&name) {
            continue;
        }

        if let Some(content) = here.get(name) {
            new_state.insert(name.clone(), checksum(content));
        }
    }

    write_state(&new_state);

    Ok(failed)
}

#[cfg(test)]
mod tests {
    use super::{bilanz_wort, front_matter, memory_path_in, Summary};
    use std::collections::BTreeMap;
    use std::path::Path;

    /// Without environment variables: the rule is a computation, not state.
    #[test]
    fn location_follows_claudes_rule() {
        assert_eq!(
            memory_path_in(
                Path::new("/home/x/.claude"),
                Path::new("/home/x/Development/ai-brain")
            ),
            Path::new("/home/x/.claude/projects/-home-x-Development-ai-brain/memory").to_path_buf()
        );
    }

    /// If `CLAUDE_CONFIG_DIR` points to an imkr account, the memory lives
    /// under ITS `projects/` — on machines with imkr a symlink to
    /// `~/.claude/projects`, so the same files, but the computation has to
    /// follow the variable.
    #[test]
    fn an_account_folder_is_honoured() {
        let account = "/home/x/.local/state/imkr/accounts/claude/alice";

        let env: BTreeMap<String, String> =
            [("CLAUDE_CONFIG_DIR".to_string(), account.to_string())]
                .into_iter()
                .collect();

        let folder = crate::konto::konfigurationsordner(&env).unwrap();

        assert_eq!(
            memory_path_in(Path::new(&folder), Path::new("/home/x/Development/imkr")),
            Path::new(account)
                .join("projects")
                .join("-home-x-Development-imkr")
                .join("memory")
        );
    }

    /// The core: a dry run must not be called "synced".
    #[test]
    fn a_dry_run_says_so_and_names_the_command() {
        let b = Summary {
            applied: false,
            pending_here: 94,
            pending_there: 7,
            ..Summary::default()
        };

        let line = bilanz_wort(&b, Path::new("/home/x/Development/imkr"));

        assert!(line.starts_with("dry run"), "{line}");
        assert!(line.contains("94"), "{line}");
        assert!(line.contains('7'), "{line}");
        // A hint without a command leaves someone searching — and the
        // location belongs to it, because the memory depends on the working
        // directory.
        assert!(line.contains("--apply"), "{line}");
        assert!(line.contains("/home/x/Development/imkr"), "{line}");
        assert!(!line.contains("synced"), "{line}");
    }

    #[test]
    fn an_applied_run_gives_the_numbers() {
        let b = Summary {
            applied: true,
            fetched: 94,
            given_back: 7,
            ..Summary::default()
        };

        assert_eq!(
            bilanz_wort(&b, Path::new("/egal")),
            "94 fetched, 7 given back"
        );
    }

    #[test]
    fn a_tie_is_not_reported_as_work() {
        let b = Summary {
            applied: true,
            ..Summary::default()
        };

        assert_eq!(
            bilanz_wort(&b, Path::new("/egal")),
            "nothing to transfer, both sides equal"
        );
    }

    /// Both belong in the line: what was left alone and what did not arrive.
    /// A summary that names only the successes hides the rest.
    #[test]
    fn conflicts_and_failures_are_in_the_line() {
        let b = Summary {
            applied: true,
            fetched: 3,
            given_back: 1,
            conflicts: 2,
            failed: 1,
            ..Summary::default()
        };

        let line = bilanz_wort(&b, Path::new("/egal"));

        assert!(line.contains("3 fetched, 1 given back"), "{line}");
        assert!(line.contains("1 did not arrive"), "{line}");
        assert!(line.contains("2 changed on both sides"), "{line}");
    }

    #[test]
    fn front_matter_reads_kind_and_description() {
        let t = "---\nname: Titel\ndescription: eine Zeile\ntype: feedback\n---\n\nText\n";

        assert_eq!(front_matter(t), ("feedback".into(), "eine Zeile".into()));
    }

    #[test]
    fn what_follows_the_front_matter_does_not_count() {
        // Otherwise a code sample in the text would overwrite the kind — and
        // the entry would land in the wrong scope.
        let t = "---\ntype: user\n---\n\ntype: feedback\ndescription: aus dem Text\n";

        assert_eq!(front_matter(t), ("user".into(), String::new()));
    }

    #[test]
    fn without_front_matter_it_stays_empty() {
        assert_eq!(front_matter("# Nur Text\n"), (String::new(), String::new()));
    }
}

#[cfg(test)]
mod three_way {
    use std::collections::BTreeMap;

    /// The decision from the three checksums, without disk or network.
    ///
    /// A separate function so the rule can be tested: comparing only here
    /// against there declares every local change a conflict, and the index
    /// could then never be given back.
    fn decide(here: &str, there: Option<&str>, last: Option<&str>) -> &'static str {
        match there {
            None => "give_back",
            Some(d) if d == here => "equal",
            Some(d) => match last {
                Some(z) if z == d => "give_back",
                Some(z) if z == here => "fetch",
                _ => "conflict",
            },
        }
    }

    #[test]
    fn changed_only_here_means_give_back() {
        assert_eq!(decide("neu", Some("alt"), Some("alt")), "give_back");
    }

    #[test]
    fn changed_only_there_means_fetch() {
        assert_eq!(decide("alt", Some("neu"), Some("alt")), "fetch");
    }

    #[test]
    fn changed_on_both_sides_stays_a_conflict() {
        assert_eq!(decide("meins", Some("deins"), Some("alt")), "conflict");
    }

    #[test]
    fn without_a_remembered_state_prefer_conflict_over_overwrite() {
        // The first sync on a machine knows no state. Doing nothing is right
        // then — a wrong direction would be expensive here.
        assert_eq!(decide("meins", Some("deins"), None), "conflict");
    }

    #[test]
    fn equal_stays_equal_whatever_held_last() {
        assert_eq!(decide("x", Some("x"), Some("ganz alt")), "equal");
        assert_eq!(decide("x", Some("x"), None), "equal");
    }

    #[test]
    fn what_is_missing_there_goes_there() {
        let empty: BTreeMap<String, String> = BTreeMap::new();

        assert!(empty.is_empty());
        assert_eq!(decide("neu", None, None), "give_back");
    }
}
