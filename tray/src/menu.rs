//! The menu as a list of entries: described once, drawn three times.
//!
//! ## Why the model lives here
//!
//! When each bar built its own menu (`linux.rs` as `ksni::MenuItem`,
//! `other_platforms.rs` as `muda` items), there were two lists of the same thing, line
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

use crate::control::{Control, DURATIONS};

/// What a menu item triggers.
///
/// The action sits on the entry, not in a table next to it: an "id → action"
/// mapping has to be renewed whenever the menu is rebuilt, or an old id points
/// to an item that no longer exists.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    /// The "Live relay" checkbox: on when off, off when on.
    #[serde(rename = "Umschalten")]
    Toggle,
    /// "… from now for 30 min" and siblings. The duration as the harness
    /// understands it (`30m`, `2h`, `8h`).
    #[serde(rename = "An")]
    On(String),
    /// The fault case: switch off, process running.
    #[serde(rename = "Aus")]
    Off,
    Brain,
    #[serde(rename = "Protokoll")]
    Log,
    #[serde(rename = "Beenden")]
    Quit,
}

/// One line in the menu.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Entry {
    /// Text only, never clickable: connection, relay, situation, error.
    #[serde(rename = "Zeile")]
    Line(String),
    #[serde(rename = "Trenner")]
    Separator,
    #[serde(rename = "Haken")]
    Check {
        text: String,
        #[serde(rename = "gesetzt")]
        checked: bool,
        #[serde(rename = "aktiv")]
        enabled: bool,
        #[serde(rename = "aktion")]
        action: Action,
    },
    #[serde(rename = "Punkt")]
    Item {
        text: String,
        #[serde(rename = "aktiv")]
        enabled: bool,
        #[serde(rename = "aktion")]
        action: Action,
    },
}

impl Entry {
    /// The action behind the entry; `None` for text and separators.
    ///
    /// A greyed-out item returns **nothing**: otherwise each of the three
    /// bindings would have to remember to check `enabled`, and the one that
    /// forgets switches out of ignorance.
    pub fn action(&self) -> Option<&Action> {
        match self {
            Entry::Check {
                action, enabled, ..
            }
            | Entry::Item {
                action, enabled, ..
            } if *enabled => Some(action),
            _ => None,
        }
    }

    /// The label, for drawing and for the window width.
    pub fn text(&self) -> Option<&str> {
        match self {
            Entry::Line(t) => Some(t),
            Entry::Check { text, .. } | Entry::Item { text, .. } => Some(text),
            Entry::Separator => None,
        }
    }

    /// Can it be clicked?
    pub fn clickable(&self) -> bool {
        self.action().is_some()
    }
}

