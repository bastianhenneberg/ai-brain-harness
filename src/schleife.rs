//! The harness' own agent loop.
//!
//! **Why at all.** Until here the harness rents other loops: `claude` and
//! `codex`. That means it can only do what they can, and whoever wants to use
//! it first has to install a competitor's command line. For `OpenRouter`,
//! Ollama and anything OpenAI-compatible there is no rented path at all.
//!
//! **What it is NOT, on purpose.** No replacement for `claude`. Compaction,
//! subagents, hooks and plan mode stay there, and `--durchreichen` stays the
//! way to them. This loop is the way to everything else.
//!
//! ## The flow
//!
//! ```text
//! question + tool list  ->  provider
//!                              |
//!          text without call   |  calls
//!                   (done) <---+---> run them, append results, again
//! ```
//!
//! ## What was measured
//!
//! | Finding | Consequence in the code |
//! |---|---|
//! | `llama3.1:8b` calls tools, `qwen2.5:14b` does not, on the same Ollama | `Werkzeugfaehig` is a property of the **provider entry**, with three values |
//! | `llama3.1:8b` made up `{"Laufzeit":"true"}` for a schema **without** fields | [`filter_arguments`] drops unknown fields, visibly |
//! | The OpenAI path sends arguments as a string, the native path as an object | `anbieter::read_arguments` accepts both |

use crate::anbieter::{self, Anbieter, Griff, Nachricht, Werkzeugfaehig};
use crate::rechner::{self, Hoheit};

/// Most model turns in one run.
///
/// A loop without a limit is a loop that burns money when it goes wrong: if
/// the model calls the same tool again and again, it runs until a human stops
/// it, and an unattended run has no human.
const MAX_TURNS: usize = 25;
const _: () = assert!(MAX_TURNS > 1 && MAX_TURNS <= 100);

/// Where a tool comes from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    /// From AI Brain, over HTTP.
    AiBrain,
    /// From this machine, in the same process.
    Machine,
}

/// What is offered to the model, and who runs it.
pub struct Catalog {
    pub tools: Vec<serde_json::Value>,
    origin: std::collections::BTreeMap<String, Source>,
}

impl Catalog {
    pub fn source(&self, name: &str) -> Option<Source> {
        self.origin.get(name).copied()
    }

    /// (from AI Brain, from this machine)
    pub fn counts(&self) -> (usize, usize) {
        let machine = self
            .origin
            .values()
            .filter(|q| **q == Source::Machine)
            .count();

        (self.origin.len() - machine, machine)
    }
}

/// Builds the catalog from both sources.
///
/// The order is deliberate: the machine **last**. Should AI Brain ever carry a
/// tool with the same name, the nearer one wins, and a `rechner-befehl` that
/// secretly goes over HTTP would be the nastier surprise.
pub fn catalog(rights: Hoheit, with_ai_brain: bool) -> Result<Catalog, String> {
    let mut tools: Vec<serde_json::Value> = Vec::new();
    let mut origin = std::collections::BTreeMap::new();

    if with_ai_brain {
        let connection = crate::config::load()?;
        let token = crate::mcp::access_token(&connection)?;

        for w in crate::mcp::tools_list(&connection, &token)? {
            if let Some(name) = w.get("name").and_then(|n| n.as_str()) {
                origin.insert(name.to_string(), Source::AiBrain);
                tools.push(w);
            }
        }
    }

    for w in rechner::liste(rights) {
        if let Some(name) = w.get("name").and_then(|n| n.as_str()) {
            let name = name.to_string();

            if origin.insert(name.clone(), Source::Machine) == Some(Source::AiBrain) {
                tools.retain(|v| v.get("name").and_then(|n| n.as_str()) != Some(&name));
            }

            tools.push(w);
        }
    }

    Ok(Catalog { tools, origin })
}

