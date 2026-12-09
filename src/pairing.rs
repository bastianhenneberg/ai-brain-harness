//! Kopplung über den Device Authorization Grant (RFC 8628).
//!
//! Der Grant ist hier nur der **Kanal**. Was am Ende herauskommt, ist nicht der
//! Zugangstoken, sondern ein eigener Gerätezugang: eigene Client-ID, eigenes
//! Secret, Besitzer ist der Mensch, der im Browser bestätigt hat. Erst dadurch
//! bleibt die Zurechnung pro Gerät erhalten — ein geteilter Token für alle
//! ai-brain-harnesss würde genau die Unterscheidung einebnen, um die es geht.

use crate::config::{self, Connection};
use crate::discovery;
use serde::Deserialize;
use std::io::Write;
use std::thread::sleep;
use std::time::{Duration, Instant};

#[derive(Debug, Deserialize)]
struct DeviceCodeResponse {
    device_code: String,
    user_code: String,
    verification_uri: String,
    verification_uri_complete: Option<String>,
    expires_in: u64,
    #[serde(default = "default_interval")]
    interval: u64,
}

fn default_interval() -> u64 {
    5
}

#[derive(Debug, Deserialize)]
struct TokenResponse {
    access_token: String,
}

#[derive(Debug, Deserialize)]
struct OAuthError {
    error: String,
    #[serde(default)]
    error_description: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ProvisionResponse {
    client_id: String,
    client_secret: String,
    device_name: String,
    owner: Owner,
}

#[derive(Debug, Deserialize)]
struct Owner {
    name: String,
}

pub fn connect(args: &[String]) -> Result<(), String> {
    let mut domain: Option<String> = None;
    let mut device_name: Option<String> = None;
    let mut configure_claude = true;
    let mut noch_einer = false;
    let mut browser = true;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--name" => {
                i += 1;
                device_name = Some(
                    args.get(i)
                        .ok_or_else(|| "--name needs a value.".to_string())?
                        .clone(),
                );
            }
            "--neu" => noch_einer = true,
            "--no-claude-config" => configure_claude = false,
            "--kein-browser" => browser = false,
            other if other.starts_with("--") => {
                return Err(format!("Unknown option: {other}"));
            }
            other => domain = Some(other.to_string()),
        }
        i += 1;
    }

    // Schon verbunden? Dann ist ein zweiter Lauf fast immer ein Versehen.
    //
    // Er wuerde naemlich nicht die bestehende Verbindung erneuern, sondern einen
    // ZWEITEN Geraetezugang anlegen: derselbe Rechner staende zweimal unter
    // „Meine Geraete", der neue startet mit der Grundausstattung statt der
    // gepflegten Auswahl, und die Zeiterfassung verteilt sich auf zwei Namen —
    // `started_by` ist der Geraetename.
    //
    // Der haeufigste Weg dorthin: Das Installationsskript riet frueher auch beim
    // blossen Update zu `connect`. Ein Update braucht das nicht; der Austausch
    // des Programms laesst die Verbindung unberuehrt.
    if !noch_einer {
        if let Ok(vorhanden) = config::load() {
            // Einrueckung ausdruecklich im Text: `main` stellt "Fehler: " voran,
            // und eine Zeilenfortsetzung im Quelltext wuerde die fuehrenden
            // Leerzeichen schlucken.
            let z = "\n           ";

            return Err([
                "This machine is connected already.".to_string(),
                format!("{z}Instance : {}", vorhanden.base_url),
                format!("{z}Device   : {}", vorhanden.device_name),
                z.to_string(),
                format!("{z}For an update, replacing the program is enough — the connection"),
                format!("{z}stays. Carry on with:"),
                z.to_string(),
                format!("{z}  ai-brain-harness status"),
                format!("{z}  ai-brain-harness sync --apply"),
                z.to_string(),
                format!("{z}If you really want a SECOND device access (say for a second"),
                format!("{z}account on this machine), ask for it explicitly:"),
                z.to_string(),
                format!("{z}  ai-brain-harness connect --new"),
                z.to_string(),
                format!("{z}To replace the connection: disconnect first, then connect."),
            ]
            .concat());
        }
    }

    // Kam das Programm vom Installationsskript einer Instanz, steht deren
    // Adresse schon fest — dann braucht `connect` kein Argument. Genau dafuer
    // liefert die Instanz das Skript selbst aus.
    let domain = match domain {
        Some(d) => d,
        None => gemerkte_instanz().ok_or_else(|| {
            "Which instance? Example:\n  ai-brain-harness connect brain.example.com\n\n             If the program came from an instance, its address is in\n             ~/.config/ai-brain-harness/instanz — it is not there."
                .to_string()
        })?,
    };

    let base_url = discovery::normalize_domain(&domain);

    println!("Asking {base_url} …");
    let instance = discovery::fetch(&base_url)?;

    let client_id = instance.oauth.companion_client_id.clone().ok_or_else(|| {
        format!(
            "{} has no CLI access yet.\n\
             Run this once on the instance:  php artisan mcp:companion-client",
            instance.name
        )
    })?;

    let device_name = device_name.unwrap_or_else(default_device_name);

    let device = request_device_code(
        &instance.oauth.device_authorization_endpoint,
        &client_id,
        &instance.mcp.scope,
    )?;

    let adresse = device
        .verification_uri_complete
        .as_deref()
        .unwrap_or(&device.verification_uri);

    // ## Code ZUERST, Browser danach
    //
    // Die Reihenfolge ist nicht Geschmack. Ein Browser, der aufgeht, nimmt
    // den Fokus — wer dann den Code sucht, muss das Terminal zurückholen.
    // Steht er vorher da, hat man ihn gelesen, bevor das Fenster kommt.
    //
    // Und er steht **immer** da, auch wenn der Browser aufgeht: `xdg-open`
    // liefert auf manchen Systemen 0 und tut nichts. Auf diesen Rückgabewert
    // zu bauen hiesse, jemanden auf ein Fenster warten zu lassen, das nicht
    // kommt — während die Angabe, die er braucht, ungelesen vor ihm steht.
    println!();
    println!("  Your code:  {}", device.user_code);
    println!();
    println!("  Confirm it at:");
    println!("  {adresse}");

    if browser && browser_sinnvoll() {
        if ai_brain_plattform::oeffnen::jetzt(adresse) {
            println!();
            println!("  (Browser opened — if none shows up, use the address above.)");
        } else {
            println!();
            println!("  (Could not open a browser — use the address above.)");
        }
    }

    println!();
    print!("Waiting for the confirmation ");
    let _ = std::io::stdout().flush();

    let access_token = poll_for_token(
        &instance.oauth.token_endpoint,
        &client_id,
        &device.device_code,
        device.interval,
        device.expires_in,
    )?;

    println!();
    println!("Confirmed. Setting up the device access …");

    let provisioned = provision(
        &instance.companion.provision_endpoint,
        &access_token,
        &device_name,
    )?;

    let connection = Connection {
        base_url: base_url.clone(),
        instance_name: instance.name.clone(),
        device_name: provisioned.device_name.clone(),
        client_id: provisioned.client_id,
        client_secret: provisioned.client_secret,
        token_endpoint: instance.oauth.token_endpoint.clone(),
        mcp_url: instance.mcp.url.clone(),
        scope: instance.mcp.scope.clone(),
        owner: provisioned.owner.name.clone(),
    };

    let stored = config::save(&connection)?;

    println!();
    println!("Done.");
    println!("  Device         : {}", connection.device_name);
    println!("  Belongs to     : {}", connection.owner);
    println!("  Stored in      : {}", stored.display());

    if configure_claude {
        match config::write_claude_config() {
            Ok(path) => {
                println!(
                    "  Claude Code    : entry \"ai-brain\" in {}",
                    path.display()
                );

                // Codex bringt `codex mcp add` mit und kennt sein TOML-Format
                // selbst — besser, als die config.toml von Hand zu schreiben.
                // Fehlt Codex, ist das kein Fehler, sondern der Normalfall.
                match config::write_codex_config() {
                    Ok(Some(stand)) => println!("  Codex          : {}", stand.wort()),
                    Ok(None) => {}
                    Err(err) => eprintln!("  Codex          : not registered ({err})"),
                }

                println!();
                println!("Restart your tools, then the commands are there.");
            }
            Err(err) => {
                // Kein Abbruch: die Kopplung ist gelungen und gespeichert. Nur
                // der bequeme Teil hat gehakt — das darf den Nutzer nicht um
                // das Ergebnis bringen.
                eprintln!();
                eprintln!("Note: Claude Code configuration not changed ({err}).");
                eprintln!("Add the MCP server \"ai-brain\" by hand, command: ai-brain-harness mcp");
            }
        }
    }

    println!();
    println!("You can revoke the device at any time at:");
    println!("  {}", instance.companion.devices_url);

    Ok(())
}

