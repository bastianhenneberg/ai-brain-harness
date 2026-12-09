//! Repository sync.
//!
//! Fetches skills and agents from the instance's repository and puts them in
//! `~/.claude/skills/` and `~/.claude/agents/`.
//!
//! ## The rules
//!
//! * Only in the repository, not local → installed.
//! * Only local → left alone. Not deleted, not uploaded. A skill someone built
//!   for themselves is none of the shared store's business.
//! * In both, equal → nothing to do.
//! * In both, different → **not** overwritten silently. Shown, and when
//!   overwritten, the local version is backed up first.
//! * Hooks are **never** set up. A hook is not a set of files but a command in
//!   `settings.json` that runs on its own. "Pulling is harmless because it only
//!   adds" holds for files — not here.
//! * MCP servers (type `mcp`) are commands too. They are only registered when
//!   this machine chose them **one by one** — never through "all". The rules
//!   for that live in `mcp_eintraege`.
//!
//! ## How changes are detected
//!
//! Not by recomputing the server's checksum: two languages would have to
//! serialize identically down to the last escape, and a single difference
//! would make everything look "changed".
//!
//! Instead the CLI records two things on every write: the checksum the server
//! named at the time, and its own hash over the files as it wrote them. On the
//! next run the first is compared with the server (did anything change
//! there?) and the second with the disk (did someone edit it here?). Each
//! comparison runs against its own value — never across the language border.

use crate::config::{self, Connection};
use crate::mcp_eintraege::{self, Lage};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

/// Per MCP server, the places to unregister it from: path of a Claude
/// config, or `None` for Codex.
type McpPlaces = Vec<(String, Option<PathBuf>)>;

#[derive(Debug, Deserialize)]
struct Manifest {
    items: Vec<ManifestItem>,
    layout: BTreeMap<String, Layout>,
}

#[derive(Debug, Deserialize, Clone)]
struct ManifestItem {
    #[serde(rename = "type")]
    kind: String,
    slug: String,
    name: String,
    checksum: String,
}

#[derive(Debug, Deserialize, Clone)]
struct Layout {
    kind: String,
    #[serde(default)]
    directory: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ItemDetail {
    checksum: String,
    files: Vec<ItemFile>,
}

#[derive(Debug, Deserialize)]
struct ItemFile {
    path: String,
    content: String,
    /// `utf-8` or `base64`. Not every file in the repository is text — kami
    /// ships a 9 MB ZIP. Without the marker its base64 text would be written
    /// as the file, leaving garbage on disk.
    #[serde(default = "default_encoding")]
    encoding: String,
}

fn default_encoding() -> String {
    "utf-8".to_string()
}

impl ItemFile {
    fn bytes(&self) -> Result<Vec<u8>, String> {
        match self.encoding.as_str() {
            "base64" => decode_base64(&self.content)
                .ok_or_else(|| format!("{} is marked as base64, but cannot be decoded", self.path)),
            _ => Ok(self.content.as_bytes().to_vec()),
        }
    }
}

/// Base64 without an extra dependency — the job is small enough.
fn decode_base64(input: &str) -> Option<Vec<u8>> {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

    let mut value = [255u8; 256];
    for (i, c) in (0u8..).zip(TABLE.iter()) {
        value[usize::from(*c)] = i;
    }

    let mut out = Vec::with_capacity(input.len() / 4 * 3);
    let mut buffer = 0u32;
    let mut bits = 0u32;

    for c in input.bytes() {
        if c == b'=' || c == b'\n' || c == b'\r' {
            continue;
        }

        let v = value[usize::from(c)];

        if v == 255 {
            return None;
        }

        buffer = (buffer << 6) | u32::from(v);
        bits += 6;

        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits).to_le_bytes()[0]);
        }
    }

    Some(out)
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct SyncState {
    /// Key: `kind/slug`
    #[serde(default)]
    items: BTreeMap<String, SyncedItem>,
}

#[derive(Debug, Serialize, Deserialize)]
struct SyncedItem {
    remote_checksum: String,
    /// Hash over the directory — empty for MCP servers, they are in `places`.
    #[serde(default)]
    local_hash: String,
    /// MCP servers only: per place (path of a Claude config, or `codex`) our
    /// own hash over the entry as the harness wrote it.
    #[serde(default, rename = "orte", skip_serializing_if = "BTreeMap::is_empty")]
    places: BTreeMap<String, String>,
}

/// An MCP server and how it stands in each place.
struct McpPlan {
    item: ManifestItem,
    definition: mcp_eintraege::Definition,
    places: Vec<McpPlace>,
}

struct McpPlace {
    /// Key in the sync state: path of the config, or `codex`.
    key: String,
    /// `None` for Codex.
    path: Option<PathBuf>,
    present: Option<serde_json::Value>,
    wanted: serde_json::Value,
    situation: Lage,
}

/// What to do with an entry.
#[derive(Debug, PartialEq)]
enum Verdict {
    /// Not here yet.
    New,
    /// The instance has a newer version, nothing was touched locally.
    Updated,
    /// Changed locally, instance unchanged — left alone.
    ChangedLocally,
    /// Both sides have moved.
    Conflict,
    /// Identical.
    Unchanged,
    /// Present locally, the CLI never wrote it, and the content differs.
    Foreign,
    /// Present locally, the CLI never wrote it — but the content is
    /// identical. Taken into the state without writing.
    Adopted,
    /// Not a set of files — never touched.
    NotFiles,
}

/// What `sync` was asked to do.
struct Options {
    apply: bool,
    force: bool,
    prune: bool,
    consented: bool,
    only: Option<String>,
}

/// One planned file entry: what it is, what to do with it, where it goes.
type FilePlan = Vec<(ManifestItem, Verdict, PathBuf)>;

/// The MCP side of a run: what is chosen, what to write, what to remove.
struct McpRun {
    plan: Vec<McpPlan>,
    not_chosen: Vec<ManifestItem>,
    failed: usize,
    surplus: Vec<(String, McpPlaces)>,
    browser: Option<PathBuf>,
}

impl McpRun {
    fn removable(&self) -> usize {
        self.surplus.iter().map(|(_, w)| w.len()).sum()
    }
}

/// The counts the closing report shows.
#[derive(Default)]
struct Tally {
    written: usize,
    skipped: usize,
    failed: usize,
    removed: usize,
}