/// Drops arguments that do not appear in the schema.
///
/// **Why this is not cosmetic.** Measured: for a tool with an **empty** schema,
/// `llama3.1:8b` sent the arguments `{"Laufzeit":"true"}`, made up entirely.
/// Passed through, something like that hits server-side validation, and the
/// message then reads "invalid argument", as if the harness had built
/// something wrong.
///
/// Dropped fields are **named**, not swallowed silently: a model that keeps
/// making up fields is a finding about the model.
pub fn filter_arguments(
    schema: &serde_json::Value,
    arguments: &serde_json::Value,
) -> (serde_json::Value, Vec<String>) {
    let Some(given) = arguments.as_object() else {
        return (serde_json::json!({}), Vec::new());
    };

    // No `properties` in the schema does not mean "no fields allowed" but "the
    // schema says nothing about it". Then nothing is filtered: otherwise a
    // tersely described tool would drop every correct argument.
    let Some(allowed) = schema.get("properties").and_then(|p| p.as_object()) else {
        return (arguments.clone(), Vec::new());
    };

    let mut kept = serde_json::Map::new();
    let mut dropped = Vec::new();

    for (key, value) in given {
        if allowed.contains_key(key) {
            kept.insert(key.clone(), value.clone());
        } else {
            dropped.push(key.clone());
        }
    }

    (serde_json::Value::Object(kept), dropped)
}

fn schema_of(catalog: &Catalog, name: &str) -> serde_json::Value {
    catalog
        .tools
        .iter()
        .find(|w| w.get("name").and_then(|n| n.as_str()) == Some(name))
        .and_then(|w| w.get("inputSchema").cloned())
        .unwrap_or_else(|| serde_json::json!({}))
}

