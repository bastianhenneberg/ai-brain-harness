//! The menu as a list of entries: described once, drawn three times.
//!
//! ## Why the model lives here
//!
//! When each bar built its own menu (`linux.rs` as `ksni::MenuItem`,
//! `fremd.rs` as `muda` items), there were two lists of the same thing, line
//! for line, and they **did** drift apart when "Clean up relay" was added.
//!
//! Our own menu window under Wayland makes it three, two of them on the same
//! machine when `AI_BRAIN_TRAY_MENUE=eigen` is set: the left click shows our
//! window, the right click still the bar's menu. Two menus offering different
//! things are worse than one awkward one. So this module describes the menu
//! once, and the three bindings only draw it.
//!
//! ## Why it is serde
//!
//! Our own menu window is a **separate process** (`ai-brain-tray --menue`).
//! The tray sends it the entries as JSON on `stdin` and reads the chosen
//! action as JSON from `stdout`. Both are the same list as in the main
//! process: no second format, no mapping that can drift.

use serde::{Deserialize, Serialize};

use crate::kern::{Kern, DAUERN};

/// What a menu item triggers.
///
/// The action sits on the entry, not in a table next to it: an "id → action"
/// mapping has to be renewed whenever the menu is rebuilt, or an old id points
/// to an item that no longer exists.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Aktion {
    /// The "Live relay" checkbox: on when off, off when on.
    Umschalten,
    /// "… from now for 30 min" and siblings. The duration as the harness
    /// understands it (`30m`, `2h`, `8h`).
    An(String),
    /// The fault case: switch off, process running.
    Aus,
    Brain,
    Protokoll,
    Beenden,
}

/// One line in the menu.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Eintrag {
    /// Text only, never clickable: connection, relay, situation, error.
    Zeile(String),
    Trenner,
    Haken {
        text: String,
        gesetzt: bool,
        aktiv: bool,
        aktion: Aktion,
    },
    Punkt {
        text: String,
        aktiv: bool,
        aktion: Aktion,
    },
}

impl Eintrag {
    /// The action behind the entry; `None` for text and separators.
    ///
    /// A greyed-out item returns **nothing**: otherwise each of the three
    /// bindings would have to remember to check `aktiv`, and the one that
    /// forgets switches out of ignorance.
    pub fn aktion(&self) -> Option<&Aktion> {
        match self {
            Eintrag::Haken { aktion, aktiv, .. } | Eintrag::Punkt { aktion, aktiv, .. }
                if *aktiv =>
            {
                Some(aktion)
            }
            _ => None,
        }
    }

    /// The label, for drawing and for the window width.
    pub fn text(&self) -> Option<&str> {
        match self {
            Eintrag::Zeile(t) => Some(t),
            Eintrag::Haken { text, .. } | Eintrag::Punkt { text, .. } => Some(text),
            Eintrag::Trenner => None,
        }
    }

    /// Can it be clicked?
    pub fn klickbar(&self) -> bool {
        self.aktion().is_some()
    }
}

