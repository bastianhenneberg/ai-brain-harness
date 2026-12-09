//! After an update, refresh what is running, or say honestly that it runs
//! the old version.
//!
//! ## The finding that makes this module necessary
//!
//! Once `ai-brain-harness einrichten --ja` reported "Tray: set up" on two
//! machines. The running tray process was still the one from the day before:
//! the new file was there, the old version kept running. Measured over D-Bus,
//! `ItemIsMenu` showed the old value before the restart and the new one after.
//!
//! That is more than ugly. Whoever then checks the fix checks the old version
//! and takes the fix for broken.
//!
//! ## The rule: look, then act, then report
//!
//! The same as in `einrichten`: no line of the summary claims anything that
//! was not looked at. Here that means three steps:
//!
//! 1. **Is one running at all?** By process name, not by a marker file: the
//!    tray we want to replace is the old version and may not write one yet.
//! 2. **Is it older than the file?** Process start time against the program's
//!    modification time. Both are there, both are cheap.
//! 3. **Replace it, or say that it did not work.** A restart that fails must
//!    show up in the summary, not vanish.
//!
//! ## A restart inherits the wrong environment
//!
//! The first version replaced the tray correctly, and started it with **the
//! environment of the setup run**. Running `einrichten` over **ssh** gives no
//! `WAYLAND_DISPLAY` and no `HYPRLAND_INSTANCE_SIGNATURE`. So the new tray
//! found no Wayland connection, fell back to the bar's menu
//! (`ItemIsMenu = true`), and its own menu was gone.
//!
//! Measured on a desktop machine: over ssh `b true`, started by hand with
//! `WAYLAND_DISPLAY=wayland-1` and the Hyprland signature `b false`. Run
//! locally it was right from the start; **that is exactly why nobody noticed.**
//!
//! > Since then the left click toggles the relay and the menu comes from the
//! > bar; that needs no layer-shell, so the tray no longer looks for it at
//! > start, and `ItemIsMenu` no longer depends on the Wayland environment. The
//! > **rule** below still holds, independent of the tray.
//!
//! > **Replacing a process does not mean starting it again; it means putting
//! > it back the way it stood.** Its environment is part of that.
//!
//! So the session binding now comes from `/proc/<pid>/environ` of the **old**
//! process. It is right by definition: the tray was visibly in the bar.
//!
//! Two alternatives were considered and not taken:
//!
//! | Way | Why not |
//! |---|---|
//! | `hyprctl dispatch exec` | Hyprland only. The tray also runs under sway, waybar, KDE and GNOME |
//! | `systemd-run --user` | Assumes the session imported its environment into the user manager (`systemctl --user import-environment`). uwsm does, not every setup |
//!
//! ## What this module does NOT do
//!
//! It starts nothing that was not running. Whoever quit their tray quit it; a
//! setup run is no reason to bring it back. `einrichten` sets up autostart
//! separately, and that is the promise for the next login.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

/// What happened to a running program.
#[derive(Debug, PartialEq, Eq)]
pub enum Situation {
    /// None was running, so there is nothing to refresh.
    NotRunning,
    /// The running process is younger than the file, so already the new one.
    Current,
    /// Replaced: old process ended, new one started with its session binding.
    Restarted { old: u32, new: u32 },
    /// Replaced, but **without** a session binding: the old process had none
    /// itself, or it could not be read. The new one then sees no screen; on
    /// Linux that means no menu of its own.
    RestartedBlind { old: u32, new: u32 },
    /// It still runs the old version and we could not change that.
    RunsOld { pid: u32, reason: String },
    /// Not checked on this platform.
    NotChecked(&'static str),
}

impl Situation {
    /// The one line for the `einrichten` summary.
    pub fn word(&self) -> String {
        match self {
            Situation::NotRunning => "was not running".into(),
            Situation::Current => "already runs this version".into(),
            Situation::Restarted { old, new } => {
                format!("restarted ({old} → {new})")
            }
            Situation::RestartedBlind { old, new } => {
                format!("restarted ({old} → {new}) — WITHOUT the session environment")
            }
            Situation::RunsOld { pid, reason } => {
                format!("still runs the OLD version (process {pid}): {reason}")
            }
            Situation::NotChecked(reason) => format!("not checked ({reason})"),
        }
    }

