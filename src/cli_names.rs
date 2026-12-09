//! English names for the command line.
//!
//! The harness grew up in German, and its German commands are a contract:
//! imkr, AI Brain's install scripts, autostart entries and services on every
//! machine call them. So the English names are a layer in front: `normalize`
//! turns an English command line into the one the modules understand, and
//! the German one passes through unchanged. Both keep working.

/// Commands whose English name differs: (English, internal).
const COMMANDS: &[(&str, &str)] = &[
    ("setup", "einrichten"),
    ("grant", "freigabe"),
    ("tasks", "aufgaben"),
    ("routines", "daueraufgaben"),
    ("scheduler", "taktgeber"),
    ("loop", "schleife"),
    ("usage", "verbrauch"),
    ("relay", "leitung"),
    ("memories", "erinnerungen"),
    ("jobs", "auftraege"),
    ("job", "auftrag"),
    ("job-report", "auftrag-melden"),
    ("message", "nachricht"),
    ("notice", "meldung"),
    ("keepers", "imker"),
    ("computer-mcp", "rechner-mcp"),
];

/// Actions (the word after the command): (internal command, English, internal).
const ACTIONS: &[(&str, &str, &str)] = &[
    ("nachricht", "contacts", "kontakte"),
    ("nachricht", "send", "senden"),
    ("nachricht", "fetch", "abholen"),
    ("nachricht", "confirm", "bestaetigen"),
    ("meldung", "send", "senden"),
    ("meldung", "read", "gelesen"),
    ("meldung", "confirm", "bestaetigen"),
    ("imker", "sync", "abgleichen"),
    ("imker", "fetch", "holen"),
    ("imker", "ended", "beendet"),
    ("leitung", "on", "an"),
    ("leitung", "off", "aus"),
    ("leitung", "service", "dienst"),
    ("leitung", "run", "laufen"),
    ("leitung", "no-autostart", "kein-autostart"),
    ("verbrauch", "on", "an"),
    ("verbrauch", "off", "aus"),
    ("verbrauch", "report", "melden"),
    ("verbrauch", "show", "zeigen"),
    ("verbrauch", "state", "stand"),
];

/// Second-level actions: (internal command, internal action, English, internal).
const SUBACTIONS: &[(&str, &str, &str, &str)] = &[
    ("verbrauch", "hook", "install", "einrichten"),
    ("verbrauch", "hook", "remove", "entfernen"),
    ("verbrauch", "hook", "on", "ein"),
    ("verbrauch", "hook", "off", "aus"),
];

/// Flags: (internal command, English, internal). The flag is renamed
/// wherever it stands in that command's arguments, up to a bare `--`.
const FLAGS: &[(&str, &str, &str)] = &[
    ("agent", "--continue", "--fortsetzen"),
    ("agent", "--write", "--schreibend"),
    ("agent", "--full-access", "--vollzugriff"),
    ("agent", "--timeout", "--zeitgrenze"),
    ("chat", "--continue", "--weiter"),
    ("chat", "--write", "--schreibend"),
    ("chat", "--full-access", "--vollzugriff"),
    ("auftrag", "--project", "--projekt"),
    ("auftrag", "--run", "--fahren"),
    ("auftrag", "--quiet", "--still"),
    ("daueraufgaben", "--run", "--fahren"),
    ("daueraufgaben", "--quiet", "--still"),
    ("einrichten", "--yes", "--ja"),
    ("einrichten", "--device", "--geraet"),
    ("einrichten", "--instance", "--instanz"),
    ("einrichten", "--no-browser", "--kein-browser"),
    ("einrichten", "--no-service", "--kein-dienst"),
    ("einrichten", "--no-tray", "--kein-tray"),
    ("einrichten", "--refresh-only", "--nur-auffrischen"),
    ("einrichten", "--show", "--zeigen"),
    ("erinnerungen", "--project", "--projekt"),
    ("erinnerungen", "--dir", "--verzeichnis"),
    ("erinnerungen", "--here-wins", "--hier-gewinnt"),
    ("erinnerungen", "--there-wins", "--dort-gewinnt"),
    ("erinnerungen", "--quiet", "--still"),
    ("freigabe", "--anyway", "--trotzdem"),
    ("imker", "--machine", "--rechner"),
    ("imker", "--folder", "--ordner"),
    ("leitung", "--duration", "--dauer"),
    ("meldung", "--kind", "--art"),
    ("meldung", "--machine", "--rechner"),
    ("meldung", "--session", "--sitzung"),
    ("meldung", "--window", "--fenster"),
    ("nachricht", "--from", "--von"),
    ("nachricht", "--to", "--ziel"),
    ("connect", "--no-browser", "--kein-browser"),
    ("connect", "--new", "--neu"),
    ("logs", "--lines", "--zeilen"),
    ("schleife", "--provider", "--anbieter"),
    ("schleife", "--base", "--basis"),
    ("schleife", "--register", "--eintragen"),
    ("schleife", "--continue", "--fortsetzen"),
    ("schleife", "--list", "--liste"),
    ("schleife", "--measure", "--messen"),
    ("schleife", "--model", "--modell"),
    ("schleife", "--no-ai-brain", "--ohne-ai-brain"),
    ("schleife", "--no-tools", "--ohne-werkzeuge"),
    ("schleife", "--rights", "--rechte"),
    ("schleife", "--key-variable", "--schluessel-variable"),
    ("schleife", "--sessions", "--sitzungen"),
    ("schleife", "--default", "--standard"),
    ("schleife", "--quiet", "--still"),
    ("select", "--all", "--alles"),
    ("select", "--add", "--dazu"),
    ("select", "--remove", "--weg"),
    ("select", "--set", "--setzen"),
    ("select", "--show", "--zeigen"),
    ("select", "--device", "--geraet"),
    ("sync", "--prune", "--aufraeumen"),
    ("sync", "--yes", "--ja"),
    ("sync", "--reason", "--grund"),
    ("taktgeber", "--install", "--einrichten"),
    ("taktgeber", "--remove", "--entfernen"),
    ("taktgeber", "--interval", "--takt"),
    ("tunnel", "--here", "--hier"),
    ("verbrauch", "--limit", "--grenze"),
    ("verbrauch", "--account", "--konto"),
    ("verbrauch", "--session", "--sitzung"),
    ("verbrauch", "--quiet", "--still"),
    ("verbrauch", "--from-hook", "--vom-hook"),
    ("verbrauch", "--show", "--zeigen"),
];