/// Runs one tool call and returns the text for the model, and whether it failed.
fn run_tool_call(catalog: &Catalog, call: &Griff) -> (String, bool) {
    let Some(source) = catalog.source(&call.name) else {
        return (
            format!(
                "There is no tool named '{}'. Offered are: {}",
                call.name,
                catalog
                    .origin
                    .keys()
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            true,
        );
    };

    let schema = schema_of(catalog, &call.name);
    let (arguments, dropped) = filter_arguments(&schema, &call.argumente);

    if !dropped.is_empty() {
        eprintln!(
            "   ⚠ '{}' got made-up arguments, dropped: {}",
            call.name,
            dropped.join(", ")
        );
    }

    let result = match source {
        Source::Machine => rechner::fuer_maske(&call.name, &arguments),
        Source::AiBrain => crate::config::load().and_then(|connection| {
            let token = crate::mcp::access_token(&connection)?;
            crate::mcp::call_tool_text(&connection, &token, &call.name, arguments)
        }),
    };

    match result {
        Ok(text) => (text, false),
        Err(reason) => (reason, true),
    }
}

/// Runs one turn at the provider.
fn turn(
    provider: &Anbieter,
    history: &[Nachricht],
    tools: &[serde_json::Value],
    system_prompt: &str,
) -> Result<anbieter::Antwort, String> {
    let payload = anbieter::nutzlast(provider, history, tools, system_prompt);
    let address = anbieter::adresse(provider);

    // A model may compute for a long time, but not forever: without a timeout
    // the run hung on a connection that never answers.
    let mut request = ureq::post(&address).timeout(std::time::Duration::from_secs(600));

    for (header, value) in anbieter::kopfzeilen(provider)? {
        request = request.set(&header, &value);
    }

    let response = request
        .send_string(&payload.to_string())
        .map_err(|e| match e {
            ureq::Error::Status(code, resp) => {
                let body = resp.into_string().unwrap_or_default();
                format!(
                    "{} answers with HTTP {code}: {}",
                    provider.name,
                    body.trim()
                )
            }
            other @ ureq::Error::Transport(_) => {
                format!("{} cannot be reached: {other}", provider.name)
            }
        })?;

    let text = response
        .into_string()
        .map_err(|e| format!("cannot read the answer from {}: {e}", provider.name))?;

    let raw: serde_json::Value = serde_json::from_str(&text).map_err(|e| {
        format!(
            "the answer from {} is not JSON: {e} — {text}",
            provider.name
        )
    })?;

    anbieter::antwort_lesen(provider.form, &raw)
}

const SYSTEM_PROMPT: &str =
    "Du bist der Harness von AI Brain und laeufst auf dem Rechner des Nutzers. \
Du hast Werkzeuge fuer diesen Rechner (Praefix 'rechner-') und fuer AI Brain. \
Antworte auf Deutsch, knapp und sachlich. \
Wenn du etwas nachsehen kannst, sieh nach statt zu vermuten. \
Nenne keine Zahlen, die du nicht aus einem Werkzeug hast.";

/// What a finished run delivered.
pub struct RunResult {
    pub text: String,
    pub turns: usize,
    pub tool_calls: usize,
    /// (in, out)
    pub tokens: (u64, u64),
}

/// The loop.
pub fn run_loop(
    provider: &Anbieter,
    catalog: &Catalog,
    question: &str,
    verbose: bool,
    history: &mut Vec<Nachricht>,
) -> Result<RunResult, String> {
    if provider.werkzeuge == Werkzeugfaehig::Nein && !catalog.tools.is_empty() {
        return Err(format!(
            "Provider '{}' was measured as unable to use tools ({}). A run with tools \
             goes nowhere there. Either another model, or '--no-tools'.",
            provider.name, provider.modell
        ));
    }

    if let Some(window) = provider.kontext {
        let with_question: Vec<Nachricht> = history
            .iter()
            .cloned()
            .chain(std::iter::once(Nachricht::Nutzer(question.to_string())))
            .collect();

        let estimated = anbieter::marken_schaetzen(&anbieter::nutzlast(
            provider,
            &with_question,
            &catalog.tools,
            SYSTEM_PROMPT,
        ));

        if estimated > window {
            let (brain, machine) = catalog.counts();

            return Err(format!(
                "The tool catalogue does not fit into the measured context window of '{}': \
                 about {estimated} tokens for {window} of room ({brain} tools from AI Brain, \
                 {machine} from this machine).\n\n\
                 The server would **silently cut off** the rest — the model would see \
                 half a catalogue and reach for nothing.\n\n\
                 Ways out: '--no-ai-brain' (machine tools only), a provider with a larger \
                 window, or with Ollama raise OLLAMA_CONTEXT_LENGTH on the server \
                 (costs VRAM) and measure again.",
                provider.name
            ));
        }
    }

    history.push(Nachricht::Nutzer(question.to_string()));

    let mut tokens = (0_u64, 0_u64);
    let mut total_calls = 0_usize;

    for nr in 1..=MAX_TURNS {
        let mut answer = turn(provider, history, &catalog.tools, SYSTEM_PROMPT)?;

        if let Some((input, output)) = answer.marken {
            tokens.0 += input;
            tokens.1 += output;
        }

        // No call came in the proper shape, but one is in the text: pick it up
        // instead of throwing the turn away. See `griff_aus_text`: the fault
        // is in the transport, not in the model.
        if answer.griffe.is_empty() {
            if let Some(text) = answer.text.as_deref() {
                let known: Vec<&str> = catalog.origin.keys().map(String::as_str).collect();

                if let Some(rescued) = anbieter::griff_aus_text(text, &known) {
                    if verbose {
                        eprintln!(
                            "   ⚠ Tool call came as text instead of in tool form — picked up."
                        );
                    }

                    answer.griffe.push(rescued);
                    answer.text = None;
                }
            }
        }

        if answer.griffe.is_empty() {
            let text = answer.text.unwrap_or_else(|| {
                "The provider returned neither text nor a tool call.".to_string()
            });

            // The final answer belongs in the history: otherwise it is missing
            // when the session continues, and the model contradicts itself.
            history.push(Nachricht::Modell {
                text: Some(text.clone()),
                griffe: Vec::new(),
            });

            return Ok(RunResult {
                text,
                turns: nr,
                tool_calls: total_calls,
                tokens,
            });
        }

        if verbose {
            if let Some(t) = answer.text.as_deref().filter(|t| !t.trim().is_empty()) {
                println!("{t}");
            }
        }

        history.push(Nachricht::Modell {
            text: answer.text.clone(),
            griffe: answer.griffe.clone(),
        });

        for call in &answer.griffe {
            total_calls += 1;

            if verbose {
                eprintln!("   ⚒ {} {}", call.name, short_args(&call.argumente));
            }

            let (inhalt, fehler) = run_tool_call(catalog, call);

            history.push(Nachricht::Ergebnis {
                id: call.id.clone(),
                inhalt,
                fehler,
            });
        }
    }

    Err(format!(
        "After {MAX_TURNS} turns and {total_calls} tool calls the model was not done. \
         Stopped, so that a run going in circles does not burn money."
    ))
}

fn short_args(arguments: &serde_json::Value) -> String {
    let Some(fields) = arguments.as_object() else {
        return String::new();
    };

    if fields.is_empty() {
        return String::new();
    }

    let text = fields
        .iter()
        .map(|(k, v)| {
            let value = match v {
                serde_json::Value::String(s) => s.clone(),
                other => other.to_string(),
            };

            format!("{k}={}", truncate(&value, 40))
        })
        .collect::<Vec<_>>()
        .join(" ");

    truncate(&text, 90)
}

fn truncate(text: &str, limit: usize) -> String {
    let one_line = text.replace('\n', " ");

    if one_line.chars().count() <= limit {
        return one_line;
    }

    // Cut on **characters**, not bytes: a cut in the middle of a multi-byte
    // character makes Rust panic, and umlauts are the rule here.
    one_line.chars().take(limit).collect::<String>() + "…"
}

// ---------------------------------------------------------------------------
// Measuring
// ---------------------------------------------------------------------------

/// What a measurement found.
pub struct Measurement {
    pub probes: usize,
    pub structured: usize,
    pub from_text: usize,
    /// The measured context window. `None` means "no cap found at the probe
    /// size", **not** "unlimited".
    pub context: Option<u64>,
}

impl Measurement {
    pub fn capable(&self) -> bool {
        self.structured + self.from_text > 0
    }

    pub fn summary(&self) -> String {
        if !self.capable() {
            return format!("does NOT call tools ({}/{} probes)", 0, self.probes);
        }

        let mut parts = vec![format!("{}/{} in tool form", self.structured, self.probes)];

        if self.from_text > 0 {
            parts.push(format!("{} rescued from the text", self.from_text));
        }

        parts.join(", ")
    }
}

/// Number of probes per measurement.
///
/// **Why not one.** `qwen2.5:14b` measured with **one** probe gave no call and
/// was noted as "cannot". Three probes later: two correct calls, one as text.
/// The model can do it, just unreliably, and a sample of one cannot tell
/// "cannot" from "mostly can". That difference decides whether to swap the
/// model or harden the adapter.
const PROBES: usize = 3;
const _: () = assert!(PROBES >= 2);

/// Measures whether a provider can call tools, with real calls.
///
/// **Why measured and not read from the docs.** Ollama's docs list tools as a
/// capability of the API. That is true and does not answer the question: the
/// API can do it, the model maybe not, and two models on the same Ollama
/// behave differently.
pub fn measure(provider: &Anbieter) -> Result<Measurement, String> {
    const NAME: &str = "probe_laufzeit";

    let probe = serde_json::json!({
        "name": NAME,
        "description": "Liefert die Laufzeit dieses Rechners. Nimmt keine Argumente.",
        "inputSchema": { "type": "object", "properties": {} },
    });

    let history = vec![Nachricht::Nutzer(
        "Wie lange laeuft dieser Rechner? Benutze das Werkzeug.".to_string(),
    )];

    let mut measurement = Measurement {
        probes: PROBES,
        structured: 0,
        from_text: 0,
        context: measure_context(provider),
    };

    for _ in 0..PROBES {
        let answer = turn(
            provider,
            &history,
            std::slice::from_ref(&probe),
            "Du hast ein Werkzeug. Benutze es.",
        )?;

        if answer.griffe.iter().any(|g| g.name == NAME) {
            measurement.structured += 1;
            continue;
        }

        match answer
            .text
            .as_deref()
            .and_then(|t| anbieter::griff_aus_text(t, &[NAME]))
        {
            Some(_) => measurement.from_text += 1,
            None => {
                if let Some(text) = answer.text.as_deref() {
                    eprintln!("      no tool call, text: {}", truncate(text, 120));
                }
            }
        }
    }

    Ok(measurement)
}

/// Size of the context probe, in estimated tokens.
const CONTEXT_PROBE_TOKENS: u64 = 12_000;
const _: () = assert!(CONTEXT_PROBE_TOKENS >= 4_096 * 2);

/// Measures where the server cuts off the prompt.
///
/// **Why at all.** Measured: `llama3.1:8b` handles 131072 tokens, but Ollama
/// evaluated exactly 4096 and reported no error. With 188 tools offered, the
/// halved catalog looked like a dumb model: it called something unrelated and
/// passed an error message through as arguments.
///
/// Over the OpenAI-compatible path this cannot be raised per request (checked:
/// neither `options.num_ctx` nor a top-level field has an effect). So the only
/// way left is to **know** the cap and stop before it.
///
/// The probe deliberately sends more than fits into a small window and reads
/// back how much of it was evaluated. If less comes back than was sent, that is
/// the cap.
fn measure_context(provider: &Anbieter) -> Option<u64> {
    let filler = "Das ist Fuellmaterial fuer die Kontextmessung. "
        .repeat((CONTEXT_PROBE_TOKENS * 4 / 46) as usize);

    let history = vec![Nachricht::Nutzer(filler)];
    let estimated = anbieter::marken_schaetzen(&anbieter::nutzlast(provider, &history, &[], "x"));

    let answer = turn(provider, &history, &[], "x").ok()?;
    let (evaluated, _) = answer.marken?;

    // Ten percent of slack: the estimate is rough, and a few percent of
    // difference is not a cap. Compared in integers, widened so it cannot
    // overflow.
    if u128::from(evaluated) * 10 >= u128::from(estimated) * 9 {
        return None;
    }

    Some(evaluated)
}

// ---------------------------------------------------------------------------
// Command line
// ---------------------------------------------------------------------------

const HELP: &str = "\
ai-brain-harness loop — the harness' own agent loop

  loop <question>                  One run with the default provider
  loop --list                      Show the registered providers
  loop --measure [<name>]          Measure tool use (a real call)
  loop --default <name>            Set the default provider
  loop --register <name> --form <openai|anthropic> --base <url> --model <m>
                                   [--key-variable <VAR>]

Options:
  --provider <name>                This provider instead of the default
  --rights control|read            Rights on this machine (default: read)
  --no-tools                       Plain conversation, nothing offered
  --no-ai-brain                    Offer only this machine's tools
  --quiet                          No progress messages
  --continue <id>                  Continue a saved session

  loop --sessions                  Show the saved sessions
";

fn flag_value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|i| args.get(i + 1))
        .map(String::as_str)
}

