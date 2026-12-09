//! Which directories an agent with extended rights may touch.
//!
//! **What this covers and what it does not.** An ordinary run needs no grant:
//! it runs with the tool's defaults and asks before it acts, so it is no more
//! dangerous than a person typing `claude` there. Forbidding such a run would
//! be theatre, and a lock that gets in the way every day gets switched off.
//!
//! What is guarded is what needs guarding: **runs that no longer ask.**
//! `--write` and `--full-access` exist only in directories that were granted
//! explicitly.
//!
//! **Without a grants file there is no full access** — anywhere. This is where
//! the default matters: if it were "everything allowed until someone
//! restricts it", the lock would never have existed.
//!
//! **Paths are resolved, not compared.** `~/Development/../../etc` is a
//! different string from `/etc`, but the same directory. Checking grants by
//! string gives you a spelling, not a lock.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Grants {
    /// Resolved absolute paths. Subdirectories are included.
    #[serde(default, rename = "verzeichnisse")]
    pub directories: Vec<String>,
}

fn grants_path() -> Result<PathBuf, String> {
    Ok(crate::config::config_dir()?.join("freigaben.json"))
}

pub fn load() -> Grants {
    // A missing or broken file means "nothing granted". An unreadable lock
    // must not turn into an open one.
    let Ok(p) = grants_path() else {
        return Grants::default();
    };

    let Ok(raw) = std::fs::read_to_string(p) else {
        return Grants::default();
    };

    serde_json::from_str(&raw).unwrap_or_default()
}

fn save(grants: &Grants) -> Result<(), String> {
    let p = grants_path()?;

    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
    }

    let json = serde_json::to_string_pretty(grants).map_err(|e| format!("{e}"))?;

    std::fs::write(&p, json).map_err(|e| format!("Cannot write {}: {e}", p.display()))
}

/// Resolves a path that exists.
///
/// `canonicalize` requires the path to exist, which is wanted here: granting a
/// directory that does not exist would be a promise about something unknown,
/// and something else could appear there later.
pub fn aufloesen(raw: &str) -> Result<PathBuf, String> {
    let expanded = if let Some(rest) = raw.strip_prefix("~/") {
        crate::config::heimat()?.join(rest)
    } else if raw == "~" {
        crate::config::heimat()?
    } else {
        PathBuf::from(raw)
    };

    std::fs::canonicalize(&expanded)
        .map_err(|e| format!("Cannot resolve {}: {e}", expanded.display()))
}

/// Does `dir` lie in a granted tree?
///
/// A pure function over a list, so it can be tested without files.
pub fn is_granted_in(dir: &Path, granted: &[String]) -> bool {
    granted
        .iter()
        .map(PathBuf::from)
        .any(|root| dir == root || dir.starts_with(&root))
}

pub fn ist_frei(dir: &Path) -> bool {
    is_granted_in(dir, &load().directories)
}

/// `grant` / `grant add <path>` / `grant rm <path>`
pub fn verwalten(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        None | Some("ls" | "list") => {
            show();
            Ok(())
        }
        Some("add" | "dazu") => add(&args[1..]),
        Some("rm" | "weg") => remove(&args[1..]),
        Some(other) => Err(format!(
            "Unknown: `{other}`. Possible: `grant`, `grant add <path>`, `grant rm <path>`."
        )),
    }
}

fn show() {
    let grants = load();

    if grants.directories.is_empty() {
        println!("No directories granted.");
        println!();
        println!("Without a grant, agents run with their tool's defaults — they ask");
        println!("before they do anything. `--write` and `--full-access` need a");
        println!("grant:");
        println!();
        println!("  ai-brain-harness grant add ~/Development");

        return;
    }

    println!("Granted for `--write` and `--full-access` (with subdirectories):");
    println!();

    for v in &grants.directories {
        let still_there = Path::new(v).is_dir();
        println!(
            "  {}{}",
            v,
            if still_there {
                ""
            } else {
                "   (no longer exists)"
            }
        );
    }
}

