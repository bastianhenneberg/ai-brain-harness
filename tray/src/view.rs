//! What the tray shows — pure, without D-Bus, windows or a clock.
//!
//! The whole "what does the user see" decision lives here. It is kept apart
//! from the bar because macOS and Windows have a different bar but should
//! show the same thing — and a module without platform code is the only one
//! that can be tested on every machine.

use serde::{Deserialize, Deserializer};

/// What `ai-brain-harness leitung status --json` returns.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Status {
    #[serde(rename = "an")]
    pub on: bool,
    #[serde(rename = "bis")]
    pub until: Option<i64>,
    /// Why the relay is on or off: `von Hand`, `automatisch`, `abgeschaltet`
    /// or `aus`. `None` means the harness predates the field.
    ///
    /// Needed because an automatic relay has NO `bis`. Without this word the
    /// bar would say "off" next to a relay that is up — the very mix-up that
    /// was a bug once already.
    #[serde(default, rename = "grund")]
    pub reason: Option<String>,
    #[serde(rename = "prozess")]
    pub process: Option<u32>,
    #[serde(rename = "lage")]
    pub situation: Option<Situation>,
    #[serde(rename = "protokoll")]
    pub log: Option<String>,
    /// Two layers on purpose:
    ///
    /// * `None` — the field is missing, the harness predates it.
    /// * `Some(None)` — the harness knows the field and says: no access stored.
    /// * `Some(Some(_))` — connected, with instance and device name.
    ///
    /// A plain `Option` could not tell "don't know" from "no", and that
    /// mix-up was the complaint: the tray looked "not connected" while it
    /// simply knew nothing.
    ///
    /// `deserialize_with` is required, not decoration: for a bare
    /// `Option<Option<_>>` serde turns an explicit `null` into the same value
    /// as a missing field, which drops exactly the distinction that matters
    /// here. Going through a plain `Option` wrapped in `Some` keeps it.
    #[serde(default, deserialize_with = "double_option", rename = "verbindung")]
    pub connection: Option<Option<Connection>>,
}

fn double_option<'de, D>(deserializer: D) -> Result<Option<Option<Connection>>, D::Error>
where
    D: Deserializer<'de>,
{
    Option::deserialize(deserializer).map(Some)
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Connection {
    #[serde(rename = "instanz")]
    pub instance: String,
    #[serde(rename = "geraet")]
    pub device: String,
    #[serde(default)]
    pub basis: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Situation {
    #[serde(rename = "stand")]
    pub status: String,
    #[serde(rename = "grund")]
    pub reason: Option<String>,
    pub pane: Option<String>,
    /// Which channels have granted this machine.
    ///
    /// Empty means "no information": an older harness, or a relay switched
    /// on by hand, which needs no grant.
    #[serde(default, rename = "freigaben")]
    pub grants: Vec<String>,
}

/// What the tray knows right now.
///
/// `Known` is much larger than the other variants, so clippy suggests a `Box`.
/// Not here: there is **exactly one** of these values, it sits in the tray
/// state and is replaced every two seconds. The lint targets many instances —
/// a collection, a queue, a return value in a loop. An indirection that saves
/// a few dozen bytes of stack and puts a `Box` into every match only makes
/// the code harder to read.
#[derive(Debug)]
#[allow(clippy::large_enum_variant)]
pub enum Knowledge {
    /// Not asked yet.
    Unknown,
    Known(Status),
    /// The harness did not answer, or answered unreadably.
    Error(String),
}

/// The colour of the icon. It tells about the CONNECTION; that the relay is
/// running is shown by the fill.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Color {
    /// No access stored, or we don't know.
    Grey,
    /// Connected, relay off — the resting state, and not an error.
    Blue,
    /// The relay is running and transmitting.
    Green,
    /// In between: connecting, or no answer yet.
    Yellow,
    /// Something is wrong.
    Red,
}

impl Color {
    /// RGB as drawn. Strong tones: the icon is 22 pixels and sits next to
    /// other icons in other themes.
    pub fn rgb(self) -> (u8, u8, u8) {
        match self {
            Color::Grey => (0x8a, 0x8f, 0x98),
            Color::Blue => (0x3b, 0x82, 0xf6),
            Color::Green => (0x22, 0xc5, 0x5e),
            Color::Yellow => (0xf5, 0x9e, 0x0b),
            Color::Red => (0xef, 0x44, 0x44),
        }
    }
}

/// What the live relay is called in the display — with what it means.
const RELAY_LABEL: &str = "Live relay (AI Brain sees your panes)";

/// The whole display in one piece.
///
/// **Two lines, not one.** "off" alone looked like "not connected" although
/// the machine was attached to its instance. Connection and relay are two
/// states and are shown apart.
#[derive(Debug, PartialEq)]
pub struct View {
    /// Line 1: access to the instance.
    pub connection: String,
    /// Line 2: the live relay.
    pub relay: String,
    /// Line 3, when there is something to say: how the relay is doing.
    pub situation: Option<String>,
    /// Where the access comes from (host name of the instance) — for the
    /// tooltip, not for the first line, where it would be in the way.
    pub source: Option<String>,
    pub color: Color,
    /// A filled icon means the relay is on.
    pub filled: bool,
}

impl View {
    /// One line for tooltip and window title.
    ///
    /// On Linux the bar has a multi-line tooltip, on macOS and Windows only
    /// one line — that is where this is needed.
    #[cfg_attr(
        not(any(target_os = "macos", windows)),
        expect(dead_code, reason = "only the macOS and Windows bars use it")
    )]
    pub fn short(&self) -> String {
        match &self.situation {
            Some(l) => format!("{} · {} · {}", self.connection, self.relay, l),
            None => format!("{} · {}", self.connection, self.relay),
        }
    }
}

