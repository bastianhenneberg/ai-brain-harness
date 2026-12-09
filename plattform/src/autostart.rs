//! Start at login: different on every platform, everywhere only on request.
//!
//! **Only on request** means: the install script asks a person, and only
//! their answer calls in here. No platform gets an exception; what starts
//! unasked on one machine has no business starting on another either.
//!
//! | Platform | Where |
//! |---|---|
//! | Linux | `~/.config/autostart/<file>.desktop` (XDG) |
//! | macOS | `~/Library/LaunchAgents/<label>.plist` |
//! | Windows | Run key under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` |
//!
//! On Windows **no** startup folder: it would need a shortcut (`.lnk`), which
//! cannot be written without COM. A `.cmd` in the same place would flash a
//! console window at every login. The Run key costs no dependency, needs no
//! admin rights (HKCU) and shows no window.
//!
//! Why this lives here and not in the tray: see the crate root.
//!
//! The text templates are platform-independent on purpose, so they can be
//! tested on every machine even though the path next to them only applies
//! to one operating system.

#[cfg(not(windows))]
use std::path::PathBuf;

/// What should start at login.
///
/// One value instead of three constants, because there are two programs and
/// the fields belong together: a label without the matching file name
/// creates two different entries on macOS and Linux, and `disable()` then only
/// finds one of them.
#[derive(Clone, Copy, Debug)]
pub struct AutostartEntry<'a> {
    /// Reverse domain, for the macOS plist and `launchctl`.
    pub label: &'a str,
    /// File name without extension, for the XDG `.desktop` file.
    pub file: &'a str,
    /// What shows in the panel or the autostart directory.
    pub name: &'a str,
    pub comment: &'a str,
    /// Name of the value in the Windows Run key.
    pub run_value: &'a str,
    /// Arguments after the program, e.g. `["leitung", "dienst"]`.
    pub args: &'a [&'a str],
}

impl AutostartEntry<'_> {
    /// Program and arguments as one command line.
    ///
    /// **The path in quotes as soon as arguments follow.** It regularly
    /// contains spaces (`C:\Users\First Last\…`, `/Users/First Last/…`), and
    /// without quotes the other side reads the first part as the program and
    /// the rest as arguments.
    ///
    /// Without arguments it stays bare: that is how existing tray `.desktop`
    /// files read, and a file that reads differently after an update invites
    /// the question whether it still applies.
    fn command_line(&self, program: &str) -> String {
        if self.args.is_empty() {
            return program.to_string();
        }

        format!("\"{program}\" {}", self.args.join(" "))
    }
}

// ---------------------------------------------------------------------------
// Text templates (compiled everywhere, testable everywhere)
// ---------------------------------------------------------------------------

#[must_use]
pub fn desktop_entry(e: &AutostartEntry, program: &str) -> String {
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name={}\n\
         Comment={}\n\
         Exec={}\n\
         Icon=network-transmit-receive\n\
         X-GNOME-Autostart-enabled=true\n",
        e.name,
        e.comment,
        e.command_line(program),
    )
}

/// The `LaunchAgent` for macOS.
///
/// `RunAtLoad` yes, `KeepAlive` **no**, for both callers, for two different
/// reasons:
///
/// - A tray that `launchd` restarts could not be ended via "Quit" in the
///   menu; the menu item would be a lie.
/// - The relay service only ends when AI Brain rejects it for good (403:
///   ownership or permission missing). Restarting it then would mean running
///   against an answer that does not change, at launchd's pace. Everything
///   that recovers on its own recovers in its own loop.
///
/// At the next login both are back, and that is what autostart promises.
#[must_use]
pub fn plist(e: &AutostartEntry, program: &str) -> String {
    use std::fmt::Write as _;

    let mut arguments = format!("        <string>{program}</string>\n");

    for arg in e.args {
        let _ = writeln!(arguments, "        <string>{arg}</string>");
    }

    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{}</string>
    <key>ProgramArguments</key>
    <array>
{arguments}    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <false/>
    <key>ProcessType</key>
    <string>Interactive</string>
</dict>
</plist>
"#,
        e.label,
    )
}

// ---------------------------------------------------------------------------
// Linux
// ---------------------------------------------------------------------------

#[cfg(target_os = "linux")]
fn path(e: &AutostartEntry) -> Result<PathBuf, String> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .ok_or("Neither XDG_CONFIG_HOME nor HOME is set.")?;

    Ok(base.join("autostart").join(format!("{}.desktop", e.file)))
}

#[cfg(target_os = "linux")]
pub fn enable(e: &AutostartEntry) -> Result<(), String> {
    let path = path(e)?;
    write_file(&path, &desktop_entry(e, &own_program()?))?;

    println!("Autostart set up: {}", path.display());
    Ok(())
}

