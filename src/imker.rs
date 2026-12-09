//! Mirrors keeper folders from imkr into AI Brain.
//!
//! **What goes through.** A keeper keeps a local folder: its bees' briefings,
//! its state, the bee list, reports and evidence. Without a mirror it was lost
//! with the machine, and nobody else saw who steers which bees.
//!
//! **One direction.** `abgleichen` pushes what changed locally and removes
//! what is missing locally. AI Brain never writes back. `holen` only hands out
//! a folder that does not exist locally — a new machine, or one after a crash.
//! Two writing sides on the same files would give conflicts nobody sees.
//!
//! **One call per sync.** imkr calls this every minute for every running
//! keeper. The work — compare, send, delete — lives here, so imkr only knows
//! this contract and not the tools behind it.
//!
//! **`--json` is a machine contract.** imkr reads the summary.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use base64::Engine;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::config;
use crate::mcp;
use crate::nachricht::flagge;

/// Largest file that is mirrored. AI Brain has the same limit
/// (`ImkerDatei::GRENZE_BYTES`); it is here only to skip and name a file that
/// is too large, instead of sending it and having it refused.
const LIMIT_BYTES: u64 = 10 * 1024 * 1024;

#[derive(Debug, Deserialize)]
struct Entry {
    #[serde(rename = "pfad")]
    path: String,
    #[serde(rename = "pruefsumme")]
    checksum: String,
}

#[derive(Debug, Deserialize)]
struct Listing {
    #[serde(rename = "dateien")]
    files: Option<Vec<Entry>>,
}

#[derive(Debug, Deserialize)]
struct RemoteFile {
    #[serde(rename = "pfad")]
    path: Option<String>,
    #[serde(default, rename = "inhalt")]
    content: Option<String>,
    #[serde(default, rename = "inhalt_base64")]
    content_base64: Option<String>,
}

/// `imker <abgleichen|holen|beendet> …`
pub fn fuehren(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("abgleichen") => sync(&args[1..]),
        Some("holen") => fetch(&args[1..]),
        Some("beendet") => ended(&args[1..]),
        Some(other) => Err(format!(
            "I do not know `{other}`. Possible: sync, fetch, ended."
        )),
        None => Err(
            "`ai-brain-harness keepers <sync|fetch|ended> --machine <m> --name <n> [--folder <path>]`"
                .to_string(),
        ),
    }
}

/// Machine, name and — where needed — the folder.
fn address(
    args: &[String],
    with_folder: bool,
) -> Result<(String, String, Option<PathBuf>), String> {
    let machine = flagge(args, "--rechner")
        .map(|(w, _)| w)
        .ok_or("`--machine` is missing.")?;
    let name = flagge(args, "--name")
        .map(|(w, _)| w)
        .ok_or("`--name` is missing.")?;
    let folder = flagge(args, "--ordner").map(|(w, _)| PathBuf::from(w));

    if with_folder && folder.is_none() {
        return Err("`--folder` is missing.".to_string());
    }

    Ok((machine, name, folder))
}

fn checksum(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// The files of a keeper folder, with paths relative to the folder, sorted.
///
/// Left out: lock files (`*.lock`, they only say that someone is writing right
/// now), hidden files and symlinks. A symlink may point out of the folder, and
/// what it hits does not belong to the keeper.
fn files(folder: &Path) -> Vec<(String, PathBuf)> {
    let mut found = Vec::new();
    let mut pending = vec![folder.to_path_buf()];

    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };

        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();

            if name.starts_with('.') {
                continue;
            }

            let Ok(kind) = entry.file_type() else {
                continue;
            };

            let path = entry.path();

            if kind.is_dir() {
                pending.push(path);
            } else if kind.is_file() && path.extension().is_none_or(|e| e != "lock") {
                if let Ok(relative) = path.strip_prefix(folder) {
                    let relative = relative
                        .components()
                        .map(|c| c.as_os_str().to_string_lossy().into_owned())
                        .collect::<Vec<_>>()
                        .join("/");
                    found.push((relative, path));
                }
            }
        }
    }

    found.sort();
    found
}

