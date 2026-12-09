//! Instanz-Steckbrief lesen.
//!
//! Die CLI kennt nur die Domain — sie steckt in der URL, mit der er
//! installiert wurde. Alles Weitere steht unter `/.well-known/ai-brain`:
//! wo der MCP-Endpunkt liegt, wo gekoppelt wird, und mit welcher öffentlichen
//! Client-ID der Device-Flow zu starten ist.
//!
//! Damit funktioniert die CLI gegen jede selbstgehostete Instanz, ohne
//! dass Pfade einkompiliert wären.

use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct Discovery {
    pub name: String,
    pub product: String,
    pub mcp: Mcp,
    pub oauth: OAuth,
    pub companion: Companion,
}

#[derive(Debug, Deserialize)]
pub struct Mcp {
    pub url: String,
    pub scope: String,
}

#[derive(Debug, Deserialize)]
pub struct OAuth {
    pub token_endpoint: String,
    pub device_authorization_endpoint: String,
    /// Gehört zum Steckbrief-Vertrag, wird aber im Ablauf nicht gebraucht:
    /// Die Antwort auf die Kopplungsanfrage liefert ihre eigene, konkretere
    /// Bestätigungs-URL mit. Das Feld bleibt, damit ein fehlender oder
    /// umbenannter Schlüssel beim Einlesen auffällt statt still zu verschwinden.
    #[allow(dead_code)]
    pub verification_uri: String,
    /// Fehlt, solange auf der Instanz `php artisan mcp:companion-client` nicht
    /// gelaufen ist. Die Instanz meldet das ehrlich als `null`, statt eine
    /// Kennung zu erfinden — wir können dem Nutzer deshalb genau sagen, was
    /// zu tun ist, statt ihn in einen OAuth-Fehler laufen zu lassen.
    pub companion_client_id: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct Companion {
    pub provision_endpoint: String,
    pub devices_url: String,
}

/// Nimmt entgegen, was ein Mensch tippt („brain.example.com",
/// „https://brain.example.com", mit oder ohne Schrägstrich am Ende) und macht
/// eine brauchbare Basis-URL daraus.
pub fn normalize_domain(input: &str) -> String {
    let trimmed = input.trim().trim_end_matches('/');

    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_string()
    } else {
        format!("https://{trimmed}")
    }
}

/// `scheme://host[:port]` einer Adresse, klein geschrieben.
fn herkunft(adresse: &str) -> Option<String> {
    let (schema, rest) = adresse.split_once("://")?;
    let wirt = rest.split(['/', '?', '#']).next()?;
    (!wirt.is_empty()).then(|| format!("{}://{}", schema.to_lowercase(), wirt.to_lowercase()))
}

/// Unverschlüsselt nur zum eigenen Rechner: Über die Basisadresse gehen danach
/// das Client-Secret und jedes Token.
pub fn sichere_basis(base_url: &str) -> Result<(), String> {
    let herkunft = herkunft(base_url).ok_or_else(|| format!("{base_url} ist keine Adresse."))?;
    if herkunft.starts_with("https://") {
        return Ok(());
    }
    let wirt = herkunft.trim_start_matches("http://");
    let wirt = wirt.rsplit_once(':').map_or(wirt, |(w, port)| {
        if port.chars().all(|c| c.is_ascii_digit()) {
            w
        } else {
            wirt
        }
    });
    if herkunft.starts_with("http://") && ["localhost", "127.0.0.1", "[::1]"].contains(&wirt) {
        return Ok(());
    }
    Err(format!(
        "{base_url} ist nicht verschlüsselt. Über diese Adresse gingen Client-Secret und \
         Tokens im Klartext — nur https://, oder http:// zum eigenen Rechner (localhost)."
    ))
}

/// Jeder Endpunkt im Steckbrief gehört zur selben Instanz wie die Basisadresse.
/// Sonst könnte ein Steckbrief das Client-Secret an einen fremden Server lenken.
fn gleiche_herkunft(base_url: &str, discovery: &Discovery) -> Result<(), String> {
    let basis = herkunft(base_url);
    for (name, adresse) in [
        ("mcp.url", &discovery.mcp.url),
        ("oauth.token_endpoint", &discovery.oauth.token_endpoint),
        (
            "oauth.device_authorization_endpoint",
            &discovery.oauth.device_authorization_endpoint,
        ),
        (
            "companion.provision_endpoint",
            &discovery.companion.provision_endpoint,
        ),
    ] {
        if herkunft(adresse) != basis {
            return Err(format!(
                "Der Steckbrief von {base_url} schickt {name} an {adresse} — eine andere \
                 Instanz. Abgebrochen, damit kein Geheimnis dorthin geht."
            ));
        }
    }
    Ok(())
}

pub fn fetch(base_url: &str) -> Result<Discovery, String> {
    sichere_basis(base_url)?;
    let url = format!("{base_url}/.well-known/ai-brain");

    let response = ureq::get(&url)
        .timeout(std::time::Duration::from_secs(30))
        .set("Accept", "application/json")
        .call()
        .map_err(|e| match e {
            ureq::Error::Status(404, _) => format!(
                "Unter {base_url} antwortet zwar ein Server, aber kein AI Brain \
                 (kein Steckbrief unter /.well-known/ai-brain). Stimmt die Adresse?"
            ),
            other => format!("{base_url} ist nicht erreichbar: {other}"),
        })?;

    let discovery: Discovery = response
        .into_json()
        .map_err(|e| format!("Der Steckbrief von {base_url} ist unlesbar: {e}"))?;

    if discovery.product != "ai-brain" {
        return Err(format!(
            "Unter {base_url} läuft etwas anderes (product = „{}“).",
            discovery.product
        ));
    }

    gleiche_herkunft(base_url, &discovery)?;

    Ok(discovery)
}

#[cfg(test)]
mod tests {
    #[test]
    fn klartext_nur_zum_eigenen_rechner() {
        assert!(super::sichere_basis("https://brain.example.com").is_ok());
        assert!(super::sichere_basis("http://localhost:8000").is_ok());
        assert!(super::sichere_basis("http://127.0.0.1").is_ok());
        assert!(super::sichere_basis("http://brain.example.com").is_err());
        assert!(super::sichere_basis("http://localhost.evil.example").is_err());
    }

    #[test]
    fn die_herkunft_vergleicht_schema_wirt_und_port() {
        assert_eq!(
            super::herkunft("https://Brain.example.com/mcp/brain"),
            super::herkunft("https://brain.example.com")
        );
        assert_ne!(
            super::herkunft("https://brain.example.com.evil.test/oauth"),
            super::herkunft("https://brain.example.com")
        );
        assert_ne!(
            super::herkunft("https://brain.example.com:8443/x"),
            super::herkunft("https://brain.example.com")
        );
    }
}
