//! What only Hyprland knows: pointer position, rounding, outer gap, the bar.
//!
//! Four answers, all over the same socket, all **optional** — if one is
//! missing, the caller falls back to a default:
//!
//! | [`zeigerstelle`] | where the pointer is, output-local |
//! | [`rundung`] | `decoration:rounding` — Omarchy's `Style.cornerRadius` |
//! | [`aussenluft`] | `general:gaps_out` halved — Omarchy's `Style.gapsOut` |
//! | the bar | the layer surface whose icon was clicked ([`Stelle::leiste`]) |
//!
//! The last three make the menu look like Omarchy's own flyouts and hang in
//! the same place: below the bar, with the same radius and the same gap.
//!
//! ## Why this has to be here
//!
//! A Wayland client cannot query the pointer position; it only learns it from
//! `wl_pointer.enter` and `motion`. That is deliberate in the protocol and
//! normally just right for a menu at the mouse: map a surface under the
//! pointer and the compositor sends an `enter` with surface-local
//! coordinates.
//!
//! **Measured on Hyprland 0.56.2, it does not.** The `enter` only comes once
//! the pointer moves. A click on the tray icon does not move it — it is
//! already there. Result: the fallback kicked in every time, and the menu
//! appeared in the corner instead of below the icon, on a multi-monitor
//! setup even on the wrong screen.
//!
//! So we ask Hyprland itself. That is compositor-specific and therefore stays
//! **optional**: without the answer, `flaeche::zeigen` keeps waiting for the
//! `enter` and finally falls back to the corner. No path relies on this
//! alone.
//!
//! ## Over the socket, not through `hyprctl`
//!
//! `hyprctl` is a program that talks to exactly this socket. Calling it
//! would mean starting a process, waiting for it, and depending on it being
//! in the `PATH` of an autostart entry — which starts without the user's
//! shell. The socket costs thirty lines and none of these three assumptions.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;

/// Where the pointer is: output name, the position **on that output**
/// (logical) — and the bar it is in, if it is in one.
#[derive(Clone, Debug, PartialEq)]
pub struct Stelle {
    pub ausgabe: String,
    pub x: f64,
    pub y: f64,
    /// The layer surface under the pointer, **output-local** — for a click on
    /// the tray icon, the bar. `None` if there is none (then the call did not
    /// come from a click in the bar, e.g. from a manual test run).
    pub leiste: Option<Flaeche>,
}

/// Asks Hyprland where the pointer is — and what lies there.
///
/// `None` means: this is not Hyprland, or it does not answer in a way we can
/// read. Neither is an error — there are two more ways.
///
/// ## Why everything in one call
///
/// Converting "global → output-local" needs the output's origin, which
/// `j/monitors` provides. `hyprctl layers` answers in **global** logical
/// coordinates, but `set_margin` of a layer surface counts from the edge of
/// its output. Doing both conversions with the same origin in the same place
/// is the difference between "always right" and "right on the first screen".
pub fn zeigerstelle() -> Option<Stelle> {
    let cursor = query("cursorpos")?;
    let (x, y) = parse_cursorpos(&cursor)?;

    let monitors = query("j/monitors")?;
    let (output, mx, my) = find_output(&monitors, x, y)?;
    let (ow, oh) = output_size(&monitors, &output).unwrap_or((0.0, 0.0));

    // If this fails the position stays usable — only the alignment to the
    // bar is lost.
    let bar = query("j/layers")
        .and_then(|json| flaeche_finden(&json, &output, x, y, ow, oh))
        .map(|f| Flaeche {
            x: f.x - mx,
            y: f.y - my,
            ..f
        });

    Some(Stelle {
        ausgabe: output,
        x: x - mx,
        y: y - my,
        leiste: bar,
    })
}

/// A layer surface in **logical**, output-local units.
///
/// Used for the bar: Omarchy's popup hangs `target.height + margin` below
/// its icon, and `target.height` is the bar height. This is the only way we
/// know it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Flaeche {
    pub x: f64,
    pub y: f64,
    pub breite: f64,
    pub hoehe: f64,
}

impl Flaeche {
    fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x && x < self.x + self.breite && y >= self.y && y < self.y + self.hoehe
    }
}