pub fn view(knowledge: &Knowledge, now: i64) -> View {
    let status = match knowledge {
        Knowledge::Unknown => {
            return View {
                connection: "Connection: reading …".into(),
                relay: format!("{RELAY_LABEL}: …"),
                situation: None,
                source: None,
                color: Color::Yellow,
                filled: false,
            }
        }
        Knowledge::Error(reason) => {
            return View {
                connection: "Harness does not answer".into(),
                relay: format!("{RELAY_LABEL}: unknown"),
                situation: Some(reason.clone()),
                source: None,
                color: Color::Red,
                filled: false,
            }
        }
        Knowledge::Known(s) => s,
    };

    // ## "AI Brain", not the instance name
    //
    // The instance name comes from `APP_NAME`, and on an instance where
    // nobody set it, it reads "Laravel". "Connected to Laravel" tells the
    // user nothing and looks like an error. The product name is more
    // reliable than a field every instance fills itself; where the access
    // comes from is in the tooltip.
    let (connection, connected, source) = match &status.connection {
        Some(Some(v)) => (
            format!("Connected to AI Brain (device {})", v.device),
            true,
            v.basis.as_deref().map(host_name),
        ),
        Some(None) => ("Not connected to AI Brain".into(), false, None),
        // The harness predates this field. Don't claim "not connected" —
        // that would be the same mix-up again, the other way round.
        None => ("Connection: unknown (harness too old)".into(), false, None),
    };

    let on_until = status.until.filter(|_| status.on);

    // ## Why the explanation in brackets is there
    //
    // "Live relay: off" alone is only clear to someone who knows what the
    // relay does. A switch whose effect is unknown gets used either never
    // or by accident.
    //
    // The addition is longer than pretty. That is the price: the line sits
    // in a menu that is rarely opened, and there clarity is worth more than
    // brevity.
    //
    // ## And why `bis` alone is not enough
    //
    // An AUTOMATIC relay has no remaining time — it has a condition.
    // `status.until` is then `null`, which used to mean "off". The bar would
    // have said "off" while AI Brain was reading along: the old mix-up
    // again, only more dangerous. So `status.on` decides, and `grund` says
    // why.
    let relay = match (status.on, on_until, status.reason.as_deref()) {
        (true, Some(until), _) => {
            format!("{RELAY_LABEL}: on, {} left", time_left(until - now))
        }
        // "Automatic" alone answers only half the question. The whole one is
        // *who is watching?* — and someone with several channels reads "a
        // channel" and still doesn't know. So the names are shown as soon as
        // the harness provides them.
        (true, None, _) => match grants(status) {
            Some(who) => format!("{RELAY_LABEL}: on — automatic, granted by {who}"),
            None => {
                format!("{RELAY_LABEL}: on — automatic, while a channel has granted this machine")
            }
        },
        // Switched off is something else than "nobody switched it on": it is
        // a decision, and it holds until the next switch-on. Whoever misses
        // that waits for the relay to come back by itself.
        (false, _, Some("abgeschaltet")) => {
            format!("{RELAY_LABEL}: off — switched off until you turn it on again")
        }
        (false, ..) => format!("{RELAY_LABEL}: off"),
    };

    let (state, fault, transmitting) = state_text(status, status.on);

    let colour = if fault {
        Color::Red
    } else if !connected {
        Color::Grey
    } else if transmitting {
        Color::Green
    } else if status.on {
        // On, but not transmitting yet.
        Color::Yellow
    } else {
        Color::Blue
    };

    View {
        connection,
        relay,
        situation: state,
        source,
        color: colour,
        filled: status.on,
    }
}

