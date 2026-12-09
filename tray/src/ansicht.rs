//! Was der Tray anzeigt — rein, ohne D-Bus, ohne Fenster, ohne Uhr.
//!
//! Hier steht die ganze Entscheidung „was sieht der Mensch". Sie ist deshalb
//! von der Leiste getrennt: Unter macOS und Windows ist die Leiste eine
//! andere, die Anzeige soll aber dieselbe sein — und ein Modul ohne
//! Plattformbezug ist das einzige, das sich auf jedem Rechner testen lässt.

use serde::{Deserialize, Deserializer};

/// Was `ai-brain-harness leitung status --json` liefert.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Status {
    pub an: bool,
    pub bis: Option<i64>,
    /// Warum sie an oder aus ist: `von Hand`, `automatisch`, `abgeschaltet`
    /// oder `aus`. `None` heisst: Der Harness ist älter als das Feld.
    ///
    /// Gebraucht wird es, weil eine automatische Leitung KEIN `bis` hat. Ohne
    /// dieses Wort stünde in der Leiste „aus" neben einer Leitung, die steht —
    /// und das ist genau die Verwechslung, die schon einmal ein Fehler war.
    #[serde(default)]
    pub grund: Option<String>,
    pub prozess: Option<u32>,
    pub lage: Option<Lage>,
    pub protokoll: Option<String>,
    /// Zwei Schichten mit Absicht:
    ///
    /// * `None` — das Feld fehlt, der Harness ist älter als diese Auskunft.
    /// * `Some(None)` — der Harness kennt es und sagt: kein Zugang hinterlegt.
    /// * `Some(Some(_))` — verbunden, mit Instanz und Gerätenamen.
    ///
    /// Ein einfaches `Option` könnte „weiss ich nicht" nicht von „nein"
    /// unterscheiden, und genau diese Verwechslung war die Beschwerde: Der
    /// Tray sah aus wie „nicht verbunden", während er nur nichts wusste.
    ///
    /// `deserialize_with` ist nötig, nicht Zierde: Ein blosses
    /// `Option<Option<_>>` macht serde aus einem ausdrücklichen `null`
    /// dasselbe wie aus einem fehlenden Feld — genau die Unterscheidung, um
    /// die es hier geht, fällt also weg. Mit dem Umweg über ein einfaches
    /// `Option`, das in ein `Some` gewickelt wird, bleibt sie erhalten.
    #[serde(default, deserialize_with = "doppel_option")]
    pub verbindung: Option<Option<Verbindung>>,
}

fn doppel_option<'de, D>(gibt: D) -> Result<Option<Option<Verbindung>>, D::Error>
where
    D: Deserializer<'de>,
{
    Option::deserialize(gibt).map(Some)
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
    /// Welche Channels diesen Rechner freigegeben haben.
    ///
    /// Leer heisst „keine Auskunft": ein älterer Harness, oder eine von Hand
    /// eingeschaltete Leitung, die keine braucht.
    #[serde(default)]
    pub freigaben: Vec<String>,
}

/// Was der Tray gerade weiss.
///
/// `Da` ist deutlich grösser als die anderen Varianten, und clippy schlägt
/// deshalb eine `Box` vor. Hier nicht: Von diesem Wert gibt es **genau einen**,
/// er liegt in der Tray-Zustandsstruktur und wird alle zwei Sekunden ersetzt.
/// Der Lint zielt auf viele Instanzen — eine Sammlung, eine Warteschlange, ein
/// Rückgabewert in einer Schleife. Eine Indirektion, die ein paar Dutzend
/// Bytes auf dem Stack spart und dafür einen `Box` in jeden Mustervergleich
/// schreibt, macht den Code schlechter lesbar und sonst nichts.
#[derive(Debug)]
#[allow(clippy::large_enum_variant)]
pub enum Wissen {
    /// Noch nicht gefragt.
    Unbekannt,
    Da(Status),
    /// Der Harness antwortete nicht oder unlesbar.
    Fehler(String),
}

/// Die Farbe des Symbols. Sie sagt etwas über die VERBINDUNG; dass die
/// Leitung läuft, sagt die Füllung.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Farbe {
    /// Kein Zugang hinterlegt, oder wir wissen es nicht.
    Grau,
    /// Verbunden, Leitung aus — der Ruhezustand, und kein Fehler.
    Blau,
    /// Leitung läuft und überträgt.
    Gruen,
    /// Unterwegs: verbindet, oder noch keine Antwort.
    Gelb,
    /// Etwas stimmt nicht.
    Rot,
}

