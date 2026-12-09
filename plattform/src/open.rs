//! Open something with the program the platform provides for it.
//!
//! A file, a folder, an address: the switch is the same, so it is one
//! function and not three. The tray uses it for the log, the harness for the
//! login confirmation page, so nobody has to type an address.

use std::process::Command;

/// The program this platform opens with, and the arguments that go before
/// the target.
///
/// Pure, so the switch can be tested without a process, on every machine and
/// not only on the one the branch is for.
#[must_use]
pub fn command() -> (&'static str, &'static [&'static str]) {
    if cfg!(target_os = "macos") {
        ("open", &[])
    } else if cfg!(windows) {
        // `explorer` instead of `cmd /C start`: cmd.exe reads `&`, `|` and
        // `^` in the target as separate commands, and Rust's quoting does not
        // protect against that for cmd. An address the instance sends while
        // pairing could otherwise start a second command before the
        // confirmation. `explorer` passes address, file and folder unchanged
        // to the program in charge.
        ("explorer", &[])
    } else {
        ("xdg-open", &[])
    }
}

/// Open and do not wait. `false` means: could not be started.
///
/// **The return value is the point.** A log that does not open is no big
/// deal; a login is. Whoever believes the browser is opening waits for it,
/// while the code they would have to type sits unnoticed in the terminal.
/// So the caller has to learn whether it worked.
///
/// What it cannot learn is whether a window really appeared: `xdg-open`
/// returns 0 on some systems and does nothing. That is why the assistant
/// **always** shows the address as well instead of relying on this value.
#[must_use]
pub fn launch(target: &str) -> bool {
    let (program, leading_args) = command();

    Command::new(program)
        .args(leading_args)
        .arg(target)
        .spawn()
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_platform_has_a_program() {
        let (program, _) = command();

        assert_ne!(program, "");
        assert!(
            ["open", "explorer", "xdg-open"].contains(&program),
            "{program}"
        );
    }

    /// Never through cmd.exe on Windows: there `&`, `|` and `^` in an
    /// address would be separate commands.
    #[test]
    fn windows_opens_without_a_shell() {
        if cfg!(windows) {
            let (program, leading_args) = command();

            assert_eq!(program, "explorer");
            assert_eq!(leading_args, &[] as &[&str]);
        }
    }
}
