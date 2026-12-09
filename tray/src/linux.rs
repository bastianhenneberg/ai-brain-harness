//! The bar on Linux: `StatusNotifierItem` over D-Bus (ksni).
//!
//! Pure Rust, without GTK. Runs in quickshell (Omarchy), waybar, KDE and
//! GNOME with the `AppIndicator` extension.
//!
//! Only the binding to the bar is here. What the menu holds is in `menu`,
//! what is shown in `view`, what happens in `control`, all three without
//! D-Bus, so macOS and Windows get the same controls and not a second,
//! similar set.
//!
//! ## One menu, and the left click switches
//!
//! | | Left click | Right click |
//! |---|---|---|
//! | **`schalter`** (default) | live relay on (30 min) or off | **the** menu, shown by the bar |
//! | `eigen` | our menu window open and closed | the bar's menu, so two again |
//! | `leiste` | the bar's menu | the bar's menu |
//!
//! With `eigen` as the default, a Hyprland machine had **two** menus for the
//! same thing: our window on the left click, the bar's on the right click.
//! That made no sense to the people using it.
//!
//! Asked for was "left click = switch, right click = our menu, a second
//! right click closes it". The first half is here. The second cannot be built
//! on Omarchy; why is measured at `MENU_ON_ACTIVATE`.
//!
//! `MENU_ON_ACTIVATE` is a **constant** in `ksni::Tray`, so it cannot be
//! switched at runtime. That is why `Tray` is generic over `BAR_MENU`: there
//! are two instances of the same struct, and `start` picks one. What the
//! click then *does* is `Click` next to it; that needs no constant, and two
//! modes share the same instance.
//!
//! The decision is made at start, not per click: a desktop does not change
//! its capabilities while a tray runs.

use std::sync::mpsc;

use ksni::blocking::TrayMethods;

use crate::control::{Control, Signal, TICK};
use crate::icon;
use crate::menu::{self, Entry};
use crate::popup;

/// The edge length of the pixmap. 22 pixels is the size bars expect tray
/// icons in; bigger ones get scaled down and blurry.
const EDGE: u32 = 22;

/// The environment variable that sets the mode by hand.
///
/// `schalter` (or nothing) means: the left click switches the relay. `eigen`
/// forces our menu window on the left click, `leiste` the bar's menu.
/// Anything else counts as nothing.
///
/// This switch is not indecision but the way back. The icon click has gone
/// through several versions, and they showed one thing: when something about
/// this click is stuck, someone sits at a work machine and needs the other
/// version **now**, not after a release.
///
/// The default needs no layer-shell, so it is not probed up front. Only
/// `eigen` needs it, and that is exactly where it is measured.
const MODE_VAR: &str = "AI_BRAIN_TRAY_MENUE";

/// What the left click on the icon does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Click {
    /// The live relay on (30 min) or off: the default, and the same as the
    /// checkbox in the menu (`Control::toggle`).
    Switch,
    /// Our own menu window open and closed.
    OwnWindow,
    /// The bar opens its menu. `Activate` does not arrive then.
    BarMenu,
}

struct Tray<const BAR_MENU: bool> {
    control: Control,
    /// What the left click does. With `BAR_MENU = true` it is never asked:
    /// `ksni` does not call `activate` at all then.
    click: Click,
    /// Our own menu window, only used with `Click::OwnWindow`.
    window: popup::PopupWindow,
}