pub fn run(args: &[String]) -> Result<(), String> {
    let mut options = parse_options(args)?;

    let connection = config::load()?;
    let token = crate::mcp::access_token(&connection)?;

    let manifest = fetch_manifest(&connection, &token)?;
    let mut state = load_state()?;
    let claude = claude_dir()?;

    // ------------------------------------------------------------ plan ----
    let (plan, mcp_candidates) = plan_files(
        &connection,
        &token,
        &manifest,
        &mut state,
        &claude,
        options.only.as_deref(),
    )?;
    let mcp = plan_mcp(&connection, &token, &manifest, &mut state, &mcp_candidates)?;
    let surplus = plan_surplus_files(&manifest, &state, &claude)?;

    // ---------------------------------------------------------- report ----
    report_surplus(&surplus, &mcp, options.prune);
    report(&plan);
    report_mcp(&mcp.plan, &mcp.not_chosen);

    if !confirm_apply(&mut options, &plan, &surplus, &mcp)? {
        println!();
        println!("Nothing written. To apply:  ai-brain-harness sync --apply");
        return Ok(());
    }

    // ----------------------------------------------------------- apply ----
    let mut tally = Tally::default();
    let mut backed_up: BTreeSet<PathBuf> = BTreeSet::new();

    apply_files(&connection, &token, &options, &plan, &mut state, &mut tally)?;
    apply_mcp(&options, &mcp, &mut state, &mut tally, &mut backed_up)?;

    tally.failed += mcp.failed;

    // Removing is the only action that takes something away — so we ask
    // explicitly, and the default is no.
    let mcp_removable = mcp.removable();

    if !options.prune
        && (!surplus.is_empty() || mcp_removable > 0)
        && crate::frage::darf_fragen(options.consented)
    {
        println!();
        options.prune = crate::frage::ja_nein(
            &format!(
                "Remove {} entries that are no longer chosen?",
                surplus.len() + mcp_removable
            ),
            false,
        )?;
    }

    if options.prune {
        prune_files(&surplus, &mut state, &mut tally)?;
        prune_mcp(&mcp, &mut state, &mut tally, &mut backed_up);
    }

    save_state(&state)?;

    print_tally(&tally);

    Ok(())
}

fn parse_options(args: &[String]) -> Result<Options, String> {
    let mut options = Options {
        apply: false,
        force: false,
        prune: false,
        consented: false,
        only: None,
    };

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--apply" => options.apply = true,
            "--force" => options.force = true,
            "--aufraeumen" => options.prune = true,
            // Answered in advance: do not ask, take the safe default. Apply
            // yes — but overwrite nothing and remove nothing; that still
            // needs --force and --prune.
            "--ja" | "--headless" => {
                options.consented = true;
                options.apply = true;
            }
            "--only" => {
                i += 1;
                options.only = Some(
                    args.get(i)
                        .ok_or_else(|| "--only needs a name.".to_string())?
                        .clone(),
                );
            }
            other => return Err(format!("Unknown option: {other}")),
        }
        i += 1;
    }

    Ok(options)
}

/// Plans skills and agents: one verdict per manifest entry. MCP servers are
/// only collected here and planned by `plan_mcp`.
///
/// Entries that are on disk correctly already are taken into the state
/// right away — adopting costs nothing and takes nothing away, so it happens
/// without --apply too; otherwise every run reports the same entries again.
fn plan_files(
    connection: &Connection,
    token: &str,
    manifest: &Manifest,
    state: &mut SyncState,
    claude: &Path,
    only: Option<&str>,
) -> Result<(FilePlan, Vec<ManifestItem>), String> {
    let mut plan: FilePlan = Vec::new();
    // Entries that are on disk correctly already: only record them in the
    // state, do not write.
    let mut adopt: Vec<(String, ItemDetail, PathBuf)> = Vec::new();
    let mut mcp_candidates: Vec<ManifestItem> = Vec::new();

    for item in &manifest.items {
        if let Some(filter) = only {
            if item.slug != filter {
                continue;
            }
        }

        // An entry without a slug has no target — its path would be the
        // parent directory. Skip it instead of failing: one broken record on
        // the instance must not stall every machine.
        if item.slug.trim().is_empty() {
            eprintln!(
                "Skipped: an entry of type {} has no name — add it on the instance.",
                item.kind
            );
            continue;
        }

        // MCP servers are planned further down — first we need to know what
        // this machine chose explicitly.
        if item.kind == "mcp" {
            mcp_candidates.push(item.clone());
            continue;
        }

        let layout = manifest.layout.get(&item.kind);

        // Everything that is not files — today only hooks. Strict on
        // purpose: better to leave out one kind too many than to set up a
        // command nobody asked for.
        if layout.map(|l| l.kind.as_str()) != Some("directory") {
            plan.push((item.clone(), Verdict::NotFiles, PathBuf::new()));
            continue;
        }

        let directory = layout
            .and_then(|l| l.directory.clone())
            .unwrap_or_else(|| format!("{}s", item.kind));

        let target = claude.join(&directory).join(&item.slug);
        let key = format!("{}/{}", item.kind, item.slug);

        let verdict = file_verdict(connection, token, item, state, &key, &target, &mut adopt)?;

        plan.push((item.clone(), verdict, target));
    }

    if !adopt.is_empty() {
        for (key, detail, target) in &adopt {
            state.items.insert(
                key.clone(),
                SyncedItem {
                    remote_checksum: detail.checksum.clone(),
                    local_hash: hash_directory(target)?,
                    places: BTreeMap::new(),
                },
            );
        }

        save_state(state)?;
    }

    Ok((plan, mcp_candidates))
}

