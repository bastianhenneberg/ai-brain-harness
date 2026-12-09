//! A small Pusher client for Reverb.
//!
//! **Why by hand and not a crate.** The Pusher crates are either only the
//! server API (*sending* events over HTTP) or pull in tokio. The harness is
//! synchronous throughout (`ureq`), and what the line needs from the protocol
//! is small: connect, subscribe to a private channel, answer pings, read
//! events. It never sends anything over the socket — output goes as a POST
//! through AI Brain, because only there do the limits and the protocol apply.
//!
//! ## The protocol, as far as it is needed here
//!
//! ```text
//! ws(s)://host:port/app/KEY?protocol=7
//!   <- pusher:connection_established  {socket_id, activity_timeout}
//!   -> pusher:subscribe               {channel, auth}
//!   <- pusher_internal:subscription_succeeded
//!   <- geraet.eingabe                 {channel, data: "<JSON as a string>"}
//!   <-> pusher:ping / pusher:pong
//! ```
//!
//! **`data` is a string with JSON inside**, not an object — that is how
//! Laravel sends every event. [`read_frame`] accepts both anyway, so a fake
//! or a future server does not trip over this detail.

use std::net::TcpStream;
use std::time::{Duration, Instant};

use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

/// Upper bound for connecting and subscribing.
const SETUP_TIMEOUT: Duration = Duration::from_secs(15);

/// How long to wait for a `pusher:pong` before the line counts as dead.
const PONG_TIMEOUT: Duration = Duration::from_secs(30);

/// A frame, as far as it matters here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rahmen {
    pub ereignis: String,
    pub kanal: Option<String>,
    /// The payload as JSON text, whether it came as a string or as an
    /// object.
    pub daten: String,
}

/// Reads a Pusher frame. `None` for anything that is not a frame.
pub fn read_frame(text: &str) -> Option<Rahmen> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    let ereignis = value.get("event")?.as_str()?.to_string();
    let kanal = value
        .get("channel")
        .and_then(|k| k.as_str())
        .map(str::to_string);

    let daten = match value.get("data") {
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(serde_json::Value::Null) | None => "{}".to_string(),
        Some(other) => other.to_string(),
    };

    Some(Rahmen {
        ereignis,
        kanal,
        daten,
    })
}

/// The socket address.
///
/// `client` and `version` are informational for Reverb; `protocol=7` is the
/// version pusher-js speaks today.
pub fn url(scheme: &str, host: &str, port: u16, app_key: &str) -> String {
    let ws = if scheme == "https" { "wss" } else { "ws" };

    format!(
        "{ws}://{host}:{port}/app/{app_key}?protocol=7&client=ai-brain-harness&version={}",
        env!("CARGO_PKG_VERSION")
    )
}

/// An open connection.
pub struct Verbindung {
    ws: WebSocket<MaybeTlsStream<TcpStream>>,
    pub socket_id: String,
    /// After this much silence the client pings on its own (`activity_timeout`).
    idle: Duration,
    last_seen: Instant,
    ping_sent: Option<Instant>,
}

impl Verbindung {
    /// Connects and waits for `pusher:connection_established`.
    pub fn oeffnen(address: &str) -> Result<Self, String> {
        let (ws, _) = tungstenite::connect(address)
            .map_err(|e| format!("Reverb at {} is not reachable: {e}", without_query(address)))?;

        let mut conn = Verbindung {
            ws,
            socket_id: String::new(),
            idle: Duration::from_secs(120),
            last_seen: Instant::now(),
            ping_sent: None,
        };

        // Short, because the line needs its own clock between two reads too:
        // gaps in the input are skipped after 300 ms.
        conn.set_read_timeout(Duration::from_millis(100))?;

        let frame = conn.wait_for(|r| {
            r.ereignis == "pusher:connection_established" || r.ereignis == "pusher:error"
        })?;

        if frame.ereignis == "pusher:error" {
            return Err(format!("Reverb refuses the connection: {}", frame.daten));
        }

        let data: serde_json::Value = serde_json::from_str(&frame.daten)
            .map_err(|e| format!("Cannot read connection_established: {e}"))?;

        conn.socket_id = data
            .get("socket_id")
            .and_then(|s| s.as_str())
            .ok_or("connection_established ohne socket_id")?
            .to_string();

        // Reverb says 30 s; a missing or absurdly small value must not cause
        // a ping storm.
        if let Some(secs) = data
            .get("activity_timeout")
            .and_then(serde_json::Value::as_u64)
        {
            conn.idle = Duration::from_secs(secs.clamp(10, 600));
        }

        Ok(conn)
    }

    /// Subscribes to a private channel with a ready-made signature.
    pub fn abonnieren(&mut self, channel: &str, auth: &str) -> Result<(), String> {
        self.send(serde_json::json!({
            "event": "pusher:subscribe",
            "data": { "channel": channel, "auth": auth },
        }))?;

        let frame = self.wait_for(|r| {
            r.ereignis == "pusher_internal:subscription_succeeded"
                || r.ereignis == "pusher:subscription_error"
                || r.ereignis == "pusher:error"
        })?;

        if frame.ereignis != "pusher_internal:subscription_succeeded" {
            return Err(format!(
                "Subscription to {channel} refused: {}",
                frame.daten
            ));
        }

        Ok(())
    }