impl<const BAR_MENU: bool> ksni::Tray for Tray<BAR_MENU> {
    /// **Who opens the menu: us or the bar.**
    ///
    /// `true` means: the bar treats the item as a menu (`ItemIsMenu`), opens
    /// it itself on the left click and calls no `Activate`. For that `ksni`
    /// sets the SNI property **and** answers `Activate` with
    /// `UnknownMethod("ItemIsMenu")`, which GNOME and KDE &lt; 6.4 take as the
    /// menu path.
    ///
    /// `false` means: the left click arrives at us as `Activate`, and that is
    /// exactly what the default needs, because the left click **switches**.
    ///
    /// ## Why the right click can NOT show our window
    ///
    /// Asked for was: left switches, right shows our menu, a second right
    /// click closes it. Measured against the source of Omarchy 4.0.4-1 /
    /// quickshell 0.3.1, the second half fails there, not with us:
    ///
    /// | Question | Finding |
    /// |---|---|
    /// | How does quickshell report the right click? | `Tray.qml`, `MouseArea.onPressed` → `displayMenu()` → `openTrayMenu()`. If we offer a dbusmenu, it **always** ends in `trayMenuOpen = true`: the bar's card, without toggling. |
    /// | And if we offer none? | `openTrayMenu` takes the `!item.menu` branch and calls `item.display(…)`. In quickshell that ends in `qCritical "No menu present for"`: **nothing** happens. |
    /// | Does quickshell call `ContextMenu`? | **Never.** The binary has exactly one occurrence of the string, in the `qt_static_metacall` of the generated D-Bus proxy. The QML interface (`quickshell-service-statusnotifier.qmltypes`) only knows `activate`, `secondaryActivate`, `scroll` and `display`, no `contextMenu`. |
    /// | Could a spec-conforming host reach us? | Not today: `ksni` 0.3.7 answers `ContextMenu` itself with `UnknownMethod("Not supported, please use `menu`")` and hands out the `Menu` property fixed as `/MenuBar`. "Offer no dbusmenu" is not possible at all. |
    ///
    /// **Consequence: on Omarchy we only learn of the left click.** "Left
    /// switches" and "our window stays reachable" exclude each other there:
    /// there is only one click we get, and the menu has to stay reachable.
    /// So the bar shows it, on the right click, and it is the only one.
    ///
    /// What is lost, named rather than claimed: a second right click does not
    /// close the bar's card, and Esc does not either (`Ui/PopupCard.qml` has
    /// no key handling). A click next to it does: its `HyprlandFocusGrab`
    /// lists `[card, bar window]`, so everything except bar and card.
    ///
    /// The finding is with Omarchy, not with us; it is not rebuilt here.
    ///
    /// Rejected, because each way would be worse than what it fixes:
    ///
    /// | Way | Why not |
    /// |---|---|
    /// | A surface of our own permanently over the icon | We would not reliably know where the icon is (the area slides in and out, icons come and go), and it would swallow the bar's hover and tooltip. |
    /// | Change `Tray.qml` | A package file, gone at the next `omarchy` update. |
    /// | Offer an empty dbusmenu | The card opens anyway: `fittedContentHeight` uses the padding as a lower bound, and an empty box of about 232×20 px appears. |
    /// | Put up a catcher on `AboutToShow` | It would lie **over** the card and swallow its rows. Covering only the bar row would be conceivable, but depends on how Hyprland releases the focus grab; noted until the current version has proven itself in daily use. |
    ///
    /// On waybar, KDE, GNOME, macOS and Windows the request is **fully** met:
    /// there the right-click menu is a proper menu with a grab that closes on
    /// the second click and on a click next to it. Only Omarchy's card lacks
    /// something.
    const MENU_ON_ACTIVATE: bool = BAR_MENU;

    /// The left click.
    ///
    /// Only arrives while `MENU_ON_ACTIVATE` is false, and with
    /// `Click::OwnWindow` additionally only while no menu is open: if one is,
    /// our catcher lies over the bar and takes the click.
    fn activate(&mut self, _x: i32, _y: i32) {
        match self.click {
            // The default. What is decided here, and that nothing is switched
            // without an answer, is in `Control::toggle` and applies to the
            // checkbox in the menu just the same.
            Click::Switch => self.control.toggle(),

            Click::OwnWindow => {
                if self.window.is_open() {
                    self.window.close();
                    return;
                }

                let entries = menu::build(&self.control);

                if let Err(reason) = self.window.open(&entries, self.control.signal_sender()) {
                    // No silent failure: a click that does nothing is exactly
                    // the complaint this started with. The line goes to the
                    // tray's log, and the error into the menu itself.
                    eprintln!("Menu window did not open: {reason}");
                    crate::control::report_error(reason);
                }
            }

            // With `MENU_ON_ACTIVATE = true` `ksni` does not even call this.
            // The arm is here so nobody concludes from the method's existence
            // that the click does something.
            Click::BarMenu => {}
        }
    }