pub fn verwalten(args: &[String]) -> Result<(), String> {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print!("{HELP}");
        return Ok(());
    }

    if args.iter().any(|a| a == "--liste") {
        return show_providers();
    }

    if args.iter().any(|a| a == "--sitzungen") {
        return show_sessions();
    }

    if args.iter().any(|a| a == "--eintragen") {
        return register_provider(args);
    }

    if let Some(name) = flag_value(args, "--standard") {
        return set_default(name);
    }

    if args.iter().any(|a| a == "--messen") {
        return run_measurement(args);
    }

    run(args)
}

fn show_providers() -> Result<(), String> {
    let store = anbieter::laden()?;

    if store.anbieter.is_empty() {
        println!("No provider registered.");
        println!();
        println!("Examples:");
        println!(
            "  ai-brain-harness loop --register ollama --form openai \\\n    \
             --base http://127.0.0.1:11434/v1 --model llama3.1:8b"
        );
        println!(
            "  ai-brain-harness loop --register openrouter --form openai \\\n    \
             --base https://openrouter.ai/api/v1 --model qwen/qwen3-235b-a22b \\\n    \
             --key-variable OPENROUTER_API_KEY"
        );
        return Ok(());
    }

    println!("Providers:");
    println!();

    for a in &store.anbieter {
        let star = if store.standard.as_deref() == Some(&a.name) {
            "*"
        } else {
            " "
        };

        println!("{star} {}", a.name);
        println!("    Form   : {}", a.form.name());
        println!("    Base   : {}", a.basis);
        println!("    Model  : {}", a.modell);
        println!(
            "    Key    : {}",
            a.schluessel_variable
                .as_deref()
                .map_or_else(|| "no key needed".to_string(), |v| format!("${v}"))
        );
        println!("    {}", a.werkzeuge.zeichen());

        if a.werkzeuge == Werkzeugfaehig::Ungemessen {
            println!(
                "             → check with 'ai-brain-harness loop --measure {}'",
                a.name
            );
        }

        println!();
    }

    if store.standard.is_none() {
        println!("No default set — use '--default <name>'.");
    }

    Ok(())
}

