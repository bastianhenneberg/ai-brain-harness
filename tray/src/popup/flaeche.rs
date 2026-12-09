//! The menu window under Wayland: two kinds of surfaces, one answer.
//!
//! ## Why a window of our own at all
//!
//! A second left click should **close** the tray menu again — and a click
//! elsewhere should close it too, even on the bar itself. That cannot be done
//! through `StatusNotifierItem`: there the menu is the host's window, we only
//! deliver the content, and the specification has no "close my menu".
//! Omarchy's bar does not toggle by itself (`openTrayMenu()` always ends with
//! `trayMenuOpen = true`).
//!
//! So we draw the menu ourselves. Then toggling is entirely up to us — and
//! without any state that would have to stay in sync with the bar. See below.
//!
//! ## Two surfaces, and the first one is the actual trick
//!
//! | Surface | Size | Purpose |
//! |---|---|---|
//! | **Catcher**, one per output | whole screen, transparent | catches every click elsewhere |
//! | **Panel**, once | as large as the menu | the menu itself |
//!
//! The catcher sits in the `Overlay` layer, i.e. **above** the bar. That way
//! all three cases of the requirement resolve themselves:
//!
//! 1. *Left click on the icon opens* — `Activate` arrives, the tray starts
//!    this window.
//! 2. *Second left click closes* — the click hits the catcher, not the icon.
//!    We exit, the window is gone. On the **third** click there is no window
//!    any more, so `Activate` reaches the icon again and opens. A toggle
//!    without a switch: there is no "menu open" state that two programs would
//!    have to agree on — the surface IS the state.
//! 3. *A click anywhere else closes* — the same, at any other place on the
//!    screen. And on every screen: a catcher is created per output. A Wayland
//!    client does not know which output is "the active one", and a click on
//!    the second screen must close just the same.
//!
//! ## Where the pointer position comes from
//!
//! Not from `hyprctl` — from Wayland itself. As soon as the catcher is
//! mapped, the compositor sends a `wl_pointer.enter` **with surface-local
//! coordinates**, because the pointer is over it. The catcher is exactly the
//! size of the output, so these are coordinates on that output — the right
//! one, without a monitor list, without computing with global positions,
//! without compositor-specific tooling. That works on every wlroots
//! compositor, not only on Hyprland.
//!
//! ## What this module does NOT do
//!
//! It does not compute what the menu looks like (`malen`), it does not know
//! the colours (`farben`), it does not know what a menu item means (`menue`,
//! `kern`). It binds to Wayland — and only that.

use std::fs::File;
use std::io::Result as IoResult;
use std::os::fd::AsFd;
use std::os::unix::fs::FileExt;

use wayland_client::protocol::{
    wl_buffer::WlBuffer,
    wl_compositor::WlCompositor,
    wl_keyboard::{self, WlKeyboard},
    wl_output::{self, WlOutput},
    wl_pointer::{self, WlPointer},
    wl_region::WlRegion,
    wl_registry::{self, WlRegistry},
    wl_seat::{self, WlSeat},
    wl_shm::{Format, WlShm},
    wl_shm_pool::WlShmPool,
    wl_surface::WlSurface,
};
use wayland_client::{delegate_noop, Connection, Dispatch, Proxy, QueueHandle, WEnum};
use wayland_protocols::wp::fractional_scale::v1::client::{
    wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
    wp_fractional_scale_v1::{self, WpFractionalScaleV1},
};
use wayland_protocols::wp::viewporter::client::{
    wp_viewport::WpViewport, wp_viewporter::WpViewporter,
};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::{Layer, ZwlrLayerShellV1},
    zwlr_layer_surface_v1::{self, Anchor, KeyboardInteractivity, ZwlrLayerSurfaceV1},
};

use crate::menue::{Aktion, Eintrag};

use super::farben::Stil;
use super::hyprland;
use super::malen::{Anker, Aufbau};
use super::schrift::Schrift;

/// The names under which the surfaces show up in `hyprctl layers`.
///
/// Not decoration: this is how it can be proven from the outside THAT the
/// menu is open — without interpreting a screenshot. The check against a real
/// Hyprland reads exactly these names.
pub const NAMENSRAUM_KASTEN: &str = "ai-brain-tray-menue";
pub const NAMENSRAUM_FAENGER: &str = "ai-brain-tray-menue-auffaenger";

/// How long to wait for `wl_pointer.enter` before the panel opens without a
/// pointer position.
///
/// 400 ms is generous on purpose: the pointer usually reports within a few
/// milliseconds, and the fallback is an emergency exit, not a second path.
/// Better to wait 400 ms once than to show the menu on the wrong screen.
const POINTER_PATIENCE: std::time::Duration = std::time::Duration::from_millis(400);

/// When set, every Wayland event is written to stderr.
///
/// Not leftover debugging: this line is what told "the click does not
/// arrive" apart from "the click arrives on the wrong surface". From the
/// outside both looked the same, and a compositor cannot be asked.
fn verbose() -> bool {
    std::env::var_os("AI_BRAIN_TRAY_MENUE_LAUT").is_some()
}

macro_rules! trace {
    ($($t:tt)*) => {
        if verbose() {
            eprintln!("[menue] {}", format!($($t)*));
        }
    };
}