/// The verdict for one skill or agent. An entry whose files already match
/// the instance is pushed onto `adopt`.
fn file_verdict(
    connection: &Connection,
    token: &str,
    item: &ManifestItem,
    state: &SyncState,
    key: &str,
    target: &Path,
    adopt: &mut Vec<(String, ItemDetail, PathBuf)>,
) -> Result<Verdict, String> {
    let verdict = match (target.exists(), state.items.get(key)) {
        (false, _) => Verdict::New,
        // Directory present, but the CLI does not know it. Instead of
        // calling it foreign outright, look: on a machine that already has
        // the skills by hand they are usually identical — then there is
        // nothing to do but adopt them.
        //
        // The files themselves are compared, not checksums. That is the
        // only comparison that holds across the language border.
        (true, None) => match fetch_item(connection, token, &item.kind, &item.slug) {
            Ok(detail) => {
                if files_match(target, &detail)? {
                    adopt.push((key.to_string(), detail, target.to_path_buf()));
                    Verdict::Adopted
                } else {
                    Verdict::Foreign
                }
            }
            // If the entry cannot be fetched, that is no reason to abort
            // the whole run. When in doubt: do not touch.
            Err(err) => {
                eprintln!("Could not check {}/{}: {err}", item.kind, item.slug);
                Verdict::Foreign
            }
        },
        (true, Some(known)) => {
            let local_same = hash_directory(target)? == known.local_hash;
            let remote_same = item.checksum == known.remote_checksum;

            match (remote_same, local_same) {
                (true, true) => Verdict::Unchanged,
                (false, true) => Verdict::Updated,
                (true, false) => Verdict::ChangedLocally,
                // By the state both sides have moved — but it is only a
                // conflict if the content really differs. If the entry was
                // written some other way (server-side through the install
                // tool, by hand, by a second tool), only the CLI's
                // bookkeeping is stale; the files are the same.
                //
                // So look first, then judge — otherwise every run reports
                // the same non-conflict and the real ones get lost in it.
                // The fetch costs a request, but only in the rare
                // conflict case.
                (false, false) => match fetch_item(connection, token, &item.kind, &item.slug) {
                    Ok(detail) => {
                        if files_match(target, &detail)? {
                            adopt.push((key.to_string(), detail, target.to_path_buf()));
                            Verdict::Adopted
                        } else {
                            Verdict::Conflict
                        }
                    }
                    // When in doubt, keep the stricter verdict: better
                    // to report a conflict someone looks at than to adopt
                    // unchecked.
                    Err(err) => {
                        eprintln!("Could not check {}/{}: {err}", item.kind, item.slug);
                        Verdict::Conflict
                    }
                },
            }
        }
    };

    Ok(verdict)
}

/// Plans the MCP servers: which are chosen, how each stands in every place,
/// and which once-written ones are no longer chosen.
///
/// The harness asks the instance itself what was chosen explicitly instead
/// of relying on the manifest alone: a server that slipped in through
/// "all" would run on this machine without anyone here asking for it.
fn plan_mcp(
    connection: &Connection,
    token: &str,
    manifest: &Manifest,
    state: &mut SyncState,
    candidates: &[ManifestItem],
) -> Result<McpRun, String> {
    let mcp_known = state.items.keys().any(|k| k.starts_with("mcp/"));
    let mcp_in_manifest = manifest.items.iter().any(|i| i.kind == "mcp");

    let chosen: Option<crate::select::Auswahl> = if mcp_known || mcp_in_manifest {
        match crate::select::ausdruecklich_gewaehlt(connection, token) {
            Ok(list) => Some(list),
            Err(err) => {
                eprintln!("Cannot fetch this machine's choice — MCP servers stay untouched: {err}");
                None
            }
        }
    } else {
        Some(crate::select::Auswahl::leer())
    };

    let browser = mcp_eintraege::browser_finden();
    let claude_configs = mcp_eintraege::claude_konfigurationen(
        &crate::config::heimat()?,
        std::env::var_os("CLAUDE_CONFIG_DIR")
            .map(PathBuf::from)
            .as_deref(),
    );
    let codex_present = mcp_eintraege::codex_vorhanden();

    let mut plan: Vec<McpPlan> = Vec::new();
    let mut not_chosen: Vec<ManifestItem> = Vec::new();
    let mut failed = 0usize;

    for item in candidates {
        // Exact kind: a skill with the same name does not choose the server.
        let explicit = chosen
            .as_ref()
            .is_some_and(|g| g.enthaelt("mcp", &item.slug));

        if !explicit {
            not_chosen.push(item.clone());
            continue;
        }

        let definition =
            match fetch_bundle_raw(connection, token, &item.kind, &item.slug).and_then(|b| {
                mcp_eintraege::definition_lesen(&b).map_err(|e| format!("mcp/{}: {e}", item.slug))
            }) {
                Ok(d) => d,
                Err(err) => {
                    eprintln!("Skipped: {err}");
                    failed += 1;
                    continue;
                }
            };

        let places = mcp_places(
            item,
            &definition,
            state,
            &claude_configs,
            codex_present,
            browser.as_deref(),
        )?;

        plan.push(McpPlan {
            item: item.clone(),
            definition,
            places,
        });
    }

    // As with files: what is there exactly like this already is taken into
    // the state without writing — without --apply too.
    let mut mcp_adopted = false;

    for plan in &plan {
        for place in plan
            .places
            .iter()
            .filter(|o| o.situation == Lage::Uebernommen)
        {
            if let Some(present) = &place.present {
                record_state(state, &plan.item, &place.key, present);
                mcp_adopted = true;
            }
        }
    }

    if mcp_adopted {
        save_state(state)?;
    }

    let surplus = match &chosen {
        Some(chosen) => plan_surplus_mcp(manifest, state, chosen, codex_present)?,
        None => Vec::new(),
    };

    Ok(McpRun {
        plan,
        not_chosen,
        failed,
        surplus,
        browser,
    })
}

