//! Etwas mit dem Programm öffnen, das die Plattform dafür vorsieht.
//!
//! Eine Datei, einen Ordner, eine Adresse — die Weiche ist dieselbe, und
//! deshalb ist es eine Funktion und nicht drei.
//!
//! Vorher stand sie im Tray (`harness::oeffnen`, für das Protokoll). Mit dem
//! Einrichtungsassistenten braucht der Harness sie auch: Er öffnet
//! die Bestätigungsseite der Anmeldung, damit niemand eine Adresse abtippen
//! muss.

use std::process::Command;

/// Das Programm, mit dem diese Plattform öffnet, und was davor muss.
///
/// Rein, damit die Weiche ohne Prozess prüfbar ist — auf jedem Rechner, nicht
/// nur auf dem, für den der Zweig gilt.
#[must_use]
pub fn befehl() -> (&'static str, &'static [&'static str]) {
    if cfg!(target_os = "macos") {
        ("open", &[])
    } else if cfg!(windows) {
        // `explorer` statt `cmd /C start`: cmd.exe liest `&`, `|` und `^`
        // im Ziel als eigene Befehle, und Rusts Quoting schuetzt davor bei
        // cmd nicht. Eine Adresse, die die Instanz beim Koppeln liefert,
        // haette so vor der Bestaetigung einen zweiten Befehl starten
        // koennen. `explorer` gibt Adresse, Datei und Ordner unveraendert an
        // das zustaendige Programm.
        ("explorer", &[])
    } else {
        ("xdg-open", &[])
    }
}

/// Öffnen und nicht warten. `false` heisst: liess sich nicht starten.
///
/// **Der Rückgabewert ist der Punkt.** Vorher war das ein `let _ = …`, weil
/// ein nicht geöffnetes Protokoll kein Drama ist. Beim Anmelden ist es eines:
/// Wer glaubt, der Browser gehe auf, wartet darauf — und der Code, den er
/// eintippen müsste, steht dann unbeachtet im Terminal. Der Aufrufer muss
/// also erfahren, ob es geklappt hat.
///
/// Nicht erfahren kann er, ob wirklich ein Fenster kam: `xdg-open` liefert
/// auf manchen Systemen 0 und tut nichts. Deshalb zeigt der Assistent die
/// Adresse **immer** zusätzlich an, statt sich auf diesen Wert zu verlassen.
#[must_use]
pub fn jetzt(ziel: &str) -> bool {
    let (programm, vorab) = befehl();

    Command::new(programm).args(vorab).arg(ziel).spawn().is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jede_plattform_hat_ein_programm() {
        let (programm, _) = befehl();

        assert!(!programm.is_empty());
        assert!(
            ["open", "explorer", "xdg-open"].contains(&programm),
            "{programm}"
        );
    }

    /// Unter Windows nie ueber cmd.exe: dort waeren `&`, `|` und `^` in einer
    /// Adresse eigene Befehle.
    #[test]
    fn windows_oeffnet_ohne_kommandozeile() {
        if cfg!(windows) {
            let (programm, vorab) = befehl();

            assert_eq!(programm, "explorer");
            assert!(vorab.is_empty());
        }
    }
}
