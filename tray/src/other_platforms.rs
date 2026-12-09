//! The bars on macOS and Windows: `tray-icon` with `tao` as the event loop.
//!
//! ## Why not ksni, and why not a second program
//!
//! ksni speaks StatusNotifierItem over D-Bus. That is a freedesktop thing; on
//! macOS the bar is `NSStatusItem`, on Windows `Shell_NotifyIcon`.
//! `tray-icon` (from the Tauri ecosystem) serves both and brings the menu
//! along with `muda`: one crate for two platforms.
//!
//! What is NOT repeated here: which line is shown, which colour applies, what
//! a click means, how the harness is found. That lives in `view`,
//! `icon`, `control` and `harness` and is shared with Linux. This module only
//! binds.
//!
//! ## The event loop
//!
//! Both bars only accept an icon from a running event loop on the **main
//! thread**: on macOS because AppKit requires it, on Windows because the icon
//! hangs off its window's message queue. So `tao` runs here and not the loop
//! from `linux.rs`: the tick comes in as an event from outside instead of a
//! loop of our own sleeping.
//!
//! The icon is only built at `StartCause::Init`, not before: before the
//! loop's first pass there is no running application on macOS yet that it
//! could attach to.

use std::collections::HashMap;
use std::sync::mpsc;

use tao::event::{Event, StartCause};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::control::{self, Control, Signal, TICK};
use crate::harness;
use crate::icon;
use crate::menu::{self, Action, Entry};
use crate::view::View;

/// The edge length of the drawn icon.
///
/// macOS scales it down to the menu bar height itself (tray-icon does that,
/// keeping the aspect ratio), so double resolution pays off there for Retina
/// screens. Windows expects 16 or 32 pixels.
#[cfg(target_os = "macos")]
const EDGE: u32 = 44;
#[cfg(windows)]
const EDGE: u32 = 32;

/// What comes into the loop from outside.
enum Message {
    /// Time to read the state again.
    Tick,
    Menu(MenuId),
    /// An item from a menu that does not belong to `muda`.
    ///
    /// Today that only exists on Linux (our own menu window), but `Signal` is
    /// the same enum for all three bars, and a signal swallowed here would be
    /// a menu item that does nothing.
    Chosen(Action),
    /// Left click on the icon itself: it switches the relay.
    IconClick,
    End,
}

/// Rebuilds the menu and returns the id → action mapping with it.
///
/// The items come from `menu::build`, shared with Linux, so the lists
/// cannot drift apart.
///
/// `muda` still needs an id → action mapping: unlike on Linux, an item does
/// not carry its callback but reports an id. The mapping is renewed **with**
/// every rebuild, otherwise an old id points to an item that no longer exists.
fn build_menu(control: &Control) -> (Menu, HashMap<MenuId, Action>) {
    let menu = Menu::new();
    let mut mapping = HashMap::new();

    for entry in menu::build(control) {
        match entry {
            Entry::Separator => {
                let _ = menu.append(&PredefinedMenuItem::separator());
            }

            Entry::Line(text) => {
                let _ = menu.append(&MenuItem::new(text, false, None));
            }

            // A checkbox, not a button, the same on every platform. The
            // reasoning is in `menu::build` and `Control::toggle`: a "Turn
            // on live" button does not say whether it is on right now, a
            // checkbox carries state and action in one.
            Entry::Check {
                text,
                checked,
                enabled,
                action,
            } => {
                let checkbox = CheckMenuItem::new(text, enabled, checked, None);
                mapping.insert(checkbox.id().clone(), action);
                let _ = menu.append(&checkbox);
            }

            Entry::Item {
                text,
                enabled,
                action,
            } => {
                let item = MenuItem::new(text, enabled, None);
                mapping.insert(item.id().clone(), action);
                let _ = menu.append(&item);
            }
        }
    }

    (menu, mapping)
}

fn build_icon(a: &View) -> Option<Icon> {
    let image = icon::draw(a.color, a.filled, EDGE);

    Icon::from_rgba(image.rgba, image.edge, image.edge).ok()
}

/// Is there a bar here that accepts icons?
///
/// On Linux the `org.kde.StatusNotifierWatcher` answers this, and it has to
/// be asked anew per platform, because there is no watcher here.
///
/// * **macOS:** `launchctl managername` says `Aqua` when the process runs in
///   a window session, and `Background` or `StandardIO` otherwise (e.g. over
///   SSH). Without Aqua there is no menu bar, and an `NSStatusItem` would have
///   nothing to attach to.
/// * **Windows:** the notification area belongs to the Explorer of the
///   logged-in session. `SESSIONNAME` is `Console` or `RDP-Tcp#…` there; a
///   service session says `Services`, and there is no bar there.
///
/// Both are less precise than the watcher: they say "there is a session
/// here", not "something here accepts icons". There is no more to get on
/// these platforms, but the silent case the watcher catches (tray starts but
/// stays invisible) is not known there either: menu bar and notification
/// area are part of the system, not a program that can be missing.
pub fn check() -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let output = std::process::Command::new("launchctl")
            .arg("managername")
            .output()
            .map_err(|e| format!("launchctl could not be started: {e}"))?;

        let name = String::from_utf8_lossy(&output.stdout).trim().to_string();

        if name != "Aqua" {
            return Err(format!(
                "No window session (launchctl managername: {name}) — there is no menu bar here."
            ));
        }
    }

    #[cfg(windows)]
    {
        let session = std::env::var("SESSIONNAME").unwrap_or_default();

        if session.eq_ignore_ascii_case("Services") {
            return Err("Service session without a notification area.".into());
        }
    }

    Ok(())
}