/// ## Who gets the keyboard — and why that decides the pointer
///
/// Measured on Hyprland 0.56.2 with two outputs:
///
/// | `keyboard_interactivity` | pointer events go to | Esc |
/// |---|---|---|
/// | `none` everywhere | the surface **under** the pointer, surface-local | does not arrive |
/// | `exclusive` on the panel | **always the panel**, panel-local (also outside) | arrives |
/// | `exclusive` on the catchers | always the **first** catcher, coordinates of the whole layout | arrives |
/// | `on_demand` | like `exclusive` | arrives |
///
/// **Hyprland redirects the pointer to every layer surface whose
/// `keyboard_interactivity` is not `none`.** Three attempts failed on this:
/// with `exclusive` on the catchers the pointer position came in
/// coordinates of the whole layout, and the panel landed on the wrong
/// screen — the pointer was on the second screen, the menu appeared on the
/// first.
///
/// Hence the design:
///
/// * **Catchers `None`.** They should catch the click where it lands.
/// * **Panel `Exclusive`.** Then Esc arrives. The redirected pointer is no
///   loss but a **second** way to close: a click next to the menu then
///   reaches us as a panel event with coordinates outside the panel — i.e.
///   "elsewhere", which means close. On a compositor without this
///   redirection the catcher gets it. One rule, two worlds (see [`decide`]).
///
/// The panel is only created **after** the pointer position is known —
/// otherwise its redirection would swallow exactly the information we need.
///
/// ## Key codes
///
/// Evdev key codes, as `wl_keyboard.key` sends them.
///
/// Raw, not through xkbcommon: pulling in a C library for four keys — and
/// making it a requirement of the tray, which needs none today — is out of
/// proportion. These codes are Linux input codes and do not change; `Esc`
/// has been 1 since evdev exists. For **letters** the same approach would be
/// wrong, because there the keyboard layout decides. No letter occurs here.
mod key {
    pub const ESC: u32 = 1;
    pub const ENTER: u32 = 28;
    pub const KP_ENTER: u32 = 96;
    pub const UP: u32 = 103;
    pub const DOWN: u32 = 108;
}

/// A catcher — a screen-sized, transparent surface.
struct Catcher {
    /// `None` only if the compositor named no output; then it picks one
    /// itself.
    output: Option<WlOutput>,
    /// What the compositor calls this output — to match it against
    /// Hyprland's monitor list.
    name: Option<String>,
    surface: WlSurface,
    layer: ZwlrLayerSurfaceV1,
    viewport: Option<WpViewport>,
    /// Logical size, from `configure`.
    width: i32,
    height: i32,
    /// Scale in 120ths — that is how Wayland counts fractional scaling.
    scale_120: Option<u32>,
    /// The output's integer scale, as a fallback.
    integer_scale: i32,
    /// Is a buffer attached already?
    filled: bool,
    /// Keeps the file descriptors alive as long as the surface exists.
    keep_alive: Option<(File, WlShmPool, WlBuffer)>,
}

/// The surface with the menu on it.
struct Panel {
    surface: WlSurface,
    layer: ZwlrLayerSurfaceV1,
    viewport: Option<WpViewport>,
    layout: Aufbau,
    file: File,
    _pool: WlShmPool,
    buffer: WlBuffer,
    /// Has the compositor confirmed the size? Nothing may be painted before:
    /// a buffer without an acknowledged `configure` is a protocol error.
    configured: bool,
}

/// Which surface a `configure` or a scale belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    Catcher(usize),
    Panel,
}

struct State {
    compositor: Option<WlCompositor>,
    shm: Option<WlShm>,
    layer_shell: Option<ZwlrLayerShellV1>,
    viewporter: Option<WpViewporter>,
    fractional: Option<WpFractionalScaleManagerV1>,
    outputs: Vec<WlOutput>,
    /// Output names, including those not matched yet: the `name` event can
    /// arrive before the catchers are created.
    output_names: Vec<(wayland_client::backend::ObjectId, String)>,

    catchers: Vec<Catcher>,
    panel: Option<Panel>,

    entries: Vec<Eintrag>,
    style: Stil,
    font: Option<Schrift>,

    /// Which surface is the pointer on, and where on it (logical)?
    pointer: Option<(Role, f64, f64)>,
    /// Which entry is highlighted?
    highlight: Option<usize>,

    chosen: Option<Aktion>,
    done: bool,
    error: Option<String>,
}