/// How one chosen MCP server stands in every Claude config and in Codex.
fn mcp_places(
    item: &ManifestItem,
    definition: &mcp_eintraege::Definition,
    state: &SyncState,
    claude_configs: &[PathBuf],
    codex_present: bool,
    browser: Option<&Path>,
) -> Result<Vec<McpPlace>, String> {
    let key = format!("mcp/{}", item.slug);
    let known = state.items.get(&key);
    let remote_same = known.is_some_and(|b| b.remote_checksum == item.checksum);

    let mut places: Vec<McpPlace> = Vec::new();

    if definition.fuer_claude() {
        let wanted = definition.claude_eintrag(browser);

        for path in claude_configs {
            let place = path.to_string_lossy().to_string();
            let present = mcp_eintraege::claude_lesen(path, &item.slug)?;
            let situation = mcp_eintraege::urteilen(
                present.as_ref(),
                &wanted,
                known.and_then(|b| b.places.get(&place)).map(String::as_str),
                remote_same,
            );

            places.push(McpPlace {
                key: place,
                path: Some(path.clone()),
                present,
                wanted: wanted.clone(),
                situation,
            });
        }
    }

    if definition.fuer_codex() && codex_present {
        let wanted = definition.codex_eintrag(browser);
        let present = mcp_eintraege::codex_lesen(&item.slug)?;
        let situation = mcp_eintraege::urteilen(
            present.as_ref(),
            &wanted,
            known
                .and_then(|b| b.places.get(mcp_eintraege::CODEX))
                .map(String::as_str),
            remote_same,
        );

        places.push(McpPlace {
            key: mcp_eintraege::CODEX.to_string(),
            path: None,
            present,
            wanted,
            situation,
        });
    }

    Ok(places)
}

/// MCP servers no longer chosen: only what the harness wrote itself and
/// what is unchanged since. Without a reliable choice the caller decides
/// nothing here at all.
fn plan_surplus_mcp(
    manifest: &Manifest,
    state: &SyncState,
    chosen: &crate::select::Auswahl,
    codex_present: bool,
) -> Result<Vec<(String, McpPlaces)>, String> {
    let mut surplus: Vec<(String, McpPlaces)> = Vec::new();

    let active: BTreeSet<String> = manifest
        .items
        .iter()
        .filter(|i| i.kind == "mcp" && chosen.enthaelt("mcp", &i.slug))
        .map(|i| format!("mcp/{}", i.slug))
        .collect();

    for (key, known) in state.items.iter().filter(|(k, _)| k.starts_with("mcp/")) {
        if active.contains(key) {
            continue;
        }

        let slug = &key["mcp/".len()..];
        let mut removable: McpPlaces = Vec::new();

        for (place, hash) in &known.places {
            let (present, path) = if place == mcp_eintraege::CODEX {
                if !codex_present {
                    continue;
                }
                (mcp_eintraege::codex_lesen(slug)?, None)
            } else {
                let path = PathBuf::from(place);
                (mcp_eintraege::claude_lesen(&path, slug)?, Some(path))
            };

            if present.is_none() {
                continue;
            }

            if mcp_eintraege::entfernbar(present.as_ref(), hash) {
                removable.push((place.clone(), path));
            } else {
                println!();
                println!("No longer chosen, but changed here — stays: {key} in {place}");
            }
        }

        surplus.push((key.clone(), removable));
    }

    Ok(surplus)
}

/// What the CLI once wrote but is no longer in the manifest: deselected
/// or gone from the repository.
///
/// Removed is ONLY what it created itself AND what is unchanged since. Own
/// builds, changed versions and anything it never wrote stay — with
/// --prune too. A sync that can delete other people's work is no longer a
/// sync.
fn plan_surplus_files(
    manifest: &Manifest,
    state: &SyncState,
    claude: &Path,
) -> Result<Vec<(String, PathBuf)>, String> {
    let in_manifest: std::collections::BTreeSet<String> = manifest
        .items
        .iter()
        .map(|i| format!("{}/{}", i.kind, i.slug))
        .collect();

    let mut surplus: Vec<(String, PathBuf)> = Vec::new();

    for (key, known) in &state.items {
        if in_manifest.contains(key) || key.starts_with("mcp/") {
            continue;
        }

        let Some((kind, slug)) = key.split_once('/') else {
            continue;
        };

        let item_dir = claude
            .join(if kind == "agent" { "agents" } else { "skills" })
            .join(slug);

        if !item_dir.exists() {
            continue;
        }

        if hash_directory(&item_dir)? == known.local_hash {
            surplus.push((key.clone(), item_dir));
        } else {
            println!();
            println!("No longer chosen, but changed here — stays: {key}");
        }
    }

    Ok(surplus)
}

fn report_surplus(surplus: &[(String, PathBuf)], mcp: &McpRun, prune: bool) {
    if !surplus.is_empty() {
        println!();
        println!("No longer chosen ({})", surplus.len());

        if !prune {
            println!("  stays — remove with --prune");
        }

        for (key, _) in surplus.iter().take(20) {
            println!("  - {key}");
        }
    }

    let mcp_removable = mcp.removable();

    if mcp_removable > 0 {
        println!();
        println!("MCP servers no longer chosen ({mcp_removable} entry/entries)");

        if !prune {
            println!("  stays registered — unregister with --prune");
        }

        for (key, removable) in &mcp.surplus {
            for (place, _) in removable {
                println!("  - {key} in {place}");
            }
        }
    }
}

/// Whether to write. An explicit --apply answers the question already; we
/// only ask when someone is there to answer.
fn confirm_apply(
    options: &mut Options,
    plan: &FilePlan,
    surplus: &[(String, PathBuf)],
    mcp: &McpRun,
) -> Result<bool, String> {
    if !options.apply && crate::frage::darf_fragen(options.consented) {
        let has_work = plan.iter().any(|(_, v, _)| {
            matches!(
                v,
                Verdict::New | Verdict::Updated | Verdict::Conflict | Verdict::Foreign
            )
        }) || !surplus.is_empty()
            || mcp.removable() > 0
            || mcp.plan.iter().any(|p| {
                p.places.iter().any(|o| {
                    matches!(
                        o.situation,
                        Lage::Neu | Lage::Aktualisiert | Lage::Konflikt | Lage::Fremd
                    )
                })
            });

        if has_work {
            println!();
            options.apply = crate::frage::ja_nein("Apply?", false)?;
        }
    }

    Ok(options.apply)
}