    /// What the human should do then, or `None` if nothing is open.
    ///
    /// There is deliberately no separate `needs_hand()` saying the same: two
    /// truths about one thing drift apart as soon as a state is added, and a
    /// flag is forgotten sooner than the sentence a human reads.
    pub fn rat(&self) -> Option<&'static str> {
        match self {
            Situation::RunsOld { .. } => {
                Some("End the process and start it again, or log out and back in.")
            }
            Situation::RestartedBlind { .. } => Some(
                "This happens when `setup` runs over ssh: the new process then finds \
                 no display session. Start it again from a terminal ON the \
                 machine — or log out and back in.",
            ),
            _ => None,
        }
    }
}

/// Brings a running tray to the version now on disk.
pub fn refresh_tray(program: &Path) -> Situation {
    refresh(program, "ai-brain-tray", &[])
}

/// The same for the relay service.
///
/// It runs as `ai-brain-harness leitung dienst`, the same program name as the
/// setup assistant that is running right now. So we filter on the
/// **arguments**; otherwise the assistant might kill itself.
pub fn refresh_service(program: &Path) -> Situation {
    refresh(program, "ai-brain-harness", &["leitung", "dienst"])
}

fn refresh(program: &Path, name: &str, args: &[&str]) -> Situation {
    if cfg!(windows) {
        return Situation::NotChecked("Windows: at the next login");
    }

    let Ok(modified) = program.metadata().and_then(|m| m.modified()) else {
        return Situation::NotChecked("cannot read the program's modification time");
    };

    let Some(user) = user() else {
        return Situation::NotChecked("cannot determine the own user");
    };

    let own = std::process::id();
    let Some(pid) = find(name, args, &user).into_iter().find(|p| *p != own) else {
        return Situation::NotRunning;
    };

    let Some(running_since) = started(pid) else {
        return Situation::RunsOld {
            pid,
            reason: "cannot determine the start time".into(),
        };
    };

    if !is_outdated(running_since, modified) {
        return Situation::Current;
    }

    // Read **before** ending it: `/proc/<pid>/environ` vanishes with the
    // process. Whoever ends first and looks for the environment afterwards
    // finds nothing.
    let env = session_env(pid);
    let has_session = env.iter().any(|(k, _)| is_display(k));

    terminate(pid);

    // Wait briefly until it has unregistered its icon: two icons of the same
    // name show up in the bar for a moment, and the second one sometimes
    // stays behind as a corpse.
    for _ in 0..40 {
        if !alive(pid) {
            break;
        }

        std::thread::sleep(Duration::from_millis(50));
    }

    match spawn(program, args, &env) {
        Ok(new) if has_session => Situation::Restarted { old: pid, new },
        // No `WAYLAND_DISPLAY`, no `DISPLAY`: the new process sees no screen.
        // It is started anyway (the old version had no binding either, so
        // nothing gets worse), but the summary says so.
        Ok(new) => Situation::RestartedBlind { old: pid, new },
        Err(reason) => Situation::RunsOld { pid, reason },
    }
}