/// Shows the menu and returns what was chosen.
///
/// `Ok(None)` means: clicked away, Esc, or the compositor took the surface
/// back — i.e. "no item chosen". For the tray that is the normal case and no
/// error: a closed menu is exactly what the user wants to see on the second
/// click.
pub fn zeigen(entries: Vec<Eintrag>) -> Result<Option<Aktion>, String> {
    let conn = Connection::connect_to_env().map_err(|e| format!("No Wayland connection: {e}"))?;

    let mut queue = conn.new_event_queue();
    let qh = queue.handle();

    let _registry = conn.display().get_registry(&qh, ());

    let mut state = State {
        compositor: None,
        shm: None,
        layer_shell: None,
        viewporter: None,
        fractional: None,
        outputs: Vec::new(),
        output_names: Vec::new(),
        catchers: Vec::new(),
        panel: None,
        entries,
        style: Stil::aus_theme(),
        font: None,
        pointer: None,
        highlight: None,
        chosen: None,
        done: false,
        error: None,
    };

    // Two rounds: the first brings the globals, the second the events of the
    // objects created from them (seat → pointer and keyboard, output →
    // scale).
    for _ in 0..2 {
        queue
            .roundtrip(&mut state)
            .map_err(|e| format!("Wayland does not answer: {e}"))?;
    }

    if state.layer_shell.is_none() {
        return Err(
            "This desktop does not know wlr-layer-shell — the bar's menu stays here.".into(),
        );
    }

    state.create_catchers(&qh)?;

    // ## Where is the pointer? Three ways, in this order
    //
    // 1. **Ask Hyprland** (`popup::hyprland`). Costs one connection to a Unix
    //    socket and answers at once.
    // 2. **Wait for `wl_pointer.enter`.** The pure Wayland way, and the right
    //    one on a compositor that sends an `enter` for a newly mapped surface.
    // 3. **The corner.** Top right, where tray icons sit.
    //
    // Why not way 2 first, being the portable one: Hyprland 0.56.2 sends
    // **no** `enter` while the pointer stands still — and on a click on a
    // tray icon it does stand still, it is already there. Way 2 would run
    // into its timeout on every click and then answer wrongly. Whoever has
    // the information should use it.
    if let Some(spot) = hyprland::zeigerstelle() {
        trace!(
            "Hyprland: pointer on {} at {},{}",
            spot.ausgabe,
            spot.x,
            spot.y
        );

        // Until the catchers have their size — without it we could not tell
        // whether the panel still fits on the screen.
        let start = std::time::Instant::now();

        while !state.catchers.iter().all(|c| c.width > 0) && start.elapsed() < POINTER_PATIENCE {
            queue
                .roundtrip(&mut state)
                .map_err(|e| format!("Wayland does not answer: {e}"))?;
        }

        let i = state
            .catchers
            .iter()
            .position(|c| c.name.as_deref() == Some(spot.ausgabe.as_str()));

        if let Some(i) = i {
            let anchor = Anker {
                maus_x: spot.x,
                maus_y: spot.y,
                leiste: spot.leiste,
            };

            if let Err(reason) = state.create_panel(&qh, i, anchor) {
                state.tear_down();
                return Err(reason);
            }
        } else {
            trace!("Output {} is not ours — going on with enter", spot.ausgabe);
        }
    }

    // Way 2: wait for `enter` — by the clock, not by rounds. A `roundtrip`
    // is one trip to the compositor and back, a handful of them are done in
    // microseconds; an `enter` needs a pass of the compositor's loop.
    let start = std::time::Instant::now();

    while state.panel.is_none() && !state.done && start.elapsed() < POINTER_PATIENCE {
        queue
            .roundtrip(&mut state)
            .map_err(|e| format!("Wayland does not answer: {e}"))?;

        if state.panel.is_some() || state.done {
            break;
        }

        std::thread::sleep(std::time::Duration::from_millis(5));
    }

    if let Some(reason) = state.error.take() {
        state.tear_down();
        return Err(reason);
    }

    if state.panel.is_none() && !state.done {
        // Way 3. No pointer to be found — the menu should open anyway.
        let (w, h) = state
            .catchers
            .first()
            .map_or((1920, 1080), |c| (c.width.max(1), c.height.max(1)));

        trace!("no pointer found, box into the corner");

        let anchor = Anker {
            maus_x: f64::from(w - 24),
            maus_y: 14.0_f64.min(f64::from(h)),
            leiste: None,
        };

        if let Err(reason) = state.create_panel(&qh, 0, anchor) {
            state.tear_down();
            return Err(reason);
        }
    }

    while !state.done {
        if queue.blocking_dispatch(&mut state).is_err() {
            break;
        }
    }

    let error = state.error.take();

    // Tear the surfaces down before the process ends: the compositor then
    // sees an orderly destroy instead of a dropped connection. A dropped
    // connection ends up in the bar's log and looks like an error there.
    state.tear_down();
    let _ = conn.roundtrip();

    match error {
        Some(reason) => Err(reason),
        None => Ok(state.chosen),
    }
}

/// Is there a desktop here on which our own menu can run?
///
/// Checks what is really needed: a Wayland connection **and**
/// `zwlr_layer_shell_v1`. "Is this Wayland?" alone is not enough — GNOME and
/// KDE are Wayland without layer-shell, and there the tray must stay with
/// the bar's menu.
///
/// The attempt itself is the check; a list of desktops that can do it would
/// be a list that ages.
pub fn moeglich() -> bool {
    let Ok(conn) = Connection::connect_to_env() else {
        return false;
    };

    let mut queue = conn.new_event_queue();
    let qh = queue.handle();
    let _registry = conn.display().get_registry(&qh, ());

    let mut probe = Probe { found: false };

    queue.roundtrip(&mut probe).is_ok() && probe.found
}

/// The minimal state for [`moeglich`] — only the one question, and no object
/// that could send events afterwards.
struct Probe {
    found: bool,
}

impl Dispatch<WlRegistry, ()> for Probe {
    fn event(
        probe: &mut Self,
        _registry: &WlRegistry,
        event: wl_registry::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global { interface, .. } = event {
            if interface == "zwlr_layer_shell_v1" {
                probe.found = true;
            }
        }
    }
}

/// What a mouse click means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Click {
    /// Take the highlighted item — and if none is highlighted (border,
    /// padding, separator, disabled item), do nothing. The menu then stays
    /// open, as in any other menu.
    Choose,
    /// The menu closes — cases 2 and 3 of the requirement.
    Close,
}

