//! Jobs that AI Brain has queued for this machine.
//!
//! **Pull, not push.** AI Brain calls nothing here — this machine asks what is
//! waiting for it. That keeps the trust direction device → instance, as
//! everywhere else, and no port has to be open.
//!
//! **The target comes from the device access, not from the request.** There is
//! no switch that would let this machine ask for another machine's jobs — the
//! AI Brain tools take no parameter for that.
//!
//! Two steps, kept apart on purpose: `auftraege` only lists, `auftrag <id>`
//! takes and starts. A command that starts work while you merely look takes
//! the decision away from you.

use serde::Deserialize;

use crate::config::{self, Connection};
use crate::mcp;

#[derive(Debug, Deserialize)]
struct Dispatch {
    id: u64,
    task_id: u64,
    #[serde(default, rename = "titel")]
    title: Option<String>,
    #[serde(default, rename = "projekt")]
    project: Option<String>,
    #[serde(default, rename = "angelegt")]
    created: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Response {
    #[serde(default, rename = "auftraege")]
    dispatches: Vec<Dispatch>,
}

/// An ISO timestamp as `14.10. 12:34`.
///
/// Only date and time of day — computing a duration would mean handling time
/// zones and leap seconds ourselves, or adding a dependency. Not worth it for
/// one column.
///
/// Public because the standing jobs need the same format: two date formats in
/// one program are a flaw everyone notices.
pub fn since(iso: Option<&str>) -> String {
    let Some(iso) = iso else {
        return "—".to_string();
    };

    // 2026-10-14T12:34:56+02:00 → 14.10. 12:34
    let Some((date, rest)) = iso.split_once('T') else {
        return iso.to_string();
    };

    let parts: Vec<&str> = date.split('-').collect();
    let time: String = rest.chars().take(5).collect();

    if parts.len() == 3 {
        format!("{}.{}. {}", parts[2], parts[1], time)
    } else {
        iso.to_string()
    }
}

/// Asks AI Brain what is waiting for this machine.
///
/// `take` decides whether the jobs are claimed in the same call. That matters:
/// a claimed job goes to no other run — so claim only when you really start.
fn fetch(connection: &Connection, take: bool) -> Result<Vec<Dispatch>, String> {
    let token = mcp::access_token(connection)?;

    let raw = mcp::call_tool(
        connection,
        &token,
        "fetch-dispatches-tool",
        serde_json::json!({ "annehmen": take }),
    )?;

    let response: Response = serde_json::from_value(raw)
        .map_err(|e| format!("Cannot read the answer of fetch-dispatches-tool: {e}"))?;

    Ok(response.dispatches)
}

/// How many unattended job runs already ran today.
///
/// **Counted from the run register, not a counter of its own.** A second
/// counter would be a second truth, and it drifts as soon as a run aborts
/// before it could count.
fn runs_today() -> usize {
    let Ok(runs) = crate::register::liste() else {
        return 0;
    };

    // Midnight as a Unix second, without a time zone library: a day has 86400
    // seconds, and we need no calendar, only a boundary that resets daily.
    let day_start = (crate::register::jetzt() / 86_400) * 86_400;

    runs.iter()
        .filter(|l| l.gestartet >= day_start)
        .filter(|l| l.auftrag.as_deref().is_some_and(|a| a.starts_with(MARK)))
        .count()
}

/// The mark that identifies unattended runs.
const MARK: &str = "[Taktgeber] ";

// The trailing space is not cosmetic: `runs_today` checks with
// `starts_with(MARK)`, and the register entry is written as "{mark} {text}".
// Without the space, "[Taktgeber]something" would count but
// "[Taktgeber] something" would not — the daily limit would do nothing.
//
// Asserted at BUILD time, not in a test: a test on a constant checks nothing
// at run time, the compiler already knows the answer.
const _: () = assert!(MARK.as_bytes()[MARK.len() - 1] == b' ');

/// The most model runs the timer starts per day.
///
/// **Why a limit.** A dispatch carries an instruction for a model — unlike a
/// standing job, which is usually a command. Starting models unattended costs
/// money without oversight: if someone (or a broken automation) queues a
/// hundred jobs, they would all run. Twenty is plenty for a working day and
/// small enough that a runaway is noticed before it gets expensive.
const LIMIT_PER_DAY: usize = 20;

// Zero would stop the timer for good without looking like an error; too
// generous means a runaway gets expensive before it is noticed.
const _: () = assert!(LIMIT_PER_DAY > 0 && LIMIT_PER_DAY <= 50);

/// `auftraege` — what is waiting?
pub fn anzeigen(args: &[String]) -> Result<(), String> {
    if args.iter().any(|a| a == "--fahren") {
        return run_all(args);
    }

    let connection = config::load()?;
    let dispatches = fetch(&connection, false)?;

    if args.iter().any(|a| a == "--json") {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "auftraege": dispatches.iter().map(|a| serde_json::json!({
                    "id": a.id,
                    "task_id": a.task_id,
                    "titel": a.title,
                    "projekt": a.project,
                })).collect::<Vec<_>>()
            }))
            .map_err(|e| format!("{e}"))?
        );

        return Ok(());
    }

    if dispatches.is_empty() {
        println!("No jobs for this machine.");
        println!();
        println!("AI Brain creates jobs — from the web interface, the avatar or with");
        println!("`dispatch-task-to-device-tool`. This machine then fetches them here.");

        return Ok(());
    }

    println!("{} job(s) for this machine:", dispatches.len());
    println!();

    for a in &dispatches {
        println!(
            "  #{:<5} task #{:<6} {:<12} {:<11} {}",
            a.id,
            a.task_id,
            a.project.as_deref().unwrap_or("—"),
            // How long has it been waiting? A job waiting for days is a
            // different message than one from five minutes ago.
            since(a.created.as_deref()),
            a.title.as_deref().unwrap_or("(no title)")
        );
    }

    println!();
    println!("Take and start:  ai-brain-harness job <number>");

    Ok(())
}

