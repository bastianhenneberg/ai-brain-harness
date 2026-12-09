//! The tray's own menu window — and the process that holds it.
//!
//! ## Why a separate process and not a thread
//!
//! The tray starts itself once more: `ai-brain-tray --menue`. The entries go
//! in as JSON on `stdin`, the chosen action comes out as JSON on `stdout`.
//! Three reasons, each enough on its own:
//!
//! 1. **The running process IS the "menu open" state.** The tray keeps
//!    nothing that would have to stay in sync with what is on screen: while
//!    the child runs, the menu is open; once it is gone, it is closed. When
//!    toggling there is no case where the two sides disagree.
//! 2. **A failure in the window must not take the bar icon with it.** The
//!    tray holds the connection to the bar and shows the relay state; a
//!    crash while drawing a menu would be a vanished icon. The other way
//!    round too: if the child dies hard, the compositor removes its
//!    surfaces — the screen does not stay covered.
//! 3. **It can be checked from outside.** `… --menue < menue.json` shows the
//!    same window a click shows and says on `stdout` what was hit. That is
//!    how toggling was verified on real Hyprland, without interpreting a
//!    screenshot.
//!
//! ## Patience
//!
//! A menu left open because nobody looks at it any more holds the keyboard
//! (the catcher grabs it exclusively so that Esc arrives). So the window
//! ends by itself after [`PATIENCE`]. That is not a timer for the normal
//! case — a menu is used within seconds — but the latch for the case where
//! something hangs.

use std::io::Read;

mod colors;
mod font;
mod hyprland;
mod paint;
mod surface;

pub use surface::is_supported;

use crate::menu::{Action, Entry};

/// After this long without a choice the window closes by itself.
pub const PATIENCE: std::time::Duration = std::time::Duration::from_secs(60);

/// The `--menue` subcommand: entries from `stdin`, action to `stdout`.
///
/// Returns `Ok(())` when nothing was chosen — clicking away is not an error.
/// Nothing is written to `stdout` then.
pub fn run_as_process() -> Result<(), String> {
    let mut input = String::new();

    std::io::stdin()
        .read_to_string(&mut input)
        .map_err(|e| format!("Cannot read the menu from stdin: {e}"))?;

    let entries: Vec<Entry> = serde_json::from_str(input.trim())
        .map_err(|e| format!("Cannot read the menu ({e}). Expected the list from `menue`."))?;

    if entries.is_empty() {
        return Err("Empty menu — there would be nothing to show.".into());
    }

    start_patience();

    let chosen = surface::show(entries)?;

    if let Some(action) = chosen {
        let line =
            serde_json::to_string(&action).map_err(|e| format!("Cannot write the action: {e}"))?;

        println!("{line}");
    }

    Ok(())
}

/// The `--menue-bild` subcommand: entries from `stdin`, image to a file.
///
/// ## Why it exists
///
/// "Does our menu look like Omarchy's?" is a question about an **image**,
/// and there was no way to get that image without sitting at a screen. On
/// the agent machine `grim` hangs (screencopy is blocked there), and a CI
/// runner has no session at all — so the look was the one property of this
/// window nobody could check.
///
/// This writes exactly the buffer the window shows: the same
/// [`paint::Layout::compute`] layout, the same theme colours, the same font.
/// What it does **not** answer is the position on screen — that depends on
/// the bar and is measured with `hyprctl layers`.
///
/// The box background may be translucent (`popups.background-alpha`), but
/// PPM has no alpha. So it is laid over a checkerboard: that shows where
/// something shines through instead of passing it off as a shade.
pub fn run_as_image(path: Option<&str>) -> Result<(), String> {
    let path = path.ok_or("Where to? `--menue-bild <file.ppm>`")?;

    let mut input = String::new();

    std::io::stdin()
        .read_to_string(&mut input)
        .map_err(|e| format!("Cannot read the menu from stdin: {e}"))?;

    let entries: Vec<Entry> = serde_json::from_str(input.trim())
        .map_err(|e| format!("Cannot read the menu ({e}). Expected the list from `menue`."))?;

    if entries.is_empty() {
        return Err("Empty menu — there would be nothing to show.".into());
    }

    // Scale from a variable, so the same box can be viewed at the device
    // size of a scaled screen — rounding errors show there that never occur
    // at 1.0.
    let scale: f32 = std::env::var("AI_BRAIN_TRAY_MENUE_SKALIERUNG")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|v: &f32| *v >= 0.5 && *v <= 4.0)
        .unwrap_or(1.0);

    // The row under the mouse: by default the first clickable one, so the
    // highlight shows in the image. `-1` leaves it out.
    let highlight = std::env::var("AI_BRAIN_TRAY_MENUE_HERVOR")
        .ok()
        .and_then(|v| v.parse::<i64>().ok())
        .map_or_else(
            || paint::Layout::first_clickable(&entries, false),
            |i| usize::try_from(i).ok(),
        );

    let style = colors::Style::from_theme();
    let mut font = font::Typeface::load(style.font_size * scale)?;

    let layout = paint::Layout::compute(
        &entries,
        &style,
        &mut font,
        scale,
        paint::PopupAnchor {
            mouse_x: 400.0,
            mouse_y: 13.0,
            bar: None,
        },
        1920,
        1080,
    );

    let mut buffer = vec![0u32; layout.pixel()];
    layout.paint(&mut buffer, &entries, &mut font, highlight);

    let (width, height) = (layout.rect.width, layout.rect.height);
    let mut ppm = format!("P6\n{width} {height}\n255\n").into_bytes();

    for y in 0..height {
        for x in 0..width {
            #[expect(
                clippy::cast_sign_loss,
                reason = "x and y count up from 0 inside a box of positive size"
            )]
            let p = buffer[(y * width + x) as usize];

            // ARGB8888, premultiplied: the colour channels already include
            // alpha, the rest of the pixel belongs to the background.
            let a = ((p >> 24) & 0xff) as u32;
            let rest = 255 - a;

            // Checkerboard, 8 pixels: two clearly different greys.
            let ground = if ((x / 8) + (y / 8)) % 2 == 0 { 96 } else { 64 };
            let over = |channel: u32| (channel + ground * rest / 255).min(255) as u8;

            ppm.push(over((p >> 16) & 0xff));
            ppm.push(over((p >> 8) & 0xff));
            ppm.push(over(p & 0xff));
        }
    }

    std::fs::write(path, ppm).map_err(|e| format!("{path} not writable: {e}"))?;

    println!("{path}: {width}×{height} at scale {scale}");

    Ok(())
}

