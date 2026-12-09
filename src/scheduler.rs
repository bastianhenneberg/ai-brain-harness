//! The fetcher as a timer.
//!
//! **Without a fetcher, a routine is the same as a paused watcher.** AI Brain
//! knows interval and deadline, but nobody fetches — and that looks exactly
//! like calm. This is how a backup watcher once sat idle in the list for
//! months.
//!
//! ## User units, not a system service
//!
//! The fetcher works with the rights of the logged-in person and fetches their
//! routines with their access. A system service would have to run as `root`
//! and borrow the identity — more rights for less clarity. User units need no
//! `sudo`; they need `Linger` on (otherwise they only run while someone is
//! logged in — we warn about that).
//!
//! ## The other side checks that the timer runs
//!
//! This module sets it up but does not watch itself — that would be the same
//! circle again. If the fetcher stops, no reports come in and the quiet period
//! in AI Brain raises the alarm. The watcher of the watcher sits on the other
//! side.

use std::path::PathBuf;
use std::process::Command;

const SERVICE: &str = "ai-brain-daueraufgaben.service";
const TIMER: &str = "ai-brain-daueraufgaben.timer";

/// The second timer: jobs from the AI Brain web interface.
///
/// **Why two.** Routines recur and mostly run without a model; dispatches run
/// once and carry an instruction FOR a model. Different intervals, different
/// costs, different limits — merged into one unit, one could not be turned off
/// without the other.
const DISPATCH_SERVICE: &str = "ai-brain-auftraege.service";
const DISPATCH_TIMER: &str = "ai-brain-auftraege.timer";

fn unit_dir() -> Result<PathBuf, String> {
    let home = std::env::var("HOME").map_err(|_| "HOME is not set.".to_string())?;

    Ok(PathBuf::from(home).join(".config/systemd/user"))
}

/// The routine unit files, as they are written.
///
/// `Persistent=true` matters: if the machine was off, the fetcher should catch
/// up after boot instead of skipping the slot. Without it a run would be lost
/// unnoticed — exactly the kind of gap routines are built against.
fn routine_units(program: &str, interval: &str) -> (String, String) {
    let service = format!(
        "[Unit]\n\
         Description=AI Brain Harness — fetch and run routines\n\
         After=network-online.target\n\
         \n\
         [Service]\n\
         Type=oneshot\n\
         ExecStart={program} daueraufgaben --fahren --still\n"
    );

    let timer = format!(
        "[Unit]\n\
         Description=AI Brain Harness — scheduler for routines\n\
         \n\
         [Timer]\n\
         OnCalendar={interval}\n\
         Persistent=true\n\
         RandomizedDelaySec=30\n\
         \n\
         [Install]\n\
         WantedBy=timers.target\n"
    );

    (service, timer)
}

/// The units for the job fetcher.
fn dispatch_units(program: &str, interval: &str) -> (String, String) {
    let service = format!(
        "[Unit]\n\
         Description=AI Brain Harness — fetch and run jobs from AI Brain\n\
         After=network-online.target\n\
         \n\
         [Service]\n\
         Type=oneshot\n\
         ExecStart={program} auftraege --fahren --still\n"
    );

    let timer = format!(
        "[Unit]\n\
         Description=AI Brain Harness — scheduler for jobs\n\
         \n\
         [Timer]\n\
         OnCalendar={interval}\n\
         Persistent=true\n\
         RandomizedDelaySec=30\n\
         \n\
         [Install]\n\
         WantedBy=timers.target\n"
    );

    (service, timer)
}

/// `taktgeber [--einrichten|--entfernen|--zustand]`
pub fn manage(args: &[String]) -> Result<(), String> {
    let has = |n: &str| args.iter().any(|a| a == n);

    if has("--entfernen") {
        return remove();
    }

    if has("--einrichten") {
        let interval = args
            .iter()
            .position(|a| a == "--takt")
            .and_then(|i| args.get(i + 1))
            .filter(|w| !w.starts_with("--"))
            .cloned()
            // Every five minutes: finer than any sensible routine interval,
            // and a run with nothing due costs one request.
            .unwrap_or_else(|| "*-*-* *:00/5:00".to_string());

        return install(&interval);
    }

    show_state()
}

