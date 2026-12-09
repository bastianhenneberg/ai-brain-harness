//! The tray's autostart. The mechanisms live in the shared crate
//! `ai-brain-plattform`; only WHAT gets started stays here. See there for why
//! the harness and the tray share them instead of keeping copies.

use ai_brain_plattform::AutostartEntry;

/// The tray starts itself, without arguments.
const TRAY: AutostartEntry = AutostartEntry {
    label: "de.peppermint.ai-brain-tray",
    file: "ai-brain-tray",
    name: "AI Brain",
    comment: "Live relay of the AI Brain Harness",
    run_value: "ai-brain-tray",
    args: &[],
};

pub fn enable() -> Result<(), String> {
    ai_brain_plattform::autostart::enable(&TRAY)
}

pub fn disable() -> Result<(), String> {
    ai_brain_plattform::autostart::disable(&TRAY)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The label belongs to an entry that `launchctl bootout` has to find
    /// again: changing it leaves an old `LaunchAgent` behind on every Mac.
    #[test]
    fn the_tray_keeps_its_existing_label() {
        assert_eq!(TRAY.label, "de.peppermint.ai-brain-tray");
        assert_eq!(TRAY.file, "ai-brain-tray");
        assert_eq!(TRAY.run_value, "ai-brain-tray");
        // And no arguments: the tray starts itself.
        assert_eq!(TRAY.args, &[] as &[&str]);
    }
}