/// Where a click belongs — as a pure function, so it can be tested without a
/// compositor.
///
/// ## Why this is the most delicate spot in the module
///
/// "Elsewhere" is **two things**, and both must close:
///
/// * a click on a **catcher** — that is how it arrives on every compositor
///   that sends the pointer to where it is;
/// * a click that arrives as a **panel event with coordinates outside the
///   panel** — that is how it arrives on Hyprland, which redirects the
///   pointer to our `exclusive` surface (see the table on [`key`]).
///
/// Without the second case the menu would stay open on every click
/// elsewhere — which is literally the bug originally reported.
fn decide(pointer: Option<(Role, f64, f64)>, panel: Option<&Aufbau>) -> Click {
    match (pointer, panel) {
        // On the panel, and really on it.
        (Some((Role::Panel, x, y)), Some(layout)) if layout.im_kasten(x, y) => Click::Choose,
        // Everything else is elsewhere: a catcher, a foreign surface, no
        // pointer — or a redirected click outside the panel.
        _ => Click::Close,
    }
}

impl State {
    /// One screen-sized, transparent surface per output.
    fn create_catchers(&mut self, qh: &QueueHandle<Self>) -> Result<(), String> {
        let compositor = self.compositor.clone().ok_or("No wl_compositor.")?;
        let layer_shell = self.layer_shell.clone().ok_or("No wlr-layer-shell.")?;

        // Without any output wlroots binds the surface to the one the
        // compositor sees fit — for a catcher that is fine.
        let outputs: Vec<Option<WlOutput>> = if self.outputs.is_empty() {
            vec![None]
        } else {
            self.outputs.iter().cloned().map(Some).collect()
        };

        for (i, output) in outputs.into_iter().enumerate() {
            let surface = compositor.create_surface(qh, ());

            let layer = layer_shell.get_layer_surface(
                &surface,
                output.as_ref(),
                // `Overlay`, so the catcher lies ABOVE the bar — otherwise it
                // misses the click on the bar, and that is case 3 of the
                // requirement.
                Layer::Overlay,
                NAMENSRAUM_FAENGER.to_string(),
                qh,
                Role::Catcher(i),
            );

            layer.set_anchor(Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right);
            // -1 means: ignore other surfaces' exclusive zones. With 0 the bar
            // would subtract its 26 pixels, and the pointer coordinates would
            // be shifted against the output — every position off.
            layer.set_exclusive_zone(-1);
            layer.set_keyboard_interactivity(KeyboardInteractivity::None);
            surface.commit();

            let name = output.as_ref().and_then(|o| {
                self.output_names
                    .iter()
                    .find(|(id, _)| *id == o.id())
                    .map(|(_, n)| n.clone())
            });

            self.catchers.push(Catcher {
                output,
                name,
                surface,
                layer,
                viewport: None,
                width: 0,
                height: 0,
                scale_120: None,
                integer_scale: 1,
                filled: false,
                keep_alive: None,
            });
        }

        Ok(())
    }

    /// Attach the transparent buffer to a catcher.
    ///
    /// With `wp_viewporter` **one pixel** is enough, stretched over the whole
    /// surface. That is not polish: a screen-sized buffer would be about
    /// 39 MB at 3840×2560 for the compositor to read — for a surface that is
    /// fully transparent and never changes.
    ///
    /// Without a viewporter, a buffer in logical size with `buffer_scale 1`.
    /// That it would be upscaled blurrily on a finely scaled screen does not
    /// matter: there is nothing to see.
    fn fill_catcher(&mut self, i: usize, qh: &QueueHandle<Self>) {
        let (Some(shm), Some(compositor)) = (self.shm.clone(), self.compositor.clone()) else {
            return;
        };

        let viewporter = self.viewporter.clone();

        let Some(c) = self.catchers.get(i) else {
            return;
        };

        if c.filled || c.width <= 0 || c.height <= 0 {
            return;
        }

        let (full_width, full_height) = (c.width, c.height);

        let (width, height) = if viewporter.is_some() {
            (1, 1)
        } else {
            (full_width, full_height)
        };

        // Both are positive, checked above.
        let size = width.unsigned_abs() as usize * height.unsigned_abs() as usize * 4;

        let file = match empty_file(size) {
            Ok(f) => f,
            Err(e) => {
                self.error = Some(format!("Cannot create a buffer: {e}"));
                self.done = true;
                return;
            }
        };

        let Ok(pool_size) = i32::try_from(size) else {
            self.error = Some("Cannot create a buffer: too large".into());
            self.done = true;
            return;
        };

        let pool = shm.create_pool(file.as_fd(), pool_size, qh, ());
        let buffer = pool.create_buffer(0, width, height, width * 4, Format::Argb8888, qh, ());

        let surface = self.catchers[i].surface.clone();

        let viewport = viewporter.as_ref().map(|v| {
            let vp = v.get_viewport(&surface, qh, ());
            vp.set_destination(full_width, full_height);
            vp
        });

        set_input_region(&compositor, &surface, full_width, full_height, qh);

        surface.attach(Some(&buffer), 0, 0);
        surface.damage_buffer(0, 0, width, height);
        surface.commit();

        let c = &mut self.catchers[i];
        c.viewport = viewport;
        c.keep_alive = Some((file, pool, buffer));
        c.filled = true;
    }

