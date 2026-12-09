//! Prompts, and the rule for when none is asked.
//!
//! The important part is not asking but staying quiet: when ai-brain-harness
//! runs without a terminal (script, cron, agent), it must **never** ask. A
//! question nobody sees holds the run until the timeout hits, and the error
//! that follows looks like an instance outage when someone only waited for a "y".
//!
//! That is why the check lives here and not at every call site: whoever wants
//! to ask cannot get past [`darf_fragen`].

use std::io::{IsTerminal, Write};

/// May we ask at all?
///
/// `assume_yes` is the caller's `--yes`: whoever sets it has answered in
/// advance and does not want to be asked, not even at a terminal.
pub fn darf_fragen(assume_yes: bool) -> bool {
    !assume_yes && std::io::stdin().is_terminal()
}

/// Yes/no with an explicit default.
///
/// The default applies on a bare Enter and on end of input (Ctrl-D). It is
/// shown in the text so nobody has to guess what Enter means.
pub fn ja_nein(text: &str, default: bool) -> Result<bool, String> {
    let hint = if default { "[Y/n]" } else { "[y/N]" };

    print!("{text} {hint} ");
    std::io::stdout()
        .flush()
        .map_err(|e| format!("cannot write output: {e}"))?;

    let mut line = String::new();
    if std::io::stdin()
        .read_line(&mut line)
        .map_err(|e| format!("cannot read input: {e}"))?
        == 0
    {
        println!();

        return Ok(default);
    }

    Ok(match line.trim().to_lowercase().as_str() {
        "" => default,
        "j" | "ja" | "y" | "yes" => true,
        _ => false,
    })
}

/// Choice between several options, each named by a letter.
///
/// Empty input or end of input picks the default. Unknown input is not
/// silently read as the default but asked again: otherwise a typo leads to
/// something nobody wanted.
pub fn auswahl(text: &str, options: &[(char, &str)], default: char) -> Result<char, String> {
    loop {
        println!("{text}");

        for (key, description) in options {
            let mark = if *key == default { "*" } else { " " };
            println!("  {mark} {key}  {description}");
        }

        print!("> ");
        std::io::stdout()
            .flush()
            .map_err(|e| format!("cannot write output: {e}"))?;

        let mut line = String::new();
        if std::io::stdin()
            .read_line(&mut line)
            .map_err(|e| format!("cannot read input: {e}"))?
            == 0
        {
            println!();

            return Ok(default);
        }

        let input = line.trim().to_lowercase();

        if input.is_empty() {
            return Ok(default);
        }

        if let Some(first) = input.chars().next() {
            if options.iter().any(|(k, _)| *k == first) {
                return Ok(first);
            }
        }

        println!("Please press one of the keys shown.");
        println!();
    }
}