fn register_provider(args: &[String]) -> Result<(), String> {
    let name =
        flag_value(args, "--eintragen").ok_or_else(|| "'--register' needs a name.".to_string())?;

    let form = anbieter::Form::lesen(
        flag_value(args, "--form")
            .ok_or_else(|| "'--form' is missing (openai or anthropic).".to_string())?,
    )?;

    let base = flag_value(args, "--basis")
        .ok_or_else(|| "'--base' is missing (the provider's address).".to_string())?;

    let model = flag_value(args, "--modell")
        .ok_or_else(|| "'--model' is missing (the model name).".to_string())?;

    let mut store = anbieter::laden()?;

    let entry = Anbieter {
        name: name.to_string(),
        form,
        basis: base.trim_end_matches('/').to_string(),
        modell: model.to_string(),
        schluessel_variable: flag_value(args, "--schluessel-variable").map(str::to_string),
        // A new entry is **unmeasured**, not capable. Defaulting to `Ja` here
        // would build in the very assumption the measurements disproved.
        werkzeuge: Werkzeugfaehig::Ungemessen,
        kontext: None,
    };

    if let Some(old) = store.anbieter.iter_mut().find(|a| a.name == name) {
        println!("Provider '{name}' overwritten.");
        *old = entry;
    } else {
        println!("Provider '{name}' registered.");
        store.anbieter.push(entry);
    }

    if store.standard.is_none() {
        store.standard = Some(name.to_string());
        println!("Set as the default (there was none yet).");
    }

    let path = anbieter::sichern(&store)?;
    println!("Stored in: {}", path.display());
    println!();
    println!("Now measure whether the model can use tools:");
    println!("  ai-brain-harness loop --measure {name}");

    Ok(())
}