    /// The scale of this output as a factor.
    #[expect(
        clippy::cast_precision_loss,
        reason = "output scales are a few hundred 120ths at most, exact in f32"
    )]
    fn scale(&self, i: usize) -> f32 {
        let Some(c) = self.catchers.get(i) else {
            return 1.0;
        };

        // Without a viewporter we paint in logical pixels — the factor is 1
        // then, on purpose: a buffer in device size would need an integer
        // scale that divides evenly, and there is none at 1.25. Rather a bit
        // softer than in the wrong place.
        if self.viewporter.is_none() {
            return 1.0;
        }

        match c.scale_120 {
            Some(v) if v > 0 => v as f32 / 120.0,
            _ => c.integer_scale.max(1) as f32,
        }
    }

    /// Create the menu panel at the pointer position.
    fn create_panel(
        &mut self,
        qh: &QueueHandle<Self>,
        i: usize,
        anchor: Anker,
    ) -> Result<(), String> {
        if self.panel.is_some() {
            return Ok(());
        }

        let compositor = self.compositor.clone().ok_or("No wl_compositor.")?;
        let layer_shell = self.layer_shell.clone().ok_or("No wlr-layer-shell.")?;
        let shm = self.shm.clone().ok_or("No wl_shm.")?;

        let scale = self.scale(i);
        let (surface_width, surface_height) = self
            .catchers
            .get(i)
            .map_or((1920, 1080), |c| (c.width.max(1), c.height.max(1)));

        // The font is loaded in DEVICE pixels — once, and then the same one
        // for measuring and for painting. Two loads in two sizes would give
        // two widths for the same text, and the panel would fit neither.
        let mut font = Schrift::laden(self.style.schriftgrad * scale)?;

        let layout = Aufbau::rechnen(
            &self.entries,
            &self.style,
            &mut font,
            scale,
            anchor,
            surface_width,
            surface_height,
        );

        let size = layout.pixel() * 4;
        let file = empty_file(size).map_err(|e| format!("Cannot create a buffer: {e}"))?;
        let pool_size =
            i32::try_from(size).map_err(|_| "Cannot create a buffer: too large".to_string())?;

        let pool = shm.create_pool(file.as_fd(), pool_size, qh, ());
        let buffer = pool.create_buffer(
            0,
            layout.kasten.breite,
            layout.kasten.hoehe,
            layout.kasten.breite * 4,
            Format::Argb8888,
            qh,
            (),
        );

        let surface = compositor.create_surface(qh, ());
        let output = self.catchers.get(i).and_then(|c| c.output.clone());

        let layer = layer_shell.get_layer_surface(
            &surface,
            output.as_ref(),
            Layer::Overlay,
            NAMENSRAUM_KASTEN.to_string(),
            qh,
            Role::Panel,
        );

        let (left, top, width, height) = layout.logisch();

        layer.set_anchor(Anchor::Top | Anchor::Left);
        // The layout gives a size of at least one pixel.
        layer.set_size(width.unsigned_abs(), height.unsigned_abs());
        // Top and left are the edges the surface hangs from; the other two
        // stay 0.
        layer.set_margin(top, 0, 0, left);
        layer.set_exclusive_zone(-1);
        layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);

        let viewport = self.viewporter.as_ref().map(|v| {
            let vp = v.get_viewport(&surface, qh, ());
            vp.set_destination(width, height);
            vp
        });

        set_input_region(&compositor, &surface, width, height, qh);
        surface.commit();

        self.font = Some(font);
        self.panel = Some(Panel {
            surface,
            layer,
            viewport,
            layout,
            file,
            _pool: pool,
            buffer,
            configured: false,
        });

        Ok(())
    }

    /// Paint the menu and show it.
    fn paint_panel(&mut self) {
        let (Some(panel), Some(font)) = (self.panel.as_mut(), self.font.as_mut()) else {
            return;
        };

        if !panel.configured {
            return;
        }

        let mut image = vec![0u32; panel.layout.pixel()];
        panel
            .layout
            .malen(&mut image, &self.entries, font, self.highlight);

        // From `Vec<u32>` into the file the compositor reads. `u32` to bytes
        // in THIS machine's byte order: `wl_shm` defines `ARGB8888` as a
        // 32-bit word in host order, not as four bytes in a fixed order.
        let mut bytes = Vec::with_capacity(image.len() * 4);

        for p in &image {
            bytes.extend_from_slice(&p.to_ne_bytes());
        }

        if let Err(e) = panel.file.write_all_at(&bytes, 0) {
            self.error = Some(format!("Buffer not writable: {e}"));
            self.done = true;
            return;
        }

        panel.surface.attach(Some(&panel.buffer), 0, 0);
        panel
            .surface
            .damage_buffer(0, 0, panel.layout.kasten.breite, panel.layout.kasten.hoehe);
        panel.surface.commit();
    }

    /// Set the highlight and repaint if it changed.
    fn set_highlight(&mut self, new: Option<usize>) {
        if self.highlight == new {
            return;
        }

        self.highlight = new;
        self.paint_panel();
    }

    /// Choose the highlighted item — or do nothing.
    fn choose(&mut self) {
        let Some(i) = self.highlight else {
            return;
        };

        if let Some(action) = self.entries.get(i).and_then(Eintrag::aktion) {
            self.chosen = Some(action.clone());
            self.done = true;
        }
    }

    /// The pointer moved — create the menu or update the highlight.
    fn pointer_moved(&mut self, qh: &QueueHandle<Self>) {
        let Some((role, x, y)) = self.pointer else {
            return;
        };

        match role {
            Role::Catcher(i) => {
                if self.panel.is_none() {
                    // No bar: this path only applies when Hyprland gave no
                    // answer — then there is no bar geometry either, and the
                    // pointer is all we have.
                    let anchor = Anker {
                        maus_x: x,
                        maus_y: y,
                        leiste: None,
                    };

                    if let Err(reason) = self.create_panel(qh, i, anchor) {
                        self.error = Some(reason);
                        self.done = true;
                    }
                }
            }
            Role::Panel => {
                // If the pointer is outside (Hyprland's redirection), `treffer`
                // returns `None` by itself — the highlight goes away, and
                // rightly so: there is no item under the pointer.
                let hit = self
                    .panel
                    .as_ref()
                    .and_then(|p| p.layout.treffer(&self.entries, x, y));

                self.set_highlight(hit);
            }
        }
    }

    fn tear_down(&mut self) {
        if let Some(p) = self.panel.take() {
            if let Some(v) = &p.viewport {
                v.destroy();
            }
            p.layer.destroy();
            p.surface.destroy();
        }

        for c in self.catchers.drain(..) {
            if let Some(v) = &c.viewport {
                v.destroy();
            }
            c.layer.destroy();
            c.surface.destroy();
        }
    }

    /// Which of our surfaces does this `wl_surface` belong to?
    fn role_of(&self, surface: &WlSurface) -> Option<Role> {
        if let Some(p) = &self.panel {
            if p.surface.id() == surface.id() {
                return Some(Role::Panel);
            }
        }

        self.catchers
            .iter()
            .position(|c| c.surface.id() == surface.id())
            .map(Role::Catcher)
    }
}