/// `auftrag <id> [--imkr] [--vollzugriff] …` — take the job and work on it.
///
/// The job is claimed **before** the start. The other way round, a second run
/// could claim it in between, and two agents would work on the same task.
pub fn annehmen(args: &[String]) -> Result<(), String> {
    let Some(raw) = args.first() else {
        return Err("Which job? `ai-brain-harness job <number>` (list: `jobs`)".to_string());
    };

    let wanted: u64 = raw
        .trim_start_matches('#')
        .parse()
        .map_err(|_| format!("`{raw}` is not a job number."))?;

    let connection = config::load()?;

    // First check that it exists for this machine at all — otherwise we would
    // claim blindly and report an error after something already happened.
    let open = fetch(&connection, false)?;

    let Some(target) = open.iter().find(|a| a.id == wanted) else {
        return Err(format!(
            "Job #{wanted} is not (or no longer) waiting for this machine.\n\
             What is waiting:  ai-brain-harness jobs"
        ));
    };

    let task = target.task_id;
    let project = target.project.clone();

    // Claim now. From here on the job belongs to this run.
    let claimed = fetch(&connection, true)?;

    if !claimed.iter().any(|a| a.id == wanted) {
        return Err(format!(
            "Job #{wanted} was gone before this call — another run has it."
        ));
    }

    println!("Job #{wanted} taken (task #{task}).");
    println!();

    // From here the ordinary run takes over. `--task` fetches the description
    // from AI Brain; everything else (rights, time limit, imkr) comes from the
    // switches passed through.
    let mut agent_args: Vec<String> = vec!["--task".to_string(), task.to_string()];

    if let Some(p) = project {
        agent_args.push("--projekt".to_string());
        agent_args.push(p);
    }

    agent_args.extend(args[1..].iter().cloned());

    let outcome = crate::agent::starten(&agent_args);

    // Report back, or the job stays "taken" forever and nobody sees whether
    // it came to anything. Reporting must not swallow the run's outcome: it
    // adds to it, it does not replace it.
    let (status, text) = match &outcome {
        Ok(()) => ("completed", format!("Run for job #{wanted} finished.")),
        Err(e) => ("failed", e.clone()),
    };

    if let Err(e) = report(&connection, wanted, status, &text) {
        eprintln!("Note: result of job #{wanted} not reported ({e}).");
        eprintln!("Report it later: ai-brain-harness job-report {wanted} {status}");
    }

    outcome
}

/// Writes a job's result back to AI Brain.
fn report(connection: &Connection, dispatch: u64, status: &str, text: &str) -> Result<(), String> {
    let token = mcp::access_token(connection)?;

    mcp::call_tool_text(
        connection,
        &token,
        "complete-dispatch-tool",
        serde_json::json!({
            "dispatch_id": dispatch,
            "status": status,
            "response": text,
        }),
    )
    .map(|_| ())
}