pub fn start() -> Result<(), String> {
    check()?;

    let event_loop = EventLoopBuilder::<Message>::with_user_event().build();

    // Two sources, one way in: the menu and our own tick.
    let proxy = event_loop.create_proxy();
    let proxy_menu = proxy.clone();

    MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
        let _ = proxy_menu.send_event(Message::Menu(e.id));
    }));

    // The left click on the icon. The bar shows the menu only on the **right
    // click** (`with_menu_on_left_click(false)` below); the left click
    // arrives here and switches.
    //
    // Only `Up`, and only `Left`: both bars report `Down` **and** `Up` (macOS
    // `platform_impl/macos/mod.rs`, Windows likewise), and a click that
    // switches twice does not switch at all. The release is taken: that is
    // the completed click everywhere.
    //
    // The right click is NOT handled here: it opens the bar's menu, and
    // `tray-icon` does that itself. Anything we did on top would run against
    // a menu that is opening.
    let proxy_click = proxy.clone();

    TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = e
        {
            let _ = proxy_click.send_event(Message::IconClick);
        }
    }));

    let (signal, woken) = mpsc::channel();
    let proxy_signal = proxy.clone();

    std::thread::spawn(move || {
        while let Ok(s) = woken.recv() {
            // Exhaustive and without `_`: when a variant is added, the
            // compiler should complain here. This file is not compiled on a
            // Linux machine at all, so it only shows in the build workflow
            // (`bauen.yml`).
            let _ = proxy_signal.send_event(match s {
                Signal::Wake => Message::Tick,
                Signal::Selected(action) => Message::Chosen(action),
                Signal::End => Message::End,
            });
        }
    });

    std::thread::spawn(move || loop {
        std::thread::sleep(TICK);

        if proxy.send_event(Message::Tick).is_err() {
            return;
        }
    });

    let mut control = Control::new(signal);
    let mut reader = harness::Reader::default();
    let mut icon: Option<TrayIcon> = None;
    let mut mapping: HashMap<MenuId, Action> = HashMap::new();
    let mut shown: Option<(View, Option<String>)> = None;

    event_loop.run(move |event, _target, flow| {
        *flow = ControlFlow::Wait;

        match event {
            Event::NewEvents(StartCause::Init) => {
                let a = control.view();
                let (menu, new_mapping) = build_menu(&control);
                mapping = new_mapping;

                match TrayIconBuilder::new()
                    .with_tooltip(a.short())
                    .with_menu(Box::new(menu))
                    // The menu only on the right click; left switches the
                    // relay.
                    //
                    // `menu_on_right_click` keeps its default `true`, so it
                    // is deliberately not set: fewer lines, and the default
                    // is exactly what is wanted.
                    //
                    // ## The convention, per platform
                    //
                    // **Windows:** this is the norm. The notification area
                    // separates left click (default action) from right click
                    // (context menu), and this tray's default action is
                    // switching the relay: it has no main window it could
                    // open, the application lives in the browser.
                    //
                    // **macOS:** here it is a deviation. An `NSStatusItem`
                    // with a menu usually shows it on every click; Apple's
                    // guidelines know no second gesture for menu bar extras.
                    // We deviate because a tray that is operated differently
                    // per bar is three trays, and because the menu stays
                    // fully reachable through the right click, including
                    // closing on the second click.
                    //
                    // On both platforms the requirement is thus **fully**
                    // met, unlike under Omarchy, where the bar cannot close
                    // its menu again. The measurement is in `linux.rs`.
                    .with_menu_on_left_click(false)
                    .build()
                {
                    Ok(t) => {
                        if let Some(i) = build_icon(&a) {
                            let _ = t.set_icon(Some(i));
                        }

                        icon = Some(t);
                    }
                    Err(e) => {
                        eprintln!("No tray available: {e}");
                        *flow = ControlFlow::ExitWithCode(1);
                    }
                }
            }

            Event::UserEvent(Message::End) => {
                // Unregister the icon before ending so nothing is left in the
                // bar: Windows only cleans up orphaned icons when someone
                // moves the mouse over them.
                icon = None;
                *flow = ControlFlow::ExitWithCode(0);
            }

            // What an item means is in `Control::perform`, once, for all three bars.
            // Working through the enum here would write the mapping a second
            // time.
            Event::UserEvent(Message::Menu(id)) => {
                if let Some(action) = mapping.get(&id).cloned() {
                    control.perform(&action);
                }
            }

            Event::UserEvent(Message::Chosen(action)) => control.perform(&action),

            // What is decided here, and that nothing is switched without an
            // answer, is in `Control::toggle`; the checkbox in the menu does
            // the same.
            Event::UserEvent(Message::IconClick) => control.toggle(),

            Event::UserEvent(Message::Tick) => {
                control.knowledge = reader.query();

                if let Some(f) = control::take_error() {
                    control.last_error = Some(f);
                }

                let a = control.view();
                let state = (a, control.last_error.clone());

                // Only set again when something changed: a menu replaced at
                // every tick closes under the user's hand on Windows.
                if shown.as_ref() == Some(&state) {
                    return;
                }

                if let Some(t) = &icon {
                    let (menu, new_mapping) = build_menu(&control);

                    mapping = new_mapping;
                    t.set_menu(Some(Box::new(menu)));
                    let _ = t.set_tooltip(Some(state.0.short()));

                    if let Some(i) = build_icon(&state.0) {
                        let _ = t.set_icon(Some(i));
                    }
                }

                shown = Some(state);
            }

            _ => {}
        }
    })
}
