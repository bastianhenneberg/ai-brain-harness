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
pub struct Selection {
    /// `type/slug`, only when `typed`.
    keys: BTreeSet<String>,
    slugs: BTreeSet<String>,
    typed: bool,
}

impl Selection {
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
            return Selection {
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

        Selection {
            keys,
            slugs,
            typed: true,
        }
    }

    /// Nothing chosen — for machines that know no MCP server yet.
    pub fn empty() -> Self {
        Selection {
            keys: BTreeSet::new(),
            slugs: BTreeSet::new(),
            typed: true,
        }
    }

    /// Is exactly this entry chosen?
    pub fn contains(&self, kind: &str, slug: &str) -> bool {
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
pub fn explicitly_chosen(connection: &Connection, token: &str) -> Result<Selection, String> {
    let state = mcp::call_tool(
        connection,
        token,
        GET_TOOL,
        serde_json::json!({ "catalogue": false, "device": "" }),
    )?;

    Ok(Selection::read(&state))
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

/// What `select` was asked to do.
struct Options {
    device: Option<String>,
    set: Option<Vec<String>>,
    all: bool,
    show_only: bool,
    add: Vec<String>,
    remove: Vec<String>,
}

/// Where a choice is saved, and under which name it is shown.
struct Target<'a> {
    connection: &'a Connection,
    token: &'a str,
    device: Option<&'a str>,
    device_name: &'a str,
}

impl Target<'_> {
    fn save(&self, mode: &str, list: &[String]) -> Result<(), String> {
        save(
            self.connection,
            self.token,
            self.device,
            mode,
            list,
            self.device_name,
        )
    }
}

/// The choice as it is being edited.
struct Choice {
    mode: String,
    chosen: BTreeSet<String>,
    typed: bool,
}

/// One line typed in the interactive list.
#[derive(Debug, PartialEq)]
enum Key<'a> {
    /// Enter: save and leave.
    Save,
    /// Leave without saving.
    Cancel,
    /// Switch to "all".
    All,
    /// Switch to "choice" with nothing ticked.
    None,
    /// `/word`: search, the word after the slash.
    Search(&'a str),
    /// Anything else: numbers to toggle.
    Toggle(&'a str),
}

impl<'a> Key<'a> {
    fn parse(input: &'a str) -> Self {
        match input {
            "" => Key::Save,
            "q" | "Q" | "quit" | "abbruch" => Key::Cancel,
            "all" | "alles" | "alle" => Key::All,
            "none" | "keine" => Key::None,
            search if search.starts_with('/') => Key::Search(&search[1..]),
            numbers => Key::Toggle(numbers),
        }
    }
}

/// What the interactive loop does after a key.
enum Next {
    Continue,
    Save,
    Cancel,
}

pub fn run(args: &[String]) -> Result<(), String> {
    let options = parse_options(args)?;

    let changes_single = !options.add.is_empty() || !options.remove.is_empty();
    if changes_single && (options.all || options.set.is_some()) {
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
            "device": options.device.clone().unwrap_or_default(),
        }),
    )?;

    let catalogue = read_catalogue(&state);
    let read = Selection::read(&state);
    let mut choice = Choice {
        typed: read.typed,
        chosen: read.as_keys(&catalogue),
        mode: state
            .get("mode")
            .and_then(|m| m.as_str())
            .unwrap_or(MODE_ALL)
            .to_string(),
    };

    let device_name = state
        .get("device")
        .and_then(|d| d.as_str())
        .unwrap_or("this machine")
        .to_string();

    let target = Target {
        connection: &connection,
        token: &token,
        device: options.device.as_deref(),
        device_name: &device_name,
    };

    // Non-interactive paths first: they work without a terminal and are the
    // way for scripts and agents.
    if options.all {
        // Chosen MCP servers stay chosen — "all" turns them neither on nor off.
        let list = to_save(MODE_ALL, &choice.chosen, choice.typed);

        return target.save(MODE_ALL, &list);
    }

    if changes_single {
        return change_single(&target, &mut choice, &catalogue, &options);
    }

    if let Some(list) = &options.set {
        return target.save(MODE_CHOICE, list);
    }

    if options.show_only || !std::io::stdin().is_terminal() {
        // Without a terminal nothing is asked — otherwise a run would hang in
        // a prompt nobody sees until the time limit hits.
        show(&device_name, &choice.mode, &choice.chosen, &catalogue);

        if !options.show_only {
            println!();
            println!("No terminal — nothing changed.");
            println!(
                "Add:    select --add mcp/playwright   ·   Remove: select --remove mcp/playwright"
            );
        }

        return Ok(());
    }

    interactive(&target, &mut choice, &catalogue)
}