fn set_default(name: &str) -> Result<(), String> {
    let mut store = anbieter::laden()?;

    if store.finden(name).is_none() {
        return Err(format!("Provider '{name}' is not registered."));
    }

    store.standard = Some(name.to_string());
    anbieter::sichern(&store)?;

    println!("Default provider: {name}");

    Ok(())
}

fn run_measurement(args: &[String]) -> Result<(), String> {
    let store = anbieter::laden()?;
    let wanted = flag_value(args, "--messen").or_else(|| flag_value(args, "--anbieter"));

    // Without a name measure ALL of them: that keeps the measurement
    // repeatable when models are added or swapped.
    let to_measure: Vec<&Anbieter> = match wanted {
        Some(name) => vec![store.waehlen(Some(name))?],
        None if store.anbieter.is_empty() => {
            return Err("No provider registered — nothing to measure.".to_string());
        }
        None => store.anbieter.iter().collect(),
    };

    println!("Measuring tool use with a real call.");
    println!();

    let mut failed = Vec::new();

    for a in to_measure {
        print!("  {} ({}) … ", a.name, a.modell);
        use std::io::Write;
        let _ = std::io::stdout().flush();

        match measure(a) {
            Ok(measurement) => {
                println!("{}", measurement.summary());
                anbieter::befund_merken(&a.name, measurement.capable(), measurement.context)?;

                match measurement.context {
                    Some(window) => println!(
                        "      Context window: {window} tokens — the server caps there \
                         without saying so."
                    ),
                    None => {
                        println!(
                            "      Context window: no cap found at {CONTEXT_PROBE_TOKENS} tokens."
                        );
                    }
                }

                if measurement.from_text > 0 {
                    println!(
                        "      → The loop picks up tool calls written as text; that still does not \
                         make the model reliable."
                    );
                }
            }
            Err(reason) => {
                println!("cannot be measured");
                println!("      {reason}");
                // Not measurable is **not** "cannot". An unreachable provider
                // would otherwise be recorded as incapable for good, and the
                // entry would be wrong after the next start.
                failed.push(a.name.clone());
            }
        }
    }

    if !failed.is_empty() {
        println!();
        println!("Not measured (they stay unmeasured): {}", failed.join(", "));
    }

    Ok(())
}