/// Who has granted this machine, as a list — or `None`.
///
/// `None` means "no information", not "nobody": an older harness does not
/// send the field, and then the line should keep its old sentence instead of
/// claiming an empty grant.
fn grants(status: &Status) -> Option<String> {
    let list = &status.situation.as_ref()?.grants;

    if list.is_empty() {
        return None;
    }

    Some(list.join(", "))
}

/// The third line — and whether it reports a fault.
///
/// Returns (text, fault, transmitting right now).
fn state_text(status: &Status, on: bool) -> (Option<String>, bool, bool) {
    if !on {
        // With the relay off an old state says nothing any more — unless it
        // explains why it hung up, which is still worth reading.
        return match &status.situation {
            Some(l) if l.status == "aufgelegt" => (
                Some(format!(
                    "Last hung up: {}",
                    l.reason.as_deref().unwrap_or("reason in the log")
                )),
                false,
                false,
            ),
            _ => (None, false, false),
        };
    }

    match (&status.situation, status.process) {
        (Some(l), _) if l.status == "aufgelegt" => (
            Some(format!(
                "Hung up: {}",
                l.reason.as_deref().unwrap_or("reason in the log")
            )),
            true,
            false,
        ),
        (_, None) => (
            Some("Relay not running, reason in the log".into()),
            true,
            false,
        ),
        (Some(l), Some(_)) if l.status == "verbunden" => (
            Some(match &l.pane {
                Some(pane) => format!("Connected, showing {pane}"),
                None => "Connected, showing nothing".into(),
            }),
            false,
            true,
        ),
        (Some(l), Some(_)) if l.status == "getrennt" => (
            Some(format!(
                "Disconnected: {}",
                l.reason.as_deref().unwrap_or("retrying")
            )),
            true,
            false,
        ),
        (_, Some(_)) => (Some("Connecting …".into()), false, false),
    }
}

/// `https://brain.example.com/path` becomes `brain.example.com`.
///
/// The scheme carries no information, and a path has no room in a bar. If
/// nothing is left, the address stays as it is — better to show too much
/// than nothing.
fn host_name(base: &str) -> String {
    let without_scheme = base.split_once("://").map_or(base, |(_, rest)| rest);

    let host = without_scheme
        .split('/')
        .next()
        .unwrap_or(without_scheme)
        .trim();

    if host.is_empty() {
        base.trim().to_string()
    } else {
        host.to_string()
    }
}