/// Set a surface's input region explicitly to `width × height` (logical
/// size).
///
/// ## Why this must not be left out
///
/// Unset, the input region is unbounded — in the specification. In practice
/// the compositor clips it to the surface, and "the surface" is the **buffer
/// size**. For the catcher the buffer is a single pixel stretched over the
/// screen (`wp_viewport`): on Hyprland 0.56.2 that meant **no**
/// `wl_pointer.enter`, although the pointer was right over the surface. From
/// the outside that looked like "the click does not arrive".
///
/// For the panel it is the same bug with the opposite sign: its buffer is in
/// DEVICE pixels and thus larger than the surface on a scaled screen — the
/// input region stuck out past the panel, and a click just next to it would
/// have counted as a hit instead of closing.
fn set_input_region(
    compositor: &WlCompositor,
    surface: &WlSurface,
    width: i32,
    height: i32,
    qh: &QueueHandle<State>,
) {
    let region = compositor.create_region(qh, ());
    region.add(0, 0, width.max(1), height.max(1));
    surface.set_input_region(Some(&region));
    region.destroy();
}

/// An empty, unlinked file of the requested size.
///
/// Removed right after creation: the open descriptor stays valid, and
/// nothing is left lying around if the process ends abruptly. `create_new`
/// instead of `create`, so a foreign file is never overwritten.
fn empty_file(size: usize) -> IoResult<File> {
    use std::io::{Error, ErrorKind};

    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map_or_else(std::env::temp_dir, std::path::PathBuf::from);

    for attempt in 0..8u32 {
        let path = dir.join(format!(
            "ai-brain-tray-menue-{}-{attempt}",
            std::process::id()
        ));

        match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => {
                let _ = std::fs::remove_file(&path);
                file.set_len(size.max(4) as u64)?;
                return Ok(file);
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }

    Err(Error::new(
        ErrorKind::AlreadyExists,
        "no free name for the buffer",
    ))
}

// ---------------------------------------------------------------------------
// Wayland events
// ---------------------------------------------------------------------------

impl Dispatch<WlRegistry, ()> for State {
    fn event(
        state: &mut Self,
        registry: &WlRegistry,
        event: wl_registry::Event,
        (): &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        else {
            return;
        };

        match interface.as_str() {
            // 4 is enough; 6 would bring `preferred_buffer_scale`, which we get
            // more precisely through fractional scaling.
            "wl_compositor" => state.compositor = Some(registry.bind(name, version.min(4), qh, ())),
            "wl_shm" => state.shm = Some(registry.bind(name, 1, qh, ())),
            "zwlr_layer_shell_v1" => {
                state.layer_shell = Some(registry.bind(name, version.min(4), qh, ()));
            }
            "wp_viewporter" => state.viewporter = Some(registry.bind(name, 1, qh, ())),
            "wp_fractional_scale_manager_v1" => {
                state.fractional = Some(registry.bind(name, 1, qh, ()));
            }
            // Version 4 for the `name` event: matching against Hyprland's
            // monitor list depends on it. Version 2 would only bring `scale`,
            // and then the pointer position could not be matched.
            "wl_output" => {
                let output: WlOutput = registry.bind(name, version.min(4), qh, ());
                state.outputs.push(output);
            }
            // Pointer and keyboard come through `Capabilities`; the seat
            // itself is not needed afterwards. A dropped proxy destroys
            // nothing in wayland-client — that is what `destroy()` is for —
            // so the handle can go.
            "wl_seat" => {
                let _: WlSeat = registry.bind(name, version.min(7), qh, ());
            }
            _ => {}
        }
    }
}

impl Dispatch<WlOutput, ()> for State {
    fn event(
        state: &mut Self,
        output: &WlOutput,
        event: wl_output::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_output::Event::Scale { factor } => {
                for c in &mut state.catchers {
                    if c.output.as_ref().map(Proxy::id) == Some(output.id()) {
                        c.integer_scale = factor.max(1);
                    }
                }
            }

            // The output name as the compositor calls it — on wlroots the
            // connector ("HDMI-A-1"), exactly as in Hyprland's monitor list.
            wl_output::Event::Name { name } => {
                state.output_names.push((output.id(), name.clone()));

                for c in &mut state.catchers {
                    if c.output.as_ref().map(Proxy::id) == Some(output.id()) {
                        c.name = Some(name.clone());
                    }
                }
            }

            _ => {}
        }
    }
}