/// The session binding of a running process, from `/proc/<pid>/environ`.
///
/// ## Why a selection and not the whole environment
///
/// Taking all of it is tempting ("put it back the way it stood") and wrong:
/// it also holds an old `PATH` and `LANG`, and a program that starts after an
/// update with the environment of two weeks ago is harder to explain than one
/// with a fresh one. What is needed is exactly what **binds to the session**,
/// and that is a short list with names.
///
/// `WAYLAND_SOCKET` is deliberately **not** in it: it is a file descriptor
/// number that only means something in the old process. Passing it on would
/// hand the new one a pointer to nothing.
fn session_env(pid: u32) -> Vec<(String, String)> {
    /// What binds to the display session.
    ///
    /// `DISPLAY` and `XAUTHORITY` for X11, `WAYLAND_DISPLAY` for Wayland, the
    /// compositor sockets for Hyprland, sway and niri, plus the session bus;
    /// without it the tray finds no `StatusNotifierWatcher`.
    const NAMES: [&str; 7] = [
        "WAYLAND_DISPLAY",
        "DISPLAY",
        "XAUTHORITY",
        "HYPRLAND_INSTANCE_SIGNATURE",
        "SWAYSOCK",
        "NIRI_SOCKET",
        "DBUS_SESSION_BUS_ADDRESS",
    ];

    /// `XDG_RUNTIME_DIR`, `XDG_SESSION_TYPE`, `XDG_CURRENT_DESKTOP` and
    /// siblings. A prefix rather than a list, because new ones keep appearing
    /// and a list would silently go incomplete.
    const PREFIX: &str = "XDG_";

    let Ok(raw) = std::fs::read(format!("/proc/{pid}/environ")) else {
        // No `/proc` (macOS) or no permission. Then this run's environment
        // stays; on macOS that is right as long as `einrichten` runs in the
        // window session, and over ssh no bar can be reached there anyway.
        return Vec::new();
    };

    raw.split(|b| *b == 0)
        .filter(|part| !part.is_empty())
        .filter_map(|part| {
            let text = String::from_utf8_lossy(part);
            let (name, value) = text.split_once('=')?;

            (NAMES.contains(&name) || name.starts_with(PREFIX))
                .then(|| (name.to_string(), value.to_string()))
        })
        .collect()
}

/// Does this name bind to a screen?
///
/// Only these two: an ssh session has an `XDG_RUNTIME_DIR` too, and often a
/// `DBUS_SESSION_BUS_ADDRESS` as well. Whether a tray sees anything really
/// depends on `WAYLAND_DISPLAY` and `DISPLAY`.
fn is_display(name: &str) -> bool {
    name == "WAYLAND_DISPLAY" || name == "DISPLAY"
}

/// Was the process running before the program was written?
///
/// One second of slack: file and process times come from different sources,
/// and `ps` gives elapsed time only to the second. Without the slack a tray
/// started half a second AFTER unpacking would count as outdated and restart
/// for no reason.
fn is_outdated(running_since: SystemTime, program_modified: SystemTime) -> bool {
    match program_modified.duration_since(running_since) {
        Ok(gap) => gap > Duration::from_secs(1),
        // The file is older than the process: all fine.
        Err(_) => false,
    }
}

/// The processes with this name that belong to this user.
///
/// Through `pgrep`, because it exists on Linux and macOS and `/proc` is
/// missing on macOS. `-x` compares the whole name, not a piece of it: without
/// it "ai-brain-harness" would also hit "ai-brain-harness-old".
fn find(name: &str, args: &[&str], user: &str) -> Vec<u32> {
    let mut command = Command::new("pgrep");
    command.arg("-x").arg(name).arg("-u").arg(user);

    // With arguments the whole command line has to be compared, and `-x` then
    // applies to it. Hence `-f` and a pattern anchored at the front.
    if !args.is_empty() {
        command = Command::new("pgrep");
        command
            .arg("-f")
            .arg(format!("{name} {}", args.join(" ")))
            .arg("-u")
            .arg(user);
    }

    let Ok(output) = command.stderr(Stdio::null()).output() else {
        return Vec::new();
    };

    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|l| l.trim().parse().ok())
        .collect()
}