/// Hyprland's `decoration:rounding` — the radius Omarchy draws its cards
/// with (`Style.cornerRadius`).
///
/// That this value **can be 0** is the point: on the test machine it is 0,
/// so Omarchy's flyouts have square corners. A default of our own like 10 is
/// then not "nice too" but visibly foreign.
pub fn rundung() -> Option<f32> {
    number_from_option(&query("j/getoption decoration:rounding")?, "int")
}

/// Hyprland's `general:gaps_out`, **halved** — Omarchy's `Style.gapsOut`.
///
/// Halving is not our idea, it is in `Commons/Style.qml`: Hyprland's window
/// gap works as a window-to-window distance but is too wide as a card's
/// distance to the screen edge, so the shell takes half. Taking the whole
/// value hangs the menu twice as far below the bar as every other flyout.
///
/// `gaps_out` answers as a CSS four-value list ("10 10 10 10"); the first
/// number counts, as in `applyGapsOutJson`.
pub fn aussenluft() -> Option<f32> {
    parse_gaps_out(&query("j/getoption general:gaps_out")?)
}

/// The calculation of [`aussenluft`], separate for testing.
fn parse_gaps_out(json: &str) -> Option<f32> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;

    let first = value
        .get("css")
        .and_then(serde_json::Value::as_str)
        .and_then(|css| {
            css.split_whitespace()
                .next()
                .and_then(|n| n.parse::<f32>().ok())
        })
        .or_else(|| {
            value
                .get("int")
                .and_then(serde_json::Value::as_f64)
                .map(narrow)
        })?;

    (first >= 0.0).then(|| (first / 2.0).round())
}

/// A number from a `getoption` answer.
fn number_from_option(json: &str, field: &str) -> Option<f32> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let number = value.get(field)?.as_f64()?;

    (number.is_finite() && number >= 0.0).then_some(narrow(number))
}

/// A Hyprland option value as `f32`.
#[expect(
    clippy::cast_possible_truncation,
    reason = "gaps and radii are a few pixels; f32 holds them exactly"
)]
fn narrow(value: f64) -> f32 {
    value as f32
}

/// The layer surface on `output` that contains `(x, y)` — the bar whose
/// icon was just clicked. `(x, y)` and the result are **global** logical;
/// [`zeigerstelle`] converts.
///
/// Separate from [`zeigerstelle`] so the search can be tested without a
/// compositor — it is the part that can be wrong.
///
/// ## Why "contains the click" and not the name
///
/// Omarchy's bar is called `omarchy-bar`, waybar's `waybar`, and a list of
/// known names would be a list that ages — every other bar would fall
/// through. The question that counts is a different one: **which surface got
/// the click?** The icon is in the bar, so the surface under the pointer is
/// the bar.
///
/// ## What tells a bar from a cover — measured, not reasoned
///
/// "The topmost surface containing the point" alone is **wrong**, and that
/// struck at once on the running compositor: the box landed at `y = 1777`
/// instead of `y = 31`. This screen has four layer surfaces, and three of
/// them are screen-sized:
///
/// | Surface | Level | Size |
/// |---|---|---|
/// | `omarchy-background` | 0 | 3072×2048 |
/// | `omarchy-bar` | 2 | 3072×**26** |
/// | `omarchy-notifications` | 3 | 3072×2048 |
/// | `ai-brain-tray-menue-auffaenger` | 3 | 3072×2048 |
///
/// Each of the three large ones contains every point of the screen. Sorting
/// by level does not help: the notification surface lies **above** the bar,
/// and our own catcher is already up when we ask. The result was "the bar is
/// 2048 high", and a menu "below a 2048-high bar" ends up clamped to the
/// bottom edge.
///
/// So we ask what actually makes a bar: **it is thin — it leaves the screen
/// to the windows.** A surface that takes more than half the output in both
/// directions is a cover (background, notifications, lock screen, our
/// catcher) and not a bar. Omarchy's bar takes 1.3 % of the height, a
/// vertical one 0.9 % of the width — so the margin to the limit is no
/// hair's-breadth case where the rule wobbles.
///
/// In addition, explicitly: **our own surfaces are skipped.** The thinness
/// rule already covers them, but aligning to ourselves is the bug that comes
/// back with the next rework — the namespace is ours to choose precisely so
/// it can be recognised.
///
/// The search then goes from the top level down, and within a level takes
/// the smallest matching surface.
///
/// `j/layers` is keyed by output and below that by level (`levels`), where
/// the key is a **string** ("0", "2"). The sizes are logical — the same units
/// `set_margin` counts in.
fn flaeche_finden(
    json: &str,
    output: &str,
    x: f64,
    y: f64,
    output_width: f64,
    output_height: f64,
) -> Option<Flaeche> {
    let root: serde_json::Value = serde_json::from_str(json).ok()?;
    let levels = root.get(output)?.get("levels")?.as_object()?;

    // By level, descending: the topmost matching surface got the click.
    let mut sorted: Vec<(i64, &serde_json::Value)> = levels
        .iter()
        .filter_map(|(k, v)| Some((k.parse::<i64>().ok()?, v)))
        .collect();

    sorted.sort_by_key(|(level, _)| std::cmp::Reverse(*level));

    for (_, list) in sorted {
        let mut best: Option<Flaeche> = None;

        for f in list.as_array()? {
            let namespace = f.get("namespace").and_then(serde_json::Value::as_str);

            if namespace.is_some_and(|n| n.starts_with(EIGENER_NAMENSRAUM)) {
                continue;
            }

            let candidate = Flaeche {
                x: f.get("x")?.as_f64()?,
                y: f.get("y")?.as_f64()?,
                breite: f.get("w")?.as_f64()?,
                hoehe: f.get("h")?.as_f64()?,
            };

            if candidate.breite <= 0.0 || candidate.hoehe <= 0.0 || !candidate.contains(x, y) {
                continue;
            }

            if !is_bar(&candidate, output_width, output_height) {
                continue;
            }

            // The smallest match: if two bars overlap within a level, the
            // narrower one is meant.
            let area = candidate.breite * candidate.hoehe;

            if best.is_none_or(|b| area < b.breite * b.hoehe) {
                best = Some(candidate);
            }
        }

        if best.is_some() {
            return best;
        }
    }

    None
}