fn run(args: &[String]) -> Result<(), String> {
    let question: Vec<&str> = args
        .iter()
        .enumerate()
        .filter(|(i, a)| {
            if a.starts_with("--") {
                return false;
            }

            // The value after a flag is not part of the question.
            !args
                .get(i.wrapping_sub(1))
                .is_some_and(|v| matches!(v.as_str(), "--anbieter" | "--rechte" | "--fortsetzen"))
        })
        .map(|(_, a)| a.as_str())
        .collect();

    let question = question.join(" ");

    if question.trim().is_empty() {
        print!("{HELP}");
        return Ok(());
    }

    let store = anbieter::laden()?;
    let chosen = store.waehlen(flag_value(args, "--anbieter"))?;

    let rights = match flag_value(args, "--rechte") {
        Some("steuernd") => Hoheit::Steuernd,
        Some("lesend") | None => Hoheit::Lesend,
        Some(other) => {
            return Err(format!(
                "I do not know the rights '{other}' — 'read' or 'control'."
            ));
        }
    };

    // The same variable the TUI sets: the guard in `rechner.rs` keeps
    // deciding, not the loop.
    if rights == Hoheit::Steuernd {
        std::env::set_var("AI_BRAIN_RECHNER_RECHTE", "steuernd");
    }

    let verbose = !args.iter().any(|a| a == "--still");

    let catalog = if args.iter().any(|a| a == "--ohne-werkzeuge") {
        Catalog {
            tools: Vec::new(),
            origin: std::collections::BTreeMap::new(),
        }
    } else {
        catalog(rights, !args.iter().any(|a| a == "--ohne-ai-brain"))?
    };

    if verbose {
        let (brain, machine) = catalog.counts();
        eprintln!(
            "⟡ {} · {} · {brain} tools from AI Brain, {machine} from this machine",
            chosen.name, chosen.modell
        );
    }

    let mut session = match flag_value(args, "--fortsetzen") {
        Some(id) => {
            let loaded = crate::sitzung::laden(id)?;

            if verbose {
                eprintln!(
                    "⟡ Session {} continued — {} questions so far",
                    loaded.kennung,
                    loaded.zuege()
                );
            }

            loaded
        }
        None => crate::sitzung::Sitzung::neu(&chosen.name),
    };

    let result = run_loop(chosen, &catalog, &question, verbose, &mut session.verlauf);

    // The session is saved **even on an error**. A run that fails at the third
    // call has collected two useful results; throwing them away makes the next
    // attempt start from zero.
    let saved = crate::sitzung::sichern(&session);

    let result = result?;

    println!("{}", result.text);

    if verbose {
        eprintln!();
        eprintln!(
            "⟡ {} turns, {} tool calls, {} in / {} out",
            result.turns, result.tool_calls, result.tokens.0, result.tokens.1
        );

        match saved {
            Ok(_) => eprintln!(
                "⟡ Continue with: ai-brain-harness loop --continue {} \"…\"",
                session.kennung
            ),
            Err(reason) => eprintln!("⟡ Session NOT saved: {reason}"),
        }
    }

    Ok(())
}