#[cfg(target_os = "linux")]
pub fn disable(e: &AutostartEntry) -> Result<(), String> {
    remove_file(&path(e)?)
}

// ---------------------------------------------------------------------------
// macOS
// ---------------------------------------------------------------------------

#[cfg(target_os = "macos")]
fn path(e: &AutostartEntry) -> Result<PathBuf, String> {
    let home = std::env::var_os("HOME").ok_or("HOME is not set.")?;

    Ok(PathBuf::from(home)
        .join("Library")
        .join("LaunchAgents")
        .join(format!("{}.plist", e.label)))
}

#[cfg(target_os = "macos")]
pub fn enable(e: &AutostartEntry) -> Result<(), String> {
    let path = path(e)?;
    write_file(&path, &plist(e, &own_program()?))?;

    println!("Autostart set up: {}", path.display());

    // Load it right away so it does not only apply from the next login. A
    // failure is no reason to abort: the file is in place, and launchd reads
    // it on its own at the next login.
    // SAFETY: getuid(2) has no preconditions and cannot fail.
    let uid = unsafe { libc_getuid() };
    let domain = format!("gui/{uid}");

    let loaded = std::process::Command::new("launchctl")
        .args(["bootstrap", &domain])
        .arg(&path)
        .output()
        .is_ok_and(|o| o.status.success());

    if !loaded {
        println!("launchctl did not load it right away — it starts at the next login.");
    }

    Ok(())
}

#[cfg(target_os = "macos")]
pub fn disable(e: &AutostartEntry) -> Result<(), String> {
    let path = path(e)?;
    // SAFETY: getuid(2) has no preconditions and cannot fail.
    let uid = unsafe { libc_getuid() };

    let _ = std::process::Command::new("launchctl")
        .args(["bootout", &format!("gui/{uid}/{}", e.label)])
        .output();

    remove_file(&path)
}

/// Our own user id. Declared here instead of depending on `libc` for this
/// one number: `launchctl` needs it for `gui/<uid>`.
#[cfg(target_os = "macos")]
extern "C" {
    #[link_name = "getuid"]
    fn libc_getuid() -> u32;
}

// ---------------------------------------------------------------------------
// Windows
// ---------------------------------------------------------------------------

#[cfg(windows)]
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

#[cfg(windows)]
pub fn enable(e: &AutostartEntry) -> Result<(), String> {
    let program = own_program()?;
    let line = e.command_line_windows(&program);

    let output = std::process::Command::new("reg")
        .args([
            "add",
            RUN_KEY,
            "/v",
            e.run_value,
            "/t",
            "REG_SZ",
            "/d",
            &line,
            "/f",
        ])
        .output()
        .map_err(|e| format!("reg.exe could not be started: {e}"))?;

    if !output.status.success() {
        return Err(format!(
            "Could not write the Run entry: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }

    println!("Autostart set up: {RUN_KEY}\\{}", e.run_value);
    Ok(())
}

#[cfg(windows)]
pub fn disable(e: &AutostartEntry) -> Result<(), String> {
    let output = std::process::Command::new("reg")
        .args(["delete", RUN_KEY, "/v", e.run_value, "/f"])
        .output()
        .map_err(|e| format!("reg.exe could not be started: {e}"))?;

    if output.status.success() {
        println!("Autostart removed.");
    } else {
        // `reg delete` also fails when there is nothing to delete; that is
        // not an error but the wanted state.
        println!("No autostart set up.");
    }

    Ok(())
}

// ---------------------------------------------------------------------------
// Shared
// ---------------------------------------------------------------------------

impl AutostartEntry<'_> {
    /// The command line for the Run key: the path ALWAYS in quotes.
    ///
    /// Unlike [`AutostartEntry::command_line`], because Windows reads differently
    /// here: an unquoted path with spaces is started at login only up to the
    /// first space, even without any argument.
    #[cfg_attr(
        all(not(windows), not(test)),
        expect(
            dead_code,
            reason = "only the Windows Run key uses it; the tests run everywhere"
        )
    )]
    fn command_line_windows(&self, program: &str) -> String {
        if self.args.is_empty() {
            return format!("\"{program}\"");
        }

        format!("\"{program}\" {}", self.args.join(" "))
    }
}

#[cfg(not(windows))]
fn write_file(path: &std::path::Path, content: &str) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("{} cannot be created: {e}", dir.display()))?;
    }

    std::fs::write(path, content).map_err(|e| format!("{} cannot be written: {e}", path.display()))
}

#[cfg(not(windows))]
fn remove_file(path: &std::path::Path) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Ok(()) => println!("Autostart removed: {}", path.display()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            println!("No autostart set up.");
        }
        Err(e) => return Err(format!("{} cannot be deleted: {e}", path.display())),
    }

    Ok(())
}