impl Farbe {
    /// RGB, wie gezeichnet wird. Kräftige Töne: Das Symbol ist 22 Pixel groß
    /// und steht neben fremden Symbolen in fremden Themes.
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

/// Wie die Live-Leitung in der Anzeige heisst — mit dem, was sie bedeutet.
const LEITUNG_WAS: &str = "Live-Leitung (AI Brain sieht deine Panes)";

/// Die ganze Anzeige in einem Stück.
///
/// **Zwei Zeilen, nicht eine.** „aus" allein hat wie „nicht verbunden"
/// ausgesehen, obwohl der Rechner an seiner Instanz hing. Verbindung und
/// Leitung sind zwei Zustände und stehen deshalb getrennt da.
#[derive(Debug, PartialEq)]
pub struct Ansicht {
    /// Zeile 1: der Zugang zur Instanz.
    pub verbindung: String,
    /// Zeile 2: die Live-Leitung.
    pub leitung: String,
    /// Zeile 3, wenn es etwas zu sagen gibt: wie es der Leitung geht.
    pub lage: Option<String>,
    /// Woher der Zugang kommt (Rechnername der Instanz) — für den Tooltip,
    /// nicht für die erste Zeile: Dort stünde er im Weg.
    pub quelle: Option<String>,
    pub farbe: Farbe,
    /// Gefülltes Symbol heisst: die Leitung ist an.
    pub gefuellt: bool,
}

impl Ansicht {
    /// Eine Zeile für Tooltip und Fenstertitel.
    ///
    /// Unter Linux hat die Leiste ein mehrzeiliges Tooltip-Feld, unter macOS
    /// und Windows nur eine Zeile — gebraucht wird das hier also dort.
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
                verbindung: "Verbindung: wird gelesen …".into(),
                leitung: format!("{LEITUNG_WAS}: …"),
                lage: None,
                quelle: None,
                farbe: Farbe::Gelb,
                gefuellt: false,
            }
        }
        Wissen::Fehler(grund) => {
            return Ansicht {
                verbindung: "Harness antwortet nicht".into(),
                leitung: format!("{LEITUNG_WAS}: unbekannt"),
                lage: Some(grund.clone()),
                quelle: None,
                farbe: Farbe::Rot,
                gefuellt: false,
            }
        }
        Wissen::Da(s) => s,
    };

    // ## „AI Brain", nicht der Instanzname
    //
    // Der Instanzname kommt aus `APP_NAME` und lautet auf einer Instanz, an
    // der das niemand gesetzt hat, „Laravel". „Mit Laravel verbunden" sagt
    // dem Menschen in der Leiste nichts und sieht nach einem Fehler aus. Der Produktname ist hier
    // zuverlässiger als ein Feld, das jede Instanz selbst füllt; woher der
    // Zugang kommt, steht im Tooltip.
    let (verbindung, verbunden, quelle) = match &status.verbindung {
        Some(Some(v)) => (
            format!("Mit AI Brain verbunden (Gerät {})", v.geraet),
            true,
            v.basis.as_deref().map(rechnername),
        ),
        Some(None) => ("Nicht mit AI Brain verbunden".into(), false, None),
        // Der Harness ist älter als dieses Feld. Nicht „nicht verbunden"
        // behaupten — das wäre dieselbe Verwechslung noch einmal, nur
        // andersherum.
        None => ("Verbindung: unbekannt (Harness zu alt)".into(), false, None),
    };

    let an_bis = status.bis.filter(|_| status.an);

    // ## Warum der Zusatz in Klammern dasteht (Stand 27.10.2026)
    //
    // „Live-Leitung: aus" allein versteht nur, wer weiss, was die Leitung
    // tut. Gemeldet am 27.10.2026: Die Zeile sagt nicht, worueber sie
    // spricht — und ein Schalter, dessen Wirkung man nicht kennt, wird
    // entweder nie oder versehentlich benutzt.
    //
    // Der Zusatz ist laenger als schoen. Das ist der Preis: Die Zeile steht
    // in einem Menue, das man selten oeffnet, und dort ist Verstaendlichkeit
    // mehr wert als Kuerze.
    //
    // ## Und warum `bis` allein nicht mehr reicht (Stand 27.10.2026)
    //
    // Eine AUTOMATISCHE Leitung hat keine Restzeit — sie hat eine Bedingung.
    // `status.bis` ist dann `null`, und bis hierher hiess das „aus". Damit
    // haette in der Leiste „aus" gestanden, waehrend AI Brain mitlas: die
    // frühere Verwechslung noch einmal, nur gefaehrlicher. Also entscheidet
    // `status.an`, und `grund` sagt, warum.
    let leitung = match (status.an, an_bis, status.grund.as_deref()) {
        (true, Some(bis), _) => format!("{LEITUNG_WAS}: an, noch {}", restzeit(bis - jetzt)),
        // „Automatisch" allein beantwortet nur die halbe Frage. Die ganze
        // lautet *wer sieht da mit?* — und wer mehrere Channels hat, liest
        // „ein Channel" und weiss es nicht. Deshalb stehen die Namen dabei,
        // sobald der Harness sie liefert.
        (true, None, _) => match freigaben(status) {
            Some(wer) => format!("{LEITUNG_WAS}: an — automatisch, Freigabe {wer}"),
            None => format!(
                "{LEITUNG_WAS}: an — automatisch, solange ein Channel diesen Rechner freigegeben hat"
            ),
        },
        // Abgeschaltet ist etwas anderes als „niemand hat eingeschaltet": Es
        // ist eine Entscheidung, und sie gilt bis zum naechsten Einschalten.
        // Wer das nicht liest, wartet darauf, dass die Leitung von selbst
        // wiederkommt.
        (false, _, Some("abgeschaltet")) => {
            format!("{LEITUNG_WAS}: aus — abgeschaltet, bis du wieder einschaltest")
        }
        (false, ..) => format!("{LEITUNG_WAS}: aus"),
    };

    let (lage, stoerung, laeuft) = lage_text(status, status.an);

    let farbe = if stoerung {
        Farbe::Rot
    } else if !verbunden {
        Farbe::Grau
    } else if laeuft {
        Farbe::Gruen
    } else if status.an {
        // An, aber noch nicht übertragend.
        Farbe::Gelb
    } else {
        Farbe::Blau
    };

    Ansicht {
        verbindung,
        leitung,
        lage,
        quelle,
        farbe,
        gefuellt: status.an,
    }
}