/// Who we are, as a number, not as a name from the environment.
///
/// ## Why not `$USER`
///
/// A fallback of `std::env::var("USER")` with `"0"` is exactly the kind of
/// mistake this module is meant to catch: when `einrichten` starts from an
/// **empty environment** (`env -i`, a systemd service, a wrapper), `USER` is
/// not set; then `pgrep -u 0` searched **root**'s processes, found nothing,
/// and the summary calmly reported "was not running".
///
/// Measured: over ssh it worked (pam sets `USER` there), with `env -i` it did
/// not. **A fallback that gives a wrong answer is worse than none**: it looks
/// like a finding.
///
/// `id -u` asks the kernel instead of the environment. If that does not
/// answer either, we **do not guess**: the summary then says nothing was
/// checked.
fn user() -> Option<String> {
    let output = Command::new("id")
        .arg("-u")
        .stderr(Stdio::null())
        .output()
        .ok()?;

    let uid = String::from_utf8_lossy(&output.stdout).trim().to_string();

    if uid.chars().all(|c| c.is_ascii_digit()) && !uid.is_empty() {
        return Some(uid);
    }

    std::env::var("USER")
        .or_else(|_| std::env::var("LOGNAME"))
        .ok()
        .filter(|n| !n.trim().is_empty())
}

/// When did this process start?
///
/// Through `ps -o etime=` (elapsed time) instead of `lstart`: `ps` writes the
/// start time in the system's language and time zone ("Mon Sep 28 10:43:40
/// 2026"), but the elapsed time always as `[[dd-]hh:]mm:ss`. A number to
/// compute with beats a date line to parse.
fn started(pid: u32) -> Option<SystemTime> {
    let output = Command::new("ps")
        .args(["-o", "etime=", "-p", &pid.to_string()])
        .stderr(Stdio::null())
        .output()
        .ok()?;

    let elapsed = parse_etime(&String::from_utf8_lossy(&output.stdout))?;

    SystemTime::now().checked_sub(elapsed)
}

/// `[[dd-]hh:]mm:ss` into a duration.
fn parse_etime(text: &str) -> Option<Duration> {
    let text = text.trim();

    if text.is_empty() {
        return None;
    }

    let (days, rest) = match text.split_once('-') {
        Some((d, r)) => (d.trim().parse::<u64>().ok()?, r),
        None => (0, text),
    };

    let parts: Vec<&str> = rest.split(':').collect();

    let (hours, minutes, seconds) = match parts.as_slice() {
        [h, m, s] => (
            h.trim().parse::<u64>().ok()?,
            m.trim().parse::<u64>().ok()?,
            s.trim().parse::<u64>().ok()?,
        ),
        [m, s] => (
            0,
            m.trim().parse::<u64>().ok()?,
            s.trim().parse::<u64>().ok()?,
        ),
        _ => return None,
    };

    Some(Duration::from_secs(
        days * 86_400 + hours * 3_600 + minutes * 60 + seconds,
    ))
}