/// Writes skills and agents.
fn apply_files(
    connection: &Connection,
    token: &str,
    options: &Options,
    plan: &FilePlan,
    state: &mut SyncState,
    tally: &mut Tally,
) -> Result<(), String> {
    for (item, verdict, target) in plan {
        let disputed = matches!(verdict, Verdict::Conflict | Verdict::Foreign);
        let undisputed = matches!(verdict, Verdict::New | Verdict::Updated);

        if !disputed && !undisputed {
            continue;
        }

        // Disputed, no --force, and nobody to ask: leave it. When in doubt,
        // touch nothing — that default does no harm.
        if disputed && !options.force && !crate::frage::darf_fragen(options.consented) {
            tally.skipped += 1;
            continue;
        }

        let detail = match fetch_item(connection, token, &item.kind, &item.slug) {
            Ok(detail) => detail,
            // One entry that cannot be fetched must not block the other 160.
            // That happened: skill/kami answered with 500 and the run ended
            // halfway.
            Err(err) => {
                eprintln!("Skipped: {err}");
                tally.failed += 1;
                continue;
            }
        };

        // Decide per entry instead of a blanket --force: whoever sets --force
        // to get rid of one entry overwrites all the others with it.
        if disputed && !options.force && !decide(item, verdict, target, &detail)? {
            tally.skipped += 1;
            continue;
        }

        // Back up the local version before overwriting. A decision that can
        // be undone is never the wrong one.
        //
        // The backup is deliberately NOT next to the original: Claude Code
        // scans ~/.claude/skills/ and loaded a `pm-task.lokal` placed there as
        // a second skill of the same name. A backup that confuses the system
        // is no backup.
        if target.exists() && matches!(verdict, Verdict::Conflict | Verdict::Foreign) {
            let backup = backup_dir()?.join(&item.kind).join(&item.slug);

            if backup.exists() {
                fs::remove_dir_all(&backup).ok();
            }

            copy_directory(target, &backup)?;
            println!("  Local version backed up: {}", backup.display());
        }

        write_item(target, &detail)?;

        state.items.insert(
            format!("{}/{}", item.kind, item.slug),
            SyncedItem {
                remote_checksum: detail.checksum.clone(),
                local_hash: hash_directory(target)?,
                places: BTreeMap::new(),
            },
        );

        tally.written += 1;
    }

    Ok(())
}

/// Registers MCP servers: decide per place, but ask only ONCE per server —
/// three Claude accounts should not raise the same question three times.
fn apply_mcp(
    options: &Options,
    mcp: &McpRun,
    state: &mut SyncState,
    tally: &mut Tally,
    backed_up: &mut BTreeSet<PathBuf>,
) -> Result<(), String> {
    for plan in &mcp.plan {
        let disputed: Vec<&McpPlace> = plan
            .places
            .iter()
            .filter(|o| matches!(o.situation, Lage::Konflikt | Lage::Fremd))
            .collect();

        let write_disputed = if disputed.is_empty() {
            false
        } else if options.force {
            true
        } else if !crate::frage::darf_fragen(options.consented) {
            false
        } else {
            decide_mcp(plan, &disputed)?
        };

        for place in &plan.places {
            let write = match place.situation {
                Lage::Neu | Lage::Aktualisiert => true,
                Lage::Konflikt | Lage::Fremd => write_disputed,
                _ => false,
            };

            if !write {
                if matches!(place.situation, Lage::Konflikt | Lage::Fremd) {
                    tally.skipped += 1;
                }
                continue;
            }

            let result = if let Some(path) = &place.path {
                mcp_eintraege::claude_schreiben(
                    path,
                    &plan.item.slug,
                    Some(&place.wanted),
                    backed_up,
                )
            } else {
                // Codex has no file we could back up — so the old entry is
                // stored next to the backups.
                if let Some(old) = &place.present {
                    backup_codex_entry(&plan.item.slug, old)?;
                }
                mcp_eintraege::codex_schreiben(
                    &plan.item.slug,
                    &plan.definition,
                    mcp.browser.as_deref(),
                )
            };

            match result {
                Ok(()) => {
                    // Read back instead of assuming: Codex stores the entry
                    // itself, and only what is really there is a valid
                    // reference value.
                    let actual = match &place.path {
                        Some(path) => mcp_eintraege::claude_lesen(path, &plan.item.slug)?,
                        None => mcp_eintraege::codex_lesen(&plan.item.slug)?,
                    };

                    record_state(
                        state,
                        &plan.item,
                        &place.key,
                        actual.as_ref().unwrap_or(&place.wanted),
                    );
                    tally.written += 1;
                }
                Err(err) => {
                    eprintln!("Skipped: mcp/{} in {}: {err}", plan.item.slug, place.key);
                    tally.failed += 1;
                }
            }
        }
    }

    Ok(())
}

/// Removes skills and agents that are no longer chosen.
fn prune_files(
    surplus: &[(String, PathBuf)],
    state: &mut SyncState,
    tally: &mut Tally,
) -> Result<(), String> {
    for (key, item_dir) in surplus {
        fs::remove_dir_all(item_dir)
            .map_err(|e| format!("cannot remove {}: {e}", item_dir.display()))?;

        state.items.remove(key);
        tally.removed += 1;
    }

    Ok(())
}

/// Unregisters MCP servers that are no longer chosen.
fn prune_mcp(
    mcp: &McpRun,
    state: &mut SyncState,
    tally: &mut Tally,
    backed_up: &mut BTreeSet<PathBuf>,
) {
    for (key, removable) in &mcp.surplus {
        let slug = &key["mcp/".len()..];
        let mut all_removed = true;

        for (place, path) in removable {
            let result = match path {
                Some(path) => mcp_eintraege::claude_schreiben(path, slug, None, backed_up),
                None => mcp_eintraege::codex_entfernen(slug),
            };

            match result {
                Ok(()) => {
                    if let Some(known) = state.items.get_mut(key) {
                        known.places.remove(place);
                    }
                    tally.removed += 1;
                }
                Err(err) => {
                    eprintln!("cannot unregister {key} in {place}: {err}");
                    all_removed = false;
                }
            }
        }

        // What was changed here stays in the state — otherwise the next
        // run sees it as foreign, although the harness once wrote it.
        let empty = state.items.get(key).is_none_or(|b| b.places.is_empty());

        if all_removed && empty {
            state.items.remove(key);
        }
    }
}

fn print_tally(tally: &Tally) {
    println!();
    println!("{} written.", tally.written);

    if tally.removed > 0 {
        println!("{} removed.", tally.removed);
    }

    if tally.failed > 0 {
        println!(
            "{} could not be fetched — see the messages above.",
            tally.failed
        );
    }

    if tally.skipped > 0 {
        println!(
            "{} skipped, because they were changed here. At a terminal you are asked \
             for each entry; --force overwrites them all. The local version is backed up \
             first.",
            tally.skipped
        );
    }
}