/// Wer diesen Rechner freigegeben hat, als Aufzählung — oder `None`.
///
/// `None` heisst „keine Auskunft", nicht „keiner": Ein älterer Harness
/// liefert das Feld nicht, und dann soll die Zeile ihren alten Satz behalten
/// statt eine leere Freigabe zu behaupten.
fn freigaben(status: &Status) -> Option<String> {
    let liste = &status.lage.as_ref()?.freigaben;

    if liste.is_empty() {
        return None;
    }

    Some(liste.join(", "))
}

/// Die dritte Zeile — und ob sie eine Störung meldet.
///
/// Rückgabe: (Text, Störung, überträgt gerade).
fn lage_text(status: &Status, an: bool) -> (Option<String>, bool, bool) {
    if !an {
        // Ist die Leitung aus, sagt eine alte Lage nichts mehr. Ausser sie
        // erklärt, warum aufgelegt wurde — das will man noch lesen.
        return match &status.lage {
            Some(l) if l.stand == "aufgelegt" => (
                Some(format!(
                    "Zuletzt aufgelegt: {}",
                    l.grund.as_deref().unwrap_or("Grund im Protokoll")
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
                "Aufgelegt: {}",
                l.grund.as_deref().unwrap_or("Grund im Protokoll")
            )),
            true,
            false,
        ),
        (_, None) => (
            Some("Leitung läuft nicht, Grund im Protokoll".into()),
            true,
            false,
        ),
        (Some(l), Some(_)) if l.stand == "verbunden" => (
            Some(match &l.pane {
                Some(pane) => format!("Verbunden, zeigt {pane}"),
                None => "Verbunden, zeigt nichts".into(),
            }),
            false,
            true,
        ),
        (Some(l), Some(_)) if l.stand == "getrennt" => (
            Some(format!(
                "Getrennt: {}",
                l.grund.as_deref().unwrap_or("versucht es wieder")
            )),
            true,
            false,
        ),
        (_, Some(_)) => (Some("Verbindet …".into()), false, false),
    }
}

/// Aus `https://brain.example.com/pfad` wird `brain.example.com`.
///
/// Das Schema trägt keine Auskunft, und ein Pfad hat in einer Leiste keinen
/// Platz. Fällt nichts ab, bleibt die Adresse, wie sie ist — lieber zu viel
/// zeigen als nichts.
fn rechnername(basis: &str) -> String {
    let ohne_schema = basis
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(basis);

    let host = ohne_schema.split('/').next().unwrap_or(ohne_schema).trim();

    if host.is_empty() {
        basis.trim().to_string()
    } else {
        host.to_string()
    }
}

pub fn restzeit(sekunden: i64) -> String {
    let minuten = (sekunden.max(0) + 59) / 60;

    match (minuten / 60, minuten % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn da(json: &str) -> Wissen {
        Wissen::Da(serde_json::from_str(json).unwrap())
    }

    #[test]
    fn verbunden_mit_leitung_aus_ist_kein_fehler() {
        let a = ansicht(
            &da(r#"{"an":false,"bis":null,"prozess":null,"lage":null,
                    "verbindung":{"instanz":"AI Brain","geraet":"laptop","basis":"https://x"}}"#),
            0,
        );

        assert_eq!(a.verbindung, "Mit AI Brain verbunden (Gerät laptop)");
        assert_eq!(a.quelle.as_deref(), Some("x"));
        assert_eq!(a.leitung, "Live-Leitung (AI Brain sieht deine Panes): aus");
        assert_eq!(a.farbe, Farbe::Blau);
        assert!(!a.gefuellt);
    }

    // ── Die automatische Leitung ───────────────────────────────────

    #[test]
    fn eine_automatische_leitung_steht_nicht_als_aus_da() {
        // Der Fall, an dem die alte Zeile zerbrochen wäre: `an` ja, `bis`
        // null. Früher entschied `bis`, und die Leiste hätte „aus"
        // gezeigt, während AI Brain mitliest.
        let a = ansicht(
            &da(
                r#"{"an":true,"bis":null,"grund":"automatisch","prozess":4242,
                    "lage":{"stand":"verbunden","seit":0,"pane":"avatar-imkr/1"},
                    "verbindung":{"instanz":"AI Brain","geraet":"Mein Laptop","basis":"https://x"}}"#,
            ),
            0,
        );

        assert!(a.leitung.contains("an — automatisch"), "{}", a.leitung);
        assert!(a.leitung.contains("freigegeben"), "{}", a.leitung);
        assert!(!a.leitung.contains("aus"), "{}", a.leitung);
        assert_eq!(a.farbe, Farbe::Gruen);
        assert!(a.gefuellt, "eine stehende Leitung ist gefüllt");
        assert_eq!(a.lage.as_deref(), Some("Verbunden, zeigt avatar-imkr/1"));
    }

    #[test]
    fn eine_automatische_leitung_nennt_den_channel() {
        // Die Frage, die ein Mensch an eine von selbst angegangene Leitung
        // stellt, ist nicht „warum", sondern „wer sieht mit".
        let a = ansicht(
            &da(
                r#"{"an":true,"bis":null,"grund":"automatisch","prozess":4242,
                    "lage":{"stand":"verbunden","seit":0,"freigaben":["avatar-1"]},
                    "verbindung":{"instanz":"AI Brain","geraet":"Mein Laptop","basis":"https://x"}}"#,
            ),
            0,
        );

        assert!(
            a.leitung.contains("an — automatisch, Freigabe avatar-1"),
            "{}",
            a.leitung
        );
    }

    #[test]
    fn mehrere_channels_stehen_alle_da() {
        let a = ansicht(
            &da(
                r#"{"an":true,"bis":null,"grund":"automatisch","prozess":4242,
                    "lage":{"stand":"verbunden","seit":0,"freigaben":["avatar-1","werkstatt"]},
                    "verbindung":{"instanz":"AI Brain","geraet":"laptop","basis":"https://x"}}"#,
            ),
            0,
        );

        assert!(
            a.leitung.contains("Freigabe avatar-1, werkstatt"),
            "{}",
            a.leitung
        );
    }

    #[test]
    fn ohne_namen_bleibt_der_alte_satz_stehen() {
        // Ein älterer Harness liefert das Feld nicht. Dann soll die Zeile
        // nicht „Freigabe " mit nichts dahinter behaupten.
        let a = ansicht(
            &da(
                r#"{"an":true,"bis":null,"grund":"automatisch","prozess":4242,
                    "lage":{"stand":"verbunden","seit":0},
                    "verbindung":{"instanz":"AI Brain","geraet":"laptop","basis":"https://x"}}"#,
            ),
            0,
        );

        assert!(a.leitung.contains("solange ein Channel"), "{}", a.leitung);
        assert!(!a.leitung.contains("Freigabe "), "{}", a.leitung);
    }

    #[test]
    fn eine_automatische_leitung_vor_der_verbindung_ist_gelb_und_gefuellt() {
        let a = ansicht(
            &da(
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
    fn abgeschaltet_sagt_dass_es_so_bleibt() {
        // „aus" allein liest sich wie „kommt gleich wieder". Bei einem Veto
        // kommt sie nicht wieder, und das ist der Punkt.
        let a = ansicht(
            &da(
                r#"{"an":false,"bis":null,"grund":"abgeschaltet","prozess":4242,
                    "lage":{"stand":"abgeschaltet","seit":0,"grund":"von Hand ausgeschaltet"},
                    "verbindung":{"instanz":"AI Brain","geraet":"laptop","basis":"https://x"}}"#,
            ),
            0,
        );

        assert!(
            a.leitung
                .contains("aus — abgeschaltet, bis du wieder einschaltest"),
            "{}",
            a.leitung
        );
        assert!(!a.gefuellt);
        // Keine Störung: Abgeschaltet ist eine Entscheidung, kein Defekt.
        assert_eq!(a.farbe, Farbe::Blau);
    }

    #[test]
    fn ein_wartender_dienst_ist_kein_fehler() {
        // Der Normalfall auf einem Rechner ohne Freigabe: Der Dienst lebt, die
        // Leitung steht nicht. Ein rotes Symbol hier würde jeden Rechner ohne
        // Haken als gestört zeigen.
        let a = ansicht(
            &da(r#"{"an":false,"bis":null,"grund":"aus","prozess":4242,
                    "lage":{"stand":"wartet","seit":0,
                            "grund":"kein Channel hat diesen Rechner freigegeben"},
                    "verbindung":{"instanz":"AI Brain","geraet":"laptop","basis":"https://x"}}"#),
            0,
        );

        assert_eq!(a.leitung, "Live-Leitung (AI Brain sieht deine Panes): aus");
        assert_eq!(a.farbe, Farbe::Blau);
        assert_eq!(a.lage, None);
    }

    #[test]
    fn ein_harness_ohne_grund_zeigt_weiter_das_richtige() {
        // Ein älterer Harness kennt `grund` nicht. Dann gibt es nur `an` und
        // `bis`, und genau so stand es früher da.
        let a = ansicht(
            &da(r#"{"an":true,"bis":1800,"prozess":4242,"lage":null,
                    "verbindung":{"instanz":"AI Brain","geraet":"laptop","basis":"https://x"}}"#),
            0,
        );

        assert!(a.leitung.contains("an, noch"), "{}", a.leitung);
        assert!(a.gefuellt);
    }

    #[test]
    fn ohne_zugang_grau() {
        let a = ansicht(
            &da(r#"{"an":false,"bis":null,"prozess":null,"lage":null,"verbindung":null}"#),
            0,
        );

        assert_eq!(a.verbindung, "Nicht mit AI Brain verbunden");
        assert_eq!(a.farbe, Farbe::Grau);
    }

    #[test]
    fn fehlendes_feld_ist_nicht_dasselbe_wie_kein_zugang() {
        let a = ansicht(
            &da(r#"{"an":false,"bis":null,"prozess":null,"lage":null}"#),
            0,
        );

        assert_eq!(a.verbindung, "Verbindung: unbekannt (Harness zu alt)");
    }

    #[test]
    fn laufende_leitung_ist_gruen_und_gefuellt() {
        let a = ansicht(
            &da(r#"{"an":true,"bis":7200,"prozess":7,
                    "lage":{"stand":"verbunden","seit":0,"pane":"bau/2"},
                    "verbindung":{"instanz":"AI Brain","geraet":"laptop"}}"#),
            0,
        );

        assert_eq!(
            a.leitung,
            "Live-Leitung (AI Brain sieht deine Panes): an, noch 2 h"
        );
        assert_eq!(a.lage.as_deref(), Some("Verbunden, zeigt bau/2"));
        assert_eq!(a.farbe, Farbe::Gruen);
        assert!(a.gefuellt);
    }

    #[test]
    fn aufgelegt_zeigt_den_grund_auch_ohne_prozess() {
        let a = ansicht(
            &da(r#"{"an":true,"bis":600,"prozess":null,
                    "lage":{"stand":"aufgelegt","seit":0,"grund":"AI Brain verweigert (403)."},
                    "verbindung":{"instanz":"AI Brain","geraet":"laptop"}}"#),
            0,
        );

        assert_eq!(
            a.lage.as_deref(),
            Some("Aufgelegt: AI Brain verweigert (403).")
        );
        assert_eq!(a.farbe, Farbe::Rot);
    }

    #[test]
    fn an_ohne_prozess_ist_ein_fehler() {
        let a = ansicht(
            &da(r#"{"an":true,"bis":600,"prozess":null,"lage":null,
                    "verbindung":{"instanz":"AI Brain","geraet":"laptop"}}"#),
            0,
        );

        assert_eq!(a.farbe, Farbe::Rot);
    }

    /// Eine Störung bleibt rot, auch wenn gar kein Zugang hinterlegt ist: Der
    /// Fehler ist die dringendere Auskunft.
    #[test]
    fn stoerung_schlaegt_grau() {
        let a = ansicht(
            &da(r#"{"an":true,"bis":600,"prozess":null,"lage":null,"verbindung":null}"#),
            0,
        );

        assert_eq!(a.farbe, Farbe::Rot);
    }

    #[test]
    fn bei_ausgeschalteter_leitung_bleibt_der_grund_lesbar() {
        let a = ansicht(
            &da(r#"{"an":false,"bis":null,"prozess":null,
                    "lage":{"stand":"aufgelegt","seit":0,"grund":"Schalter gefallen."},
                    "verbindung":{"instanz":"AI Brain","geraet":"laptop"}}"#),
            0,
        );

        assert_eq!(
            a.lage.as_deref(),
            Some("Zuletzt aufgelegt: Schalter gefallen.")
        );
        assert_eq!(a.farbe, Farbe::Blau);
    }

    #[test]
    fn harness_stumm_ist_rot() {
        let a = ansicht(&Wissen::Fehler("nicht startbar".into()), 0);

        assert_eq!(a.verbindung, "Harness antwortet nicht");
        assert_eq!(a.farbe, Farbe::Rot);
    }

    /// Der Instanzname wird NICHT angezeigt — er heisst auf echten Instanzen
    /// „Laravel", und das stand vorher in der ersten Zeile.
    #[test]
    fn der_instanzname_steht_nicht_in_der_zeile() {
        let a = ansicht(
            &da(r#"{"an":false,"bis":null,"prozess":null,"lage":null,
                    "verbindung":{"instanz":"Laravel","geraet":"laptop",
                                  "basis":"https://brain.example.com/"}}"#),
            0,
        );

        assert!(!a.verbindung.contains("Laravel"));
        assert_eq!(a.quelle.as_deref(), Some("brain.example.com"));
    }

    #[test]
    fn rechnername_kuerzt_die_adresse() {
        assert_eq!(
            rechnername("https://brain.example.com/x"),
            "brain.example.com"
        );
        assert_eq!(rechnername("brain.example.com"), "brain.example.com");
        assert_eq!(rechnername("https://"), "https://");
    }

    /// Der Zusatz muss in JEDEM Zustand dastehen, auch im Fehlerfall — sonst
    /// erklaert sich die Zeile genau dann nicht, wenn man sie liest.
    #[test]
    fn die_leitung_erklaert_sich_in_jedem_zustand() {
        let faelle = [
            ansicht(&Wissen::Unbekannt, 0),
            ansicht(&Wissen::Fehler("stumm".into()), 0),
            ansicht(
                &da(r#"{"an":false,"bis":null,"prozess":null,"lage":null,"verbindung":null}"#),
                0,
            ),
        ];

        for a in faelle {
            assert!(
                a.leitung.contains("AI Brain sieht deine Panes"),
                "ohne Erklaerung: {}",
                a.leitung
            );
        }
    }

    #[test]
    fn restzeit_rundet_auf() {
        assert_eq!(restzeit(1), "1 min");
        assert_eq!(restzeit(60 * 90), "1 h 30 min");
        assert_eq!(restzeit(8 * 3600), "8 h");
        assert_eq!(restzeit(-5), "0 min");
    }
}