fn install(interval: &str) -> Result<(), String> {
    let dir = unit_dir()?;

    std::fs::create_dir_all(&dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;

    let program = std::env::current_exe()
        .map_err(|e| format!("Cannot find this program's own path: {e}"))?
        .display()
        .to_string();

    let (service, timer) = routine_units(&program, interval);

    std::fs::write(dir.join(SERVICE), &service)
        .map_err(|e| format!("Cannot write {SERVICE}: {e}"))?;
    std::fs::write(dir.join(TIMER), &timer).map_err(|e| format!("Cannot write {TIMER}: {e}"))?;

    let (d_service, d_timer) = dispatch_units(&program, interval);

    std::fs::write(dir.join(DISPATCH_SERVICE), &d_service)
        .map_err(|e| format!("Cannot write {DISPATCH_SERVICE}: {e}"))?;
    std::fs::write(dir.join(DISPATCH_TIMER), &d_timer)
        .map_err(|e| format!("Cannot write {DISPATCH_TIMER}: {e}"))?;

    systemctl(&["daemon-reload"])?;
    systemctl(&["enable", "--now", TIMER])?;
    systemctl(&["enable", "--now", DISPATCH_TIMER])?;

    println!("Scheduler installed.");
    println!();
    println!("  Routines        {}", dir.join(SERVICE).display());
    println!("  Jobs            {}", dir.join(DISPATCH_SERVICE).display());
    println!("  Interval        {interval}");
    println!();
    println!("  Until now a job from the web interface waited FOREVER —");
    println!("  until someone typed `jobs`. Now at most one interval.");
    println!();

    // Without lingering the timer only runs while someone is logged in — and a
    // fetcher that stops at logout is exactly the silent gap routines are
    // built against.
    match lingering() {
        Some(true) => {
            println!("  Lingering is on — the scheduler runs even without a logged-in session.");
        }
        Some(false) => {
            println!("  \x1b[33mLingering is OFF.\x1b[0m The scheduler then only runs while");
            println!("  someone is logged in. Turn it on:");
            println!(
                "    sudo loginctl enable-linger {}",
                std::env::var("USER").unwrap_or_default()
            );
        }
        None => println!("  Cannot tell whether lingering is on — please check."),
    }

    println!();
    println!("See its state:  ai-brain-harness scheduler");

    Ok(())
}

fn remove() -> Result<(), String> {
    let dir = unit_dir()?;

    // Disable first, then delete. The other way round a unit stays enabled
    // whose file is missing, and systemd complains on every `daemon-reload`.
    let _ = systemctl(&["disable", "--now", TIMER]);
    let _ = systemctl(&["disable", "--now", DISPATCH_TIMER]);

    for file in [SERVICE, TIMER, DISPATCH_SERVICE, DISPATCH_TIMER] {
        let path = dir.join(file);

        if path.exists() {
            std::fs::remove_file(&path)
                .map_err(|e| format!("Cannot delete {}: {e}", path.display()))?;
        }
    }

    systemctl(&["daemon-reload"])?;

    println!("Scheduler removed.");
    println!();
    println!("Note: with nothing fetching them, the routines no longer report. AI Brain");
    println!("raises an alarm after their quiet period — that is intended, but it will come.");
    println!("If you really do not need them any more, turn them off there.");

    Ok(())
}

fn show_state() -> Result<(), String> {
    let dir = unit_dir()?;

    if !dir.join(TIMER).exists() {
        println!("No scheduler installed.");
        println!();
        println!("Without it nobody fetches this machine's routines — and that");
        println!("looks like quiet until the quiet period runs out.");
        println!();
        println!("Install:  ai-brain-harness scheduler --install");

        return Ok(());
    }

    let active = output(&["is-active", TIMER]).unwrap_or_else(|| "unknown".into());

    println!("Scheduler: {active}");
    println!();

    if let Some(next) = output(&["list-timers", "--no-legend", "--no-pager", TIMER]) {
        if !next.trim().is_empty() {
            println!("  {}", next.trim());
            println!();
        }
    }

    // **`ExecMainExitTimestamp`, not `ActiveEnterTimestamp`.** With
    // `Type=oneshot` the latter is EMPTY once the run has finished — the line
    // drops out and every following value shifts up by one. That showed
    // "last run 0, result (empty)" although the run had succeeded seconds
    // before.
    //
    // Ask one property at a time rather than as a list: then no missing line
    // can shift the mapping.
    let field = |name: &str| -> String {
        output(&["show", SERVICE, "-p", name, "--value"])
            .map(|w| w.trim().to_string())
            .filter(|w| !w.is_empty() && w != "n/a")
            .unwrap_or_else(|| "—".to_string())
    };

    println!("  Last run       {}", field("ExecMainExitTimestamp"));
    println!("  Result         {}", field("Result"));
    println!("  Exit status    {}", field("ExecMainStatus"));

    if lingering() == Some(false) {
        println!();
        println!("  \x1b[33mLingering is OFF\x1b[0m — the scheduler stops as soon as nobody is logged in.");
    }

    Ok(())
}

/// What `status` includes about the timer in its answer.
#[derive(serde::Serialize)]
pub struct SchedulerSummary {
    /// Are the unit files in place?
    #[serde(rename = "eingerichtet")]
    pub installed: bool,
    /// What `systemctl --user is-active` says — `active`, `inactive`, or
    /// `None` if systemd does not answer.
    #[serde(skip_serializing_if = "Option::is_none", rename = "aktiv")]
    pub active: Option<String>,
}

/// The state of both timers in one word.
///
/// Only the routine timer is asked. Asking both would be two `systemctl` calls
/// in a view that is read every 30 seconds — and the installer always sets
/// them together. Whoever needs them separately runs `taktgeber`.
pub fn summary() -> SchedulerSummary {
    let installed = unit_dir().is_ok_and(|v| v.join(TIMER).exists());

    if !installed {
        return SchedulerSummary {
            installed: false,
            active: None,
        };
    }

    SchedulerSummary {
        installed: true,
        active: output(&["is-active", TIMER])
            .map(|w| w.trim().to_string())
            .filter(|w| !w.is_empty()),
    }
}

fn lingering() -> Option<bool> {
    let user = std::env::var("USER").ok()?;

    let out = Command::new("loginctl")
        .args(["show-user", &user, "-p", "Linger", "--value"])
        .output()
        .ok()?;

    if !out.status.success() {
        return None;
    }

    match String::from_utf8_lossy(&out.stdout).trim() {
        "yes" => Some(true),
        "no" => Some(false),
        _ => None,
    }
}

fn systemctl(args: &[&str]) -> Result<(), String> {
    let mut all = vec!["--user"];
    all.extend_from_slice(args);

    let out = Command::new("systemctl")
        .args(&all)
        .output()
        .map_err(|e| format!("Cannot start systemctl: {e}"))?;

    if out.status.success() {
        return Ok(());
    }

    Err(format!(
        "`systemctl {}` failed: {}",
        all.join(" "),
        String::from_utf8_lossy(&out.stderr).trim()
    ))
}

fn output(args: &[&str]) -> Option<String> {
    let mut all = vec!["--user"];
    all.extend_from_slice(args);

    let out = Command::new("systemctl").args(&all).output().ok()?;

    Some(String::from_utf8_lossy(&out.stdout).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dispatch_service_calls_the_right_command() {
        let (service, _) = dispatch_units("/usr/bin/ai-brain-harness", "*-*-* *:00/5:00");

        assert!(service.contains("auftraege --fahren --still"), "{service}");
        assert!(service.contains("Type=oneshot"));
        // Strict: NOT the routine command.
        assert!(!service.contains("daueraufgaben"), "{service}");
    }

    #[test]
    fn both_timers_are_separate_units() {
        // Merged into one unit, one could not be turned off without the
        // other — and they have different costs.
        assert_ne!(SERVICE, DISPATCH_SERVICE);
        assert_ne!(TIMER, DISPATCH_TIMER);

        let (d1, _) = routine_units("/x", "*-*-* *:00/5:00");
        let (d2, _) = dispatch_units("/x", "*-*-* *:00/5:00");

        assert_ne!(d1, d2);
    }

    #[test]
    fn dispatch_timer_catches_up_missed_runs() {
        let (_, timer) = dispatch_units("/x", "*-*-* *:00/5:00");

        assert!(timer.contains("Persistent=true"));
        assert!(timer.contains("WantedBy=timers.target"));
    }

    #[test]
    fn service_runs_the_fetcher_quietly() {
        let (service, _) = routine_units("/usr/bin/ai-brain-harness", "*-*-* *:00/5:00");

        assert!(service.contains("daueraufgaben --fahren --still"));
        assert!(service.contains("Type=oneshot"));
    }

    #[test]
    fn timer_catches_up_missed_runs() {
        // Without `Persistent=true` the run is lost after a reboot — and a
        // lost run is exactly the silent gap.
        let (_, timer) = routine_units("/x", "*-*-* *:00/5:00");

        assert!(timer.contains("Persistent=true"));
        assert!(timer.contains("OnCalendar=*-*-* *:00/5:00"));
        assert!(timer.contains("WantedBy=timers.target"));
    }

    #[test]
    fn interval_goes_into_the_timer_not_the_service() {
        let (service, timer) = routine_units("/x", "*-*-* 04:00:00");

        assert!(timer.contains("04:00:00"));
        assert!(!service.contains("04:00:00"));
    }
}