/// The namespace all our own surfaces start with.
///
/// Lives here and not in `flaeche` so this module does not depend on it; the
/// two constants there (`NAMENSRAUM_KASTEN`, `NAMENSRAUM_FAENGER`) both start
/// with it, and a test in `flaeche` pins that down.
pub const EIGENER_NAMENSRAUM: &str = "ai-brain-tray-menue";

/// Is this surface thin enough to be a bar?
///
/// The reasoning is at [`flaeche_finden`]. Here only the number: at most half
/// the output in **one** of the two directions. Without a known output size
/// we don't guess but accept — then the level order is the best we have.
fn is_bar(f: &Flaeche, output_width: f64, output_height: f64) -> bool {
    if output_width <= 0.0 || output_height <= 0.0 {
        return true;
    }

    f.breite <= output_width / 2.0 || f.hoehe <= output_height / 2.0
}

/// One request to the Hyprland socket.
fn query(command: &str) -> Option<String> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")?;
    let signature = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").ok()?;

    let path = std::path::PathBuf::from(runtime)
        .join("hypr")
        .join(signature)
        .join(".socket.sock");

    let mut socket = UnixStream::connect(path).ok()?;

    // The timeouts are not decoration: a menu waiting on a hung compositor
    // never opens at all. Better the corner than nothing.
    let timeout = std::time::Duration::from_millis(150);
    socket.set_read_timeout(Some(timeout)).ok()?;
    socket.set_write_timeout(Some(timeout)).ok()?;

    socket.write_all(command.as_bytes()).ok()?;
    socket.flush().ok()?;

    let mut text = String::new();
    socket.read_to_string(&mut text).ok()?;

    (!text.trim().is_empty()).then_some(text)
}

/// `cursorpos` answers with "1234, 56".
fn parse_cursorpos(text: &str) -> Option<(f64, f64)> {
    let (x, y) = text.trim().split_once(',')?;

    Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
}

/// The **logical** size of an output: `width/scale` × `height/scale`.
///
/// The trap is described at [`find_output`]: `width`/`height` are in device
/// pixels, `x`/`y` logical.
fn output_size(json: &str, name: &str) -> Option<(f64, f64)> {
    let monitors: Vec<serde_json::Value> = serde_json::from_str(json).ok()?;

    for m in &monitors {
        if m.get("name")?.as_str()? != name {
            continue;
        }

        let scale = m
            .get("scale")
            .and_then(serde_json::Value::as_f64)
            .unwrap_or(1.0);

        if scale <= 0.0 {
            return None;
        }

        return Some((
            m.get("width")?.as_f64()? / scale,
            m.get("height")?.as_f64()? / scale,
        ));
    }

    None
}