/// A thread that ends the process after [`PATIENCE`].
///
/// `exit(0)` and not a signal to the event loop: this process is throwaway,
/// and "end without a choice" is exactly what a timeout should mean. Going
/// through the loop would mean making it interruptible — more work for the
/// same result, and one more way for it to hang.
fn start_patience() {
    std::thread::spawn(|| {
        std::thread::sleep(PATIENCE);
        std::process::exit(0);
    });
}

/// The tray's handle on a running menu window.
pub struct PopupWindow {
    child: Option<std::process::Child>,
}

impl PopupWindow {
    pub fn none() -> Self {
        Self { child: None }
    }

    /// Is the menu open right now?
    ///
    /// This asks the operating system, not a flag of our own: `try_wait`
    /// says whether the child still runs. A flag would be wrong exactly when
    /// it matters — after the user clicked the window away and the tray
    /// never heard of it.
    pub fn is_open(&mut self) -> bool {
        let Some(child) = self.child.as_mut() else {
            return false;
        };

        if let Ok(None) = child.try_wait() {
            true
        } else {
            self.child = None;
            false
        }
    }

    /// Close the menu if it is open.
    pub fn close(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// Open the menu. The chosen action arrives later through `signals`.
    ///
    /// The way back is a thread, not a return value: `Activate` arrives on
    /// the D-Bus thread and must be answered at once — while the user looks
    /// at the menu, the bar must not wait for a reply.
    pub fn open(
        &mut self,
        entries: &[Entry],
        signals: std::sync::mpsc::Sender<crate::control::Signal>,
    ) -> Result<(), String> {
        use std::io::Write;
        use std::process::{Command, Stdio};

        self.close();

        let own_exe = std::env::current_exe().map_err(|e| format!("Own path not found: {e}"))?;

        let text =
            serde_json::to_string(entries).map_err(|e| format!("Cannot write the menu: {e}"))?;

        let mut child = Command::new(&own_exe)
            .arg("--menue")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| format!("Menu window could not be started: {e}"))?;

        // The write end must be dropped, or the child waits forever for the
        // end of its input.
        {
            let mut input = child.stdin.take().ok_or("Menu window takes no input.")?;

            input
                .write_all(text.as_bytes())
                .map_err(|e| format!("Cannot hand over the menu: {e}"))?;
        }

        let output = child.stdout.take();
        self.child = Some(child);

        std::thread::spawn(move || {
            let Some(mut output) = output else {
                return;
            };

            let mut answer = String::new();

            if output.read_to_string(&mut answer).is_err() {
                return;
            }

            let answer = answer.trim();

            if answer.is_empty() {
                // Clicked away. No signal — there is nothing to do, and a
                // wake-up would re-read the state for no reason.
                return;
            }

            if let Ok(action) = serde_json::from_str::<Action>(answer) {
                let _ = signals.send(crate::control::Signal::Selected(action));
            } else {
                // Unreadable answer: do nothing. Guessing an action would be
                // worse than missing one — "relay on" and "quit tray" share
                // this channel.
            }
        });

        Ok(())
    }
}

impl Drop for PopupWindow {
    /// When the tray ends, its menu goes too.
    ///
    /// Otherwise a screen-sized surface would sit over the bar, waiting for a
    /// click for a tray that no longer exists.
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A window that was never opened is closed — and stays so when asked
    /// again.
    #[test]
    fn without_a_child_nothing_is_open() {
        let mut f = PopupWindow::none();

        assert!(!f.is_open());
        assert!(!f.is_open());

        // And closing must still not fail.
        f.close();
        assert!(!f.is_open());
    }

    /// `is_open()` asks the operating system, not a flag.
    ///
    /// Checked with a process that ends at once: afterwards `is_open()` must
    /// say `false` without anyone telling it. Toggling depends on exactly
    /// this — it is the only way the tray learns of a click-away.
    #[test]
    fn a_finished_child_counts_as_closed() {
        let child = std::process::Command::new("true").spawn();

        let Ok(child) = child else {
            // No `/bin/true` — then this test says nothing.
            return;
        };

        let mut f = PopupWindow { child: Some(child) };

        // Give the child a moment; `true` is fast, but not instant.
        for _ in 0..100 {
            if !f.is_open() {
                return;
            }

            std::thread::sleep(std::time::Duration::from_millis(10));
        }

        panic!("A long-finished child still counts as open");
    }

    /// Patience is long enough to use the menu and short enough to clean up.
    #[test]
    fn patience_is_in_a_sensible_range() {
        assert!(PATIENCE >= std::time::Duration::from_secs(20));
        assert!(PATIENCE <= std::time::Duration::from_secs(300));
    }
}