/// What AI Brain holds for the keeper: path → checksum.
fn listing(
    connection: &config::Connection,
    token: &str,
    machine: &str,
    name: &str,
) -> Result<HashMap<String, String>, String> {
    let raw = mcp::call_tool(
        connection,
        token,
        "imker-holen-tool",
        serde_json::json!({ "rechner": machine, "name": name }),
    )?;
    let listing: Listing = serde_json::from_value(raw)
        .map_err(|e| format!("Cannot read the answer of imker-holen-tool: {e}"))?;

    Ok(listing
        .files
        .unwrap_or_default()
        .into_iter()
        .map(|e| (e.path, e.checksum))
        .collect())
}

fn sync(args: &[String]) -> Result<(), String> {
    let (machine, name, folder) = address(args, true)?;
    let folder = folder.unwrap_or_default();

    if !folder.is_dir() {
        return Err(format!("{} is not a folder.", folder.display()));
    }

    let connection = config::load()?;
    let token = mcp::access_token(&connection)?;
    let remote = listing(&connection, &token, &machine, &name)?;

    let mut sent = Vec::new();
    let mut skipped = Vec::new();
    let mut errors = Vec::new();
    let mut local = std::collections::HashSet::new();

    for (path, file) in files(&folder) {
        local.insert(path.clone());

        let size = std::fs::metadata(&file).map_or(0, |m| m.len());

        if size > LIMIT_BYTES {
            skipped.push(format!(
                "{path} ({size} bytes, mirrored up to {LIMIT_BYTES})"
            ));
            continue;
        }

        let Ok(bytes) = std::fs::read(&file) else {
            errors.push(format!("{path}: not readable"));
            continue;
        };

        if remote.get(&path) == Some(&checksum(&bytes)) {
            continue;
        }

        let mut payload = serde_json::json!({ "rechner": machine, "name": name, "pfad": path });

        // Text when it is text: then it is readable and searchable in AI
        // Brain. Everything else — screenshots as evidence — as Base64.
        match String::from_utf8(bytes) {
            Ok(text) if !text.contains('\0') => payload["inhalt"] = serde_json::json!(text),
            Ok(text) => {
                payload["inhalt_base64"] = serde_json::json!(
                    base64::engine::general_purpose::STANDARD.encode(text.as_bytes())
                );
            }
            Err(e) => {
                payload["inhalt_base64"] = serde_json::json!(
                    base64::engine::general_purpose::STANDARD.encode(e.as_bytes())
                );
            }
        }

        if let Some(time) = std::fs::metadata(&file)
            .ok()
            .and_then(|m| m.modified().ok())
        {
            if let Ok(since) = time.duration_since(std::time::UNIX_EPOCH) {
                payload["geaendert"] = serde_json::json!(format!("@{}", since.as_secs()));
            }
        }

        match mcp::call_tool(&connection, &token, "imker-melden-tool", payload) {
            Ok(_) => sent.push(path),
            Err(e) => errors.push(format!("{path}: {e}")),
        }
    }

    // What is missing locally goes missing there too: the mirror shows the
    // folder as it is. Only what AI Brain assigns to this keeper is deleted.
    let mut deleted = Vec::new();

    for path in remote.keys().filter(|p| !local.contains(*p)) {
        let payload =
            serde_json::json!({ "rechner": machine, "name": name, "pfad": path, "loeschen": true });

        match mcp::call_tool(&connection, &token, "imker-melden-tool", payload) {
            Ok(_) => deleted.push(path.clone()),
            Err(e) => errors.push(format!("{path}: {e}")),
        }
    }

    // Even without a change: the keeper is alive.
    if sent.is_empty() && deleted.is_empty() {
        let payload = serde_json::json!({ "rechner": machine, "name": name });

        if let Err(e) = mcp::call_tool(&connection, &token, "imker-melden-tool", payload) {
            errors.push(e);
        }
    }

    let summary = serde_json::json!({
        "geschickt": sent,
        "geloescht": deleted,
        "uebersprungen": skipped,
        "fehler": errors,
    });

    if args.iter().any(|a| a == "--json") {
        println!("{summary}");
    } else {
        println!(
            "{name}: {} sent, {} deleted, {} skipped, {} errors",
            sent.len(),
            deleted.len(),
            skipped.len(),
            errors.len()
        );

        for line in skipped.iter().chain(errors.iter()) {
            println!("  {line}");
        }
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(format!("{} file(s) not mirrored.", errors.len()))
    }
}

