//! Choose and unchoose this machine's entries.
//!
//! The choice lives on the **instance**, not here — per device, also visible
//! under "My devices". This command is a second way to operate the same
//! setting, not a second setting. Filtering locally here would give three
//! truths (web form, instance, machine) and no valid one.
//!
//! Operated by numbers rather than arrow keys on purpose: that works the same
//! over SSH, in Windows Terminal and in every other terminal, and it costs no
//! dependency.
//!
//! MCP servers (type `mcp`) are commands that run on their own. They never
//! belong to "all" — neither here nor on the instance. Whoever wants one ticks
//! it individually; the choice stays in `slugs`, in mode "all" too.

use crate::config::{self, Connection};
use crate::mcp;
use std::collections::BTreeSet;
use std::io::{IsTerminal, Write};

const GET_TOOL: &str = "get-device-selection-tool";
const SET_TOOL: &str = "set-device-selection-tool";

const MODE_ALL: &str = "alles";
const MODE_CHOICE: &str = "auswahl";

const TYPE_MCP: &str = "mcp";

struct Entry {
    slug: String,
    kind: String,
    name: String,
}

impl Entry {
    fn is_mcp(&self) -> bool {
        self.kind == TYPE_MCP
    }

    /// `type/slug` — the form in which the choice is kept here.
    fn key(&self) -> String {
        format!("{}/{}", self.kind, self.slug)
    }
}

/// What a machine has chosen, as precisely as the instance says it.
///
/// Newer instances send `items` with type and slug. Older ones only `slugs` —
/// then a name means every type, and a skill `playwright` cannot be told apart
/// from the MCP server `playwright`. For that case the old behaviour stays,
/// rather than guessing.
pub struct Auswahl {
    /// `type/slug`, only when `typed`.
    keys: BTreeSet<String>,
    slugs: BTreeSet<String>,
    typed: bool,
}

impl Auswahl {
    fn read(state: &serde_json::Value) -> Self {
        let slugs = state
            .get("slugs")
            .and_then(|s| s.as_array())
            .map_or_default(|a| {
                a.iter()
                    .filter_map(|v| v.as_str())
                    .map(str::to_string)
                    .collect()
            });

        let Some(items) = state.get("items").and_then(|i| i.as_array()) else {
            return Auswahl {
                keys: BTreeSet::new(),
                slugs,
                typed: false,
            };
        };

        let keys = items
            .iter()
            .filter_map(|i| {
                let kind = i.get("type")?.as_str()?;
                let slug = i.get("slug")?.as_str()?;
                Some(format!("{kind}/{slug}"))
            })
            .collect();

        Auswahl {
            keys,
            slugs,
            typed: true,
        }
    }

    /// Nothing chosen — for machines that know no MCP server yet.
    pub fn leer() -> Self {
        Auswahl {
            keys: BTreeSet::new(),
            slugs: BTreeSet::new(),
            typed: true,
        }
    }

    /// Is exactly this entry chosen?
    pub fn enthaelt(&self, kind: &str, slug: &str) -> bool {
        if self.typed {
            self.keys.contains(&format!("{kind}/{slug}"))
        } else {
            self.slugs.contains(slug)
        }
    }

    /// The choice as `type/slug`, measured against the catalogue. Without
    /// types from the instance, a slug counts for every entry of that name —
    /// as before.
    fn as_keys(&self, catalogue: &[Entry]) -> BTreeSet<String> {
        if self.typed {
            return self.keys.clone();
        }

        catalogue
            .iter()
            .filter(|e| self.slugs.contains(&e.slug))
            .map(Entry::key)
            .collect()
    }
}

/// What this machine has chosen EXPLICITLY — whatever the mode.
///
/// For `sync`: MCP servers are only registered when they are listed here.
/// Mode "all" does not count for that.
pub fn ausdruecklich_gewaehlt(connection: &Connection, token: &str) -> Result<Auswahl, String> {
    let state = mcp::call_tool(
        connection,
        token,
        GET_TOOL,
        serde_json::json!({ "catalogue": false, "device": "" }),
    )?;

    Ok(Auswahl::read(&state))
}

fn is_mcp_key(key: &str) -> bool {
    key.split_once('/')
        .is_some_and(|(kind, _)| kind == TYPE_MCP)
}