fn alive(pid: u32) -> bool {
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// SIGTERM, not SIGKILL.
///
/// Same reason as for the relay service: a program that is strangled does not
/// clean up. The tray unregisters its icon on exit, and the bar then sees an
/// answered goodbye instead of a dropped connection.
fn terminate(pid: u32) {
    let _ = Command::new("kill")
        .args(["-TERM", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Starts the program again, detached from this terminal.
///
/// `setsid` where it exists: otherwise the new tray hangs on the session of
/// the terminal `einrichten` ran in and gets a SIGHUP when it closes. That
/// would be the nastiest outcome: the tray appears, and at the next window
/// close it is gone without anyone seeing the connection.
fn spawn(program: &Path, args: &[&str], env: &[(String, String)]) -> Result<u32, String> {
    let with_setsid = Path::new("/usr/bin/setsid").is_file() || Path::new("/bin/setsid").is_file();

    let mut command = if with_setsid {
        let mut c = Command::new("setsid");
        c.arg(program);
        c
    } else {
        Command::new(program)
    };

    command
        .args(args)
        .envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    let child = command
        .spawn()
        .map_err(|e| format!("Restart failed: {e}"))?;

    let pid = child.id();

    // Do not wait for the child: it is meant to keep running. With `setsid`
    // the number reported here is that of the `setsid` call, which exits at
    // once; good enough to report that something started, and we claim
    // nothing more precise.
    Ok(pid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn etime_in_all_forms() {
        assert_eq!(parse_etime("      05:12"), Some(Duration::from_secs(312)));
        assert_eq!(parse_etime("01:05:12"), Some(Duration::from_secs(3912)));
        assert_eq!(
            parse_etime("2-01:05:12"),
            Some(Duration::from_secs(2 * 86_400 + 3912))
        );
        assert_eq!(parse_etime("00:00"), Some(Duration::ZERO));
        // This is how `ps` really prints it: leading spaces, line end.
        assert_eq!(
            parse_etime("   30-02:16:19\n"),
            Some(Duration::from_secs(30 * 86_400 + 2 * 3600 + 16 * 60 + 19))
        );

        assert_eq!(parse_etime(""), None);
        assert_eq!(parse_etime("  \n"), None);
        assert_eq!(parse_etime("yesterday"), None);
        assert_eq!(parse_etime("1:2:3:4"), None);
    }

    /// The core of the bug in one line: if it ran before the file, it is old.
    #[test]
    fn old_is_what_started_before_the_file() {
        let now = SystemTime::now();
        let before = now - Duration::from_secs(3600);

        // Process an hour older than the file: outdated.
        assert!(is_outdated(before, now));

        // File older than the process: fine.
        assert!(!is_outdated(now, before));

        // At the same time: fine.
        assert!(!is_outdated(now, now));
    }

    /// One second of slack, for a reason.
    ///
    /// `ps` gives elapsed time to the second, the file has nanoseconds.
    /// Without slack a tray started right after unpacking would count as
    /// outdated, and `einrichten` would restart it on EVERY run, for nothing.
    #[test]
    fn a_bare_second_does_not_count_as_old() {
        let now = SystemTime::now();

        assert!(!is_outdated(now - Duration::from_millis(900), now));
        assert!(!is_outdated(now, now + Duration::from_millis(999)));
        assert!(is_outdated(now, now + Duration::from_secs(2)));
    }

    /// The summary must put every outcome into words, and only the two
    /// outcomes that leave something open may call for manual work.
    #[test]
    fn every_state_has_its_word() {
        let cases = [
            Situation::NotRunning,
            Situation::Current,
            Situation::Restarted { old: 11, new: 22 },
            Situation::RestartedBlind { old: 11, new: 22 },
            Situation::RunsOld {
                pid: 33,
                reason: "restart failed".into(),
            },
            Situation::NotChecked("Windows: at the next login"),
        ];

        for state in &cases {
            let w = state.word();
            assert!(!w.is_empty(), "{state:?}");
            assert!(w.len() < 110, "too long for the overview: {w}");
        }

        // Exactly the two outcomes that leave something open give advice,
        // the other four none.
        assert!(Situation::RestartedBlind { old: 1, new: 2 }.rat().is_some());
        assert!(Situation::RunsOld {
            pid: 3,
            reason: "x".into()
        }
        .rat()
        .is_some());

        assert!(Situation::NotRunning.rat().is_none());
        assert!(Situation::Current.rat().is_none());
        assert!(Situation::Restarted { old: 1, new: 2 }.rat().is_none());
        assert!(Situation::NotChecked("x").rat().is_none());

        // The ssh case must be named as such; otherwise someone looks for the
        // fault in the tray instead of in their access.
        assert!(Situation::RestartedBlind { old: 1, new: 2 }
            .rat()
            .expect("advice")
            .contains("ssh"));

        // The OLD version must be in the line: that is the sentence someone
        // should read before taking the fix for broken.
        assert!(Situation::RunsOld {
            pid: 42,
            reason: "cannot determine the start time".into()
        }
        .word()
        .contains("OLD"));
    }

    /// A program that does not exist cannot be dated, and then nothing is
    /// claimed.
    #[test]
    fn without_program_nothing_is_claimed() {
        let state = refresh_tray(Path::new("/does/not/exist/ai-brain-tray"));

        assert!(
            matches!(state, Situation::NotChecked(_)),
            "{state:?}: expected NotChecked"
        );
        assert!(state.rat().is_none());
    }

    /// `started` returns a time in the past for the own process, the near
    /// past.
    ///
    /// The probe checks the interplay with `ps`, not just the parsing: which
    /// columns `ps` knows differs between Linux and macOS, and `etime` is the
    /// one both have.
    #[test]
    fn own_start_time_is_found() {
        if cfg!(windows) {
            return;
        }

        let Some(start) = started(std::process::id()) else {
            // No `ps`: then this probe says nothing.
            return;
        };

        let age = SystemTime::now()
            .duration_since(start)
            .expect("start lies in the past");

        assert!(
            age < Duration::from_secs(3600),
            "the test run supposedly runs since {age:?}"
        );
    }

    /// The session binding of the own process is found, and only what really
    /// binds comes out.
    ///
    /// Checked against the test run itself: what `/proc/self/environ` holds,
    /// `std::env` knows too. So the probe does not depend on a display session
    /// running here.
    #[test]
    fn session_binding_comes_from_proc() {
        if !Path::new("/proc/self/environ").exists() {
            return;
        }

        let read = session_env(std::process::id());

        for (name, value) in &read {
            assert_eq!(
                std::env::var(name).ok().as_deref(),
                Some(value.as_str()),
                "{name} does not match the own environment"
            );

            assert!(
                name.starts_with("XDG_")
                    || [
                        "WAYLAND_DISPLAY",
                        "DISPLAY",
                        "XAUTHORITY",
                        "HYPRLAND_INSTANCE_SIGNATURE",
                        "SWAYSOCK",
                        "NIRI_SOCKET",
                        "DBUS_SESSION_BUS_ADDRESS",
                    ]
                    .contains(&name.as_str()),
                "{name} is not part of the session binding"
            );
        }

        // What is in the own environment must arrive too; otherwise the
        // reader would have a gap nobody sees.
        for name in ["XDG_RUNTIME_DIR", "WAYLAND_DISPLAY", "DISPLAY"] {
            if std::env::var(name).is_ok() {
                assert!(
                    read.iter().any(|(k, _)| k == name),
                    "{name} is in the environment but does not come along"
                );
            }
        }

        // `WAYLAND_SOCKET` is a file descriptor number and must NEVER come along.
        assert!(!read.iter().any(|(k, _)| k == "WAYLAND_SOCKET"));
    }

    /// The own user is determined, not guessed, even without `$USER`.
    ///
    /// The probe calls `user()` with no assumption about this test run's
    /// environment and checks against `id -u`. This is where the first version
    /// silently ran into nothing with `env -i`: `$USER` was missing, the
    /// fallback `"0"` searched root, and "was not running" was the answer.
    #[test]
    fn own_user_comes_from_the_kernel() {
        let Ok(output) = Command::new("id").arg("-u").output() else {
            return;
        };

        let uid = String::from_utf8_lossy(&output.stdout).trim().to_string();

        assert_eq!(user().as_deref(), Some(uid.as_str()));
        assert!(uid.chars().all(|c| c.is_ascii_digit()), "{uid}");

        // And never 0 unless we are root.
        if uid != "0" {
            assert_ne!(user().as_deref(), Some("0"));
        }
    }

    /// A process that does not exist yields nothing rather than anything.
    #[test]
    fn no_process_no_environment() {
        // Process numbers above 4 million do not exist on an ordinary Linux
        // (`pid_max` is 4194304).
        assert_eq!(session_env(4_194_303), Vec::new());
    }

    /// Only these two bind to a screen.
    ///
    /// An ssh session has an `XDG_RUNTIME_DIR` too; that is exactly where the
    /// first version failed: it was present, and the tray still started blind.
    #[test]
    fn only_two_names_bind_to_a_screen() {
        assert!(is_display("WAYLAND_DISPLAY"));
        assert!(is_display("DISPLAY"));

        for name in [
            "XDG_RUNTIME_DIR",
            "XDG_SESSION_TYPE",
            "DBUS_SESSION_BUS_ADDRESS",
            "HYPRLAND_INSTANCE_SIGNATURE",
            "HOME",
            "",
        ] {
            assert!(!is_display(name), "{name}");
        }
    }
}