    fn id(&self) -> String {
        "ai-brain-tray".into()
    }

    fn title(&self) -> String {
        "AI Brain".into()
    }

    /// Empty, on purpose.
    ///
    /// If an item names an icon, the bar takes **that** and ignores the
    /// pixmap. That was the cause of "dark on dark": the theme decides the
    /// colour, and no promise about the contrast to the bar comes with it.
    /// See `icon.rs`.
    fn icon_name(&self) -> String {
        String::new()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        let a = self.control.view();
        let image = icon::draw(a.color, a.filled, EDGE);
        #[expect(clippy::cast_possible_wrap, reason = "the edge is EDGE, 22 pixels")]
        let edge = image.edge as i32;

        vec![ksni::Icon {
            width: edge,
            height: edge,
            data: image.argb(),
        }]
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        let a = self.control.view();

        let mut lines = vec![a.relay];

        if let Some(situation) = a.situation {
            lines.push(situation);
        }

        if let Some(source) = a.source {
            lines.push(source);
        }

        ksni::ToolTip {
            title: format!("AI Brain — {}", a.connection),
            description: lines.join("\n"),
            ..Default::default()
        }
    }

    /// The menu: by default **the** menu, on the right click.
    ///
    /// Built from `menu::build`, not put together here: under
    /// `AI_BRAIN_TRAY_MENUE=eigen` there are two menus for the same thing (our
    /// window on the left click, this one on the right click), and two lists
    /// would be two chances to differ.
    ///
    /// This list being there is also the condition for the right click doing
    /// anything at all: without a dbusmenu quickshell shows nothing. See
    /// `MENU_ON_ACTIVATE`.
    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::{CheckmarkItem, MenuItem, StandardItem};

        menu::build(&self.control)
            .into_iter()
            .map(|e| match e {
                Entry::Separator => MenuItem::Separator,

                Entry::Line(text) => StandardItem {
                    label: text,
                    enabled: false,
                    ..Default::default()
                }
                .into(),

                Entry::Check {
                    text,
                    checked,
                    enabled,
                    action,
                } => CheckmarkItem {
                    label: text,
                    checked,
                    enabled,
                    activate: Box::new(move |t: &mut Self| t.control.perform(&action)),
                    ..Default::default()
                }
                .into(),

                Entry::Item {
                    text,
                    enabled,
                    action,
                } => {
                    // No `process::exit` in the callback: it runs in the
                    // D-Bus thread, and a process ending in the middle of a
                    // reply leaves the bar waiting for an answer that never
                    // comes. `Action::Quit` therefore goes through a signal
                    // to the main thread, see `Control::end`.
                    let icon_name = if matches!(action, crate::menu::Action::Quit) {
                        "application-exit"
                    } else {
                        ""
                    };

                    StandardItem {
                        label: text,
                        enabled,
                        icon_name: icon_name.to_string(),
                        activate: Box::new(move |t: &mut Self| t.control.perform(&action)),
                        ..Default::default()
                    }
                    .into()
                }
            })
            .collect()
    }
}