    /// The next frame that is not protocol noise — or `None` if nothing came
    /// within the read timeout.
    ///
    /// Ping and pong are handled here. An `Err` means: this connection is
    /// dead, build a new one.
    pub fn naechster(&mut self) -> Result<Option<Rahmen>, String> {
        if let Some(since) = self.ping_sent {
            if since.elapsed() > PONG_TIMEOUT {
                return Err("Reverb no longer answers ping.".to_string());
            }
        } else if self.last_seen.elapsed() > self.idle {
            self.send(serde_json::json!({ "event": "pusher:ping", "data": {} }))?;
            self.ping_sent = Some(Instant::now());
        }

        let Some(frame) = self.read()? else {
            return Ok(None);
        };

        match frame.ereignis.as_str() {
            "pusher:ping" => {
                self.send(serde_json::json!({ "event": "pusher:pong", "data": {} }))?;
                Ok(None)
            }
            "pusher:pong" => Ok(None),
            "pusher:error" => {
                // 4000–4099: do not retry; anything else: reconnect. Both are
                // the same for the line — the connection is gone.
                Err(format!("Reverb reports an error: {}", frame.daten))
            }
            _ => Ok(Some(frame)),
        }
    }

    /// Hang up cleanly. Errors do not matter — this is the end anyway.
    pub fn schliessen(mut self) {
        let _ = self.ws.close(None);
        let _ = self.ws.flush();
    }

    fn set_read_timeout(&mut self, timeout: Duration) -> Result<(), String> {
        let tcp = match self.ws.get_mut() {
            MaybeTlsStream::Plain(s) => s,
            MaybeTlsStream::Rustls(s) => s.get_mut(),
            _ => return Err("Unknown socket kind.".to_string()),
        };

        tcp.set_read_timeout(Some(timeout))
            .map_err(|e| format!("Cannot set the read timeout: {e}"))
    }

    fn send(&mut self, value: serde_json::Value) -> Result<(), String> {
        self.ws
            .send(Message::text(value.to_string()))
            .map_err(|e| format!("Sending to Reverb failed: {e}"))
    }

    /// A frame, or `None` once the read timeout has passed.
    fn read(&mut self) -> Result<Option<Rahmen>, String> {
        match self.ws.read() {
            Ok(Message::Text(text)) => {
                self.last_seen = Instant::now();
                self.ping_sent = None;
                Ok(read_frame(text.as_str()))
            }
            Ok(Message::Close(_)) => Err("Reverb closed the connection.".to_string()),
            Ok(_) => {
                // tungstenite answers WebSocket ping/pong itself; that is a
                // sign of life too.
                self.last_seen = Instant::now();
                Ok(None)
            }
            Err(tungstenite::Error::Io(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                Ok(None)
            }
            Err(e) => Err(format!("Reading from Reverb failed: {e}")),
        }
    }

    fn wait_for(&mut self, matches: impl Fn(&Rahmen) -> bool) -> Result<Rahmen, String> {
        let start = Instant::now();

        while start.elapsed() < SETUP_TIMEOUT {
            if let Some(frame) = self.read()? {
                if matches(&frame) {
                    return Ok(frame);
                }
            }
        }

        Err(format!(
            "Reverb did not answer within {} s.",
            SETUP_TIMEOUT.as_secs()
        ))
    }
}

/// The address without its query part — for messages.
fn without_query(address: &str) -> &str {
    address.split('?').next().unwrap_or(address)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_as_string_like_laravel() {
        let r = read_frame(
            r#"{"event":"geraet.eingabe","channel":"private-geraet.7.eingabe","data":"{\"art\":\"erstbild\"}"}"#,
        )
        .unwrap();

        assert_eq!(r.ereignis, "geraet.eingabe");
        assert_eq!(r.kanal.as_deref(), Some("private-geraet.7.eingabe"));
        assert_eq!(r.daten, r#"{"art":"erstbild"}"#);
    }

    #[test]
    fn data_as_object_works_too() {
        let r = read_frame(r#"{"event":"pusher:ping","data":{}}"#).unwrap();
        assert_eq!(r.daten, "{}");
        assert_eq!(r.kanal, None);
    }

    #[test]
    fn not_a_frame() {
        assert_eq!(read_frame("kaputt"), None);
        assert_eq!(read_frame(r#"{"data":"x"}"#), None);
    }

    #[test]
    fn address_follows_the_scheme() {
        assert!(url("https", "brain.example", 443, "k")
            .starts_with("wss://brain.example:443/app/k?protocol=7"));
        assert!(url("http", "127.0.0.1", 8080, "k").starts_with("ws://127.0.0.1:8080/app/k?"));
    }
}