/// `auftrag-melden <id> <completed|failed> [text]` — report by hand.
///
/// Exists because reporting can fail after a long run (network gone, token
/// expired). Without it the job would stay "taken" and the task would hang in
/// `in_progress`, invisible to every filter.
pub fn nachmelden(args: &[String]) -> Result<(), String> {
    let (Some(raw), Some(status)) = (args.first(), args.get(1)) else {
        return Err("`ai-brain-harness job-report <number> <completed|failed> [text]`".to_string());
    };

    if status != "completed" && status != "failed" {
        return Err(format!(
            "`{status}` is not a status. Possible: completed, failed."
        ));
    }

    let number: u64 = raw
        .trim_start_matches('#')
        .parse()
        .map_err(|_| format!("`{raw}` is not a job number."))?;

    let connection = config::load()?;
    let text = if args.len() > 2 {
        args[2..].join(" ")
    } else {
        format!("Marked as {status} by hand.")
    };

    report(&connection, number, status, &text)?;
    println!("Job #{number} reported as {status}.");

    Ok(())
}

/// `auftraege --fahren` — fetch and work through jobs unattended.
///
/// **The gap this closes.** A timer fetches standing jobs every five minutes;
/// a dispatch from the AI Brain web interface, though, waited INDEFINITELY —
/// until someone typed `auftraege`. Sending a task to a machine from the web
/// interface was a promise without a deadline.
///
/// **Why not in parallel.** Jobs run one after another. Two model runs on the
/// same machine compete for quota and attention, and the second failure hides
/// the first.
fn run_all(args: &[String]) -> Result<(), String> {
    let quiet = args.iter().any(|a| a == "--still");
    let connection = config::load()?;
    let open = fetch(&connection, false)?;

    if open.is_empty() {
        if !quiet {
            println!("No jobs for this machine.");
        }

        return Ok(());
    }

    let already = runs_today();

    if already >= LIMIT_PER_DAY {
        // Do not swallow it: a reached limit is a finding. Whoever does not
        // see it takes the jobs for forgotten.
        return Err(format!(
            "Daily limit reached: {already} of {LIMIT_PER_DAY} unattended runs.\n             {} job(s) stay waiting. Run by hand:  ai-brain-harness job <number>",
            open.len()
        ));
    }

    let free = LIMIT_PER_DAY - already;
    let to_run: Vec<&Dispatch> = open.iter().take(free).collect();

    if !quiet {
        println!(
            "{} job(s), {} run today already (limit {LIMIT_PER_DAY}).",
            open.len(),
            already
        );
        println!();
    }

    let mut ran = 0usize;
    let mut failed = 0usize;

    for dispatch in &to_run {
        if !quiet {
            println!(
                "  #{} {}",
                dispatch.id,
                dispatch.title.as_deref().unwrap_or("(no title)")
            );
        }

        // Same path as by hand: `annehmen` claims atomically, starts the run
        // and reports back. A second implementation of the same flow would be
        // a second place to forget the report.
        let mut own: Vec<String> = vec![dispatch.id.to_string()];

        // The mark makes the run recognisable as unattended in the register —
        // the daily limit counts by it.
        own.push("--marke".to_string());
        own.push(MARK.trim().to_string());

        own.extend(
            args.iter()
                .filter(|a| *a != "--fahren" && *a != "--still")
                .cloned(),
        );

        match annehmen(&own) {
            Ok(()) => ran += 1,
            Err(e) => {
                failed += 1;
                eprintln!("  #{}: {e}", dispatch.id);
            }
        }
    }

    let waiting = open.len().saturating_sub(to_run.len());

    if !quiet || failed > 0 || waiting > 0 {
        println!();
        println!("{ran} run, {failed} failed, {waiting} waiting (daily limit).");
    }

    if failed > 0 {
        return Err(format!("{failed} job(s) failed."));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::since;

    #[test]
    fn since_reads_the_timestamp_and_drops_nothing() {
        assert_eq!(since(Some("2026-10-14T12:34:56+02:00")), "14.10. 12:34");
        assert_eq!(since(Some("2026-01-02T09:05:00Z")), "02.01. 09:05");

        // No timestamp: a dash, no crash and nothing made up.
        assert_eq!(since(None), "—");

        // What does not look like ISO is passed through instead of taken
        // apart — a wrongly guessed line is worse than an ugly one.
        assert_eq!(since(Some("irgendwann")), "irgendwann");
        assert_eq!(since(Some("2026-10T12:00")), "2026-10T12:00");
    }
}