/// What the left click should do on this machine.
///
/// Separate from the environment variable so the decision can be tested: a
/// test calling `set_var` reaches into every test running at the same time,
/// and since Rust 2024 `set_var` is rightly `unsafe`.
///
/// `layer_shell` measures whether `zwlr_layer_shell_v1` exists here. It
/// counts **only** for `eigen`: whoever asks for a window we cannot draw gets
/// the switch and a line in the log; a click that does nothing is worse than
/// the wrong click.
fn decide(value: &str, layer_shell: impl FnOnce() -> bool) -> Click {
    match value.trim() {
        "eigen" => {
            if layer_shell() {
                Click::OwnWindow
            } else {
                eprintln!(
                    "{MODE_VAR}=eigen, but there is no wlr-layer-shell here — \
                     a left click switches the relay instead."
                );
                Click::Switch
            }
        }
        "leiste" => Click::BarMenu,
        _ => Click::Switch,
    }
}

fn click_mode() -> Click {
    decide(
        &std::env::var(MODE_VAR).unwrap_or_default(),
        popup::is_supported,
    )
}

/// Is there a bar here that accepts icons?
///
/// The attempt itself is the check: without a watcher `spawn` returns an
/// error, while a tray without a watcher would otherwise start and stay
/// **invisible**, the nastier case, because nothing points to it.
pub fn check() -> Result<(), String> {
    let (tx, _rx) = mpsc::channel();

    // The mode does not matter for this question: it is about the watcher,
    // not the click.
    let handle = Tray::<false> {
        control: Control::new(tx),
        click: Click::Switch,
        window: popup::PopupWindow::none(),
    }
    .spawn()
    .map_err(|e| format!("No bar with StatusNotifier: {e}"))?;

    handle.shutdown().wait();

    Ok(())
}

/// How long the tray waits at start for a bar to take it.
const WAIT_FOR_BAR: std::time::Duration = std::time::Duration::from_secs(60);

/// Calls `attempt` until it succeeds or `limit` has passed, pausing in
/// between; the last error is returned.
fn retry_until<T, E>(
    limit: std::time::Duration,
    pause: std::time::Duration,
    mut attempt: impl FnMut() -> Result<T, E>,
) -> Result<T, E> {
    let deadline = std::time::Instant::now() + limit;
    loop {
        match attempt() {
            Ok(value) => return Ok(value),
            Err(e) if std::time::Instant::now() + pause > deadline => return Err(e),
            Err(_) => std::thread::sleep(pause),
        }
    }
}

pub fn start() -> Result<(), String> {
    match click_mode() {
        // Only here may the bar open the menu on the left click, and only
        // here is `ItemIsMenu` true.
        Click::BarMenu => run::<true>(Click::BarMenu),
        other => run::<false>(other),
    }
}