/// Values of a flag: (internal command, internal flag, English, internal).
const VALUES: &[(&str, &str, &str, &str)] = &[
    ("schleife", "--rechte", "control", "steuernd"),
    ("schleife", "--rechte", "read", "lesend"),
];

/// The command line as the modules understand it: English names turned into
/// the internal ones, everything else as it was.
pub fn normalize(args: Vec<String>) -> Vec<String> {
    let mut args = args;
    let Some(first) = args.first_mut() else {
        return args;
    };
    if let Some((_, internal)) = COMMANDS.iter().find(|(en, _)| *en == first.as_str()) {
        *first = (*internal).to_owned();
    }
    let command = args[0].clone();
    if let Some(action) = args.get_mut(1) {
        if let Some((_, _, internal)) = ACTIONS
            .iter()
            .find(|(c, en, _)| *c == command && *en == action.as_str())
        {
            *action = (*internal).to_owned();
        }
    }
    let action = args.get(1).cloned().unwrap_or_default();
    if let Some(sub) = args.get_mut(2) {
        if let Some((_, _, _, internal)) = SUBACTIONS
            .iter()
            .find(|(c, a, en, _)| *c == command && *a == action && *en == sub.as_str())
        {
            *sub = (*internal).to_owned();
        }
    }
    let mut flag_before: Option<String> = None;
    for arg in args.iter_mut().skip(1) {
        if arg == "--" {
            break;
        }
        if let Some((_, _, internal)) = FLAGS
            .iter()
            .find(|(c, en, _)| *c == command && *en == arg.as_str())
        {
            *arg = (*internal).to_owned();
        } else if let Some((_, _, _, internal)) = flag_before.as_deref().and_then(|flag| {
            VALUES
                .iter()
                .find(|(c, f, en, _)| *c == command && *f == flag && *en == arg.as_str())
        }) {
            *arg = (*internal).to_owned();
        }
        flag_before = arg.starts_with("--").then(|| arg.clone());
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(line: &str) -> Vec<String> {
        normalize(line.split(' ').map(str::to_owned).collect())
    }

    #[test]
    fn english_commands_reach_the_internal_ones() {
        assert_eq!(
            n("message send alice - --from me --to laptop"),
            n("nachricht senden alice - --von me --ziel laptop")
        );
        assert_eq!(
            n("notice send --kind done --machine m --session s --window 1 title"),
            n("meldung senden --art done --rechner m --sitzung s --fenster 1 title")
        );
        assert_eq!(
            n("keepers sync --machine m --name k --folder /f"),
            n("imker abgleichen --rechner m --name k --ordner /f")
        );
        assert_eq!(n("relay on --duration 30m"), n("leitung an --dauer 30m"));
        assert_eq!(n("usage hook install"), n("verbrauch hook einrichten"));
        assert_eq!(n("usage hook off"), n("verbrauch hook aus"));
        // `install` is no action of its own: only below `hook`.
        assert_eq!(n("usage install").join(" "), "verbrauch install");
        assert_eq!(n("loop --rights control"), n("schleife --rechte steuernd"));
        assert_eq!(n("setup --yes --no-tray"), n("einrichten --ja --kein-tray"));
    }

    #[test]
    fn german_lines_pass_unchanged() {
        let line = "nachricht senden alice - --von me --ziel laptop";
        assert_eq!(n(line).join(" "), line);
    }

    #[test]
    fn a_flag_of_another_command_and_text_after_double_dash_stay() {
        // `--to` is tunnel's own flag, not message's `--ziel`.
        assert_eq!(
            n("tunnel start --to host").join(" "),
            "tunnel start --to host"
        );
        assert_eq!(
            n("agent --continue x -- --write y").join(" "),
            "agent --fortsetzen x -- --write y"
        );
    }

    #[test]
    fn every_name_is_unique_within_its_command() {
        for (i, (c, en, _)) in FLAGS.iter().enumerate() {
            assert!(
                !FLAGS[i + 1..]
                    .iter()
                    .any(|(c2, en2, _)| c2 == c && en2 == en),
                "{c} {en} twice"
            );
        }
        for (en, internal) in COMMANDS {
            assert_ne!(en, internal);
            assert!(
                !COMMANDS.iter().any(|(_, i)| i == en),
                "{en} is also an internal name"
            );
        }
    }
}
