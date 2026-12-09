//! The tray's autostart. The mechanisms live in the shared crate
//! `ai-brain-plattform`; only WHAT gets started stays here. See there for why
//! the harness and the tray share them instead of keeping copies.

use ai_brain_plattform::Eintrag;

/// The tray starts itself, without arguments.
const TRAY: Eintrag = Eintrag {
    label: "de.peppermint.ai-brain-tray",
    datei: "ai-brain-tray",
    name: "AI Brain",
    kommentar: "Live relay of the AI Brain Harness",
    run_wert: "ai-brain-tray",
    args: &[],
};

pub fn ein() -> Result<(), String> {
    ai_brain_plattform::autostart::ein(&TRAY)
}

pub fn aus() -> Result<(), String> {
    ai_brain_plattform::autostart::aus(&TRAY)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The label belongs to an entry that `launchctl bootout` has to find
    /// again: changing it leaves an old `LaunchAgent` behind on every Mac.
    #[test]
    fn the_tray_keeps_its_existing_label() {
        assert_eq!(TRAY.label, "de.peppermint.ai-brain-tray");
        assert_eq!(TRAY.datei, "ai-brain-tray");
        assert_eq!(TRAY.run_wert, "ai-brain-tray");
        // And no arguments: the tray starts itself.
        assert_eq!(TRAY.args, &[] as &[&str]);
    }
}