/// The menu as it should look now.
///
/// 1. Connection, relay, situation, error as text
/// 2. "Live relay" checkbox, then the durations
/// 3. "Clean up relay" **only in the fault case** (switch off, process runs)
/// 4. Open AI Brain, open log, quit tray
pub fn bauen(kern: &Kern) -> Vec<Eintrag> {
    let a = kern.ansicht();
    let mut entries = Vec::new();

    // Two lines, not one: connection and relay are two states. The third is
    // added when there is something to say.
    for text in [Some(a.verbindung), Some(a.leitung), a.lage]
        .into_iter()
        .flatten()
    {
        entries.push(Eintrag::Zeile(text));
    }

    if let Some(error) = &kern.letzter_fehler {
        entries.push(Eintrag::Zeile(format!("Error: {error}")));
    }

    entries.push(Eintrag::Trenner);

    // ## A checkbox, not a button
    //
    // A "Turn on live" button does not say whether it is on right now; you
    // have to read the lines above to know. A checkbox carries state and
    // action in one, and it is what a menu in any other program offers.
    //
    // No switching without an answer: a click that does the opposite of what
    // was wanted for lack of knowledge would be the next complaint.
    entries.push(Eintrag::Haken {
        text: "Live relay".into(),
        gesetzt: kern.an(),
        aktiv: kern.weiss_etwas(),
        aktion: Aktion::Umschalten,
    });

    for (label, duration) in DAUERN {
        entries.push(Eintrag::Punkt {
            text: format!("… from now for {label}"),
            aktiv: true,
            aktion: Aktion::An(duration.to_string()),
        });
    }

    // ## "Clean up" only appears when there is something to clean up
    //
    // A permanent "Turn off live" item enabled only while on would be wrong
    // in the fault case: switch off, process still running, and exactly the
    // item that cleans up would be greyed out.
    //
    // The checkbox carries the normal case, and this item stays for the case
    // the checkbox does NOT cover: with the switch off while a process keeps
    // running the checkbox is empty, and clicking it would switch on, not
    // clean up.
    if kern.aufraeumen_noetig() {
        entries.push(Eintrag::Punkt {
            text: "Clean up relay (process runs without switch)".into(),
            aktiv: true,
            aktion: Aktion::Aus,
        });
    }

    entries.push(Eintrag::Trenner);

    // Without a known address the item is greyed out and so says what is
    // missing; a made-up URL would be worse than a click that does nothing.
    entries.push(Eintrag::Punkt {
        text: "Open AI Brain".into(),
        aktiv: kern.instanz_adresse().is_some(),
        aktion: Aktion::Brain,
    });

    entries.push(Eintrag::Punkt {
        text: "Open log".into(),
        aktiv: kern.protokoll().is_some(),
        aktion: Aktion::Protokoll,
    });

    entries.push(Eintrag::Punkt {
        text: "Quit tray".into(),
        aktiv: true,
        aktion: Aktion::Beenden,
    });

    entries
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ansicht::{Status, Wissen};
    use std::sync::mpsc;

    /// The receiver is returned too and has to stay alive: a `Kern` whose
    /// other end is dropped fails on every `send`. These probes switch
    /// nothing, but a probe failing on teardown says something about itself
    /// and not about the code.
    fn kern(wissen: Wissen) -> (Kern, mpsc::Receiver<crate::kern::Signal>) {
        let (tx, rx) = mpsc::channel();
        let mut k = Kern::neu(tx);
        k.wissen = wissen;
        (k, rx)
    }

    /// Without an answer the checkbox is greyed out, and so has no action.
    ///
    /// This is where the shared model pays off: the check "do not switch when
    /// we know nothing" lives here once instead of in every binding.
    #[test]
    fn without_an_answer_the_checkbox_has_no_action() {
        let (k, _rx) = kern(Wissen::Unbekannt);
        let entries = bauen(&k);

        let checkbox = entries
            .iter()
            .find(|e| matches!(e, Eintrag::Haken { .. }))
            .expect("checkbox missing");

        assert_eq!(checkbox.aktion(), None);
        assert!(!checkbox.klickbar());
    }

    #[test]
    fn with_an_answer_the_checkbox_switches() {
        let (k, _rx) = kern(Wissen::Da(Status {
            an: true,
            ..Status::default()
        }));
        let entries = bauen(&k);

        let checkbox = entries
            .iter()
            .find(|e| matches!(e, Eintrag::Haken { .. }))
            .expect("checkbox missing");

        assert_eq!(checkbox.aktion(), Some(&Aktion::Umschalten));
        assert!(matches!(checkbox, Eintrag::Haken { gesetzt: true, .. }));
    }

    /// "Clean up" is the fault case and must not be there otherwise.
    #[test]
    fn clean_up_only_in_the_fault_case() {
        let (k, _rx) = kern(Wissen::Da(Status::default()));
        let without = bauen(&k);
        assert!(!without.iter().any(|e| e.aktion() == Some(&Aktion::Aus)));

        let (k, _rx2) = kern(Wissen::Da(Status {
            an: false,
            prozess: Some(4711),
            ..Status::default()
        }));
        let with = bauen(&k);
        assert!(with.iter().any(|e| e.aktion() == Some(&Aktion::Aus)));
    }

    /// The durations from `DAUERN` all appear, in the same order.
    #[test]
    fn every_duration_has_its_item() {
        let (k, _rx) = kern(Wissen::Da(Status::default()));
        let entries = bauen(&k);

        let durations: Vec<&str> = entries
            .iter()
            .filter_map(|e| match e.aktion() {
                Some(Aktion::An(d)) => Some(d.as_str()),
                _ => None,
            })
            .collect();

        assert_eq!(durations, DAUERN.map(|(_, d)| d).to_vec());
    }

    /// Without an address "Open AI Brain" stays greyed out: no made-up target.
    #[test]
    fn without_an_address_no_brain_click() {
        let (k, _rx) = kern(Wissen::Da(Status::default()));
        let entries = bauen(&k);

        let item = entries
            .iter()
            .find(|e| e.text() == Some("Open AI Brain"))
            .expect("item missing");

        assert_eq!(item.aktion(), None);
    }

    /// Same model, same items, through JSON and back.
    ///
    /// The menu window is a separate process; this probe makes sure nothing
    /// gets lost on the way there.
    #[test]
    fn the_model_survives_the_trip_through_json() {
        let (k, _rx) = kern(Wissen::Da(Status::default()));
        let entries = bauen(&k);

        let text = serde_json::to_string(&entries).expect("write");
        let back: Vec<Eintrag> = serde_json::from_str(&text).expect("read");

        assert_eq!(entries, back);
    }
}