/// Which output contains this position — and where is its top-left corner?
///
/// `j/monitors` gives `x`/`y` **logical** but `width`/`height` in device
/// pixels; the logical size is the quotient with `scale`. Mixing that up
/// shifts everything on a scaled screen — by a quarter at 1.25.
fn find_output(json: &str, x: f64, y: f64) -> Option<(String, f64, f64)> {
    let monitors: Vec<serde_json::Value> = serde_json::from_str(json).ok()?;

    for m in &monitors {
        let name = m.get("name")?.as_str()?;
        let mx = m.get("x")?.as_f64()?;
        let my = m.get("y")?.as_f64()?;
        let width = m.get("width")?.as_f64()?;
        let height = m.get("height")?.as_f64()?;
        let scale = m
            .get("scale")
            .and_then(serde_json::Value::as_f64)
            .unwrap_or(1.0);

        if scale <= 0.0 {
            continue;
        }

        let (lw, lh) = (width / scale, height / scale);

        // With Hyprland's `transform`, width and height would be swapped. We
        // don't query it: on a rotated output the match may then be wrong,
        // and the way via `wl_pointer.enter` or the corner takes over.
        // Guessing wrong would be worse than not knowing.
        if x >= mx && x < mx + lw && y >= my && y < my + lh {
            return Some((name.to_string(), mx, my));
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursorpos_is_parsed() {
        assert_eq!(parse_cursorpos("1234, 56"), Some((1234.0, 56.0)));
        assert_eq!(parse_cursorpos("  22,11\n"), Some((22.0, 11.0)));
        assert_eq!(parse_cursorpos("0, 0"), Some((0.0, 0.0)));

        assert_eq!(parse_cursorpos("22"), None);
        assert_eq!(parse_cursorpos(""), None);
        assert_eq!(parse_cursorpos("left, top"), None);
    }

    /// The test machine's layout, verbatim from `hyprctl -j monitors`:
    /// HDMI-A-1 at 3840×2560 with scale 1.25 (logical 3072×2048) and
    /// HEADLESS-1 next to it.
    ///
    /// This is where the bug this test pins down was: with `width` instead
    /// of `width/scale`, HDMI-A-1 would be 3840 logical wide, and every
    /// position on HEADLESS-1 (from 3072) would still be on HDMI-A-1.
    const REAL: &str = r#"[
      {"name":"HDMI-A-1","x":0,"y":0,"width":3840,"height":2560,"scale":1.25},
      {"name":"HEADLESS-1","x":3072,"y":0,"width":1920,"height":1080,"scale":1.25}
    ]"#;

    #[test]
    fn the_output_under_the_pointer_is_found() {
        assert_eq!(
            find_output(REAL, 22.0, 11.0),
            Some(("HDMI-A-1".into(), 0.0, 0.0))
        );

        // Just before the edge of HEADLESS-1 …
        assert_eq!(
            find_output(REAL, 3071.0, 500.0),
            Some(("HDMI-A-1".into(), 0.0, 0.0))
        );

        // … and just past it. This is where the scaling trap strikes.
        assert_eq!(
            find_output(REAL, 3072.0, 11.0),
            Some(("HEADLESS-1".into(), 3072.0, 0.0))
        );
        assert_eq!(
            find_output(REAL, 4200.0, 60.0),
            Some(("HEADLESS-1".into(), 3072.0, 0.0))
        );

        // HDMI-A-1 goes down to 2048 logical, not 2560.
        assert_eq!(
            find_output(REAL, 500.0, 2047.0),
            Some(("HDMI-A-1".into(), 0.0, 0.0))
        );
        assert_eq!(find_output(REAL, 500.0, 2048.0), None);

        // Outside everything.
        assert_eq!(find_output(REAL, 9000.0, 60.0), None);
        assert_eq!(find_output(REAL, -1.0, 60.0), None);
    }

    #[test]
    fn unreadable_answers_give_nothing_rather_than_anything() {
        assert_eq!(find_output("not json", 0.0, 0.0), None);
        assert_eq!(find_output("[]", 0.0, 0.0), None);
        assert_eq!(find_output(r#"[{"name":"X"}]"#, 0.0, 0.0), None);
        // Scale 0 would divide by zero.
        assert_eq!(
            find_output(
                r#"[{"name":"X","x":0,"y":0,"width":100,"height":100,"scale":0}]"#,
                10.0,
                10.0
            ),
            None
        );
    }

    /// The test machine's `j/layers`, verbatim — cut down to the fields we
    /// read, plus the two surfaces that caused the wrong pick.
    ///
    /// **Three** of the four surfaces on HDMI-A-1 are screen-sized: the
    /// background (level 0), the notification surface (level 3) and our own
    /// catcher (level 3). Only `omarchy-bar` is 26 pixels high. Sorting by
    /// level alone picks the notification surface — it lies ABOVE the bar.
    const LAYERS: &str = r#"{
      "HDMI-A-1": { "levels": {
        "0": [ {"x":0,"y":0,"w":3072,"h":2048,"namespace":"omarchy-background"} ],
        "2": [ {"x":0,"y":0,"w":3072,"h":26,"namespace":"omarchy-bar"} ],
        "3": [ {"x":0,"y":0,"w":3072,"h":2048,"namespace":"omarchy-notifications"},
               {"x":0,"y":0,"w":3072,"h":2048,"namespace":"ai-brain-tray-menue-auffaenger"} ]
      }},
      "HEADLESS-1": { "levels": {
        "2": [ {"x":3072,"y":0,"w":1536,"h":26,"namespace":"omarchy-bar"} ]
      }}
    }"#;

    /// The logical size of HDMI-A-1 — 3840×2560 at scale 1.25.
    const OUTPUT: (f64, f64) = (3072.0, 2048.0);

    fn search(output: &str, x: f64, y: f64) -> Option<Flaeche> {
        flaeche_finden(LAYERS, output, x, y, OUTPUT.0, OUTPUT.1)
    }

    /// A click in the bar finds the bar.
    #[test]
    fn a_click_in_the_bar_finds_the_bar() {
        assert_eq!(
            search("HDMI-A-1", 2400.0, 13.0),
            Some(Flaeche {
                x: 0.0,
                y: 0.0,
                breite: 3072.0,
                hoehe: 26.0
            })
        );

        // The second screen's bar comes in GLOBAL units — `zeigerstelle`
        // converts, not this function.
        assert_eq!(
            search("HEADLESS-1", 3500.0, 10.0),
            Some(Flaeche {
                x: 3072.0,
                y: 0.0,
                breite: 1536.0,
                hoehe: 26.0
            })
        );

        // An output that does not exist, and a position outside everything.
        assert_eq!(search("DP-9", 10.0, 10.0), None);
        assert_eq!(search("HEADLESS-1", 10.0, 10.0), None);
        assert_eq!(
            flaeche_finden("not json", "HDMI-A-1", 0.0, 0.0, 3072.0, 2048.0),
            None
        );
        assert_eq!(
            flaeche_finden("{}", "HDMI-A-1", 0.0, 0.0, 3072.0, 2048.0),
            None
        );
    }

    /// **The measured bug.** A click in the MIDDLE of the screen finds no bar
    /// — neither the background nor the notification surface nor our own
    /// catcher.
    ///
    /// This used to yield a "bar" of 3072×2048, and the box landed at
    /// `y = 1777` instead of `y = 31`: it hung below a 2048-pixel bar and was
    /// clamped to the bottom edge. Measured on running Hyprland, not
    /// reasoned.
    #[test]
    fn a_screen_sized_cover_is_not_a_bar() {
        assert_eq!(
            search("HDMI-A-1", 1920.0, 1280.0),
            None,
            "background, notifications and our own catcher are not bars"
        );

        // Also right below the bar, where all three covers lie.
        assert_eq!(search("HDMI-A-1", 2400.0, 400.0), None);
    }

    /// Our own surfaces are skipped — even if they were thin.
    #[test]
    fn own_surfaces_do_not_count_as_a_bar() {
        let json = r#"{"M": { "levels": { "3": [
          {"x":0,"y":0,"w":3000,"h":26,"namespace":"ai-brain-tray-menue"},
          {"x":0,"y":0,"w":3000,"h":26,"namespace":"ai-brain-tray-menue-auffaenger"}
        ]}}}"#;

        assert_eq!(flaeche_finden(json, "M", 100.0, 10.0, 3000.0, 2000.0), None);
    }

    /// If two bars overlap within one level, the narrower one wins.
    #[test]
    fn within_a_level_the_smaller_surface_wins() {
        let json = r#"{"M": { "levels": { "2": [
          {"x":0,"y":0,"w":3000,"h":200,"namespace":"thick"},
          {"x":0,"y":0,"w":3000,"h":26,"namespace":"bar"}
        ]}}}"#;

        let f = flaeche_finden(json, "M", 100.0, 10.0, 3000.0, 2000.0).expect("match");

        assert_eq!(f.hoehe, 26.0);
    }

    /// A vertical bar is thin in width.
    #[test]
    fn a_vertical_bar_counts_as_a_bar_too() {
        let json = r#"{"M": { "levels": { "2": [
          {"x":0,"y":0,"w":28,"h":2000,"namespace":"omarchy-bar"}
        ]}}}"#;

        let f = flaeche_finden(json, "M", 14.0, 1000.0, 3000.0, 2000.0).expect("match");

        assert_eq!(f.breite, 28.0);
    }

    /// The logical size of an output is `width/scale`, not `width`.
    #[test]
    fn the_output_size_is_logical() {
        assert_eq!(output_size(REAL, "HDMI-A-1"), Some((3072.0, 2048.0)));
        assert_eq!(output_size(REAL, "HEADLESS-1"), Some((1536.0, 864.0)));
        assert_eq!(output_size(REAL, "DP-9"), None);
        assert_eq!(output_size("not json", "HDMI-A-1"), None);
    }

    /// `decoration:rounding` is read — **including 0**.
    ///
    /// Not a nitpick: on the test machine the value is 0, and a reader that
    /// takes 0 for "not set" keeps the default exactly where Omarchy draws
    /// square corners.
    #[test]
    fn rounding_is_read_including_zero() {
        assert_eq!(
            number_from_option(
                r#"{"option":"decoration:rounding","int":0,"set":true}"#,
                "int"
            ),
            Some(0.0)
        );
        assert_eq!(
            number_from_option(
                r#"{"option":"decoration:rounding","int":12,"set":true}"#,
                "int"
            ),
            Some(12.0)
        );
        assert_eq!(number_from_option(r#"{"int":-3}"#, "int"), None);
        assert_eq!(number_from_option(r#"{"float":3.0}"#, "int"), None);
        assert_eq!(number_from_option("not json", "int"), None);
    }

    /// `gaps_out` is halved — like `Style.applyGapsOutJson`.
    #[test]
    fn the_outer_gap_is_half_the_window_gap() {
        // The test machine's value: 10 → Style.gapsOut = 5.
        assert_eq!(
            parse_gaps_out(r#"{"option":"general:gaps_out","css":"10 10 10 10","set":true}"#),
            Some(5.0)
        );
        // Four different values: the first number counts.
        assert_eq!(parse_gaps_out(r#"{"css":"8 20 20 20"}"#), Some(4.0));
        // Without `css`, the `int`.
        assert_eq!(parse_gaps_out(r#"{"int":6}"#), Some(3.0));
        // Odd values halve to a whole number, like Math.round.
        assert_eq!(parse_gaps_out(r#"{"css":"5 5 5 5"}"#), Some(3.0));
        assert_eq!(parse_gaps_out(r#"{"css":"0 0 0 0"}"#), Some(0.0));

        assert_eq!(parse_gaps_out(r#"{"css":"-4 0 0 0"}"#), None);
        assert_eq!(parse_gaps_out("{}"), None);
        assert_eq!(parse_gaps_out("not json"), None);
    }

    /// The position is converted to the output, not returned global.
    ///
    /// That is the whole point: `set_margin` of a layer surface counts from
    /// the edge of its output, not from the corner of the layout. A global
    /// value lands on the first screen and is clamped to its edge — exactly
    /// the measured bug.
    #[test]
    fn the_position_is_output_local() {
        let (output, mx, my) = find_output(REAL, 4200.0, 60.0).expect("output");

        assert_eq!(output, "HEADLESS-1");
        assert_eq!((4200.0 - mx, 60.0 - my), (1128.0, 60.0));
    }
}