/// What to do with a disputed entry — asked one by one.
///
/// `--force` applies to the whole run: whoever wanted to get rid of one entry
/// would overwrite all the others with it. So the default is "keep" — the
/// answer that breaks nothing.
fn decide(
    item: &ManifestItem,
    verdict: &Verdict,
    target: &Path,
    detail: &ItemDetail,
) -> Result<bool, String> {
    let situation = match verdict {
        Verdict::Conflict => "changed here AND on the instance",
        _ => "is here, but did not come from ai-brain-harness",
    };

    println!();
    println!("{} {} — {situation}", item.kind, item.slug);

    loop {
        match crate::frage::auswahl(
            "What to do with it?",
            &[
                ('k', "keep — the local version stays"),
                (
                    'o',
                    "overwrite — the instance's version wins (the local one is backed up)",
                ),
                ('d', "show the difference"),
            ],
            'k',
        )? {
            'k' => return Ok(false),
            'o' => return Ok(true),
            _ => show_difference(target, detail)?,
        }
    }
}

/// Shows how the local version differs from the instance's.
///
/// Deliberately not a full diff: files are compared one by one, and for text
/// files differing lines are set side by side by line number. That answers
/// the question before the decision — "is this my change or something
/// foreign?" — without a diff engine whose output nobody can check.
fn show_difference(target: &Path, detail: &ItemDetail) -> Result<(), String> {
    println!();

    let mut differing = 0usize;
    let mut known: BTreeSet<String> = BTreeSet::new();

    for file in &detail.files {
        known.insert(file.path.clone());

        let here = target.join(&file.path);
        let there = file.bytes()?;

        if !here.exists() {
            println!("  only on the instance: {}", file.path);
            differing += 1;
            continue;
        }

        let local = fs::read(&here).map_err(|e| format!("cannot read {}: {e}", here.display()))?;

        if local == there {
            continue;
        }

        differing += 1;
        println!("  different: {}", file.path);

        // Do not dump binary files on screen — the size says more here.
        match (String::from_utf8(local.clone()), String::from_utf8(there)) {
            (Ok(a), Ok(b)) => compare_lines(&a, &b),
            _ => println!("      (not a text file, {} bytes here)", local.len()),
        }
    }

    // What is only here is often the real reason for the conflict.
    let mut local_files: Vec<(String, Vec<u8>)> = Vec::new();
    if target.exists() {
        collect_files(target, target, &mut local_files)?;
    }

    for (path, _) in local_files {
        if !known.contains(&path) {
            println!("  only here: {path}");
            differing += 1;
        }
    }

    if differing == 0 {
        println!("  No difference in the files.");
    }

    println!();

    Ok(())
}

fn compare_lines(here: &str, there: &str) {
    let a: Vec<&str> = here.lines().collect();
    let b: Vec<&str> = there.lines().collect();

    let mut shown = 0usize;

    for i in 0..a.len().max(b.len()) {
        let x = a.get(i).copied().unwrap_or("");
        let y = b.get(i).copied().unwrap_or("");

        if x == y {
            continue;
        }

        if shown == 0 {
            println!("      differing lines  (- here  /  + instance):");
        }

        println!("      {:>5} - {}", i + 1, shorten(x));
        println!("      {:>5} + {}", i + 1, shorten(y));

        shown += 1;

        if shown >= 8 {
            println!("      … more not shown");
            break;
        }
    }

    // If something was inserted above, everything after it shifts and shows
    // as differing. The line counts make that visible instead of leaving a
    // wrong impression.
    println!(
        "      lines in total: here {}, instance {}",
        a.len(),
        b.len()
    );
}

fn shorten(line: &str) -> String {
    let trimmed = line.trim_end();

    if trimmed.chars().count() <= 96 {
        return trimmed.to_string();
    }

    format!("{}…", trimmed.chars().take(96).collect::<String>())
}

/// Records for a place how the entry stands there now.
fn record_state(
    state: &mut SyncState,
    item: &ManifestItem,
    place: &str,
    value: &serde_json::Value,
) {
    let entry = state
        .items
        .entry(format!("mcp/{}", item.slug))
        .or_insert_with(|| SyncedItem {
            remote_checksum: item.checksum.clone(),
            local_hash: String::new(),
            places: BTreeMap::new(),
        });

    entry.remote_checksum.clone_from(&item.checksum);
    entry
        .places
        .insert(place.to_string(), mcp_eintraege::eintrag_hash(value));
}

/// Puts a Codex entry that is about to be replaced into the backups.
fn backup_codex_entry(slug: &str, value: &serde_json::Value) -> Result<(), String> {
    let target = backup_dir()?.join("mcp").join(format!("{slug}-codex.json"));

    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }

    let json = serde_json::to_string_pretty(value).unwrap_or_default();
    fs::write(&target, json).map_err(|e| format!("cannot write {}: {e}", target.display()))?;
    println!("  Previous Codex entry backed up: {}", target.display());

    Ok(())
}

/// What to do with a disputed MCP server — once per server.
fn decide_mcp(plan: &McpPlan, disputed: &[&McpPlace]) -> Result<bool, String> {
    println!();
    println!(
        "mcp {} — differs in {} place(s) from what the instance intends",
        plan.item.slug,
        disputed.len()
    );

    loop {
        match crate::frage::auswahl(
            "What to do with it?",
            &[
                ('k', "keep — the local entries stay"),
                (
                    'o',
                    "overwrite — the instance's version wins (backed up first)",
                ),
                ('d', "show the difference"),
            ],
            'k',
        )? {
            'k' => return Ok(false),
            'o' => return Ok(true),
            _ => {
                for place in disputed {
                    println!();
                    println!("  {}", place.key);
                    println!(
                        "    here     : {}",
                        place
                            .present
                            .as_ref()
                            .map_or_else(|| "—".to_string(), std::string::ToString::to_string)
                    );
                    println!("    instance : {}", place.wanted);
                }
                println!();
            }
        }
    }
}