/// The list that is saved. In mode "all" only the MCP servers — everything
/// else is included there anyway, the servers never on their own.
///
/// If the instance knows types (`typed`), `type/slug` goes out, otherwise only
/// the slug: an older instance would not find `skill/brain` and would report
/// the entry as unknown.
fn to_save(mode: &str, chosen: &BTreeSet<String>, typed: bool) -> Vec<String> {
    let kept = chosen.iter().filter(|s| mode != MODE_ALL || is_mcp_key(s));

    if typed {
        return kept.cloned().collect();
    }

    let slugs: BTreeSet<String> = kept
        .map(|s| {
            s.split_once('/')
                .map_or(s.as_str(), |(_, slug)| slug)
                .to_string()
        })
        .collect();

    slugs.into_iter().collect()
}

/// A name from `--dazu`/`--weg` as `type/slug`.
///
/// `type/slug` is taken as it is, as long as the catalogue knows the entry. A
/// bare slug must be unique — otherwise a typo or a skill of the same name
/// would silently have chosen the MCP server too.
fn resolve(name: &str, catalogue: &[Entry]) -> Result<String, String> {
    if name.contains('/') {
        return if catalogue.iter().any(|e| e.key() == name) {
            Ok(name.to_string())
        } else {
            Err(format!("{name}: no such entry in the repository"))
        };
    }

    let hits: Vec<String> = catalogue
        .iter()
        .filter(|e| e.slug == name)
        .map(Entry::key)
        .collect();

    match hits.len() {
        0 => Err(format!("{name}: no such entry in the repository")),
        1 => Ok(hits[0].clone()),
        _ => Err(format!(
            "{name}: ambiguous, please give the type: {}",
            hits.join(", ")
        )),
    }
}

/// Applies `--dazu`/`--weg` to the choice. The mode stays as it is.
///
/// Returns whether anything changed, and one line per name.
fn change(
    mode: &str,
    chosen: &mut BTreeSet<String>,
    add: &[String],
    remove: &[String],
) -> (bool, Vec<String>) {
    let mut changed = false;
    let mut notes = Vec::new();

    for s in add {
        if mode == MODE_ALL && !is_mcp_key(s) {
            notes.push(format!("  {s}: in mode \"all\" it is included anyway"));
        } else if chosen.insert(s.clone()) {
            changed = true;
            notes.push(format!("+ {s}"));
        } else {
            notes.push(format!("  {s}: was chosen already"));
        }
    }

    for s in remove {
        if mode == MODE_ALL && !is_mcp_key(s) {
            notes.push(format!(
                "  {s}: cannot be removed one by one in mode \"all\" (use select at a terminal)"
            ));
        } else if chosen.remove(s) {
            changed = true;
            notes.push(format!("- {s}"));
        } else {
            notes.push(format!("  {s}: was not chosen"));
        }
    }

    (changed, notes)
}

fn read_list(args: &[String], i: usize, option: &str) -> Result<Vec<String>, String> {
    let list = args
        .get(i)
        .ok_or_else(|| format!("{option} needs a list, e.g. {option} brain,mcp/playwright"))?;

    Ok(list
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect())
}

