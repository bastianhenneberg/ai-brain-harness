//! HTTP to Brain.

use std::time::Duration;

use super::prozess::Abort;
use super::HTTP_TIMEOUT;
use crate::config::Connection;
use crate::mcp;

#[derive(Debug)]
pub(super) enum HttpError {
    /// 403: ownership or permission missing. Do not retry in circles.
    Forbidden(String),
    /// 409: Brain ended the tap; start over, with a full screen.
    Gone,
    /// 404: unknown, expired, foreign or already done.
    NotFound(String),
    /// 422: block too large (then with `grenze` and `gewicht`), or a refused
    /// payload (Laravel validation, without the two).
    TooLarge {
        reason: String,
        limit: Option<u64>,
        weight: Option<u64>,
    },
    Other(String),
}

impl HttpError {
    pub(super) fn into_abort(self) -> Abort {
        match self {
            HttpError::Forbidden(reason) => Abort::Fatal(format!(
                "AI Brain refuses the relay: {reason} — hanging up, no retry."
            )),
            HttpError::Gone => Abort::Retry("AI Brain reports 409.".to_string()),
            HttpError::TooLarge { reason, .. }
            | HttpError::NotFound(reason)
            | HttpError::Other(reason) => Abort::Retry(reason),
        }
    }
}

pub(super) fn api_url(c: &Connection, path: &str) -> String {
    format!("{}/api/v1/{path}", c.base_url.trim_end_matches('/'))
}

/// What the instance names as the reason: `message` (Laravel) or `fehler`.
pub(super) fn reason(answer: ureq::Response) -> String {
    reason_from(&answer.into_string().unwrap_or_default())
}

/// The readable part of an error answer. An HTML page (say from the proxy
/// while Brain restarts) is not dumped into the log.
pub(super) fn reason_from(text: &str) -> String {
    if text.trim_start().starts_with('<') {
        return "HTML page instead of JSON (proxy or restart?)".to_string();
    }

    serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .and_then(|v| {
            v.get("message")
                .or_else(|| v.get("fehler"))
                .and_then(|m| m.as_str())
                .map(str::to_string)
        })
        .unwrap_or_else(|| text.chars().take(300).collect())
}

/// A request to `/api/v1/…`, with a fresh token on 401.
///
/// The body goes as a finished string: exactly the one whose weight the
/// bundler measured. `send_json` would serialize again; the same today, but
/// the limit hangs on this one byte counter.
pub(super) fn request(
    c: &Connection,
    method: &str,
    path: &str,
    body: Option<&str>,
) -> Result<String, HttpError> {
    request_with_timeout(c, method, path, body, HTTP_TIMEOUT)
}

/// The same with its own timeout.
///
/// For calls on a path that must not wait for anything: the tray reads
/// `leitung status --json` every two seconds, and an instance not answering
/// for 15 s would leave a visibly hanging tray.
pub(super) fn request_with_timeout(
    c: &Connection,
    method: &str,
    path: &str,
    body: Option<&str>,
    timeout: Duration,
) -> Result<String, HttpError> {
    for attempt in 0..2 {
        let token = mcp::access_token(c).map_err(HttpError::Other)?;

        let request = ureq::request(method, &api_url(c, path))
            .timeout(timeout)
            .set("Accept", "application/json")
            .set("Authorization", &format!("Bearer {token}"));

        let answer = match body {
            Some(r) => request
                .set("Content-Type", "application/json")
                .send_string(r),
            None => request.call(),
        };

        return match answer {
            Ok(a) => Ok(a.into_string().unwrap_or_default()),
            Err(ureq::Error::Status(401, _)) if attempt == 0 => {
                mcp::token_verwerfen();
                continue;
            }
            Err(ureq::Error::Status(403, a)) => Err(HttpError::Forbidden(reason(a))),
            Err(ureq::Error::Status(409, _)) => Err(HttpError::Gone),
            Err(ureq::Error::Status(404, a)) => {
                Err(HttpError::NotFound(format!("{path}: 404 {}", reason(a))))
            }
            Err(ureq::Error::Status(422, a)) => {
                let text = a.into_string().unwrap_or_default();
                let value = serde_json::from_str::<serde_json::Value>(&text).ok();
                let number = |field: &str| value.as_ref()?.get(field)?.as_u64();

                Err(HttpError::TooLarge {
                    reason: format!("{path}: 422 {text}"),
                    limit: number("grenze"),
                    weight: number("gewicht"),
                })
            }
            Err(ureq::Error::Status(code, a)) => {
                Err(HttpError::Other(format!("{path}: {code} {}", reason(a))))
            }
            Err(e) => Err(HttpError::Other(format!("{path}: {e}"))),
        };
    }

    Err(HttpError::Other(format!(
        "{path}: 401 even with a fresh token."
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_error_page_stays_out_of_the_log() {
        assert_eq!(
            reason_from("<!doctype html>\n<html><title>NetBird Service</title>"),
            "HTML page instead of JSON (proxy or restart?)"
        );
        assert_eq!(reason_from(r#"{"message":"too large"}"#), "too large");
        assert_eq!(reason_from(&"x".repeat(1000)).len(), 300);
    }
}