pub fn time_left(seconds: i64) -> String {
    let minutes = (seconds.max(0) + 59) / 60;

    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known(json: &str) -> Knowledge {
        Knowledge::Known(serde_json::from_str(json).unwrap())
    }

    #[test]
    fn connected_with_relay_off_is_no_error() {
        let a = view(
            &known(
                r#"{"an":false,"bis":null,"prozess":null,"lage":null,
                    "verbindung":{"instanz":"AI Brain","geraet":"laptop","basis":"https://x"}}"#,
            ),
            0,
        );

        assert_eq!(a.connection, "Connected to AI Brain (device laptop)");
        assert_eq!(a.source.as_deref(), Some("x"));
        assert_eq!(a.relay, "Live relay (AI Brain sees your panes): off");
        assert_eq!(a.color, Color::Blue);
        assert!(!a.filled);
    }

    // ── The automatic relay ───────────────────────────────────────

    #[test]
    fn an_automatic_relay_does_not_show_as_off() {
        // The case the old line would have broken on: `an` true, `bis`
        // null. When `bis` decided, the bar would have said "off" while
        // AI Brain was reading along.
        let a = view(
            &known(
                r#"{"an":true,"bis":null,"grund":"automatisch","prozess":4242,
                    "lage":{"stand":"verbunden","seit":0,"pane":"avatar-imkr/1"},
                    "verbindung":{"instanz":"AI Brain","geraet":"My laptop","basis":"https://x"}}"#,
            ),
            0,
        );

        assert!(a.relay.contains("on — automatic"), "{}", a.relay);
        assert!(a.relay.contains("granted"), "{}", a.relay);
        assert!(!a.relay.contains("off"), "{}", a.relay);
        assert_eq!(a.color, Color::Green);
        assert!(a.filled, "a running relay is filled");
        assert_eq!(
            a.situation.as_deref(),
            Some("Connected, showing avatar-imkr/1")
        );
    }

    #[test]
    fn an_automatic_relay_names_the_channel() {
        // The question a person asks about a relay that came on by itself is
        // not "why" but "who is watching".
        let a = view(
            &known(
                r#"{"an":true,"bis":null,"grund":"automatisch","prozess":4242,
                    "lage":{"stand":"verbunden","seit":0,"freigaben":["avatar-1"]},
                    "verbindung":{"instanz":"AI Brain","geraet":"My laptop","basis":"https://x"}}"#,
            ),
            0,
        );

        assert!(
            a.relay.contains("on — automatic, granted by avatar-1"),
            "{}",
            a.relay
        );
    }

    #[test]
    fn several_channels_are_all_listed() {
        let a = view(
            &known(
                r#"{"an":true,"bis":null,"grund":"automatisch","prozess":4242,
                    "lage":{"stand":"verbunden","seit":0,"freigaben":["avatar-1","werkstatt"]},
                    "verbindung":{"instanz":"AI Brain","geraet":"laptop","basis":"https://x"}}"#,
            ),
            0,
        );

        assert!(
            a.relay.contains("granted by avatar-1, werkstatt"),
            "{}",
            a.relay
        );
    }

    #[test]
    fn without_names_the_old_sentence_stays() {
        // An older harness does not send the field. Then the line must not
        // claim "granted by " with nothing after it.
        let a = view(
            &known(
                r#"{"an":true,"bis":null,"grund":"automatisch","prozess":4242,
                    "lage":{"stand":"verbunden","seit":0},
                    "verbindung":{"instanz":"AI Brain","geraet":"laptop","basis":"https://x"}}"#,
            ),
            0,
        );

        assert!(a.relay.contains("while a channel"), "{}", a.relay);
        assert!(!a.relay.contains("granted by "), "{}", a.relay);
    }

    #[test]
    fn an_automatic_relay_before_connecting_is_yellow_and_filled() {
        let a = view(
            &known(
                r#"{"an":true,"bis":null,"grund":"automatisch","prozess":4242,
                    "lage":{"stand":"verbindet","seit":0},
                    "verbindung":{"instanz":"AI Brain","geraet":"laptop","basis":"https://x"}}"#,
            ),
            0,
        );

        assert_eq!(a.color, Color::Yellow);
        assert!(a.filled);
    }

    #[test]
    fn switched_off_says_it_stays_off() {
        // "off" alone reads like "back in a moment". After a veto it does not
        // come back, and that is the point.
        let a = view(
            &known(
                r#"{"an":false,"bis":null,"grund":"abgeschaltet","prozess":4242,
                    "lage":{"stand":"abgeschaltet","seit":0,"grund":"von Hand ausgeschaltet"},
                    "verbindung":{"instanz":"AI Brain","geraet":"laptop","basis":"https://x"}}"#,
            ),
            0,
        );

        assert!(
            a.relay
                .contains("off — switched off until you turn it on again"),
            "{}",
            a.relay
        );
        assert!(!a.filled);
        // No fault: switched off is a decision, not a defect.
        assert_eq!(a.color, Color::Blue);
    }

    #[test]
    fn a_waiting_service_is_no_error() {
        // The normal case on a machine without a grant: the service is alive,
        // the relay is not up. A red icon here would show every machine
        // without the tick as broken.
        let a = view(
            &known(
                r#"{"an":false,"bis":null,"grund":"aus","prozess":4242,
                    "lage":{"stand":"wartet","seit":0,
                            "grund":"no channel has granted this machine"},
                    "verbindung":{"instanz":"AI Brain","geraet":"laptop","basis":"https://x"}}"#,
            ),
            0,
        );

        assert_eq!(a.relay, "Live relay (AI Brain sees your panes): off");
        assert_eq!(a.color, Color::Blue);
        assert_eq!(a.situation, None);
    }

    #[test]
    fn a_harness_without_reason_still_shows_the_right_thing() {
        // An older harness does not know `grund`. Then there is only `an` and
        // `bis`, and the line must read as it did before.
        let a = view(
            &known(
                r#"{"an":true,"bis":1800,"prozess":4242,"lage":null,
                    "verbindung":{"instanz":"AI Brain","geraet":"laptop","basis":"https://x"}}"#,
            ),
            0,
        );

        assert!(a.relay.contains("on, "), "{}", a.relay);
        assert!(a.filled);
    }

    #[test]
    fn no_access_is_grey() {
        let a = view(
            &known(r#"{"an":false,"bis":null,"prozess":null,"lage":null,"verbindung":null}"#),
            0,
        );

        assert_eq!(a.connection, "Not connected to AI Brain");
        assert_eq!(a.color, Color::Grey);
    }

    #[test]
    fn missing_field_is_not_the_same_as_no_access() {
        let a = view(
            &known(r#"{"an":false,"bis":null,"prozess":null,"lage":null}"#),
            0,
        );

        assert_eq!(a.connection, "Connection: unknown (harness too old)");
    }

    #[test]
    fn running_relay_is_green_and_filled() {
        let a = view(
            &known(
                r#"{"an":true,"bis":7200,"prozess":7,
                    "lage":{"stand":"verbunden","seit":0,"pane":"bau/2"},
                    "verbindung":{"instanz":"AI Brain","geraet":"laptop"}}"#,
            ),
            0,
        );

        assert_eq!(
            a.relay,
            "Live relay (AI Brain sees your panes): on, 2 h left"
        );
        assert_eq!(a.situation.as_deref(), Some("Connected, showing bau/2"));
        assert_eq!(a.color, Color::Green);
        assert!(a.filled);
    }

    #[test]
    fn hung_up_shows_the_reason_even_without_a_process() {
        let a = view(
            &known(
                r#"{"an":true,"bis":600,"prozess":null,
                    "lage":{"stand":"aufgelegt","seit":0,"grund":"AI Brain refused (403)."},
                    "verbindung":{"instanz":"AI Brain","geraet":"laptop"}}"#,
            ),
            0,
        );

        assert_eq!(
            a.situation.as_deref(),
            Some("Hung up: AI Brain refused (403).")
        );
        assert_eq!(a.color, Color::Red);
    }

    #[test]
    fn on_without_process_is_an_error() {
        let a = view(
            &known(
                r#"{"an":true,"bis":600,"prozess":null,"lage":null,
                    "verbindung":{"instanz":"AI Brain","geraet":"laptop"}}"#,
            ),
            0,
        );

        assert_eq!(a.color, Color::Red);
    }

    /// A fault stays red even when no access is stored: the error is the more
    /// urgent news.
    #[test]
    fn fault_beats_grey() {
        let a = view(
            &known(r#"{"an":true,"bis":600,"prozess":null,"lage":null,"verbindung":null}"#),
            0,
        );

        assert_eq!(a.color, Color::Red);
    }

    #[test]
    fn with_relay_off_the_reason_stays_readable() {
        let a = view(
            &known(
                r#"{"an":false,"bis":null,"prozess":null,
                    "lage":{"stand":"aufgelegt","seit":0,"grund":"Switch tripped."},
                    "verbindung":{"instanz":"AI Brain","geraet":"laptop"}}"#,
            ),
            0,
        );

        assert_eq!(
            a.situation.as_deref(),
            Some("Last hung up: Switch tripped.")
        );
        assert_eq!(a.color, Color::Blue);
    }

    #[test]
    fn silent_harness_is_red() {
        let a = view(&Knowledge::Error("cannot start".into()), 0);

        assert_eq!(a.connection, "Harness does not answer");
        assert_eq!(a.color, Color::Red);
    }

    /// The instance name is NOT shown — on real instances it reads "Laravel",
    /// which once stood in the first line.
    #[test]
    fn the_instance_name_is_not_in_the_line() {
        let a = view(
            &known(
                r#"{"an":false,"bis":null,"prozess":null,"lage":null,
                    "verbindung":{"instanz":"Laravel","geraet":"laptop",
                                  "basis":"https://brain.example.com/"}}"#,
            ),
            0,
        );

        assert!(!a.connection.contains("Laravel"));
        assert_eq!(a.source.as_deref(), Some("brain.example.com"));
    }

    #[test]
    fn host_name_shortens_the_address() {
        assert_eq!(
            host_name("https://brain.example.com/x"),
            "brain.example.com"
        );
        assert_eq!(host_name("brain.example.com"), "brain.example.com");
        assert_eq!(host_name("https://"), "https://");
    }

    /// The explanation must be there in EVERY state, errors included —
    /// otherwise the line fails to explain itself exactly when it is read.
    #[test]
    fn the_relay_explains_itself_in_every_state() {
        let cases = [
            view(&Knowledge::Unknown, 0),
            view(&Knowledge::Error("silent".into()), 0),
            view(
                &known(r#"{"an":false,"bis":null,"prozess":null,"lage":null,"verbindung":null}"#),
                0,
            ),
        ];

        for a in cases {
            assert!(
                a.relay.contains("AI Brain sees your panes"),
                "without explanation: {}",
                a.relay
            );
        }
    }

    #[test]
    fn time_left_rounds_up() {
        assert_eq!(time_left(1), "1 min");
        assert_eq!(time_left(60 * 90), "1 h 30 min");
        assert_eq!(time_left(8 * 3600), "8 h");
        assert_eq!(time_left(-5), "0 min");
    }
}