pub fn run(args: &[String]) -> Result<(), String> {
    let mut device: Option<String> = None;
    let mut set: Option<Vec<String>> = None;
    let mut all = false;
    let mut show_only = false;
    let mut add: Vec<String> = Vec::new();
    let mut remove: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--geraet" | "--gerät" => {
                i += 1;
                device = args.get(i).cloned();
            }
            "--setzen" => {
                i += 1;
                set = Some(read_list(args, i, "--set")?);
            }
            "--dazu" => {
                i += 1;
                add.extend(read_list(args, i, "--add")?);
            }
            "--weg" => {
                i += 1;
                remove.extend(read_list(args, i, "--remove")?);
            }
            "--alles" => all = true,
            "--zeigen" => show_only = true,
            other => return Err(format!("Unknown option for select: {other}")),
        }
        i += 1;
    }

    let changes_single = !add.is_empty() || !remove.is_empty();
    if changes_single && (all || set.is_some()) {
        return Err(
            "--add/--remove change the existing choice; not together with --set or --all."
                .to_string(),
        );
    }

    let connection = config::load()?;
    let token = mcp::access_token(&connection)?;

    let state = mcp::call_tool(
        &connection,
        &token,
        GET_TOOL,
        serde_json::json!({
            "catalogue": true,
            "device": device.clone().unwrap_or_default(),
        }),
    )?;

    let catalogue = read_catalogue(&state);
    let choice = Auswahl::read(&state);
    let typed = choice.typed;
    let mut chosen: BTreeSet<String> = choice.as_keys(&catalogue);

    let mut mode = state
        .get("mode")
        .and_then(|m| m.as_str())
        .unwrap_or(MODE_ALL)
        .to_string();

    let device_name = state
        .get("device")
        .and_then(|d| d.as_str())
        .unwrap_or("this machine")
        .to_string();

    // Non-interactive paths first: they work without a terminal and are the
    // way for scripts and agents.
    if all {
        // Chosen MCP servers stay chosen — "all" turns them neither on nor off.
        let list = to_save(MODE_ALL, &chosen, typed);

        return save(
            &connection,
            &token,
            device.as_deref(),
            MODE_ALL,
            &list,
            &device_name,
        );
    }

    if changes_single {
        // Resolve everything first, then change: an unknown or ambiguous name
        // aborts before anything is saved.
        let mut errors = Vec::new();
        let mut resolved = |names: &[String]| -> Vec<String> {
            names
                .iter()
                .filter_map(|n| resolve(n, &catalogue).map_err(|e| errors.push(e)).ok())
                .collect()
        };
        let add = resolved(&add);
        let remove = resolved(&remove);

        if !errors.is_empty() {
            for f in &errors {
                eprintln!("{f}");
            }
            return Err("Nothing saved.".to_string());
        }

        let (changed, notes) = change(&mode, &mut chosen, &add, &remove);
        for m in &notes {
            println!("{m}");
        }

        if !changed {
            println!("Nothing changed.");
            return Ok(());
        }

        let list = to_save(&mode, &chosen, typed);

        return save(
            &connection,
            &token,
            device.as_deref(),
            &mode,
            &list,
            &device_name,
        );
    }

    if let Some(list) = set {
        return save(
            &connection,
            &token,
            device.as_deref(),
            MODE_CHOICE,
            &list,
            &device_name,
        );
    }

    if show_only || !std::io::stdin().is_terminal() {
        // Without a terminal nothing is asked — otherwise a run would hang in
        // a prompt nobody sees until the time limit hits.
        show(&device_name, &mode, &chosen, &catalogue);

        if !show_only {
            println!();
            println!("No terminal — nothing changed.");
            println!(
                "Add:    select --add mcp/playwright   ·   Remove: select --remove mcp/playwright"
            );
        }

        return Ok(());
    }

    loop {
        show(&device_name, &mode, &chosen, &catalogue);
        println!();
        println!("Numbers toggle · \"all\" · \"none\" · \"/word\" searches · Enter saves · \"q\" cancels");
        print!("> ");
        std::io::stdout()
            .flush()
            .map_err(|e| format!("cannot write the output: {e}"))?;

        let mut line = String::new();
        if std::io::stdin()
            .read_line(&mut line)
            .map_err(|e| format!("cannot read the input: {e}"))?
            == 0
        {
            // End of input (Ctrl-D) — treat it as cancel, not as confirm. What
            // gets saved is something someone says explicitly.
            println!();
            println!("Cancelled, nothing changed.");

            return Ok(());
        }

        let input = line.trim();

        match input {
            "" => {
                let list = to_save(&mode, &chosen, typed);

                return save(
                    &connection,
                    &token,
                    device.as_deref(),
                    &mode,
                    &list,
                    &device_name,
                );
            }
            "q" | "Q" | "quit" | "abbruch" => {
                println!("Cancelled, nothing changed.");

                return Ok(());
            }
            "all" | "alles" | "alle" => {
                mode = MODE_ALL.to_string();
            }
            "none" | "keine" => {
                mode = MODE_CHOICE.to_string();
                chosen.clear();
            }
            search if search.starts_with('/') => {
                let word = search[1..].trim().to_lowercase();
                let hits: Vec<&Entry> = catalogue
                    .iter()
                    .filter(|e| {
                        e.slug.to_lowercase().contains(&word)
                            || e.name.to_lowercase().contains(&word)
                    })
                    .collect();

                println!();
                if hits.is_empty() {
                    println!("Nothing found for \"{word}\".");
                } else {
                    for e in hits {
                        let number = catalogue
                            .iter()
                            .position(|k| k.key() == e.key())
                            .unwrap_or(0)
                            + 1;
                        println!(
                            "  {number:>3} [{}] {} ({})",
                            if chosen.contains(&e.key()) { "x" } else { " " },
                            e.name,
                            e.kind
                        );
                    }
                }
                println!();
            }
            _ => {
                let mut unknown: Vec<String> = Vec::new();

                for part in input.split_whitespace() {
                    match part.parse::<usize>() {
                        Ok(n) if n >= 1 && n <= catalogue.len() => {
                            let entry = &catalogue[n - 1];
                            let key = entry.key();
                            if !chosen.remove(&key) {
                                chosen.insert(key);
                            }
                            // As soon as someone chooses one by one, "all" is
                            // no longer meant — otherwise you tick something
                            // and nothing changes, because everything applies
                            // anyway. MCP servers are the exception: they
                            // never belong to "all", so ticking one does not
                            // mean unticking the rest.
                            if !entry.is_mcp() {
                                mode = MODE_CHOICE.to_string();
                            }
                        }
                        _ => unknown.push(part.to_string()),
                    }
                }

                if !unknown.is_empty() {
                    println!();
                    println!("Not a valid number: {}", unknown.join(", "));
                }
            }
        }
    }
}