fn add(args: &[String]) -> Result<(), String> {
    let Some(raw) = args.first() else {
        return Err("Which directory? `ai-brain-harness grant add <path>`".to_string());
    };

    let path = aufloesen(raw)?;

    if !path.is_dir() {
        return Err(format!("{} is not a directory.", path.display()));
    }

    // Granting the home directory or the root means "everything", including
    // `.ssh`, `.config` and this CLI's credentials. That must not happen to
    // anyone in passing.
    let sweeping = path == crate::config::heimat()? || path == Path::new("/");

    if sweeping && !args.iter().any(|a| a == "--trotzdem") {
        return Err(format!(
            "Granting {} means: everything, including ~/.ssh and this CLI's credentials.\n\
             Grant a project directory instead of the whole tree. If you \
             really want it:  ai-brain-harness grant add {} --anyway",
            path.display(),
            raw
        ));
    }

    let mut grants = load();
    let as_text = path.display().to_string();

    if grants.directories.contains(&as_text) {
        println!("{as_text} was granted already.");

        return Ok(());
    }

    // If the new path already lies in a granted tree, the entry adds nothing,
    // and two entries for the same thing drift apart once one is removed.
    if is_granted_in(&path, &grants.directories) {
        println!("{as_text} is inside a grant already — no second entry needed.");

        return Ok(());
    }

    grants.directories.push(as_text.clone());
    grants.directories.sort();
    save(&grants)?;

    println!("Granted: {as_text}");

    if sweeping {
        println!();
        println!("⚠  That is the whole tree. `ai-brain-harness grant rm` takes it back.");
    }

    Ok(())
}

fn remove(args: &[String]) -> Result<(), String> {
    let Some(raw) = args.first() else {
        return Err("Which directory? `ai-brain-harness grant rm <path>`".to_string());
    };

    let mut grants = load();

    // Do NOT insist on existence here: an entry for a deleted directory must
    // be removable, or it stays forever.
    let wanted = aufloesen(raw).map_or_else(|_| raw.clone(), |p| p.display().to_string());

    let before = grants.directories.len();
    grants.directories.retain(|v| v != &wanted);

    if grants.directories.len() == before {
        return Err(format!(
            "{wanted} was not granted. List: ai-brain-harness grant"
        ));
    }

    save(&grants)?;
    println!("Grant removed: {wanted}");

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn granted_covers_subdirectories_but_not_neighbours() {
        let granted = vec!["/home/x/Development".to_string()];

        assert!(is_granted_in(Path::new("/home/x/Development"), &granted));
        assert!(is_granted_in(
            Path::new("/home/x/Development/project"),
            &granted
        ));
        assert!(is_granted_in(
            Path::new("/home/x/Development/project/deep/inside"),
            &granted
        ));

        // A neighbour sharing the name prefix must NOT count: compared as
        // strings, `/home/x/Development-secret` would be granted.
        assert!(!is_granted_in(
            Path::new("/home/x/Development-secret"),
            &granted
        ));
        assert!(!is_granted_in(Path::new("/home/x"), &granted));
        assert!(!is_granted_in(Path::new("/etc"), &granted));

        // An empty list means nothing is granted. That is the default when
        // there is no grants file.
        assert!(!is_granted_in(Path::new("/home/x/Development"), &[]));
    }

    #[test]
    fn resolve_follows_dot_dot() {
        // The case that defeats a string comparison: a path that leads out of
        // a granted tree but looks as if it were inside.
        let tmp = std::env::temp_dir();
        let around = format!("{}/../../etc", tmp.display());

        if let Ok(resolved) = aufloesen(&around) {
            assert_eq!(
                resolved,
                PathBuf::from("/etc"),
                "`..` must be resolved, otherwise the grant is just a spelling"
            );
            assert!(!is_granted_in(&resolved, &[tmp.display().to_string()]));
        }
    }
}