fn own_program() -> Result<String, String> {
    std::env::current_exe()
        .map(|p| p.display().to_string())
        .map_err(|e| format!("Own path unknown: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TRAY: AutostartEntry = AutostartEntry {
        label: "de.peppermint.ai-brain-tray",
        file: "ai-brain-tray",
        name: "AI Brain",
        comment: "Live relay of the AI Brain Harness",
        run_value: "ai-brain-tray",
        args: &[],
    };

    const SERVICE: AutostartEntry = AutostartEntry {
        label: "de.peppermint.ai-brain-leitung",
        file: "ai-brain-leitung",
        name: "AI Brain — Relay",
        comment: "Keeps the relay to AI Brain open while a channel has granted this machine",
        run_value: "ai-brain-leitung",
        args: &["leitung", "dienst"],
    };

    #[test]
    fn autostart_starts_exactly_this_program() {
        let e = desktop_entry(&TRAY, "/home/x/.local/bin/ai-brain-tray");

        assert!(e.contains("\nExec=/home/x/.local/bin/ai-brain-tray\n"));
        assert!(e.starts_with("[Desktop Entry]\n"));
    }

    #[test]
    fn autostart_with_arguments_quotes_the_path() {
        // Without quotes a path with spaces only starts up to the first
        // space, and `leitung dienst` would be a second program.
        let e = desktop_entry(&SERVICE, "/home/first last/.local/bin/ai-brain-harness");

        assert!(
            e.contains("\nExec=\"/home/first last/.local/bin/ai-brain-harness\" leitung dienst\n"),
            "{e}"
        );
    }

    #[test]
    fn without_arguments_the_line_stays_bare() {
        // How existing tray entries read. A file that reads differently
        // after an update invites the question whether it still applies.
        assert_eq!(TRAY.command_line("/x/ai-brain-tray"), "/x/ai-brain-tray");
    }

    #[test]
    #[allow(non_snake_case)]
    fn the_run_key_ALWAYS_quotes_the_path() {
        // Different from the .desktop file on purpose: Windows starts an
        // unquoted path with spaces only up to the first space, even without
        // arguments.
        assert_eq!(
            TRAY.command_line_windows(r"C:\Users\First Last\ai-brain-tray.exe"),
            r#""C:\Users\First Last\ai-brain-tray.exe""#
        );
        assert_eq!(
            SERVICE.command_line_windows(r"C:\Users\First Last\ai-brain-harness.exe"),
            r#""C:\Users\First Last\ai-brain-harness.exe" leitung dienst"#
        );
    }

    #[test]
    fn plist_names_program_and_label() {
        let p = plist(&TRAY, "/Users/x/.local/bin/ai-brain-tray");

        assert!(p.contains("<string>/Users/x/.local/bin/ai-brain-tray</string>"));
        assert!(p.contains("<string>de.peppermint.ai-brain-tray</string>"));
        assert!(p.contains("<key>RunAtLoad</key>\n    <true/>"));
    }

    #[test]
    fn plist_lists_every_argument_as_its_own_string() {
        // `launchd` takes a list, not a command line. "leitung dienst" in
        // ONE <string> would be one argument containing a space, and the
        // harness would read it as an unknown subcommand.
        let p = plist(&SERVICE, "/usr/local/bin/ai-brain-harness");

        assert!(p.contains("<string>/usr/local/bin/ai-brain-harness</string>"));
        assert!(p.contains("<string>leitung</string>"));
        assert!(p.contains("<string>dienst</string>"));
        assert!(!p.contains("<string>leitung dienst</string>"));
    }

    /// A `launchd` agent with `KeepAlive` could not be ended: "Quit tray" in
    /// the menu would do nothing, and the relay service would keep running
    /// against a 403 that does not change.
    #[test]
    fn plist_keeps_nothing_alive() {
        for e in [TRAY, SERVICE] {
            assert!(plist(&e, "/x").contains("<key>KeepAlive</key>\n    <false/>"));
        }
    }

    /// The plist has to be valid XML: launchd silently ignores a broken one.
    #[test]
    fn plist_is_well_formed() {
        for e in [TRAY, SERVICE] {
            let p = plist(&e, "/x");

            assert!(p.starts_with("<?xml version=\"1.0\""));
            assert_eq!(p.matches("<dict>").count(), p.matches("</dict>").count());
            assert_eq!(p.matches("<array>").count(), p.matches("</array>").count());
            assert!(p.trim_end().ends_with("</plist>"));
        }
    }

    /// Two entries, two labels and two file names; otherwise one overwrites
    /// the other, and `disable()` removes the wrong one.
    #[test]
    fn tray_and_service_share_no_slot() {
        assert_ne!(TRAY.label, SERVICE.label);
        assert_ne!(TRAY.file, SERVICE.file);
        assert_ne!(TRAY.run_value, SERVICE.run_value);
    }
}