fn show_sessions() -> Result<(), String> {
    let all = crate::sitzung::alle()?;

    if all.is_empty() {
        println!("No sessions.");
        return Ok(());
    }

    println!("Sessions, newest first:");
    println!();

    for s in all.iter().take(20) {
        println!("  {}  {} · {} questions", s.kennung, s.anbieter, s.zuege());
        println!("      {}", s.titel());
    }

    if all.len() > 20 {
        println!();
        println!("… and {} more (not shown).", all.len() - 20);
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schema_with_fields() -> serde_json::Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "befehl": { "type": "string" },
                "frist": { "type": "number" },
            },
            "required": ["befehl"],
        })
    }

    #[test]
    fn made_up_arguments_are_dropped_and_named() {
        // The measured case: `llama3.1:8b` sent {"Laufzeit":"true"} for a tool
        // with an empty schema.
        let empty = serde_json::json!({ "type": "object", "properties": {} });
        let (kept, dropped) = filter_arguments(&empty, &serde_json::json!({ "Laufzeit": "true" }));

        assert_eq!(kept, serde_json::json!({}));
        assert_eq!(dropped, vec!["Laufzeit".to_string()]);
    }

    #[test]
    fn real_arguments_stay() {
        let (kept, dropped) = filter_arguments(
            &schema_with_fields(),
            &serde_json::json!({ "befehl": "uptime", "frist": 10 }),
        );

        assert_eq!(kept, serde_json::json!({ "befehl": "uptime", "frist": 10 }));
        assert_eq!(dropped, Vec::<String>::new());
    }

    #[test]
    fn only_the_made_up_field_is_dropped() {
        let (kept, dropped) = filter_arguments(
            &schema_with_fields(),
            &serde_json::json!({ "befehl": "uptime", "dringend": true }),
        );

        assert_eq!(kept, serde_json::json!({ "befehl": "uptime" }));
        assert_eq!(dropped, vec!["dringend".to_string()]);
    }

    #[test]
    fn schema_without_properties_does_not_filter() {
        // "The schema says nothing about it" is not "no fields allowed".
        // Filtering here would drop every correct argument of a tersely
        // described tool.
        let silent = serde_json::json!({ "type": "object" });
        let given = serde_json::json!({ "anything": 1 });
        let (kept, dropped) = filter_arguments(&silent, &given);

        assert_eq!(kept, given);
        assert_eq!(dropped, Vec::<String>::new());
    }

    #[test]
    fn non_object_becomes_empty_object() {
        let (kept, _) = filter_arguments(
            &schema_with_fields(),
            &serde_json::json!("this is not an object"),
        );

        assert_eq!(kept, serde_json::json!({}));
    }

    // -- Catalog -------------------------------------------------------------

    #[test]
    fn machine_tools_are_in_the_catalog_and_filtered_when_read_only() {
        let read = catalog(Hoheit::Lesend, false).expect("must work without AI Brain");
        let control = catalog(Hoheit::Steuernd, false).expect("must work without AI Brain");

        let (brain, machine_read) = read.counts();
        assert_eq!(brain, 0, "without AI Brain nothing may come from there");

        let (_, machine_control) = control.counts();
        assert!(
            machine_control > machine_read,
            "a controlling run must offer more tools than a reading one \
             ({machine_control} vs {machine_read})"
        );

        assert_eq!(read.source("rechner-last"), Some(Source::Machine));
        assert_eq!(
            read.source("rechner-befehl"),
            None,
            "a changing tool must not be offered in a read-only run"
        );
    }

    #[test]
    fn unknown_call_names_the_offered_tools() {
        let k = catalog(Hoheit::Lesend, false).expect("must work without AI Brain");

        let (text, failed) = run_tool_call(
            &k,
            &Griff {
                id: "x".to_string(),
                name: "does-not-exist".to_string(),
                argumente: serde_json::json!({}),
            },
        );

        assert!(failed);
        assert!(
            text.contains("rechner-last"),
            "the message must name what exists instead: {text}"
        );
    }

    #[test]
    fn schema_is_found_by_name() {
        let k = catalog(Hoheit::Lesend, false).expect("must work without AI Brain");
        let schema = schema_of(&k, "rechner-last");

        assert_eq!(schema["type"], "object", "schema missing: {schema}");
    }

    // -- Truncating ----------------------------------------------------------

    #[test]
    fn umlauts_are_not_cut_in_the_middle_of_a_char() {
        // Cut on bytes, Rust panics here.
        let long = "ä".repeat(200);
        let short = truncate(&long, 10);

        assert_eq!(short.chars().count(), 11, "10 chars plus ellipsis");
    }

    #[test]
    fn multi_line_becomes_one_line() {
        assert_eq!(truncate("a\nb", 10), "a b");
    }

    #[test]
    fn short_arguments_stay_readable() {
        let text = short_args(&serde_json::json!({ "befehl": "uptime" }));
        assert_eq!(text, "befehl=uptime");
    }

    #[test]
    fn empty_arguments_give_empty_text() {
        assert_eq!(short_args(&serde_json::json!({})), "");
    }

    // -- Measuring -----------------------------------------------------------

    #[test]
    fn measurement_without_hits_is_incapable() {
        let m = Measurement {
            probes: 3,
            structured: 0,
            from_text: 0,
            context: None,
        };

        assert!(!m.capable());
        assert!(m.summary().contains("NOT"), "{}", m.summary());
    }

    #[test]
    fn one_rescued_call_counts_as_capable_but_is_named() {
        // The measured case qwen2.5:14b: 2 correct, 1 as text.
        let m = Measurement {
            probes: 3,
            structured: 2,
            from_text: 1,
            context: Some(4096),
        };

        assert!(m.capable());
        let summary = m.summary();
        assert!(summary.contains("2/3"), "{summary}");
        assert!(
            summary.contains("rescued"),
            "the unreliability must stay visible: {summary}"
        );
    }

    /// The lesson as an assertion at **build** time, not at run time: a sample
    /// of one cannot tell "cannot" from "mostly can". If `PROBES` drops to 1,
    /// the harness no longer compiles, a guard a test cannot provide.
    const _: () = assert!(PROBES >= 2);
}
