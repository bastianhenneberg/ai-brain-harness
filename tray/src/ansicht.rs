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
    pub an: bool,
    pub bis: Option<i64>,
    /// Why the relay is on or off: `von Hand`, `automatisch`, `abgeschaltet`
    /// or `aus`. `None` means the harness predates the field.
    ///
    /// Needed because an automatic relay has NO `bis`. Without this word the
    /// bar would say "off" next to a relay that is up — the very mix-up that
    /// was a bug once already.
    #[serde(default)]
    pub grund: Option<String>,
    pub prozess: Option<u32>,
    pub lage: Option<Lage>,
    pub protokoll: Option<String>,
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
    #[serde(default, deserialize_with = "double_option")]
    pub verbindung: Option<Option<Verbindung>>,
}

fn double_option<'de, D>(deserializer: D) -> Result<Option<Option<Verbindung>>, D::Error>
where
    D: Deserializer<'de>,
{
    Option::deserialize(deserializer).map(Some)
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Verbindung {
    pub instanz: String,
    pub geraet: String,
    #[serde(default)]
    pub basis: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Lage {
    pub stand: String,
    pub grund: Option<String>,
    pub pane: Option<String>,
    /// Which channels have granted this machine.
    ///
    /// Empty means "no information": an older harness, or a relay switched
    /// on by hand, which needs no grant.
    #[serde(default)]
    pub freigaben: Vec<String>,
}

/// What the tray knows right now.
///
/// `Da` is much larger than the other variants, so clippy suggests a `Box`.
/// Not here: there is **exactly one** of these values, it sits in the tray
/// state and is replaced every two seconds. The lint targets many instances —
/// a collection, a queue, a return value in a loop. An indirection that saves
/// a few dozen bytes of stack and puts a `Box` into every match only makes
/// the code harder to read.
#[derive(Debug)]
#[allow(clippy::large_enum_variant)]
pub enum Wissen {
    /// Not asked yet.
    Unbekannt,
    Da(Status),
    /// The harness did not answer, or answered unreadably.
    Fehler(String),
}

/// The colour of the icon. It tells about the CONNECTION; that the relay is
/// running is shown by the fill.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Farbe {
    /// No access stored, or we don't know.
    Grau,
    /// Connected, relay off — the resting state, and not an error.
    Blau,
    /// The relay is running and transmitting.
    Gruen,
    /// In between: connecting, or no answer yet.
    Gelb,
    /// Something is wrong.
    Rot,
}

impl Farbe {
    /// RGB as drawn. Strong tones: the icon is 22 pixels and sits next to
    /// other icons in other themes.
    pub fn rgb(self) -> (u8, u8, u8) {
        match self {
            Farbe::Grau => (0x8a, 0x8f, 0x98),
            Farbe::Blau => (0x3b, 0x82, 0xf6),
            Farbe::Gruen => (0x22, 0xc5, 0x5e),
            Farbe::Gelb => (0xf5, 0x9e, 0x0b),
            Farbe::Rot => (0xef, 0x44, 0x44),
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
pub struct Ansicht {
    /// Line 1: access to the instance.
    pub verbindung: String,
    /// Line 2: the live relay.
    pub leitung: String,
    /// Line 3, when there is something to say: how the relay is doing.
    pub lage: Option<String>,
    /// Where the access comes from (host name of the instance) — for the
    /// tooltip, not for the first line, where it would be in the way.
    pub quelle: Option<String>,
    pub farbe: Farbe,
    /// A filled icon means the relay is on.
    pub gefuellt: bool,
}

impl Ansicht {
    /// One line for tooltip and window title.
    ///
    /// On Linux the bar has a multi-line tooltip, on macOS and Windows only
    /// one line — that is where this is needed.
    #[allow(dead_code)]
    pub fn kurz(&self) -> String {
        match &self.lage {
            Some(l) => format!("{} · {} · {}", self.verbindung, self.leitung, l),
            None => format!("{} · {}", self.verbindung, self.leitung),
        }
    }
}

pub fn ansicht(wissen: &Wissen, jetzt: i64) -> Ansicht {
    let status = match wissen {
        Wissen::Unbekannt => {
            return Ansicht {
                verbindung: "Connection: reading …".into(),
                leitung: format!("{RELAY_LABEL}: …"),
                lage: None,
                quelle: None,
                farbe: Farbe::Gelb,
                gefuellt: false,
            }
        }
        Wissen::Fehler(reason) => {
            return Ansicht {
                verbindung: "Harness does not answer".into(),
                leitung: format!("{RELAY_LABEL}: unknown"),
                lage: Some(reason.clone()),
                quelle: None,
                farbe: Farbe::Rot,
                gefuellt: false,
            }
        }
        Wissen::Da(s) => s,
    };

    // ## "AI Brain", not the instance name
    //
    // The instance name comes from `APP_NAME`, and on an instance where
    // nobody set it, it reads "Laravel". "Connected to Laravel" tells the
    // user nothing and looks like an error. The product name is more
    // reliable than a field every instance fills itself; where the access
    // comes from is in the tooltip.
    let (connection, connected, source) = match &status.verbindung {
        Some(Some(v)) => (
            format!("Connected to AI Brain (device {})", v.geraet),
            true,
            v.basis.as_deref().map(host_name),
        ),
        Some(None) => ("Not connected to AI Brain".into(), false, None),
        // The harness predates this field. Don't claim "not connected" —
        // that would be the same mix-up again, the other way round.
        None => ("Connection: unknown (harness too old)".into(), false, None),
    };

    let on_until = status.bis.filter(|_| status.an);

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
    // `status.bis` is then `null`, which used to mean "off". The bar would
    // have said "off" while AI Brain was reading along: the old mix-up
    // again, only more dangerous. So `status.an` decides, and `grund` says
    // why.
    let relay = match (status.an, on_until, status.grund.as_deref()) {
        (true, Some(until), _) => {
            format!("{RELAY_LABEL}: on, {} left", restzeit(until - jetzt))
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

    let (state, fault, transmitting) = state_text(status, status.an);

    let colour = if fault {
        Farbe::Rot
    } else if !connected {
        Farbe::Grau
    } else if transmitting {
        Farbe::Gruen
    } else if status.an {
        // On, but not transmitting yet.
        Farbe::Gelb
    } else {
        Farbe::Blau
    };

    Ansicht {
        verbindung: connection,
        leitung: relay,
        lage: state,
        quelle: source,
        farbe: colour,
        gefuellt: status.an,
    }
}

/// Who has granted this machine, as a list — or `None`.
///
/// `None` means "no information", not "nobody": an older harness does not
/// send the field, and then the line should keep its old sentence instead of
/// claiming an empty grant.
fn grants(status: &Status) -> Option<String> {
    let list = &status.lage.as_ref()?.freigaben;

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
        return match &status.lage {
            Some(l) if l.stand == "aufgelegt" => (
                Some(format!(
                    "Last hung up: {}",
                    l.grund.as_deref().unwrap_or("reason in the log")
                )),
                false,
                false,
            ),
            _ => (None, false, false),
        };
    }

    match (&status.lage, status.prozess) {
        (Some(l), _) if l.stand == "aufgelegt" => (
            Some(format!(
                "Hung up: {}",
                l.grund.as_deref().unwrap_or("reason in the log")
            )),
            true,
            false,
        ),
        (_, None) => (
            Some("Relay not running, reason in the log".into()),
            true,
            false,
        ),
        (Some(l), Some(_)) if l.stand == "verbunden" => (
            Some(match &l.pane {
                Some(pane) => format!("Connected, showing {pane}"),
                None => "Connected, showing nothing".into(),
            }),
            false,
            true,
        ),
        (Some(l), Some(_)) if l.stand == "getrennt" => (
            Some(format!(
                "Disconnected: {}",
                l.grund.as_deref().unwrap_or("retrying")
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

pub fn restzeit(seconds: i64) -> String {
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

    fn known(json: &str) -> Wissen {
        Wissen::Da(serde_json::from_str(json).unwrap())
    }

    #[test]
    fn connected_with_relay_off_is_no_error() {
        let a = ansicht(
            &known(
                r#"{"an":false,"bis":null,"prozess":null,"lage":null,
                    "verbindung":{"instanz":"AI Brain","geraet":"laptop","basis":"https://x"}}"#,
            ),
            0,
        );

        assert_eq!(a.verbindung, "Connected to AI Brain (device laptop)");
        assert_eq!(a.quelle.as_deref(), Some("x"));
        assert_eq!(a.leitung, "Live relay (AI Brain sees your panes): off");
        assert_eq!(a.farbe, Farbe::Blau);
        assert!(!a.gefuellt);
    }

    // ── The automatic relay ───────────────────────────────────────

    #[test]
    fn an_automatic_relay_does_not_show_as_off() {
        // The case the old line would have broken on: `an` true, `bis`
        // null. When `bis` decided, the bar would have said "off" while
        // AI Brain was reading along.
        let a = ansicht(
            &known(
                r#"{"an":true,"bis":null,"grund":"automatisch","prozess":4242,
                    "lage":{"stand":"verbunden","seit":0,"pane":"avatar-imkr/1"},
                    "verbindung":{"instanz":"AI Brain","geraet":"My laptop","basis":"https://x"}}"#,
            ),
            0,
        );

        assert!(a.leitung.contains("on — automatic"), "{}", a.leitung);
        assert!(a.leitung.contains("granted"), "{}", a.leitung);
        assert!(!a.leitung.contains("off"), "{}", a.leitung);
        assert_eq!(a.farbe, Farbe::Gruen);
        assert!(a.gefuellt, "a running relay is filled");
        assert_eq!(a.lage.as_deref(), Some("Connected, showing avatar-imkr/1"));
    }

    #[test]
    fn an_automatic_relay_names_the_channel() {
        // The question a person asks about a relay that came on by itself is
        // not "why" but "who is watching".
        let a = ansicht(
            &known(
                r#"{"an":true,"bis":null,"grund":"automatisch","prozess":4242,
                    "lage":{"stand":"verbunden","seit":0,"freigaben":["avatar-1"]},
                    "verbindung":{"instanz":"AI Brain","geraet":"My laptop","basis":"https://x"}}"#,
            ),
            0,
        );

        assert!(
            a.leitung.contains("on — automatic, granted by avatar-1"),
            "{}",
            a.leitung
        );
    }

    #[test]
    fn several_channels_are_all_listed() {
        let a = ansicht(
            &known(
                r#"{"an":true,"bis":null,"grund":"automatisch","prozess":4242,
                    "lage":{"stand":"verbunden","seit":0,"freigaben":["avatar-1","werkstatt"]},
                    "verbindung":{"instanz":"AI Brain","geraet":"laptop","basis":"https://x"}}"#,
            ),
            0,
        );

        assert!(
            a.leitung.contains("granted by avatar-1, werkstatt"),
            "{}",
            a.leitung
        );
    }

    #[test]
    fn without_names_the_old_sentence_stays() {
        // An older harness does not send the field. Then the line must not
        // claim "granted by " with nothing after it.
        let a = ansicht(
            &known(
                r#"{"an":true,"bis":null,"grund":"automatisch","prozess":4242,
                    "lage":{"stand":"verbunden","seit":0},
                    "verbindung":{"instanz":"AI Brain","geraet":"laptop","basis":"https://x"}}"#,
            ),
            0,
        );

        assert!(a.leitung.contains("while a channel"), "{}", a.leitung);
        assert!(!a.leitung.contains("granted by "), "{}", a.leitung);
    }

    #[test]
    fn an_automatic_relay_before_connecting_is_yellow_and_filled() {
        let a = ansicht(
            &known(
                r#"{"an":true,"bis":null,"grund":"automatisch","prozess":4242,
                    "lage":{"stand":"verbindet","seit":0},
                    "verbindung":{"instanz":"AI Brain","geraet":"laptop","basis":"https://x"}}"#,
            ),
            0,
        );

        assert_eq!(a.farbe, Farbe::Gelb);
        assert!(a.gefuellt);
    }

    #[test]
    fn switched_off_says_it_stays_off() {
        // "off" alone reads like "back in a moment". After a veto it does not
        // come back, and that is the point.
        let a = ansicht(
            &known(
                r#"{"an":false,"bis":null,"grund":"abgeschaltet","prozess":4242,
                    "lage":{"stand":"abgeschaltet","seit":0,"grund":"von Hand ausgeschaltet"},
                    "verbindung":{"instanz":"AI Brain","geraet":"laptop","basis":"https://x"}}"#,
            ),
            0,
        );

        assert!(
            a.leitung
                .contains("off — switched off until you turn it on again"),
            "{}",
            a.leitung
        );
        assert!(!a.gefuellt);
        // No fault: switched off is a decision, not a defect.
        assert_eq!(a.farbe, Farbe::Blau);
    }

    #[test]
    fn a_waiting_service_is_no_error() {
        // The normal case on a machine without a grant: the service is alive,
        // the relay is not up. A red icon here would show every machine
        // without the tick as broken.
        let a = ansicht(
            &known(
                r#"{"an":false,"bis":null,"grund":"aus","prozess":4242,
                    "lage":{"stand":"wartet","seit":0,
                            "grund":"no channel has granted this machine"},
                    "verbindung":{"instanz":"AI Brain","geraet":"laptop","basis":"https://x"}}"#,
            ),
            0,
        );

        assert_eq!(a.leitung, "Live relay (AI Brain sees your panes): off");
        assert_eq!(a.farbe, Farbe::Blau);
        assert_eq!(a.lage, None);
    }

    #[test]
    fn a_harness_without_grund_still_shows_the_right_thing() {
        // An older harness does not know `grund`. Then there is only `an` and
        // `bis`, and the line must read as it did before.
        let a = ansicht(
            &known(
                r#"{"an":true,"bis":1800,"prozess":4242,"lage":null,
                    "verbindung":{"instanz":"AI Brain","geraet":"laptop","basis":"https://x"}}"#,
            ),
            0,
        );

        assert!(a.leitung.contains("on, "), "{}", a.leitung);
        assert!(a.gefuellt);
    }

    #[test]
    fn no_access_is_grey() {
        let a = ansicht(
            &known(r#"{"an":false,"bis":null,"prozess":null,"lage":null,"verbindung":null}"#),
            0,
        );

        assert_eq!(a.verbindung, "Not connected to AI Brain");
        assert_eq!(a.farbe, Farbe::Grau);
    }

    #[test]
    fn missing_field_is_not_the_same_as_no_access() {
        let a = ansicht(
            &known(r#"{"an":false,"bis":null,"prozess":null,"lage":null}"#),
            0,
        );

        assert_eq!(a.verbindung, "Connection: unknown (harness too old)");
    }

    #[test]
    fn running_relay_is_green_and_filled() {
        let a = ansicht(
            &known(
                r#"{"an":true,"bis":7200,"prozess":7,
                    "lage":{"stand":"verbunden","seit":0,"pane":"bau/2"},
                    "verbindung":{"instanz":"AI Brain","geraet":"laptop"}}"#,
            ),
            0,
        );

        assert_eq!(
            a.leitung,
            "Live relay (AI Brain sees your panes): on, 2 h left"
        );
        assert_eq!(a.lage.as_deref(), Some("Connected, showing bau/2"));
        assert_eq!(a.farbe, Farbe::Gruen);
        assert!(a.gefuellt);
    }

    #[test]
    fn hung_up_shows_the_reason_even_without_a_process() {
        let a = ansicht(
            &known(
                r#"{"an":true,"bis":600,"prozess":null,
                    "lage":{"stand":"aufgelegt","seit":0,"grund":"AI Brain refused (403)."},
                    "verbindung":{"instanz":"AI Brain","geraet":"laptop"}}"#,
            ),
            0,
        );

        assert_eq!(a.lage.as_deref(), Some("Hung up: AI Brain refused (403)."));
        assert_eq!(a.farbe, Farbe::Rot);
    }

    #[test]
    fn on_without_process_is_an_error() {
        let a = ansicht(
            &known(
                r#"{"an":true,"bis":600,"prozess":null,"lage":null,
                    "verbindung":{"instanz":"AI Brain","geraet":"laptop"}}"#,
            ),
            0,
        );

        assert_eq!(a.farbe, Farbe::Rot);
    }

    /// A fault stays red even when no access is stored: the error is the more
    /// urgent news.
    #[test]
    fn fault_beats_grey() {
        let a = ansicht(
            &known(r#"{"an":true,"bis":600,"prozess":null,"lage":null,"verbindung":null}"#),
            0,
        );

        assert_eq!(a.farbe, Farbe::Rot);
    }

    #[test]
    fn with_relay_off_the_reason_stays_readable() {
        let a = ansicht(
            &known(
                r#"{"an":false,"bis":null,"prozess":null,
                    "lage":{"stand":"aufgelegt","seit":0,"grund":"Switch tripped."},
                    "verbindung":{"instanz":"AI Brain","geraet":"laptop"}}"#,
            ),
            0,
        );

        assert_eq!(a.lage.as_deref(), Some("Last hung up: Switch tripped."));
        assert_eq!(a.farbe, Farbe::Blau);
    }

    #[test]
    fn silent_harness_is_red() {
        let a = ansicht(&Wissen::Fehler("cannot start".into()), 0);

        assert_eq!(a.verbindung, "Harness does not answer");
        assert_eq!(a.farbe, Farbe::Rot);
    }

    /// The instance name is NOT shown — on real instances it reads "Laravel",
    /// which once stood in the first line.
    #[test]
    fn the_instance_name_is_not_in_the_line() {
        let a = ansicht(
            &known(
                r#"{"an":false,"bis":null,"prozess":null,"lage":null,
                    "verbindung":{"instanz":"Laravel","geraet":"laptop",
                                  "basis":"https://brain.example.com/"}}"#,
            ),
            0,
        );

        assert!(!a.verbindung.contains("Laravel"));
        assert_eq!(a.quelle.as_deref(), Some("brain.example.com"));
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
            ansicht(&Wissen::Unbekannt, 0),
            ansicht(&Wissen::Fehler("silent".into()), 0),
            ansicht(
                &known(r#"{"an":false,"bis":null,"prozess":null,"lage":null,"verbindung":null}"#),
                0,
            ),
        ];

        for a in cases {
            assert!(
                a.leitung.contains("AI Brain sees your panes"),
                "without explanation: {}",
                a.leitung
            );
        }
    }

    #[test]
    fn restzeit_rounds_up() {
        assert_eq!(restzeit(1), "1 min");
        assert_eq!(restzeit(60 * 90), "1 h 30 min");
        assert_eq!(restzeit(8 * 3600), "8 h");
        assert_eq!(restzeit(-5), "0 min");
    }
}
