//! Pairing via the Device Authorization Grant (RFC 8628).
//!
//! The grant is only the **channel** here. What comes out at the end is not
//! the access token but a device access of its own: its own client id, its own
//! secret, owned by the person who confirmed in the browser. Only that keeps
//! attribution per device — one shared token for every harness would flatten
//! exactly the distinction this is about.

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

/// What `connect` was asked to do.
struct Options {
    domain: Option<String>,
    device_name: Option<String>,
    configure_claude: bool,
    another: bool,
    browser: bool,
}

pub fn connect(args: &[String]) -> Result<(), String> {
    let options = parse_options(args)?;

    if !options.another {
        refuse_if_connected()?;
    }

    // ----------------------------------------------------- discovery ----
    let (base_url, instance, client_id) = discover(options.domain)?;

    let device_name = options.device_name.unwrap_or_else(default_device_name);

    // --------------------------------------------------- device flow ----
    let access_token = device_flow(&instance, &client_id, options.browser)?;

    // ---------------------------------------------------------- save ----
    println!();
    println!("Confirmed. Setting up the device access …");

    save(&base_url, &instance, &access_token, &device_name)?;

    if options.configure_claude {
        configure_tools();
    }

    println!();
    println!("You can revoke the device at any time at:");
    println!("  {}", instance.companion.devices_url);

    Ok(())
}

fn parse_options(args: &[String]) -> Result<Options, String> {
    let mut options = Options {
        domain: None,
        device_name: None,
        configure_claude: true,
        another: false,
        browser: true,
    };

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--name" => {
                i += 1;
                options.device_name = Some(
                    args.get(i)
                        .ok_or_else(|| "--name needs a value.".to_string())?
                        .clone(),
                );
            }
            "--neu" => options.another = true,
            "--no-claude-config" => options.configure_claude = false,
            "--kein-browser" => options.browser = false,
            other if other.starts_with("--") => {
                return Err(format!("Unknown option: {other}"));
            }
            other => options.domain = Some(other.to_string()),
        }
        i += 1;
    }

    Ok(options)
}