fn report_mcp(plan: &[McpPlan], not_chosen: &[ManifestItem]) {
    let rows: Vec<(String, &str)> = plan
        .iter()
        .flat_map(|p| {
            p.places
                .iter()
                .filter(|o| o.situation != Lage::Unveraendert)
                .map(move |o| {
                    let situation = match o.situation {
                        Lage::Neu => "new",
                        Lage::Aktualisiert => "updated",
                        Lage::LokalGeaendert => "changed here — stays",
                        Lage::Konflikt => "conflict — not touched without --force",
                        Lage::Fremd => {
                            "foreign entry with the same name — not touched without --force"
                        }
                        Lage::Uebernommen => "was right already",
                        Lage::Unveraendert => "unchanged",
                    };
                    (format!("{} in {}", p.item.slug, o.key), situation)
                })
        })
        .collect();

    if !rows.is_empty() {
        println!();
        println!("MCP servers ({})", rows.len());

        for (location, situation) in &rows {
            println!("  - {location}: {situation}");
        }
    }

    let unchanged: usize = plan
        .iter()
        .map(|p| {
            p.places
                .iter()
                .filter(|o| o.situation == Lage::Unveraendert)
                .count()
        })
        .sum();

    if unchanged > 0 {
        println!();
        println!("MCP servers unchanged: {unchanged} entry/entries");
    }

    if !not_chosen.is_empty() {
        println!();
        println!("MCP servers not chosen one by one ({})", not_chosen.len());
        println!("  not registered — MCP servers only through `select`, never through \"all\"");

        for item in not_chosen.iter().take(20) {
            println!("  - {}", item.name);
        }
    }
}

fn report(plan: &[(ManifestItem, Verdict, PathBuf)]) {
    let show = |verdict: &Verdict, title: &str, hint: &str| {
        let matches: Vec<&(ManifestItem, Verdict, PathBuf)> =
            plan.iter().filter(|(_, v, _)| v == verdict).collect();

        if matches.is_empty() {
            return;
        }

        println!();
        println!("{title} ({})", matches.len());

        if !hint.is_empty() {
            println!("  {hint}");
        }

        for (item, _, _) in matches.iter().take(20) {
            println!("  - {} {}", item.kind, item.name);
        }

        if matches.len() > 20 {
            println!("  … and {} more", matches.len() - 20);
        }
    };

    show(&Verdict::New, "New", "");
    show(&Verdict::Updated, "Updated", "");
    show(
        &Verdict::Conflict,
        "Conflict",
        "changed here AND there — not touched without --force",
    );
    show(
        &Verdict::Adopted,
        "Was right here already",
        "same content — known from now on, nothing written",
    );
    show(
        &Verdict::Foreign,
        "Is here in another version",
        "not touched without --force",
    );
    show(
        &Verdict::ChangedLocally,
        "Changed locally",
        "stays as it is, the instance has not moved",
    );
    show(
        &Verdict::NotFiles,
        "Cannot be stored as a file",
        "hooks are commands in settings.json — the CLI does not set them up itself",
    );

    let unchanged = plan
        .iter()
        .filter(|(_, v, _)| *v == Verdict::Unchanged)
        .count();

    if unchanged > 0 {
        println!();
        println!("Unchanged: {unchanged}");
    }
}

/// Fetches an entry over MCP.
///
/// **This is the only way** — see `fetch_manifest`. There is no REST fallback
/// to `GET /api/v1/repository/items/{kind}/{slug}` any more.
fn fetch_item(
    connection: &Connection,
    token: &str,
    kind: &str,
    slug: &str,
) -> Result<ItemDetail, String> {
    let value = fetch_bundle_raw(connection, token, kind, slug)?;

    serde_json::from_value(value).map_err(|e| format!("{kind}/{slug} cannot be read: {e}"))
}

/// The bundle of an entry, uninterpreted — MCP servers read it differently
/// from sets of files.
fn fetch_bundle_raw(
    connection: &Connection,
    token: &str,
    kind: &str,
    slug: &str,
) -> Result<serde_json::Value, String> {
    let value = crate::mcp::call_tool(
        connection,
        token,
        "get-repository-bundle-tool",
        serde_json::json!({ "type": kind, "slug": slug }),
    )?;

    // A missing entry comes as a finding, not as an error — the run should
    // not abort on it but skip it.
    if let Some(error_text) = value.get("error").and_then(|e| e.as_str()) {
        return Err(format!("{kind}/{slug}: {error_text}"));
    }

    Ok(value)
}

/// Fetches the manifest over MCP.
///
/// **This is the only way.** There used to be a fallback to
/// `GET /api/v1/repository/manifest` for instances that did not know the MCP
/// sync yet. It did harm: while the instance's Octane workers ran mixed
/// versions, the MCP call failed at times, the sync silently fell back to
/// REST — and the traffic on the old route made it look as if someone still
/// needed it. A fallback that hides an outage prolongs it.
///
/// If MCP fails, the run should fail and say so.
fn fetch_manifest(connection: &Connection, token: &str) -> Result<Manifest, String> {
    let value = crate::mcp::call_tool(
        connection,
        token,
        "get-repository-manifest-tool",
        serde_json::json!({}),
    )?;

    serde_json::from_value(value).map_err(|e| format!("The manifest from MCP cannot be read: {e}"))
}

fn write_item(target: &Path, detail: &ItemDetail) -> Result<(), String> {
    for file in &detail.files {
        // Paths from the instance end up in the file system. A `..` in them
        // would write outside the target directory — not a theory, but the
        // classic way to overwrite other files through a sync.
        if file.path.contains("..") || file.path.starts_with('/') {
            return Err(format!("Suspicious path refused: {}", file.path));
        }

        let full = target.join(&file.path);

        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        }

        fs::write(&full, file.bytes()?)
            .map_err(|e| format!("cannot write {}: {e}", full.display()))?;
    }

    Ok(())
}

fn copy_directory(from: &Path, to: &Path) -> Result<(), String> {
    fs::create_dir_all(to).map_err(|e| format!("cannot create {}: {e}", to.display()))?;

    for entry in fs::read_dir(from).map_err(|e| format!("cannot read {}: {e}", from.display()))? {
        let entry = entry.map_err(|e| format!("cannot read an entry: {e}"))?;
        let target = to.join(entry.file_name());

        if entry.path().is_dir() {
            copy_directory(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), &target)
                .map_err(|e| format!("cannot copy {}: {e}", entry.path().display()))?;
        }
    }

    Ok(())
}

