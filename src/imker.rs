//! Keeper-Ordner aus imkr ins AI Brain spiegeln.
//!
//! **Was hier durchgeht.** Ein Keeper führt lokal einen Ordner: Briefings
//! seiner Bienen, seinen Stand, die Bienenliste, Berichte und Belege. Ohne
//! Spiegel ging er mit dem Rechner verloren, und niemand sonst sah, wer welche
//! Bienen steuert.
//!
//! **Eine Richtung.** `abgleichen` schiebt, was sich lokal geändert hat, und
//! nimmt heraus, was lokal fehlt. AI Brain schreibt nie zurück. `holen` gibt
//! einen Ordner nur heraus, wenn es ihn lokal nicht gibt — ein neuer Rechner
//! oder einer nach einem Absturz. Zwei schreibende Seiten an denselben Dateien
//! gäben Konflikte, die niemand sieht.
//!
//! **Ein Aufruf je Abgleich.** imkr ruft das jede Minute für jeden laufenden
//! Keeper. Die Arbeit — vergleichen, schicken, löschen — liegt hier, damit imkr
//! nur diesen Vertrag kennt und nicht die Werkzeuge dahinter.
//!
//! **`--json` ist ein Maschinenvertrag.** imkr liest die Zusammenfassung.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use base64::Engine;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::config;
use crate::mcp;
use crate::nachricht::flagge;

/// Grösste Datei, die gespiegelt wird. Dieselbe Grenze steht in AI Brain
/// (`ImkerDatei::GRENZE_BYTES`); hier nur, um eine zu grosse Datei zu
/// überspringen und zu nennen, statt sie hinzuschicken und abgewiesen zu
/// bekommen.
const GRENZE_BYTES: u64 = 10 * 1024 * 1024;

#[derive(Debug, Deserialize)]
struct Eintrag {
    pfad: String,
    pruefsumme: String,
}

#[derive(Debug, Deserialize)]
struct Liste {
    dateien: Option<Vec<Eintrag>>,
}

#[derive(Debug, Deserialize)]
struct Datei {
    pfad: Option<String>,
    #[serde(default)]
    inhalt: Option<String>,
    #[serde(default)]
    inhalt_base64: Option<String>,
}

/// `imker <abgleichen|holen|beendet> …`
pub fn fuehren(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("abgleichen") => abgleichen(&args[1..]),
        Some("holen") => holen(&args[1..]),
        Some("beendet") => beendet(&args[1..]),
        Some(anderes) => Err(format!(
            "`{anderes}` kenne ich nicht. Möglich: abgleichen, holen, beendet."
        )),
        None => Err(
            "`ai-brain-harness imker <abgleichen|holen|beendet> --rechner <r> --name <n> [--ordner <pfad>]`"
                .to_string(),
        ),
    }
}

/// Rechner, Name und — wo gebraucht — der Ordner.
fn adresse(args: &[String], mit_ordner: bool) -> Result<(String, String, Option<PathBuf>), String> {
    let rechner = flagge(args, "--rechner")
        .map(|(w, _)| w)
        .ok_or("`--rechner` fehlt.")?;
    let name = flagge(args, "--name")
        .map(|(w, _)| w)
        .ok_or("`--name` fehlt.")?;
    let ordner = flagge(args, "--ordner").map(|(w, _)| PathBuf::from(w));

    if mit_ordner && ordner.is_none() {
        return Err("`--ordner` fehlt.".to_string());
    }

    Ok((rechner, name, ordner))
}