fn parse_options(args: &[String]) -> Result<Options, String> {
    let mut options = Options {
        device: None,
        set: None,
        all: false,
        show_only: false,
        add: Vec::new(),
        remove: Vec::new(),
    };

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--geraet" | "--gerät" => {
                i += 1;
                options.device = args.get(i).cloned();
            }
            "--setzen" => {
                i += 1;
                options.set = Some(read_list(args, i, "--set")?);
            }
            "--dazu" => {
                i += 1;
                options.add.extend(read_list(args, i, "--add")?);
            }
            "--weg" => {
                i += 1;
                options.remove.extend(read_list(args, i, "--remove")?);
            }
            "--alles" => options.all = true,
            "--zeigen" => options.show_only = true,
            other => return Err(format!("Unknown option for select: {other}")),
        }
        i += 1;
    }

    Ok(options)
}

/// `--add` / `--remove`: change the existing choice by name.
fn change_single(
    target: &Target,
    choice: &mut Choice,
    catalogue: &[Entry],
    options: &Options,
) -> Result<(), String> {
    // Resolve everything first, then change: an unknown or ambiguous name
    // aborts before anything is saved.
    let mut errors = Vec::new();
    let mut resolved = |names: &[String]| -> Vec<String> {
        names
            .iter()
            .filter_map(|n| resolve(n, catalogue).map_err(|e| errors.push(e)).ok())
            .collect()
    };
    let add = resolved(&options.add);
    let remove = resolved(&options.remove);

    if !errors.is_empty() {
        for f in &errors {
            eprintln!("{f}");
        }
        return Err("Nothing saved.".to_string());
    }

    let (changed, notes) = change(&choice.mode, &mut choice.chosen, &add, &remove);
    for m in &notes {
        println!("{m}");
    }

    if !changed {
        println!("Nothing changed.");
        return Ok(());
    }

    let list = to_save(&choice.mode, &choice.chosen, choice.typed);

    target.save(&choice.mode, &list)
}

/// The interactive list: show, read a line, handle it — until saved or
/// cancelled.
fn interactive(target: &Target, choice: &mut Choice, catalogue: &[Entry]) -> Result<(), String> {
    loop {
        show(target.device_name, &choice.mode, &choice.chosen, catalogue);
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

        match handle_key(Key::parse(line.trim()), choice, catalogue) {
            Next::Continue => {}
            Next::Save => {
                let list = to_save(&choice.mode, &choice.chosen, choice.typed);

                return target.save(&choice.mode, &list);
            }
            Next::Cancel => {
                println!("Cancelled, nothing changed.");

                return Ok(());
            }
        }
    }
}

/// Applies one typed line to the choice.
fn handle_key(key: Key, choice: &mut Choice, catalogue: &[Entry]) -> Next {
    match key {
        Key::Save => return Next::Save,
        Key::Cancel => return Next::Cancel,
        Key::All => {
            choice.mode = MODE_ALL.to_string();
        }
        Key::None => {
            choice.mode = MODE_CHOICE.to_string();
            choice.chosen.clear();
        }
        Key::Search(word) => search(word, &choice.chosen, catalogue),
        Key::Toggle(input) => toggle(input, choice, catalogue),
    }

    Next::Continue
}

/// `/word`: lists the entries whose slug or name contains the word.
fn search(word: &str, chosen: &BTreeSet<String>, catalogue: &[Entry]) {
    let word = word.trim().to_lowercase();
    let hits: Vec<&Entry> = catalogue
        .iter()
        .filter(|e| e.slug.to_lowercase().contains(&word) || e.name.to_lowercase().contains(&word))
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

/// Numbers: toggles each listed entry.
fn toggle(input: &str, choice: &mut Choice, catalogue: &[Entry]) {
    let mut unknown: Vec<String> = Vec::new();

    for part in input.split_whitespace() {
        match part.parse::<usize>() {
            Ok(n) if n >= 1 && n <= catalogue.len() => {
                let entry = &catalogue[n - 1];
                let key = entry.key();
                if !choice.chosen.remove(&key) {
                    choice.chosen.insert(key);
                }
                // As soon as someone chooses one by one, "all" is
                // no longer meant — otherwise you tick something
                // and nothing changes, because everything applies
                // anyway. MCP servers are the exception: they
                // never belong to "all", so ticking one does not
                // mean unticking the rest.
                if !entry.is_mcp() {
                    choice.mode = MODE_CHOICE.to_string();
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
        let choice = Selection::read(&state);

        assert!(choice.contains("skill", "playwright"));
        // The skill of the same name does NOT choose the server too.
        assert!(!choice.contains("mcp", "playwright"));
    }

    #[test]
    fn without_items_the_slug_applies_to_every_type() {
        let state = serde_json::json!({ "mode": "alles", "slugs": ["playwright"] });
        let choice = Selection::read(&state);

        assert!(choice.contains("mcp", "playwright"));
        assert!(choice.contains("skill", "playwright"));
        assert_eq!(
            choice.as_keys(&catalogue()),
            set(&["mcp/playwright", "skill/playwright"])
        );
    }
}