/// Does what is on disk match the instance's entry?
///
/// The instance's files are compared. Extra local files (`.DS_Store`, notes,
/// whatever) do NOT make the entry different — otherwise they would be why
/// every second machine reports a conflict nobody caused.
fn files_match(target: &Path, detail: &ItemDetail) -> Result<bool, String> {
    for file in &detail.files {
        let full = target.join(&file.path);

        if !full.exists() {
            return Ok(false);
        }

        let present =
            fs::read(&full).map_err(|e| format!("cannot read {}: {e}", full.display()))?;

        if present != file.bytes()? {
            return Ok(false);
        }
    }

    Ok(true)
}

/// Hash over all files of a directory — paths included, sorted.
///
/// Only ever compared with itself, never with the server side.
fn hash_directory(dir: &Path) -> Result<String, String> {
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    collect_files(dir, dir, &mut files)?;
    files.sort_by(|a, b| a.0.cmp(&b.0));

    let mut hasher = Sha256::new();

    for (path, content) in files {
        hasher.update(path.as_bytes());
        hasher.update([0u8]);
        hasher.update(&content);
        hasher.update([0u8]);
    }

    Ok(format!("{:x}", hasher.finalize()))
}

fn collect_files(root: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) -> Result<(), String> {
    if !dir.exists() {
        return Ok(());
    }

    for entry in fs::read_dir(dir).map_err(|e| format!("cannot read {}: {e}", dir.display()))? {
        let entry = entry.map_err(|e| format!("cannot read an entry: {e}"))?;
        let path = entry.path();

        if path.is_dir() {
            collect_files(root, &path, out)?;
            continue;
        }

        let relative = path
            .strip_prefix(root)
            .map_err(|_| "path outside the directory".to_string())?
            .to_string_lossy()
            .to_string();

        let content =
            fs::read(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;

        out.push((relative, content));
    }

    Ok(())
}

fn claude_dir() -> Result<PathBuf, String> {
    // Claude Code puts its `.claude` in the home directory on Windows too —
    // not in %APPDATA%. Hence `heimat()` here and not `config_dir()`.
    Ok(crate::config::heimat()?.join(".claude"))
}

/// Where overwritten local versions go.
///
/// Outside ~/.claude/, so Claude Code does not load them as skills.
fn backup_dir() -> Result<PathBuf, String> {
    Ok(config::config_dir()?.join("gesicherte-fassungen"))
}

fn state_path() -> Result<PathBuf, String> {
    Ok(config::config_dir()?.join("sync-state.json"))
}

fn load_state() -> Result<SyncState, String> {
    let path = state_path()?;

    if !path.exists() {
        return Ok(SyncState::default());
    }

    let raw =
        fs::read_to_string(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;

    serde_json::from_str(&raw).map_err(|e| format!("{} is damaged: {e}", path.display()))
}

fn save_state(state: &SyncState) -> Result<(), String> {
    let path = state_path()?;

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }

    let json =
        serde_json::to_string_pretty(state).map_err(|e| format!("cannot write the state: {e}"))?;

    fs::write(&path, json).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

// -------------------------------------------------------------- publish ----

/// Hands a locally built entry to the repository.
///
/// Deliberately a command of its own and not a side effect of `sync`: a skill
/// someone built for themselves — with notes, paths or access details in it —
/// would otherwise end up unasked in a store everyone can read.
pub fn publish(args: &[String]) -> Result<(), String> {
    let mut name: Option<String> = None;
    let mut reason: Option<String> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--grund" => {
                i += 1;
                reason = Some(
                    args.get(i)
                        .ok_or_else(|| "--reason needs a text.".to_string())?
                        .clone(),
                );
            }
            other if other.starts_with("--") => return Err(format!("Unknown option: {other}")),
            other => name = Some(other.to_string()),
        }
        i += 1;
    }

    let name = name
        .ok_or_else(|| "Which entry? Example:\n  ai-brain-harness publish my-skill".to_string())?;

    let connection = config::load()?;
    let claude = claude_dir()?;

    // Search instead of making the user say: they type the name, not the kind.
    let (kind, item_dir, main_name) = if claude.join("skills").join(&name).exists() {
        ("skill", claude.join("skills").join(&name), "SKILL.md")
    } else if claude.join("agents").join(&name).exists() {
        ("agent", claude.join("agents").join(&name), "AGENTS.md")
    } else {
        return Err(format!(
            "\"{name}\" is neither in ~/.claude/skills/ nor in ~/.claude/agents/."
        ));
    };

    let main_file = item_dir.join(main_name);

    let content = fs::read_to_string(&main_file)
        .map_err(|e| format!("cannot read {}: {e}", main_file.display()))?;

    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    collect_files(&item_dir, &item_dir, &mut files)?;
    files.sort_by(|a, b| a.0.cmp(&b.0));

    let mut attachments = Vec::new();
    let mut skipped = Vec::new();

    for (path, raw) in &files {
        if path == main_name {
            continue;
        }

        // This path leaves binary files out on purpose: the endpoint takes
        // text, and silently uploading something broken would be worse than
        // reporting it.
        match String::from_utf8(raw.clone()) {
            Ok(text) => attachments.push(serde_json::json!({ "path": path, "content": text })),
            Err(_) => skipped.push(path.clone()),
        }
    }

    let token = crate::mcp::access_token(&connection)?;

    // `sync-repository-item-tool`: upsert by (type, slug), attachments are
    // replaced, the reason goes into the version history.
    let response = crate::mcp::call_tool(
        &connection,
        &token,
        "sync-repository-item-tool",
        serde_json::json!({
            "type": kind,
            "slug": name,
            "name": name,
            "content": content,
            "files": attachments,
            "change_reason": reason.unwrap_or_else(|| format!("Returned from machine {}", connection.device_name)),
        }),
    )?;

    let status = response
        .get("status")
        .and_then(|v| v.as_str())
        .unwrap_or("transferred");

    println!("{name} ({kind}) — {status}.");
    println!("  {} file(s) transferred", attachments.len() + 1);

    if !skipped.is_empty() {
        println!();
        println!("Not transferred, because they are not text files:");

        for path in &skipped {
            println!("  - {path}");
        }
    }

    println!();
    println!(
        "Visible in the repository at {}/command-center/repository",
        connection.base_url
    );

    Ok(())
}