fn run<const BAR_MENU: bool>(click: Click) -> Result<(), String> {
    let (signal, woken) = mpsc::channel();

    // At login the tray often starts before the bar: the Omarchy shell
    // registers its watcher a fraction of a second later. Giving up at the
    // first try left the tray gone for the whole session.
    let handle = retry_until(WAIT_FOR_BAR, std::time::Duration::from_secs(1), || {
        Tray::<BAR_MENU> {
            control: Control::new(signal.clone()),
            click,
            window: popup::PopupWindow::none(),
        }
        .spawn()
    })
    .map_err(|e| {
        format!("No tray available ({e}). Is a bar with StatusNotifier running, e.g. waybar?")
    })?;

    let mut reader = crate::harness::Reader::default();

    loop {
        let knowledge = reader.query();
        let error = crate::control::take_error();

        handle.update(|t: &mut Tray<BAR_MENU>| {
            t.control.knowledge = knowledge;
            if error.is_some() {
                t.control.last_error = error;
            }
        });

        if handle.is_closed() {
            return Ok(());
        }

        // Right away after an action, otherwise at the tick.
        match woken.recv_timeout(TICK) {
            Ok(Signal::Selected(action)) => {
                // The item came from our menu window. It is carried out here
                // and not there: `Control` lives in the tray, and what an item
                // means should exist only once.
                handle.update(|t: &mut Tray<BAR_MENU>| t.control.perform(&action));
            }

            Ok(Signal::End) => {
                // Let the menu call have its reply first.
                //
                // Measured: without this pause the caller reports "Remote
                // peer disconnected", because the process ends before ksni
                // could answer the menu's `Event`. The tray disappears
                // correctly, but the bar sees a dropped connection instead of
                // an answered click, and that ends up in its log.
                std::thread::sleep(std::time::Duration::from_millis(250));

                handle.shutdown().wait();
                return Ok(());
            }

            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_bar_that_comes_late_still_gets_the_tray() {
        let mut tries = 0;
        let got = super::retry_until(
            std::time::Duration::from_millis(500),
            std::time::Duration::from_millis(10),
            || {
                tries += 1;
                if tries < 5 {
                    Err("no watcher yet")
                } else {
                    Ok("tray")
                }
            },
        );
        assert_eq!(got, Ok("tray"));
        assert_eq!(tries, 5);
    }

    #[test]
    fn no_bar_at_all_gives_up_with_the_error() {
        let started = std::time::Instant::now();
        let got: Result<(), _> = super::retry_until(
            std::time::Duration::from_millis(100),
            std::time::Duration::from_millis(10),
            || Err("no watcher"),
        );
        assert_eq!(got, Err("no watcher"));
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
    }

    use super::*;

    /// The promise to the click, nailed down in two lines.
    ///
    /// This constant is the whole decision on whether we **see** the left
    /// click at all, and it has changed value several times, each time on
    /// explicit feedback, never while tidying up on the side. So there is a
    /// probe here and not a comment.
    ///
    /// Checked in a `const` block, not at runtime: the value is known at
    /// compile time, so the compiler should complain and not only the test
    /// run.
    #[test]
    fn only_the_bar_menu_version_leaves_the_click_alone() {
        const {
            assert!(
                !<Tray<false> as ksni::Tray>::MENU_ON_ACTIVATE,
                "Without ItemIsMenu=false no Activate arrives, and the left click does not switch"
            );
        };

        const {
            assert!(
                <Tray<true> as ksni::Tray>::MENU_ON_ACTIVATE,
                "In the bar-menu version the bar has to open the menu, or the click does nothing"
            );
        };
    }

    /// The default is the switch, and it does not ask for layer-shell.
    #[test]
    fn without_the_variable_the_left_click_switches() {
        for value in ["", "ja", "1", "wayland", "unsinn", "schalter"] {
            assert_eq!(
                decide(value, || panic!("measured although not needed")),
                Click::Switch,
                "{value}"
            );
        }
    }

    /// The variable set by hand beats the default, in both directions.
    #[test]
    fn the_variable_picks_the_version() {
        assert_eq!(decide("eigen", || true), Click::OwnWindow);
        assert_eq!(decide("leiste", || true), Click::BarMenu);
        assert_eq!(
            decide(" eigen ", || true),
            Click::OwnWindow,
            "spaces do not count"
        );
    }

    /// `eigen` without layer-shell gives the switch, not a dead click.
    ///
    /// A window we cannot draw would be a click that does nothing, exactly
    /// the complaint this started with.
    #[test]
    fn own_window_without_layer_shell_falls_back_to_the_switch() {
        assert_eq!(decide("eigen", || false), Click::Switch);

        // `leiste` needs no layer-shell and does not ask for it either.
        assert_eq!(
            decide("leiste", || panic!("measured although not needed")),
            Click::BarMenu
        );
    }

    /// Both menus come from the same list.
    ///
    /// The probe does not look at ksni (that needs a D-Bus) but at the
    /// source: `menu::build` is the only place items come from. Adding a
    /// second one does not break this probe, but the count in `menu::tests`
    /// pins the list itself.
    #[test]
    fn the_menu_comes_from_the_shared_list() {
        let (tx, _rx) = mpsc::channel();
        let control = Control::new(tx);

        let entries = menu::build(&control);

        assert!(
            entries.iter().any(|e| e.text() == Some("Live relay")),
            "{entries:?}"
        );
        assert!(
            entries.iter().any(|e| e.text() == Some("Quit tray")),
            "{entries:?}"
        );
    }
}