fn pruefsumme(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// Die Dateien eines Keeper-Ordners mit Pfad relativ zum Ordner, sortiert.
///
/// Ausgelassen: Sperrdateien (`*.lock`, sie sagen nur, dass gerade jemand
/// schreibt), versteckte Dateien und Verweise. Ein Verweis zeigt womöglich
/// aus dem Ordner hinaus, und was er trifft, gehört nicht dem Keeper.
fn dateien(ordner: &Path) -> Vec<(String, PathBuf)> {
    let mut gefunden = Vec::new();
    let mut offen = vec![ordner.to_path_buf()];

    while let Some(dir) = offen.pop() {
        let Ok(eintraege) = std::fs::read_dir(&dir) else {
            continue;
        };

        for eintrag in eintraege.flatten() {
            let name = eintrag.file_name().to_string_lossy().into_owned();

            if name.starts_with('.') {
                continue;
            }

            let Ok(art) = eintrag.file_type() else {
                continue;
            };

            let pfad = eintrag.path();

            if art.is_dir() {
                offen.push(pfad);
            } else if art.is_file() && !name.ends_with(".lock") {
                if let Ok(relativ) = pfad.strip_prefix(ordner) {
                    let relativ = relativ
                        .components()
                        .map(|c| c.as_os_str().to_string_lossy().into_owned())
                        .collect::<Vec<_>>()
                        .join("/");
                    gefunden.push((relativ, pfad));
                }
            }
        }
    }

    gefunden.sort();
    gefunden
}

/// Was AI Brain vom Keeper hält: Pfad → Prüfsumme.
fn liste(
    connection: &config::Connection,
    token: &str,
    rechner: &str,
    name: &str,
) -> Result<HashMap<String, String>, String> {
    let roh = mcp::call_tool(
        connection,
        token,
        "imker-holen-tool",
        serde_json::json!({ "rechner": rechner, "name": name }),
    )?;
    let liste: Liste = serde_json::from_value(roh)
        .map_err(|e| format!("Antwort auf imker-holen-tool ist unlesbar: {e}"))?;

    Ok(liste
        .dateien
        .unwrap_or_default()
        .into_iter()
        .map(|e| (e.pfad, e.pruefsumme))
        .collect())
}

fn abgleichen(args: &[String]) -> Result<(), String> {
    let (rechner, name, ordner) = adresse(args, true)?;
    let ordner = ordner.unwrap_or_default();

    if !ordner.is_dir() {
        return Err(format!("{} ist kein Ordner.", ordner.display()));
    }

    let connection = config::load()?;
    let token = mcp::access_token(&connection)?;
    let dort = liste(&connection, &token, &rechner, &name)?;

    let mut geschickt = Vec::new();
    let mut uebersprungen = Vec::new();
    let mut fehler = Vec::new();
    let mut hier = std::collections::HashSet::new();

    for (pfad, datei) in dateien(&ordner) {
        hier.insert(pfad.clone());

        let groesse = std::fs::metadata(&datei).map(|m| m.len()).unwrap_or(0);

        if groesse > GRENZE_BYTES {
            uebersprungen.push(format!(
                "{pfad} ({groesse} Bytes, gespiegelt wird bis {GRENZE_BYTES})"
            ));
            continue;
        }

        let Ok(bytes) = std::fs::read(&datei) else {
            fehler.push(format!("{pfad}: nicht lesbar"));
            continue;
        };

        if dort.get(&pfad) == Some(&pruefsumme(&bytes)) {
            continue;
        }

        let mut nutzlast = serde_json::json!({ "rechner": rechner, "name": name, "pfad": pfad });

        // Text, wenn es Text ist: dann steht er in AI Brain lesbar und
        // durchsuchbar. Alles andere — Bildschirmfotos als Belege — als Base64.
        match String::from_utf8(bytes) {
            Ok(text) if !text.contains('\0') => nutzlast["inhalt"] = serde_json::json!(text),
            Ok(text) => {
                nutzlast["inhalt_base64"] = serde_json::json!(
                    base64::engine::general_purpose::STANDARD.encode(text.as_bytes())
                )
            }
            Err(e) => {
                nutzlast["inhalt_base64"] = serde_json::json!(
                    base64::engine::general_purpose::STANDARD.encode(e.as_bytes())
                )
            }
        }

        if let Some(zeit) = std::fs::metadata(&datei)
            .ok()
            .and_then(|m| m.modified().ok())
        {
            if let Ok(seit) = zeit.duration_since(std::time::UNIX_EPOCH) {
                nutzlast["geaendert"] = serde_json::json!(format!("@{}", seit.as_secs()));
            }
        }

        match mcp::call_tool(&connection, &token, "imker-melden-tool", nutzlast) {
            Ok(_) => geschickt.push(pfad),
            Err(e) => fehler.push(format!("{pfad}: {e}")),
        }
    }

    // Was lokal fehlt, fehlt auch dort: Der Spiegel zeigt den Ordner, wie er
    // ist. Gelöscht wird nur, was AI Brain diesem Keeper zuordnet.
    let mut geloescht = Vec::new();

    for pfad in dort.keys().filter(|p| !hier.contains(*p)) {
        let nutzlast =
            serde_json::json!({ "rechner": rechner, "name": name, "pfad": pfad, "loeschen": true });

        match mcp::call_tool(&connection, &token, "imker-melden-tool", nutzlast) {
            Ok(_) => geloescht.push(pfad.clone()),
            Err(e) => fehler.push(format!("{pfad}: {e}")),
        }
    }

    // Auch ohne Änderung: Der Keeper lebt.
    if geschickt.is_empty() && geloescht.is_empty() {
        let nutzlast = serde_json::json!({ "rechner": rechner, "name": name });

        if let Err(e) = mcp::call_tool(&connection, &token, "imker-melden-tool", nutzlast) {
            fehler.push(e);
        }
    }

    let zusammen = serde_json::json!({
        "geschickt": geschickt,
        "geloescht": geloescht,
        "uebersprungen": uebersprungen,
        "fehler": fehler,
    });

    if args.iter().any(|a| a == "--json") {
        println!("{zusammen}");
    } else {
        println!(
            "{name}: {} geschickt, {} gelöscht, {} übersprungen, {} Fehler",
            geschickt.len(),
            geloescht.len(),
            uebersprungen.len(),
            fehler.len()
        );

        for zeile in uebersprungen.iter().chain(fehler.iter()) {
            println!("  {zeile}");
        }
    }

    if fehler.is_empty() {
        Ok(())
    } else {
        Err(format!("{} Datei(en) nicht gespiegelt.", fehler.len()))
    }
}

/// Stellt einen Keeper-Ordner aus AI Brain wieder her. Nur in einen Ordner,
/// den es noch nicht gibt oder der leer ist: Ein vorhandener Ordner ist die
/// Arbeitskopie und gewinnt immer.
fn holen(args: &[String]) -> Result<(), String> {
    let (rechner, name, ordner) = adresse(args, true)?;
    let ordner = ordner.unwrap_or_default();

    let leer = std::fs::read_dir(&ordner)
        .map(|mut d| d.next().is_none())
        .unwrap_or(true);

    if !leer {
        return Err(format!(
            "{} gibt es schon — eine vorhandene Arbeitskopie wird nie überschrieben.",
            ordner.display()
        ));
    }

    let connection = config::load()?;
    let token = mcp::access_token(&connection)?;
    let dort = liste(&connection, &token, &rechner, &name)?;
    let mut geholt = 0usize;

    for pfad in dort.keys() {
        // AI Brain prüft Pfade beim Annehmen; hier noch einmal, weil daraus
        // ein Dateiname auf DIESEM Rechner wird.
        if pfad
            .split('/')
            .any(|teil| teil.is_empty() || teil == "." || teil == "..")
            || pfad.starts_with('/')
        {
            return Err(format!(
                "`{pfad}` ist kein Pfad innerhalb eines Keeper-Ordners."
            ));
        }

        let roh = mcp::call_tool(
            &connection,
            &token,
            "imker-holen-tool",
            serde_json::json!({ "rechner": rechner, "name": name, "pfad": pfad }),
        )?;
        let datei: Datei = serde_json::from_value(roh)
            .map_err(|e| format!("Antwort auf imker-holen-tool ist unlesbar: {e}"))?;

        if datei.pfad.is_none() {
            continue;
        }

        let bytes = match (datei.inhalt, datei.inhalt_base64) {
            (Some(text), _) => text.into_bytes(),
            (None, Some(b64)) => base64::engine::general_purpose::STANDARD
                .decode(b64)
                .map_err(|e| format!("{pfad}: {e}"))?,
            (None, None) => continue,
        };

        let ziel = ordner.join(pfad);

        if let Some(eltern) = ziel.parent() {
            std::fs::create_dir_all(eltern).map_err(|e| format!("{}: {e}", eltern.display()))?;
        }

        std::fs::write(&ziel, bytes).map_err(|e| format!("{}: {e}", ziel.display()))?;
        geholt += 1;
    }

    if args.iter().any(|a| a == "--json") {
        println!("{}", serde_json::json!({ "geholt": geholt }));
    } else {
        println!("{geholt} Datei(en) nach {} geholt.", ordner.display());
    }

    Ok(())
}

/// Der Keeper wurde abgemeldet. Er bleibt in AI Brain als Archiv stehen.
fn beendet(args: &[String]) -> Result<(), String> {
    let (rechner, name, _) = adresse(args, false)?;
    let connection = config::load()?;
    let token = mcp::access_token(&connection)?;
    mcp::call_tool(
        &connection,
        &token,
        "imker-melden-tool",
        serde_json::json!({ "rechner": rechner, "name": name, "beendet": true }),
    )?;

    println!("{name} ist in AI Brain als beendet vermerkt.");

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn der_ordner_wird_ohne_sperren_verstecktes_und_verweise_gelesen() {
        let ordner = std::env::temp_dir().join(format!("imker-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ordner);
        std::fs::create_dir_all(ordner.join("briefings")).unwrap();
        std::fs::write(ordner.join("keeper-stand.md"), "Stand").unwrap();
        std::fs::write(ordner.join("briefings/a.md"), "A").unwrap();
        std::fs::write(ordner.join("bees.lock"), "").unwrap();
        std::fs::write(ordner.join(".versteckt"), "").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("/etc/hostname", ordner.join("verweis")).unwrap();

        let pfade: Vec<String> = dateien(&ordner).into_iter().map(|(p, _)| p).collect();
        let _ = std::fs::remove_dir_all(&ordner);

        assert_eq!(
            pfade,
            vec!["briefings/a.md".to_string(), "keeper-stand.md".to_string()]
        );
    }
}