impl Dispatch<WlSeat, ()> for State {
    fn event(
        _state: &mut Self,
        seat: &WlSeat,
        event: wl_seat::Event,
        (): &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(caps),
        } = event
        else {
            return;
        };

        if caps.contains(wl_seat::Capability::Pointer) {
            let _ = seat.get_pointer(qh, ());
        }

        if caps.contains(wl_seat::Capability::Keyboard) {
            let _ = seat.get_keyboard(qh, ());
        }
    }
}

impl Dispatch<ZwlrLayerSurfaceV1, Role> for State {
    fn event(
        state: &mut Self,
        layer: &ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        role: &Role,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_layer_surface_v1::Event::Configure {
                serial,
                width,
                height,
            } => {
                trace!("configure {role:?}: {width}x{height}");
                layer.ack_configure(serial);

                match *role {
                    Role::Catcher(i) => {
                        let mut needs_scale = false;

                        if let Some(c) = state.catchers.get_mut(i) {
                            c.width = i32::try_from(width).unwrap_or(i32::MAX);
                            c.height = i32::try_from(height).unwrap_or(i32::MAX);
                            needs_scale = c.scale_120.is_none();
                        }

                        // Request fractional scaling only now: before, there
                        // is no surface it could refer to.
                        if needs_scale {
                            if let (Some(m), Some(surface)) = (
                                state.fractional.clone(),
                                state.catchers.get(i).map(|c| c.surface.clone()),
                            ) {
                                let _ = m.get_fractional_scale(&surface, qh, *role);
                            }
                        }

                        state.fill_catcher(i, qh);
                    }

                    Role::Panel => {
                        if let Some(p) = state.panel.as_mut() {
                            p.configured = true;
                        }

                        state.paint_panel();
                    }
                }
            }

            zwlr_layer_surface_v1::Event::Closed => {
                trace!("{role:?} was closed");

                // The compositor takes the surface away (output removed,
                // session ends). Then the menu is closed — without a choice.
                state.done = true;
            }

            _ => {}
        }
    }
}

impl Dispatch<WpFractionalScaleV1, Role> for State {
    fn event(
        state: &mut Self,
        _proxy: &WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        role: &Role,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let wp_fractional_scale_v1::Event::PreferredScale { scale } = event else {
            return;
        };

        if let Role::Catcher(i) = *role {
            if let Some(c) = state.catchers.get_mut(i) {
                c.scale_120 = Some(scale);
            }
        }
    }
}

impl Dispatch<WlPointer, ()> for State {
    fn event(
        state: &mut Self,
        _pointer: &WlPointer,
        event: wl_pointer::Event,
        (): &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_pointer::Event::Enter {
                surface,
                surface_x,
                surface_y,
                ..
            } => {
                trace!(
                    "enter {:?} at {surface_x:.0},{surface_y:.0}",
                    state.role_of(&surface)
                );

                let Some(role) = state.role_of(&surface) else {
                    return;
                };

                state.pointer = Some((role, surface_x, surface_y));
                state.pointer_moved(qh);
            }

            wl_pointer::Event::Motion {
                surface_x,
                surface_y,
                ..
            } => {
                if let Some((role, _, _)) = state.pointer {
                    state.pointer = Some((role, surface_x, surface_y));
                    state.pointer_moved(qh);
                }
            }

            wl_pointer::Event::Leave { surface, .. } => {
                if let (Some(left), Some((current, _, _))) =
                    (state.role_of(&surface), state.pointer)
                {
                    if left == current {
                        state.pointer = None;

                        if current == Role::Panel {
                            state.set_highlight(None);
                        }
                    }
                }
            }

            wl_pointer::Event::Button {
                state: pressed,
                button,
                ..
            } => {
                trace!(
                    "button {button} {pressed:?}, pointer on {:?}",
                    state.pointer.map(|(r, _, _)| r)
                );

                if pressed != WEnum::Value(wl_pointer::ButtonState::Pressed) {
                    return;
                }

                match decide(state.pointer, state.panel.as_ref().map(|p| &p.layout)) {
                    Click::Close => state.done = true,
                    Click::Choose => state.choose(),
                }
            }

            _ => {}
        }
    }
}

impl Dispatch<WlKeyboard, ()> for State {
    fn event(
        state: &mut Self,
        _keyboard: &WlKeyboard,
        event: wl_keyboard::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let wl_keyboard::Event::Key {
            key,
            state: pressed,
            ..
        } = event
        else {
            trace!("keyboard {event:?}");
            return;
        };

        trace!("key {key} {pressed:?}");

        if pressed != WEnum::Value(wl_keyboard::KeyState::Pressed) {
            return;
        }

        match key {
            key::ESC => state.done = true,
            key::ENTER | key::KP_ENTER => state.choose(),
            key::DOWN => {
                let next = Aufbau::naechster_klickbarer(&state.entries, state.highlight, false);
                state.set_highlight(next);
            }
            key::UP => {
                let next = Aufbau::naechster_klickbarer(&state.entries, state.highlight, true);
                state.set_highlight(next);
            }
            _ => {}
        }
    }
}