/// Lohnt es, hier einen Browser zu öffnen?
///
/// Unter macOS und Windows gibt es immer eine Oberfläche. Unter Linux nicht:
/// Auf einem Server über ssh würde `xdg-open` entweder scheitern oder — was
/// schlimmer ist — einen Textbrowser in dieselbe Sitzung starten und die
/// Ausgabe übernehmen, in der gerade der Code steht.
///
/// Gefragt wird deshalb nach einer Anzeige, nicht nach dem Betriebssystem.
fn browser_sinnvoll() -> bool {
    if cfg!(target_os = "macos") || cfg!(windows) {
        return true;
    }

    std::env::var_os("DISPLAY").is_some() || std::env::var_os("WAYLAND_DISPLAY").is_some()
}

fn request_device_code(
    endpoint: &str,
    client_id: &str,
    scope: &str,
) -> Result<DeviceCodeResponse, String> {
    ureq::post(endpoint)
        .timeout(std::time::Duration::from_secs(30))
        .set("Accept", "application/json")
        .send_form(&[("client_id", client_id), ("scope", scope)])
        .map_err(|e| format!("Cannot start pairing: {}", describe(e)))?
        .into_json()
        .map_err(|e| format!("The answer to the pairing request cannot be read: {e}"))
}

fn poll_for_token(
    endpoint: &str,
    client_id: &str,
    device_code: &str,
    interval: u64,
    expires_in: u64,
) -> Result<String, String> {
    let deadline = Instant::now() + Duration::from_secs(expires_in);
    let mut wait = Duration::from_secs(interval.max(1));

    loop {
        if Instant::now() >= deadline {
            return Err("The code has expired. Start the pairing again.".to_string());
        }

        sleep(wait);
        print!(".");
        let _ = std::io::stdout().flush();

        let attempt = ureq::post(endpoint)
            .timeout(std::time::Duration::from_secs(30))
            .set("Accept", "application/json")
            .send_form(&[
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                ("device_code", device_code),
                ("client_id", client_id),
            ]);

        match attempt {
            Ok(response) => {
                let token: TokenResponse = response
                    .into_json()
                    .map_err(|e| format!("The token answer cannot be read: {e}"))?;

                return Ok(token.access_token);
            }
            Err(ureq::Error::Status(code, response)) => {
                // Erst als Text lesen: ist es kein JSON (eine HTML-Fehlerseite
                // des Proxys, ein 500), sind Code und Anfang des Rumpfs das
                // Einzige, womit sich die Ursache finden lässt.
                let text = response.into_string().unwrap_or_default();
                let err: OAuthError = serde_json::from_str(&text).map_err(|_| {
                    let anfang: String = text.chars().take(200).collect();
                    format!("Error answer (HTTP {code}) is not JSON: {}", anfang.trim())
                })?;

                match err.error.as_str() {
                    // Der Normalfall, solange niemand bestätigt hat.
                    "authorization_pending" => continue,
                    // Der Server bittet um mehr Geduld — RFC 8628 verlangt,
                    // das Intervall dauerhaft zu erhöhen, nicht nur einmal.
                    "slow_down" => {
                        wait += Duration::from_secs(5);
                        continue;
                    }
                    "access_denied" => {
                        return Err("The pairing was declined in the browser.".to_string());
                    }
                    "expired_token" => {
                        return Err("The code has expired. Start the pairing again.".to_string());
                    }
                    other => {
                        let detail = err.error_description.unwrap_or_default();
                        return Err(format!("Pairing failed ({other}). {detail}"));
                    }
                }
            }
            Err(transport) => {
                return Err(format!("Lost the connection to the instance: {transport}"));
            }
        }
    }
}