fn read_catalogue(state: &serde_json::Value) -> Vec<Entry> {
    state
        .get("catalogue")
        .and_then(|c| c.as_array())
        .map_or_default(|a| {
            a.iter()
                .map(|e| Entry {
                    slug: e
                        .get("slug")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    kind: e
                        .get("type")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    name: e
                        .get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                })
                .filter(|e| !e.slug.is_empty())
                .collect()
        })
}

fn show(device: &str, mode: &str, chosen: &BTreeSet<String>, catalogue: &[Entry]) {
    println!();
    println!("Machine: {device}");

    if mode == MODE_ALL {
        println!("Mode   : all — this machine gets every entry, future ones too");
    } else {
        println!(
            "Mode   : choice — exactly the ticked ones ({})",
            chosen.len()
        );
    }

    let mut last_kind = String::new();

    for (i, e) in catalogue.iter().enumerate() {
        if e.kind != last_kind {
            println!();
            if e.is_mcp() {
                println!("MCP SERVERS — one by one only, \"all\" never includes them");
            } else {
                println!("{}", e.kind.to_uppercase());
            }
            last_kind.clone_from(&e.kind);
        }

        println!(
            "  {:>3} [{}] {}",
            i + 1,
            if chosen.contains(&e.key()) { "x" } else { " " },
            e.name
        );
    }
}