// These objects send nothing we care about.
delegate_noop!(State: ignore WlCompositor);
delegate_noop!(State: ignore WlSurface);
delegate_noop!(State: ignore WlRegion);
delegate_noop!(State: ignore WlShm);
delegate_noop!(State: ignore WlShmPool);
delegate_noop!(State: ignore WlBuffer);
delegate_noop!(State: ignore ZwlrLayerShellV1);
delegate_noop!(State: ignore WpViewporter);
delegate_noop!(State: ignore WpViewport);
delegate_noop!(State: ignore WpFractionalScaleManagerV1);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menue::Aktion;

    use super::super::farben::Stil;
    use super::super::schrift::Schrift;

    fn entries() -> Vec<Eintrag> {
        vec![
            Eintrag::Zeile("Connected to AI Brain".into()),
            Eintrag::Trenner,
            Eintrag::Haken {
                text: "Live relay".into(),
                gesetzt: false,
                aktiv: true,
                aktion: Aktion::Umschalten,
            },
            Eintrag::Punkt {
                text: "Quit tray".into(),
                aktiv: true,
                aktion: Aktion::Beenden,
            },
        ]
    }

    fn layout() -> Option<Aufbau> {
        let list = entries();
        let style = Stil::default();
        let mut font = Schrift::laden(style.schriftgrad).ok()?;

        let anchor = Anker {
            maus_x: 900.0,
            maus_y: 20.0,
            leiste: None,
        };

        Some(Aufbau::rechnen(
            &list, &style, &mut font, 1.0, anchor, 1920, 1080,
        ))
    }

    /// Our namespaces start with the prefix by which
    /// `hyprland::flaeche_finden` skips our own surfaces.
    ///
    /// Without this check, the link between the two constants here and the
    /// one there is an agreement that breaks silently on the next rename —
    /// and then the menu aligns itself to its own catcher.
    #[test]
    fn our_namespaces_carry_the_prefix() {
        let prefix = hyprland::EIGENER_NAMENSRAUM;

        assert!(NAMENSRAUM_KASTEN.starts_with(prefix), "{NAMENSRAUM_KASTEN}");
        assert!(
            NAMENSRAUM_FAENGER.starts_with(prefix),
            "{NAMENSRAUM_FAENGER}"
        );
    }

    /// A click on the menu chooses, every other click closes.
    ///
    /// This is the check that cannot always be run against a real
    /// compositor: the test machine's session delivers button events only at
    /// times (lock failsafe). The decision itself does not depend on the
    /// compositor — only the question where the pointer is.
    #[test]
    fn a_click_elsewhere_closes_on_both_paths() {
        let Some(a) = layout() else {
            return;
        };

        let middle = (
            f64::from(a.kasten.breite / 2),
            f64::from(a.kasten.hoehe / 2),
        );

        // On the panel: choose.
        assert_eq!(
            decide(Some((Role::Panel, middle.0, middle.1)), Some(&a)),
            Click::Choose
        );

        // On a catcher — the path without pointer redirection.
        assert_eq!(
            decide(Some((Role::Catcher(0), 10.0, 10.0)), Some(&a)),
            Click::Close
        );
        assert_eq!(
            decide(Some((Role::Catcher(1), 900.0, 20.0)), Some(&a)),
            Click::Close
        );

        // As a panel event, but outside — the path WITH pointer redirection.
        // The numbers are measured ones: on a click on the bar, Hyprland sent
        // `(-2818, -6)` to the panel.
        for (x, y) in [
            (-2818.0, -6.0),
            (-1.0, 10.0),
            (10.0, -1.0),
            (f64::from(a.kasten.breite), 10.0),
            (10.0, f64::from(a.kasten.hoehe)),
            (99_999.0, 99_999.0),
        ] {
            assert_eq!(
                decide(Some((Role::Panel, x, y)), Some(&a)),
                Click::Close,
                "({x},{y}) is next to the panel"
            );
        }

        // No pointer, no panel: closed as well. A menu that does not react to
        // a click is the bug this is about.
        assert_eq!(decide(None, Some(&a)), Click::Close);
        assert_eq!(decide(Some((Role::Panel, 5.0, 5.0)), None), Click::Close);
        assert_eq!(decide(None, None), Click::Close);
    }

    /// The panel's corners still belong to the panel, one pixel further they
    /// do not.
    #[test]
    fn the_border_runs_along_the_panel_edge() {
        let Some(a) = layout() else {
            return;
        };

        let (w, h) = (f64::from(a.kasten.breite), f64::from(a.kasten.hoehe));

        for (x, y) in [
            (0.0, 0.0),
            (w - 1.0, 0.0),
            (0.0, h - 1.0),
            (w - 1.0, h - 1.0),
        ] {
            assert_eq!(
                decide(Some((Role::Panel, x, y)), Some(&a)),
                Click::Choose,
                "({x},{y}) is still on the panel"
            );
        }

        for (x, y) in [(-0.6, 0.0), (w, 0.0), (0.0, h), (w, h)] {
            assert_eq!(
                decide(Some((Role::Panel, x, y)), Some(&a)),
                Click::Close,
                "({x},{y}) is already outside"
            );
        }
    }
}