fn provision(
    endpoint: &str,
    access_token: &str,
    device_name: &str,
) -> Result<ProvisionResponse, String> {
    ureq::post(endpoint)
        .timeout(std::time::Duration::from_secs(30))
        .set("Authorization", &format!("Bearer {access_token}"))
        .set("Accept", "application/json")
        .send_json(serde_json::json!({
            "device_name": device_name,
            "platform": platform_label(),
        }))
        .map_err(|e| format!("Could not create the device access: {}", describe(e)))?
        .into_json()
        .map_err(|e| format!("The provisioning answer cannot be read: {e}"))
}

/// Die Adresse, die das Installationsskript der Instanz hinterlassen hat.
///
/// Wer `curl -fsSL https://brain.example.com/install.sh | sh` ausfuehrt, hat
/// die Instanz bereits genannt — sie dann noch einmal eintippen zu muessen
/// waere eine ueberfluessige Gelegenheit, sich zu vertippen.
fn gemerkte_instanz() -> Option<String> {
    let pfad = crate::config::config_dir().ok()?.join("instanz");
    let inhalt = std::fs::read_to_string(pfad).ok()?;
    let adresse = inhalt.trim().to_string();

    if adresse.is_empty() {
        None
    } else {
        Some(adresse)
    }
}

/// Standard-Gerätename: `konto@rechner`.
///
/// Der blanke Hostname reicht nicht. Zwei Konten auf derselben Maschine
/// erzeugen sonst zwei Einträge mit identischem Namen — und weil dieser Name
/// in der Zeitstatistik als `started_by` erscheint, wäre die Auswertung pro
/// Gerät damit wertlos. Genau das ist beim ersten Feldtest passiert.
fn default_device_name() -> String {
    let host = gethostname::gethostname().to_string_lossy().to_string();

    let user = std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_default();

    if user.is_empty() {
        host
    } else {
        format!("{user}@{host}")
    }
}

fn platform_label() -> String {
    format!("{} {}", std::env::consts::OS, std::env::consts::ARCH)
}

/// ureq packt den Antworttext bei Statusfehlern in die Response — ohne das
/// Auslesen sieht der Nutzer nur „400 Bad Request" und weiß nichts.
fn describe(error: ureq::Error) -> String {
    match error {
        ureq::Error::Status(code, response) => {
            let body = response.into_string().unwrap_or_default();
            let trimmed = body.trim();

            if trimmed.is_empty() {
                format!("HTTP {code}")
            } else {
                format!("HTTP {code} — {trimmed}")
            }
        }
        other => other.to_string(),
    }
}