fn save(
    connection: &Connection,
    token: &str,
    device: Option<&str>,
    mode: &str,
    slugs: &[String],
    device_name: &str,
) -> Result<(), String> {
    let result = mcp::call_tool(
        connection,
        token,
        SET_TOOL,
        serde_json::json!({
            "mode": mode,
            "slugs": slugs,
            "device": device.unwrap_or_default(),
        }),
    )?;

    let count = result
        .get("count")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);

    println!();
    if mode == MODE_ALL {
        println!("Saved: {device_name} gets everything.");
    } else {
        println!("Saved: {device_name} gets {count} entries.");
    }

    // A typo must not pass as "unchosen".
    if let Some(unknown) = result.get("unbekannt").and_then(|u| u.as_array()) {
        if !unknown.is_empty() {
            let names: Vec<&str> = unknown.iter().filter_map(|v| v.as_str()).collect();
            println!("Unknown and therefore NOT set: {}", names.join(", "));
        }
    }

    println!();
    println!("It takes effect with the next sync:  ai-brain-harness sync --apply");

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(slug: &str, kind: &str) -> Entry {
        Entry {
            slug: slug.to_string(),
            kind: kind.to_string(),
            name: slug.to_string(),
        }
    }

    fn set(values: &[&str]) -> BTreeSet<String> {
        values.iter().map(ToString::to_string).collect()
    }

    fn catalogue() -> Vec<Entry> {
        vec![
            entry("brain", "skill"),
            entry("fertig", "skill"),
            entry("playwright", "mcp"),
            entry("playwright", "skill"),
            entry("chrome-devtools", "mcp"),
        ]
    }

    #[test]
    fn all_saves_only_the_chosen_mcp_servers() {
        let chosen = set(&["skill/brain", "mcp/playwright"]);

        assert_eq!(to_save(MODE_ALL, &chosen, true), vec!["mcp/playwright"]);

        // In mode "auswahl" the list applies as it is.
        assert_eq!(
            to_save(MODE_CHOICE, &chosen, true),
            vec!["mcp/playwright", "skill/brain"]
        );

        // Nothing chosen: "all" takes no server along.
        assert_eq!(
            to_save(MODE_ALL, &BTreeSet::new(), true),
            Vec::<String>::new()
        );
    }

    #[test]
    fn old_instance_gets_slugs_only() {
        let chosen = set(&["skill/brain", "mcp/playwright", "skill/playwright"]);

        assert_eq!(
            to_save(MODE_CHOICE, &chosen, false),
            vec!["brain", "playwright"]
        );
        assert_eq!(to_save(MODE_ALL, &chosen, false), vec!["playwright"]);
    }

    #[test]
    fn resolve_unique_ambiguous_unknown() {
        let k = catalogue();

        assert_eq!(resolve("brain", &k).unwrap(), "skill/brain");
        assert_eq!(
            resolve("chrome-devtools", &k).unwrap(),
            "mcp/chrome-devtools"
        );
        assert_eq!(resolve("mcp/playwright", &k).unwrap(), "mcp/playwright");

        let ambiguous = resolve("playwright", &k).unwrap_err();
        assert!(ambiguous.contains("ambiguous"));
        assert!(ambiguous.contains("mcp/playwright") && ambiguous.contains("skill/playwright"));

        assert!(resolve("doesnotexist", &k).is_err());
        assert!(resolve("agent/brain", &k).is_err());
    }

    #[test]
    fn add_and_remove_in_mode_all() {
        let mut chosen = set(&["mcp/playwright"]);

        let (changed, notes) = change(
            MODE_ALL,
            &mut chosen,
            &["mcp/chrome-devtools".to_string(), "skill/brain".to_string()],
            &["mcp/playwright".to_string()],
        );

        assert!(changed);
        assert_eq!(chosen, set(&["mcp/chrome-devtools"]));
        // In mode "all" a skill is not kept one by one — a note, no entry.
        assert!(notes
            .iter()
            .any(|m| m.contains("skill/brain") && m.contains("included anyway")));
        // Saving stays in mode "all", only with the servers.
        assert_eq!(
            to_save(MODE_ALL, &chosen, true),
            vec!["mcp/chrome-devtools"]
        );
    }

    #[test]
    fn add_and_remove_in_mode_choice() {
        let mut chosen = set(&["skill/brain", "skill/fertig"]);

        let (changed, _) = change(
            MODE_CHOICE,
            &mut chosen,
            &["mcp/playwright".to_string()],
            &["skill/fertig".to_string()],
        );

        assert!(changed);
        assert_eq!(chosen, set(&["mcp/playwright", "skill/brain"]));

        // What is already chosen or not chosen changes nothing.
        let (changed, notes) = change(
            MODE_CHOICE,
            &mut chosen,
            &["skill/brain".to_string()],
            &["skill/fertig".to_string()],
        );
        assert!(!changed);
        assert_eq!(notes.len(), 2);
    }

    #[test]
    fn typed_choice_separates_skill_and_server() {
        let state = serde_json::json!({
            "mode": "alles",
            "slugs": ["playwright"],
            "items": [{ "type": "skill", "slug": "playwright" }],
        });
        let choice = Auswahl::read(&state);

        assert!(choice.enthaelt("skill", "playwright"));
        // The skill of the same name does NOT choose the server too.
        assert!(!choice.enthaelt("mcp", "playwright"));
    }

    #[test]
    fn without_items_the_slug_applies_to_every_type() {
        let state = serde_json::json!({ "mode": "alles", "slugs": ["playwright"] });
        let choice = Auswahl::read(&state);

        assert!(choice.enthaelt("mcp", "playwright"));
        assert!(choice.enthaelt("skill", "playwright"));
        assert_eq!(
            choice.as_keys(&catalogue()),
            set(&["mcp/playwright", "skill/playwright"])
        );
    }
}