/// The menu as it should look now.
///
/// 1. Connection, relay, situation, error as text
/// 2. "Live relay" checkbox, then the durations
/// 3. "Clean up relay" **only in the fault case** (switch off, process runs)
/// 4. Open AI Brain, open log, quit tray
pub fn build(control: &Control) -> Vec<Entry> {
    let a = control.view();
    let mut entries = Vec::new();

    // Two lines, not one: connection and relay are two states. The third is
    // added when there is something to say.
    for text in [Some(a.connection), Some(a.relay), a.situation]
        .into_iter()
        .flatten()
    {
        entries.push(Entry::Line(text));
    }

    if let Some(error) = &control.last_error {
        entries.push(Entry::Line(format!("Error: {error}")));
    }

    entries.push(Entry::Separator);

    // ## A checkbox, not a button
    //
    // A "Turn on live" button does not say whether it is on right now; you
    // have to read the lines above to know. A checkbox carries state and
    // action in one, and it is what a menu in any other program offers.
    //
    // No switching without an answer: a click that does the opposite of what
    // was wanted for lack of knowledge would be the next complaint.
    entries.push(Entry::Check {
        text: "Live relay".into(),
        checked: control.is_on(),
        enabled: control.knows_something(),
        action: Action::Toggle,
    });

    for (label, duration) in DURATIONS {
        entries.push(Entry::Item {
            text: format!("… from now for {label}"),
            enabled: true,
            action: Action::On(duration.to_string()),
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
    if control.needs_cleanup() {
        entries.push(Entry::Item {
            text: "Clean up relay (process runs without switch)".into(),
            enabled: true,
            action: Action::Off,
        });
    }

    entries.push(Entry::Separator);

    // Without a known address the item is greyed out and so says what is
    // missing; a made-up URL would be worse than a click that does nothing.
    entries.push(Entry::Item {
        text: "Open AI Brain".into(),
        enabled: control.instance_address().is_some(),
        action: Action::Brain,
    });

    entries.push(Entry::Item {
        text: "Open log".into(),
        enabled: control.log().is_some(),
        action: Action::Log,
    });

    entries.push(Entry::Item {
        text: "Quit tray".into(),
        enabled: true,
        action: Action::Quit,
    });

    entries
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::{Knowledge, Status};
    use std::sync::mpsc;

    /// The receiver is returned too and has to stay alive: a `Control` whose
    /// other end is dropped fails on every `send`. These probes switch
    /// nothing, but a probe failing on teardown says something about itself
    /// and not about the code.
    fn control(knowledge: Knowledge) -> (Control, mpsc::Receiver<crate::control::Signal>) {
        let (tx, rx) = mpsc::channel();
        let mut k = Control::new(tx);
        k.knowledge = knowledge;
        (k, rx)
    }

    /// Without an answer the checkbox is greyed out, and so has no action.
    ///
    /// This is where the shared model pays off: the check "do not switch when
    /// we know nothing" lives here once instead of in every binding.
    #[test]
    fn without_an_answer_the_checkbox_has_no_action() {
        let (k, _rx) = control(Knowledge::Unknown);
        let entries = build(&k);

        let checkbox = entries
            .iter()
            .find(|e| matches!(e, Entry::Check { .. }))
            .expect("checkbox missing");

        assert_eq!(checkbox.action(), None);
        assert!(!checkbox.clickable());
    }

    #[test]
    fn with_an_answer_the_checkbox_switches() {
        let (k, _rx) = control(Knowledge::Known(Status {
            on: true,
            ..Status::default()
        }));
        let entries = build(&k);

        let checkbox = entries
            .iter()
            .find(|e| matches!(e, Entry::Check { .. }))
            .expect("checkbox missing");

        assert_eq!(checkbox.action(), Some(&Action::Toggle));
        assert!(matches!(checkbox, Entry::Check { checked: true, .. }));
    }

    /// "Clean up" is the fault case and must not be there otherwise.
    #[test]
    fn clean_up_only_in_the_fault_case() {
        let (k, _rx) = control(Knowledge::Known(Status::default()));
        let without = build(&k);
        assert!(!without.iter().any(|e| e.action() == Some(&Action::Off)));

        let (k, _rx2) = control(Knowledge::Known(Status {
            on: false,
            process: Some(4711),
            ..Status::default()
        }));
        let with = build(&k);
        assert!(with.iter().any(|e| e.action() == Some(&Action::Off)));
    }

    /// The durations from `DURATIONS` all appear, in the same order.
    #[test]
    fn every_duration_has_its_item() {
        let (k, _rx) = control(Knowledge::Known(Status::default()));
        let entries = build(&k);

        let durations: Vec<&str> = entries
            .iter()
            .filter_map(|e| match e.action() {
                Some(Action::On(d)) => Some(d.as_str()),
                _ => None,
            })
            .collect();

        assert_eq!(durations, DURATIONS.map(|(_, d)| d).to_vec());
    }

    /// Without an address "Open AI Brain" stays greyed out: no made-up target.
    #[test]
    fn without_an_address_no_brain_click() {
        let (k, _rx) = control(Knowledge::Known(Status::default()));
        let entries = build(&k);

        let item = entries
            .iter()
            .find(|e| e.text() == Some("Open AI Brain"))
            .expect("item missing");

        assert_eq!(item.action(), None);
    }

    /// Same model, same items, through JSON and back.
    ///
    /// The menu window is a separate process; this probe makes sure nothing
    /// gets lost on the way there.
    #[test]
    fn the_model_survives_the_trip_through_json() {
        let (k, _rx) = control(Knowledge::Known(Status::default()));
        let entries = build(&k);

        let text = serde_json::to_string(&entries).expect("write");
        let back: Vec<Entry> = serde_json::from_str(&text).expect("read");

        assert_eq!(entries, back);
    }
}
