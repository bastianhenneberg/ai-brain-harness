//! The tray for the AI Brain harness (companion).
//!
//! **It shows and switches, nothing more.** Everything that has a rule
//! (maximum duration, expiry, hanging up) stays in the harness. The tray calls
//! `ai-brain-harness leitung status --json`, `leitung an --dauer …` and
//! `leitung aus` for it, so every rule exists exactly once.
//!
//! **Why a separate binary.** A tray needs a desktop session, the harness does
//! not (on the agent machine it runs without a screen). A crash here must not
//! cut a relay, and GUI dependencies do not belong in every headless install.
//!
//! ## One program, three bars
//!
//! `ksni` speaks `StatusNotifierItem` over D-Bus, which macOS and Windows do
//! not have. A separate program for them would be a second set of controls
//! that drifts apart: other labels, other colours, every bug fixed twice.
//! So it is three bars in one program:
//!
//! | | Bar | Crate |
//! |---|---|---|
//! | Linux | `StatusNotifierItem` (D-Bus) | `ksni` |
//! | macOS | `NSStatusItem` | `tray-icon` + `winit` |
//! | Windows | `Shell_NotifyIcon` | `tray-icon` + `winit` |
//!
//! What is shown (`ansicht`), what a click does (`kern`), what the icon looks
//! like (`symbol`) and how the harness is found (`harness`) is the same for
//! all three and free of platform code, so it is testable everywhere. Only
//! attaching to the bar is per platform.
//!
//! Meant for work machines. It is not set up on the agent machine: nobody
//! sits there to click a menu.

mod autostart;
mod control;
mod harness;
mod icon;
mod menu;
mod view;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
mod popup;
#[cfg(target_os = "linux")]
use linux as bar;

#[cfg(any(target_os = "macos", windows))]
mod other_platforms;
#[cfg(any(target_os = "macos", windows))]
use other_platforms as bar;

const HELP: &str = "\
ai-brain-tray — shows the connection and the live relay of the AI Brain Harness
in the bar and switches the relay.

Usage:
  ai-brain-tray               start the tray
  ai-brain-tray --pruefen     only check whether there is a bar here
  ai-brain-tray --autostart   start at login
  ai-brain-tray --kein-autostart
                              do not start at login any more

Controls:
  Left click    turns the live relay on (30 min) or off
  Right click   opens the menu
  In the menu   checkbox \u{201c}Live relay\u{201d}, durations, open AI Brain, open log,
                quit

The bar shows the menu. Under Omarchy (quickshell) a second right click does
not close it again — a click next to it does. That is the bar's doing:
StatusNotifierItem has no way to tell it \u{201c}close my menu\u{201d}, and quickshell
does not call ContextMenu.

AI_BRAIN_TRAY_MENUE sets the controls by hand:
  schalter   default, see above
  eigen      left click shows our own menu window (open/close, Esc, click
             next to it); needs Wayland with wlr-layer-shell. Right click
             still shows the bar's menu — so two menus.
  leiste     left click opens the bar's menu, nothing is switched

The icon: grey not connected, blue connected, green relay running,
yellow on its way, red failing. Filled means relay on, hollow means off.

The harness is looked for next to this program, in ~/.local/bin and in PATH,
or at AI_BRAIN_HARNESS if set.
";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();

    let result = match args.first().map(String::as_str) {
        None => bar::start(),
        Some("--pruefen") => bar::check(),
        Some("--autostart") => autostart::enable(),
        Some("--kein-autostart") => autostart::disable(),

        // Not in the help: the tray calls itself with this when the left
        // click opens our own menu window (`AI_BRAIN_TRAY_MENUE=eigen`). That
        // it can be **called** is on purpose: the window can be checked
        // without a bar and without a mouse:
        //
        //   ai-brain-tray --menue < menue.json
        //
        // The list on stdin is the same as in the tray (`menu::Entry`), the
        // chosen action comes out on stdout. See `popup`.
        #[cfg(target_os = "linux")]
        Some("--menue") => popup::run_as_process(),

        // Not in the help either, and on purpose too: this paints the menu
        // card into an image file, without a compositor and without a bar.
        //
        //   ai-brain-tray --menue-bild /tmp/menue.ppm < menue.json
        //
        // Needed because "does it look like Omarchy's menu?" is a question
        // for an IMAGE, and nothing else can answer it: on an agent machine
        // `grim` hangs (screencopy is blocked there), a CI runner has no
        // session at all. This writes exactly the buffer the window shows:
        // same layout, same theme colours, same font.
        //
        // PPM (P6), because it can be written without a single extra crate;
        // `magick image.ppm image.png` turns it into something a person views.
        #[cfg(target_os = "linux")]
        Some("--menue-bild") => popup::run_as_image(args.get(1).map(String::as_str)),
        Some("--help" | "-h") => {
            print!("{HELP}");
            Ok(())
        }
        Some(other) => Err(format!("Unknown: {other}\n\n{HELP}")),
    };

    if let Err(reason) = result {
        eprintln!("{reason}");
        std::process::exit(1);
    }
}
