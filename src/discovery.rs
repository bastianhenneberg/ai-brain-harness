//! Reads the instance's discovery document.
//!
//! The harness only knows the domain — it is in the URL it was installed
//! from. Everything else is under `/.well-known/ai-brain`: where the MCP
//! endpoint is, where pairing happens, and which public client ID starts the
//! device flow.
//!
//! So the harness works against any self-hosted instance without compiled-in
//! paths.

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
    /// Part of the discovery contract but not used in the flow: the pairing
    /// response brings its own, more specific verification URL. The field
    /// stays so that a missing or renamed key fails on parsing instead of
    /// vanishing silently.
    #[expect(
        dead_code,
        reason = "never read: a required key, so a missing or renamed one fails parsing"
    )]
    pub verification_uri: String,
    /// Missing until `php artisan mcp:companion-client` has run on the
    /// instance. The instance reports that as `null` instead of inventing an
    /// ID, so we can tell the user exactly what to do instead of letting them
    /// run into an OAuth error.
    pub companion_client_id: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct Companion {
    pub provision_endpoint: String,
    pub devices_url: String,
}

/// Takes what a person types ("brain.example.com",
/// "<https://brain.example.com>", with or without a trailing slash) and turns
/// it into a usable base URL.
pub fn normalize_domain(input: &str) -> String {
    let trimmed = input.trim().trim_end_matches('/');

    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_string()
    } else {
        format!("https://{trimmed}")
    }
}

/// `scheme://host[:port]` of an address, lower-cased.
fn origin(address: &str) -> Option<String> {
    let (scheme, rest) = address.split_once("://")?;
    let host = rest.split(['/', '?', '#']).next()?;
    (!host.is_empty()).then(|| format!("{}://{}", scheme.to_lowercase(), host.to_lowercase()))
}

/// Unencrypted only to this machine: the client secret and every token go
/// over the base address afterwards.
pub fn require_secure_base(base_url: &str) -> Result<(), String> {
    let origin = origin(base_url).ok_or_else(|| format!("{base_url} is not an address."))?;
    if origin.starts_with("https://") {
        return Ok(());
    }
    let host = origin.trim_start_matches("http://");
    let host = host.rsplit_once(':').map_or(host, |(h, port)| {
        if port.chars().all(|c| c.is_ascii_digit()) {
            h
        } else {
            host
        }
    });
    if origin.starts_with("http://") && ["localhost", "127.0.0.1", "[::1]"].contains(&host) {
        return Ok(());
    }
    Err(format!(
        "{base_url} is not encrypted. The client secret and tokens would cross this address \
         in plain text — https:// only, or http:// to this machine (localhost)."
    ))
}

/// Every endpoint in the discovery document belongs to the same instance as
/// the base address. Otherwise a document could steer the client secret to a
/// foreign server.
fn require_same_origin(base_url: &str, discovery: &Discovery) -> Result<(), String> {
    let base = origin(base_url);
    for (name, address) in [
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
        if origin(address) != base {
            return Err(format!(
                "The discovery document of {base_url} sends {name} to {address} — another \
                 instance. Stopped, so that no secret goes there."
            ));
        }
    }
    Ok(())
}

pub fn fetch(base_url: &str) -> Result<Discovery, String> {
    require_secure_base(base_url)?;
    let url = format!("{base_url}/.well-known/ai-brain");

    let response = ureq::get(&url)
        .timeout(std::time::Duration::from_secs(30))
        .set("Accept", "application/json")
        .call()
        .map_err(|e| match e {
            ureq::Error::Status(404, _) => format!(
                "A server answers at {base_url}, but not AI Brain \
                 (no discovery document at /.well-known/ai-brain). Is the address right?"
            ),
            other => format!("{base_url} cannot be reached: {other}"),
        })?;

    let discovery: Discovery = response
        .into_json()
        .map_err(|e| format!("The discovery document of {base_url} cannot be read: {e}"))?;

    if discovery.product != "ai-brain" {
        return Err(format!(
            "Something else runs at {base_url} (product = \"{}\").",
            discovery.product
        ));
    }

    require_same_origin(base_url, &discovery)?;

    Ok(discovery)
}

#[cfg(test)]
mod tests {
    #[test]
    fn plain_http_only_to_this_machine() {
        assert!(super::require_secure_base("https://brain.example.com").is_ok());
        assert!(super::require_secure_base("http://localhost:8000").is_ok());
        assert!(super::require_secure_base("http://127.0.0.1").is_ok());
        assert!(super::require_secure_base("http://brain.example.com").is_err());
        assert!(super::require_secure_base("http://localhost.evil.example").is_err());
    }

    #[test]
    fn origin_compares_scheme_host_and_port() {
        assert_eq!(
            super::origin("https://Brain.example.com/mcp/brain"),
            super::origin("https://brain.example.com")
        );
        assert_ne!(
            super::origin("https://brain.example.com.evil.test/oauth"),
            super::origin("https://brain.example.com")
        );
        assert_ne!(
            super::origin("https://brain.example.com:8443/x"),
            super::origin("https://brain.example.com")
        );
    }
}