/// Restores a keeper folder from AI Brain. Only into a folder that does not
/// exist yet or is empty: an existing folder is the working copy and always
/// wins.
fn fetch(args: &[String]) -> Result<(), String> {
    let (machine, name, folder) = address(args, true)?;
    let folder = folder.unwrap_or_default();

    let empty = std::fs::read_dir(&folder).map_or(true, |mut d| d.next().is_none());

    if !empty {
        return Err(format!(
            "{} exists already — an existing working copy is never overwritten.",
            folder.display()
        ));
    }

    let connection = config::load()?;
    let token = mcp::access_token(&connection)?;
    let remote = listing(&connection, &token, &machine, &name)?;
    let mut fetched = 0usize;

    for path in remote.keys() {
        // AI Brain checks paths when it accepts them; check again here,
        // because this becomes a file name on THIS machine.
        if path
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
            || path.starts_with('/')
        {
            return Err(format!("`{path}` is not a path inside a keeper folder."));
        }

        let raw = mcp::call_tool(
            &connection,
            &token,
            "imker-holen-tool",
            serde_json::json!({ "rechner": machine, "name": name, "pfad": path }),
        )?;
        let file: RemoteFile = serde_json::from_value(raw)
            .map_err(|e| format!("Cannot read the answer of imker-holen-tool: {e}"))?;

        if file.path.is_none() {
            continue;
        }

        let bytes = match (file.content, file.content_base64) {
            (Some(text), _) => text.into_bytes(),
            (None, Some(b64)) => base64::engine::general_purpose::STANDARD
                .decode(b64)
                .map_err(|e| format!("{path}: {e}"))?,
            (None, None) => continue,
        };

        let target = folder.join(path);

        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }

        std::fs::write(&target, bytes).map_err(|e| format!("{}: {e}", target.display()))?;
        fetched += 1;
    }

    if args.iter().any(|a| a == "--json") {
        println!("{}", serde_json::json!({ "geholt": fetched }));
    } else {
        println!("{fetched} file(s) fetched into {}.", folder.display());
    }

    Ok(())
}

/// The keeper was signed off. It stays in AI Brain as an archive.
fn ended(args: &[String]) -> Result<(), String> {
    let (machine, name, _) = address(args, false)?;
    let connection = config::load()?;
    let token = mcp::access_token(&connection)?;
    mcp::call_tool(
        &connection,
        &token,
        "imker-melden-tool",
        serde_json::json!({ "rechner": machine, "name": name, "beendet": true }),
    )?;

    println!("{name} is marked as ended in AI Brain.");

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_is_read_without_locks_hidden_files_and_symlinks() {
        let folder = std::env::temp_dir().join(format!("imker-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("briefings")).unwrap();
        std::fs::write(folder.join("keeper-stand.md"), "Stand").unwrap();
        std::fs::write(folder.join("briefings/a.md"), "A").unwrap();
        std::fs::write(folder.join("bees.lock"), "").unwrap();
        std::fs::write(folder.join(".hidden"), "").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("/etc/hostname", folder.join("link")).unwrap();

        let paths: Vec<String> = files(&folder).into_iter().map(|(p, _)| p).collect();
        let _ = std::fs::remove_dir_all(&folder);

        assert_eq!(
            paths,
            vec!["briefings/a.md".to_string(), "keeper-stand.md".to_string()]
        );
    }
}