/// Connected already? Then a second run is almost always a mistake.
///
/// It would not renew the existing connection but create a SECOND device
/// access: the same machine would show up twice under "My devices", the new
/// one starts with the defaults instead of the curated selection, and time
/// tracking splits across two names — `started_by` is the device name.
///
/// The usual way there: running `connect` again after an update. An update
/// does not need it; replacing the program leaves the connection alone.
fn refuse_if_connected() -> Result<(), String> {
    if let Ok(existing) = config::load() {
        // Indentation spelled out in the text: `main` puts an error prefix
        // in front, and a line continuation in the source would swallow
        // the leading spaces.
        let z = "\n           ";

        return Err([
            "This machine is connected already.".to_string(),
            format!("{z}Instance : {}", existing.base_url),
            format!("{z}Device   : {}", existing.device_name),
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

    Ok(())
}

/// Finds the instance and its CLI client: base URL, discovery document,
/// client id.
fn discover(domain: Option<String>) -> Result<(String, discovery::Discovery, String), String> {
    // If the program came from an instance's install script, its address is
    // known already — then `connect` needs no argument. That is why the
    // instance serves the script itself.
    let domain = match domain {
        Some(d) => d,
        None => remembered_instance().ok_or_else(|| {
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

    Ok((base_url, instance, client_id))
}

/// The device flow: request a code, show it, wait for the confirmation.
/// Returns the access token.
fn device_flow(
    instance: &discovery::Discovery,
    client_id: &str,
    browser: bool,
) -> Result<String, String> {
    let device = request_device_code(
        &instance.oauth.device_authorization_endpoint,
        client_id,
        &instance.mcp.scope,
    )?;

    let address = device
        .verification_uri_complete
        .as_deref()
        .unwrap_or(&device.verification_uri);

    // ## Code FIRST, browser after
    //
    // The order is not taste. A browser that opens takes the focus — whoever
    // then looks for the code has to bring the terminal back. Printed before,
    // it has been read before the window comes.
    //
    // And it is printed **always**, even when the browser opens: `xdg-open`
    // returns 0 on some systems and does nothing. Relying on that exit code
    // would leave someone waiting for a window that never comes, while the
    // detail they need sits unread in front of them.
    println!();
    println!("  Your code:  {}", device.user_code);
    println!();
    println!("  Confirm it at:");
    println!("  {address}");

    if browser && browser_makes_sense() {
        if ai_brain_plattform::oeffnen::jetzt(address) {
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

    poll_for_token(
        &instance.oauth.token_endpoint,
        client_id,
        &device.device_code,
        device.interval,
        device.expires_in,
    )
}

/// Turns the confirmed grant into a device access of its own and stores it.
fn save(
    base_url: &str,
    instance: &discovery::Discovery,
    access_token: &str,
    device_name: &str,
) -> Result<(), String> {
    let provisioned = provision(
        &instance.companion.provision_endpoint,
        access_token,
        device_name,
    )?;

    let connection = Connection {
        base_url: base_url.to_string(),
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

    Ok(())
}

/// Registers the MCP server with Claude Code and, if present, Codex.
fn configure_tools() {
    match config::write_claude_config() {
        Ok(path) => {
            println!(
                "  Claude Code    : entry \"ai-brain\" in {}",
                path.display()
            );

            // Codex ships `codex mcp add` and knows its own TOML format —
            // better than writing config.toml by hand. Codex missing is not
            // an error but the normal case.
            match config::write_codex_config() {
                Ok(Some(state)) => println!("  Codex          : {}", state.wort()),
                Ok(None) => {}
                Err(err) => eprintln!("  Codex          : not registered ({err})"),
            }

            println!();
            println!("Restart your tools, then the commands are there.");
        }
        Err(err) => {
            // No abort: the pairing worked and is stored. Only the
            // convenience part failed — that must not cost the user the
            // result.
            eprintln!();
            eprintln!("Note: Claude Code configuration not changed ({err}).");
            eprintln!("Add the MCP server \"ai-brain\" by hand, command: ai-brain-harness mcp");
        }
    }
}

/// Is it worth opening a browser here?
///
/// macOS and Windows always have a desktop. Linux does not: on a server over
/// ssh, `xdg-open` would either fail or — worse — start a text browser in the
/// same session and take over the output that shows the code.
///
/// So the question is whether there is a display, not which OS this is.
fn browser_makes_sense() -> bool {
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
                // Read as text first: if it is not JSON (a proxy's HTML error
                // page, a 500), status code and the start of the body are all
                // there is to find the cause with.
                let text = response.into_string().unwrap_or_default();
                let err: OAuthError = serde_json::from_str(&text).map_err(|_| {
                    let start: String = text.chars().take(200).collect();
                    format!("Error answer (HTTP {code}) is not JSON: {}", start.trim())
                })?;

                match err.error.as_str() {
                    // The normal case as long as nobody has confirmed.
                    "authorization_pending" => {}
                    // The server asks for more patience — RFC 8628 requires
                    // raising the interval for good, not just once.
                    "slow_down" => {
                        wait += Duration::from_secs(5);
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

/// The address the instance's install script left behind.
///
/// Whoever runs `curl -fsSL https://brain.example.com/install.sh | sh` has
/// named the instance already — typing it again would be a needless chance to
/// mistype it.
fn remembered_instance() -> Option<String> {
    let path = crate::config::config_dir().ok()?.join("instanz");
    let content = std::fs::read_to_string(path).ok()?;
    let address = content.trim().to_string();

    if address.is_empty() {
        None
    } else {
        Some(address)
    }
}

/// Default device name: `account@machine`.
///
/// The bare hostname is not enough. Two accounts on the same machine would
/// otherwise create two entries with the same name — and since that name
/// shows up as `started_by` in the time statistics, per-device numbers would
/// be worthless.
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

/// On status errors ureq puts the body into the response — without reading
/// it the user only sees "400 Bad Request" and learns nothing.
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
        other @ ureq::Error::Transport(_) => other.to_string(),
    }
}
