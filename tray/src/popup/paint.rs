//! Lay out and paint the menu box — without Wayland, so it is testable
//! anywhere.
//!
//! ## The split, and why it is here
//!
//! This module knows no compositor, no surface, no buffer from outside: it
//! gets entries, a style and a font, says how big the box will be and which
//! entry lies under a point — and paints into a `Vec<u32>`. That makes layout
//! and hit boundaries provable in ordinary tests, and that is the part where
//! a menu can really be wrong: a click that lands one row off.
//!
//! ## Logical and device
//!
//! Two units, and mixing them up is the most common mistake on a scaled
//! screen:
//!
//! | | |
//! |---|---|
//! | **logical** | what Wayland speaks: surface size, margins, pointer position |
//! | **device** | what is painted: pixels in the buffer |
//!
//! `scale` is the factor between them (1.0, 1.25, 2.0 …). Inside this module
//! everything is in **device pixels**, because that is where the font is
//! measured; towards the outside [`Layout::logical`] gives the values Wayland
//! wants. Conversion happens in exactly these two places and nowhere else.
//!
//! ## The pixel format
//!
//! `ARGB8888` with **premultiplied** alpha — `wl_shm` requires it. Forgetting
//! the multiplication gives bright fringes on semi-transparent edges; that is
//! the classic mistake here.

use crate::menu::Entry;

use super::colors::{Color, Style};
use super::font::Typeface;

/// A box in **device pixels**.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// The computed layout: box, rows, hit areas.
///
/// All sizes in this struct are **device pixels**; [`Layout::logical`]
/// converts them for the outside.
pub struct Layout {
    /// The box in device pixels, origin is the top left corner of the output.
    pub rect: Rect,
    pub scale: f32,
    /// Per entry: index, top and height — **relative to the box**, in device
    /// pixels.
    rows: Vec<(usize, i32, i32)>,
    style: Style,
    font_size: f32,
    padding: f32,
    border: f32,
    radius: f32,
    /// Radius of the hover fill: `max(2, radius)` as in `Tray.qml`.
    hover_radius: f32,
    check_column: f32,
    /// Where the text starts, from the content edge — `Style.space(28)`.
    text_indent: f32,
    /// Indent of the separator line from the content edge — `Style.space(10)`.
    separator_indent: f32,
}

/// Where the menu hangs.
///
/// ## Why not at the pointer
///
/// Hanging the box at the pointer, with 6 pixels of room and a flip towards
/// the screen edge, worked but did not look like Omarchy: its `PopupCard`
/// aligns to the **icon**, not to the mouse — `localX = target.width / 2 -
/// popupWidth / 2`, `localY = target.height + margin`. The card hangs
/// horizontally centred under its icon and vertically below the **bar**,
/// always at the same height, no matter where in the bar the pointer was.
///
/// That is the most visible difference of all: a menu whose top edge moves a
/// few pixels on every click reads as a foreign window, even when colours and
/// font are right.
#[derive(Clone, Copy, Debug)]
pub struct PopupAnchor {
    /// The pointer position, **output-local and logical**. Horizontally it is
    /// the best information about the icon's centre a Wayland client has: the
    /// click hit the icon, and an icon slot in Omarchy's bar is
    /// `Style.bar.iconSlot` (27 pixels) wide — so the deviation from the real
    /// centre is at most half a slot.
    pub mouse_x: f64,
    pub mouse_y: f64,
    /// The bar the click landed in — output-local, logical.
    ///
    /// `None` means we do not know where the bar is (no Hyprland, or the call
    /// did not come from a click). Then the box hangs at the pointer.
    pub bar: Option<super::hyprland::LayerArea>,
}

/// The widest label must not blow up the screen.
///
/// "Clean up relay (process runs without switch)" is the longest row that
/// occurs, and it should be fully readable. An error row from the harness can
/// be any length, though — that one gets elided, because a menu that runs
/// across half the screen is no longer a menu.
const MAX_WIDTH_LOGICAL: f32 = 460.0;

impl Layout {
    /// Computes the box for `entries` at `anchor` on a surface of
    /// `surface_width` × `surface_height` — **both logical**.
    ///
    /// `font` must be loaded in device pixels (i.e. with
    /// `style.font_size * scale`); here it is only measured.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        reason = "pixel sizes and positions within one output, far below 2^23"
    )]
    pub fn compute(
        entries: &[Entry],
        style: &Style,
        font: &mut Typeface,
        scale: f32,
        anchor: PopupAnchor,
        surface_width: i32,
        surface_height: i32,
    ) -> Self {
        let s = |logical: f32| (logical * scale).round().max(0.0);

        let padding = s(style.padding);
        let border = s(style.border_width);
        let row_height = s(style.line_height).max(8.0);
        let info_height = s(style.info_height).max(8.0);
        let separator_height = s(style.separator_height).max(3.0);
        let radius = s(style.radius);
        let hover_radius = s(style.hover_radius);
        let check_column = s(style.check_column);
        let text_indent = s(style.text_indent);
        let separator_indent = s(style.separator_indent);
        let margin = s(style.margin);

        // ## The width
        //
        // Omarchy's tray menu is a **fixed** `Style.space(232)` wide and
        // elides every longer row with `elide: Text.ElideRight`. That is right
        // for a menu whose items are called "Settings" and "Quit" — and wrong
        // for ours: "Clean up relay (process runs without switch)" and the
        // connection row are longer, and elided they say nothing.
        //
        // So 232 is the **minimum** width here, not the width: a short menu
        // looks exactly like Omarchy's, a long one grows instead of becoming
        // unreadable. This is the one place where this window deliberately
        // differs from the original — and the reason is written here so that
        // nobody takes it for an oversight and "fixes" it.
        let mut text_width: f32 = 0.0;

        for e in entries {
            if let Some(t) = e.text() {
                text_width = text_width.max(font.width(t));
            }
        }

        // `ceil`, not `round`, plus one pixel: the width is computed from
        // exactly the same text width that is subtracted again when painting.
        // Rounding down there loses half a pixel — and `elide` turns that into
        // "…": the very row that set the width came out cut off.
        let width = (text_width + text_indent + 2.0 * (padding + border) + 1.0)
            .ceil()
            .max(s(style.target_width))
            .min(s(MAX_WIDTH_LOGICAL))
            .min((surface_width as f32 * scale - 2.0 * margin).max(s(120.0)));

        // Height: sum up row by row, recording where each one sits on the
        // way. Two passes over the same list would be two chances to compute
        // differently.
        let mut cursor = border + padding;
        let mut rows = Vec::with_capacity(entries.len());

        for (i, e) in entries.iter().enumerate() {
            let h = match e {
                Entry::Separator => separator_height,
                Entry::Line(_) => info_height,
                _ => row_height,
            };

            rows.push((i, cursor.round() as i32, h.round() as i32));
            cursor += h;
        }

        let height = (cursor + padding + border).round();

        let surface_width_dev = (surface_width as f32 * scale).round();
        let surface_height_dev = (surface_height as f32 * scale).round();
        let mouse_x_dev = (anchor.mouse_x as f32 * scale).round();
        let mouse_y_dev = (anchor.mouse_y as f32 * scale).round();

        // ## The normal case: at the bar
        //
        // Exactly the computation from `PopupCard.onAnchoring`, only with the
        // bar instead of the icon button — a Wayland client does not know the
        // icon's width, but it knows the bar's height via `hyprctl layers`.
        let (mut x, mut y) = if let Some(bar) = anchor.bar {
            let bx = (bar.x as f32 * scale).round();
            let by = (bar.y as f32 * scale).round();
            let bw = (bar.width as f32 * scale).round();
            let bh = (bar.height as f32 * scale).round();

            // Horizontal or vertical? Omarchy asks `bar.position`; we only
            // see the surface, and a bar is always clearly longer in its main
            // direction. With equal sides (there is no square "bar") it counts
            // as horizontal.
            if bw >= bh {
                // Top or bottom? What matters is which edge it sticks to, not
                // where its centre lies: a tall bar at the top edge may have
                // its centre below the middle of the screen and still hang at
                // the top.
                let at_bottom = by + bh / 2.0 > surface_height_dev / 2.0;

                let y = if at_bottom {
                    by - height - margin
                } else {
                    by + bh + margin
                };

                // Centred under the icon and clamped into the bar —
                // `PopupCard` clamps to `[margin, window.width - popupWidth -
                // margin]` of the bar window.
                let x = (mouse_x_dev - width / 2.0)
                    .clamp(bx + margin, (bx + bw - width - margin).max(bx + margin));

                (x, y)
            } else {
                let at_right = bx + bw / 2.0 > surface_width_dev / 2.0;

                let x = if at_right {
                    bx - width - margin
                } else {
                    bx + bw + margin
                };

                let y = (mouse_y_dev - height / 2.0)
                    .clamp(by + margin, (by + bh - height - margin).max(by + margin));

                (x, y)
            }
        } else {
            // ## The fallback: at the pointer
            //
            // Horizontally the box is aligned to the pointer, but flipped
            // **towards the screen edge**: if the icon is on the right — and
            // tray icons are on the right — a left-aligned box runs off the
            // edge.
            let x = if mouse_x_dev > surface_width_dev / 2.0 {
                mouse_x_dev - width + s(12.0)
            } else {
                mouse_x_dev - s(12.0)
            };

            let mut y = mouse_y_dev + margin;

            // Flip vertically when there is no room below — with a bar at the
            // bottom of the screen that is the normal case, not the exception.
            if y + height > surface_height_dev - margin {
                let above = mouse_y_dev - margin - height;

                y = if above >= margin {
                    above
                } else {
                    // No room below or above: move to the edge, rather
                    // shifted than cut off.
                    (surface_height_dev - height - margin).max(margin)
                };
            }

            (x, y)
        };

        // And in any case into the surface.
        x = x.clamp(margin, (surface_width_dev - width - margin).max(margin));
        y = y.clamp(margin, (surface_height_dev - height - margin).max(margin));

        Self {
            rect: Rect {
                x: x.round() as i32,
                y: y.round() as i32,
                width: width as i32,
                height: height as i32,
            },
            scale,
            rows,
            style: style.clone(),
            font_size: s(style.font_size),
            padding,
            border,
            radius,
            hover_radius,
            check_column,
            text_indent,
            separator_indent,
        }
    }

    /// The box in **logical** units: `(left, top, width, height)`.
    ///
    /// These are the four numbers the surface needs: `set_margin` for the
    /// first two, `set_size` for the last two. Rounded up, not to nearest: a
    /// surface half a logical pixel too small cuts off the border.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        reason = "pixel sizes and positions within one output, far below 2^23"
    )]
    pub fn logical(&self) -> (i32, i32, i32, i32) {
        let nearest = |dev: i32| (dev as f32 / self.scale).round() as i32;
        let up = |dev: i32| (dev as f32 / self.scale).ceil() as i32;

        (
            nearest(self.rect.x),
            nearest(self.rect.y),
            up(self.rect.width).max(1),
            up(self.rect.height).max(1),
        )
    }

    /// How many pixels does the buffer have?
    pub fn pixel(&self) -> usize {
        let width = usize::try_from(self.rect.width).unwrap_or(0);
        let height = usize::try_from(self.rect.height).unwrap_or(0);

        width * height
    }

    /// Is `(x, y)` on the box at all — **box-local**, logical?
    ///
    /// Used to tell apart two clicks that are both "no hit" and mean opposite
    /// things: on the border (menu stays open) and beside it (menu closes).
    /// That the question reaches the box at all is due to Hyprland's pointer
    /// redirection — see the header of `surface`.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "pointer positions within one output, far below 2^23"
    )]
    pub fn in_rect(&self, x: f64, y: f64) -> bool {
        let x_dev = (x as f32 * self.scale).round() as i32;
        let y_dev = (y as f32 * self.scale).round() as i32;

        x_dev >= 0 && y_dev >= 0 && x_dev < self.rect.width && y_dev < self.rect.height
    }

    /// Which entry lies under `(x, y)` — **box-local**, logical?
    ///
    /// Returns the index into the entry list. Separators and info rows give
    /// `None`, even when the pointer is right on them: they are not items,
    /// and a highlight on a row that reacts to no click is a promise that is
    /// not kept.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "pointer positions within one output, far below 2^23"
    )]
    pub fn hit(&self, entries: &[Entry], x: f64, y: f64) -> Option<usize> {
        if !self.in_rect(x, y) {
            return None;
        }

        let y_dev = (y as f32 * self.scale).round() as i32;

        self.rows
            .iter()
            .find(|(_, top, height)| y_dev >= *top && y_dev < *top + *height)
            .map(|(i, _, _)| *i)
            .filter(|i| entries.get(*i).is_some_and(Entry::clickable))
    }

    /// The first or last clickable entry — for the keyboard.
    pub fn first_clickable(entries: &[Entry], backwards: bool) -> Option<usize> {
        let mut candidates: Vec<usize> = entries
            .iter()
            .enumerate()
            .filter(|(_, e)| e.clickable())
            .map(|(i, _)| i)
            .collect();

        if backwards {
            candidates.reverse();
        }

        candidates.first().copied()
    }

    /// The next clickable entry after `from`, wrapping around.
    pub fn next_clickable(
        entries: &[Entry],
        from: Option<usize>,
        backwards: bool,
    ) -> Option<usize> {
        let Some(from) = from else {
            return Self::first_clickable(entries, backwards);
        };

        let count = entries.len();

        for step in 1..=count {
            let i = if backwards {
                (from + count - step % count) % count
            } else {
                (from + step) % count
            };

            if entries[i].clickable() {
                return Some(i);
            }
        }

        None
    }

    /// Paints the menu into `buffer` (ARGB8888, premultiplied).
    ///
    /// `buffer` is exactly `rect.width × rect.height` large, and all
    /// coordinates in it are box-local — the surface that catches the click
    /// beside it is a **different** one and stays empty.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        reason = "pixel sizes and positions within one output, far below 2^23"
    )]
    pub fn paint(
        &self,
        buffer: &mut [u32],
        entries: &[Entry],
        font: &mut Typeface,
        under_pointer: Option<usize>,
    ) {
        let width = self.rect.width;
        let height = self.rect.height;

        buffer.fill(0);

        // ## Background and border in one pass
        //
        // Two coverages per pixel: the outer area (box with round corners)
        // and the inner one (the same area, inset by the border width). The
        // border is the **difference** of the two, not "the outer N pixels" —
        // only that way does it stay equally thick in the rounding.
        //
        // As a difference rather than painted on top of each other, because
        // the background may be semi-transparent (`background-alpha`): if the
        // border colour lay underneath, it would shine through and tint the
        // area.
        let r = self.border.round() as i32;

        for y in 0..height {
            for x in 0..width {
                let outer = rounded_coverage(x, y, width, height, self.radius);

                if outer <= 0.0 {
                    continue;
                }

                let inner = if r > 0 {
                    rounded_coverage(
                        x - r,
                        y - r,
                        width - 2 * r,
                        height - 2 * r,
                        (self.radius - r as f32).max(0.0),
                    )
                } else {
                    outer
                };

                let on_border = (outer - inner).clamp(0.0, 1.0);

                if on_border > 0.0 {
                    blend(buffer, width, height, x, y, self.style.border, on_border);
                }

                if inner > 0.0 {
                    blend(buffer, width, height, x, y, self.style.background, inner);
                }
            }
        }

        // ## The content area
        //
        // Omarchy's rows sit in the card's `contentItem`, i.e. between border
        // and padding — a row's `anchors.fill: parent` reaches from there to
        // there. Every horizontal number below counts from `content_left`,
        // just like `anchors.leftMargin` in `Tray.qml`.
        let content_left = (self.border + self.padding).round() as i32;
        let content_right = width - content_left;

        for (i, top, row_height) in &self.rows {
            let entry = &entries[*i];

            // ## The separator line
            //
            // In Omarchy this is a row of `Style.space(11)` with a 1 pixel high
            // rectangle in its vertical middle, inset by `Style.space(10)` left
            // and right, in `Color.popups.border` at `opacity: 0.45`.
            //
            // One pixel means a **logical** one — on a scaled screen that is
            // `scale` device pixels. With a fixed 1 the line would be half as
            // thick as Omarchy's at scale 2 and look like a rendering glitch.
            if let Entry::Separator = entry {
                let thickness = self.scale.round().max(1.0) as i32;
                let y = top + (*row_height - thickness) / 2;
                let x0 = content_left + self.separator_indent.round() as i32;
                let x1 = content_right - self.separator_indent.round() as i32;

                for yy in y..y + thickness {
                    for xx in x0..x1 {
                        blend(buffer, width, height, xx, yy, self.style.separator, 1.0);
                    }
                }

                continue;
            }

            let highlighted = under_pointer == Some(*i);

            // ## The highlight
            //
            // `Rectangle { anchors.fill: parent; radius: max(2, cornerRadius) }`
            // in `Style.hoverFillFor(fg, fg)`. Two things follow from that:
            //
            // * It spans the **whole** content width, with no inset.
            // * Its radius is `max(2, radius)`, not half the card radius. With
            //   `decoration:rounding = 0` Omarchy's row is therefore
            //   **slightly** rounded even though the card is square.
            if highlighted {
                for yy in *top..top + row_height {
                    for xx in content_left..content_right {
                        let d = rounded_coverage(
                            xx - content_left,
                            yy - top,
                            content_right - content_left,
                            *row_height,
                            self.hover_radius,
                        );

                        if d > 0.0 {
                            blend(buffer, width, height, xx, yy, self.style.selection, d);
                        }
                    }
                }
            }

            // ## The text colour
            //
            // Omarchy has only **one**: `color: root.foreground`. What shows a
            // state is the opacity of the whole row
            // (`opacity: modelData.enabled ? 1.0 : 0.45`) — not another hue.
            // The colour of the **selection** in the launcher
            // (`menu.selected-text`) is a different state and wrong in the
            // tray menu.
            let colour = match entry {
                Entry::Line(_) => self.style.text_dim,
                _ if !entry.clickable() => self.style.text.faded(self.style.disabled_opacity),
                _ => self.style.text,
            };

            let text_x = content_left as f32 + self.text_indent;
            let baseline = font.baseline(*top as f32, *row_height as f32);

            if let Some(t) = entry.text() {
                // Elide labels that are too long instead of painting over the
                // border.
                let room = content_right as f32 - text_x;
                let t = elide(t, room, font);

                font.draw_text(&t, text_x, baseline, |x, y, d| {
                    blend(buffer, width, height, x, y, colour, f32::from(d) / 255.0);
                });
            }

            // ## The check mark
            //
            // Omarchy sets it as a glyph in a `Style.space(22)` wide, centred
            // column at the left of the row — the same glyph every other menu
            // of the bar shows. If the font has it, we use it; if not, we draw
            // two strokes. Why not always draw: a self-drawn check mark next to
            // a typeset one is exactly the difference this is meant to remove.
            // Why not always typeset: see `Typeface::has_glyph`.
            if let Entry::Check { checked: true, .. } = entry {
                let colour = if entry.clickable() {
                    self.style.text
                } else {
                    self.style.text.faded(self.style.disabled_opacity)
                };

                let centre_x = content_left as f32 + self.check_column / 2.0;
                let centre_y = *top as f32 + *row_height as f32 / 2.0;

                if font.has_glyph(CHECK_GLYPH) {
                    let glyph = CHECK_GLYPH.to_string();
                    let x = centre_x - font.width(&glyph) / 2.0;

                    font.draw_text(&glyph, x, baseline, |px, py, d| {
                        blend(buffer, width, height, px, py, colour, f32::from(d) / 255.0);
                    });
                } else {
                    let mut canvas = Canvas {
                        buffer,
                        width,
                        height,
                    };
                    draw_check(
                        &mut canvas,
                        (centre_x, centre_y),
                        self.font_size * 0.62,
                        (self.font_size / 7.0).max(1.4),
                        colour,
                    );
                }
            }
        }
    }
}

/// The check mark as Omarchy's tray menu sets it: U+F00C from the Nerd Font
/// range (`Tray.qml`: `text: … ? "" : ""`).
///
/// A private-use code point, so no standard promises it — that is why
/// [`Typeface::has_glyph`] asks first instead of painting an empty box.
const CHECK_GLYPH: char = '\u{f00c}';

/// Shorten text until it fits into `room` device pixels.
///
/// With `…` at the end, not cut hard: a word that ends in the middle of a
/// letter reads like a rendering glitch, and a glitch in the display of an
/// error hides the error.
fn elide(text: &str, room: f32, font: &mut Typeface) -> String {
    if room <= 0.0 || font.width(text) <= room {
        return text.to_string();
    }

    let dots = font.width("…");
    let mut shortened = String::new();

    for c in text.chars() {
        let attempt = font.width(&shortened) + font.width(&c.to_string()) + dots;

        if attempt > room {
            break;
        }

        shortened.push(c);
    }

    shortened.push('…');
    shortened
}

/// Coverage of a pixel in a box with rounded corners: 0 outside, 1 inside,
/// values in between at the edge (so the rounding does not look jagged).
#[expect(
    clippy::cast_precision_loss,
    reason = "pixel coordinates within one output, far below 2^23"
)]
fn rounded_coverage(x: i32, y: i32, width: i32, height: i32, radius: f32) -> f32 {
    if x < 0 || y < 0 || x >= width || y >= height || width <= 0 || height <= 0 {
        return 0.0;
    }

    if radius <= 0.5 {
        return 1.0;
    }

    let r = radius.min(width as f32 / 2.0).min(height as f32 / 2.0);
    let px = x as f32 + 0.5;
    let py = y as f32 + 0.5;

    // Distance to the nearest corner centre, but only inside the corner.
    let dx = if px < r {
        r - px
    } else if px > width as f32 - r {
        px - (width as f32 - r)
    } else {
        0.0
    };

    let dy = if py < r {
        r - py
    } else if py > height as f32 - r {
        py - (height as f32 - r)
    } else {
        0.0
    };

    if dx == 0.0 || dy == 0.0 {
        return 1.0;
    }

    let distance = (dx * dx + dy * dy).sqrt();

    (r + 0.5 - distance).clamp(0.0, 1.0)
}

/// A check mark made of two strokes.
///
/// Drawn, not typeset: whether a font contains "✓" (U+2713) is not
/// guaranteed — a monospace font without symbol coverage gives an empty box,
/// and an empty box next to "Live relay" reads like an **unset** check mark.
/// Exactly wrong.
fn draw_check(
    canvas: &mut Canvas<'_>,
    (centre_x, centre_y): (f32, f32),
    size: f32,
    thickness: f32,
    colour: Color,
) {
    let h = size / 2.0;

    // From the left third down into the tip, then up to the right.
    let strokes = [
        (
            centre_x - h,
            centre_y + h * 0.05,
            centre_x - h * 0.25,
            centre_y + h * 0.75,
        ),
        (
            centre_x - h * 0.25,
            centre_y + h * 0.75,
            centre_x + h,
            centre_y - h * 0.7,
        ),
    ];

    for (x0, y0, x1, y1) in strokes {
        draw_line(
            canvas,
            Stroke {
                from: (x0, y0),
                to: (x1, y1),
                thickness,
                colour,
            },
        );
    }
}

/// The pixel buffer a stroke is drawn into, with its size.
struct Canvas<'a> {
    buffer: &'a mut [u32],
    width: i32,
    height: i32,
}

/// One straight stroke of the pen.
struct Stroke {
    from: (f32, f32),
    to: (f32, f32),
    thickness: f32,
    colour: Color,
}

/// An anti-aliased line — distance from point to segment, per pixel.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "pixel coordinates within one output, far below 2^23"
)]
fn draw_line(canvas: &mut Canvas<'_>, stroke: Stroke) {
    let Canvas {
        buffer,
        width,
        height,
    } = canvas;
    let (width, height) = (*width, *height);
    let Stroke {
        from: (x0, y0),
        to: (x1, y1),
        thickness,
        colour,
    } = stroke;
    let half = thickness / 2.0;
    let from_x = (x0.min(x1) - half - 1.0).floor().max(0.0) as i32;
    let to_x = (x0.max(x1) + half + 1.0).ceil().min(width as f32) as i32;
    let from_y = (y0.min(y1) - half - 1.0).floor().max(0.0) as i32;
    let to_y = (y0.max(y1) + half + 1.0).ceil().min(height as f32) as i32;

    let dx = x1 - x0;
    let dy = y1 - y0;
    let length_sq = dx * dx + dy * dy;

    for y in from_y..to_y {
        for x in from_x..to_x {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;

            let t = if length_sq > 0.0 {
                (((px - x0) * dx + (py - y0) * dy) / length_sq).clamp(0.0, 1.0)
            } else {
                0.0
            };

            let nx = x0 + t * dx;
            let ny = y0 + t * dy;
            let distance = ((px - nx).powi(2) + (py - ny).powi(2)).sqrt();
            let coverage = (half + 0.5 - distance).clamp(0.0, 1.0);

            if coverage > 0.0 {
                blend(buffer, width, height, x, y, colour, coverage);
            }
        }
    }
}

/// Lay a colour with `coverage` over the pixel — ARGB8888, premultiplied.
fn blend(
    buffer: &mut [u32],
    width: i32,
    height: i32,
    x: i32,
    y: i32,
    colour: Color,
    coverage: f32,
) {
    if x < 0 || y < 0 || x >= width || y >= height {
        return;
    }

    #[expect(
        clippy::cast_sign_loss,
        reason = "x, y and width are checked non-negative above"
    )]
    let i = y as usize * width as usize + x as usize;

    let Some(target) = buffer.get_mut(i) else {
        return;
    };

    let a = (colour.a * coverage).clamp(0.0, 1.0);

    if a <= 0.0 {
        return;
    }

    // The background is premultiplied, so `src + dst * (1 - a)`.
    let [old_a, old_r, old_g, old_b] = target.to_be_bytes().map(|v| f32::from(v) / 255.0);

    let rest = 1.0 - a;
    let new_a = a + old_a * rest;
    let new_r = (f32::from(colour.r) / 255.0) * a + old_r * rest;
    let new_g = (f32::from(colour.g) / 255.0) * a + old_g * rest;
    let new_b = (f32::from(colour.b) / 255.0) * a + old_b * rest;

    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to 0.0..=255.0"
    )]
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;

    *target = (byte(new_a) << 24) | (byte(new_r) << 16) | (byte(new_g) << 8) | byte(new_b);
}

#[cfg(test)]
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "test geometry: screens of a few thousand pixels, indices checked by the asserts"
)]
mod tests {
    use super::*;
    use crate::menu::Action;
    use crate::popup::hyprland::LayerArea;

    fn entries() -> Vec<Entry> {
        vec![
            Entry::Line("Connected to AI Brain".into()),
            Entry::Line("Relay off".into()),
            Entry::Separator,
            Entry::Check {
                text: "Live relay".into(),
                checked: false,
                enabled: true,
                action: Action::Toggle,
            },
            Entry::Item {
                text: "… from now for 30 min".into(),
                enabled: true,
                action: Action::On("30m".into()),
            },
            Entry::Separator,
            Entry::Item {
                text: "Open AI Brain".into(),
                enabled: false,
                action: Action::Brain,
            },
            Entry::Item {
                text: "Quit tray".into(),
                enabled: true,
                action: Action::Quit,
            },
        ]
    }

    /// Without a single font on the machine these tests say nothing instead
    /// of failing — that is the state of a headless CI runner.
    fn font(scale: f32) -> Option<Typeface> {
        Typeface::load(Style::default().font_size * scale).ok()
    }

    /// The layout at the pointer — the fallback, without a known bar.
    fn layout(
        list: &[Entry],
        s: &mut Typeface,
        scale: f32,
        mouse: (f64, f64),
        surface: (i32, i32),
    ) -> Layout {
        layout_with(list, s, scale, mouse, None, surface)
    }

    fn layout_with(
        list: &[Entry],
        s: &mut Typeface,
        scale: f32,
        mouse: (f64, f64),
        bar: Option<LayerArea>,
        surface: (i32, i32),
    ) -> Layout {
        Layout::compute(
            list,
            &Style::default(),
            s,
            scale,
            PopupAnchor {
                mouse_x: mouse.0,
                mouse_y: mouse.1,
                bar,
            },
            surface.0,
            surface.1,
        )
    }

    /// The bar of the test machine, output-local and logical: top, 3072 wide,
    /// 26 high (`hyprctl layers`, namespace `omarchy-bar`).
    const BAR_TOP: LayerArea = LayerArea {
        x: 0.0,
        y: 0.0,
        width: 3072.0,
        height: 26.0,
    };

    /// The menu hangs below the bar and centred under its icon.
    ///
    /// These are the two numbers from `PopupCard.onAnchoring`:
    /// `localY = target.height + margin` and
    /// `localX = target.width / 2 - popupWidth / 2`. Measured against a real
    /// bar (26 pixels high) and `gaps_out = 10`, i.e. `Style.gapsOut = 5`.
    #[test]
    fn the_menu_hangs_below_the_bar_centred_under_the_icon() {
        let Some(mut s) = font(1.0) else {
            return;
        };

        let list = entries();
        let a = layout_with(
            &list,
            &mut s,
            1.0,
            (2400.0, 13.0),
            Some(BAR_TOP),
            (3072, 2048),
        );

        let margin = Style::default().margin as i32;

        assert_eq!(
            a.rect.y,
            BAR_TOP.height as i32 + margin,
            "the top edge belongs right below the bar"
        );
        assert_eq!(
            a.rect.x,
            2400 - a.rect.width / 2,
            "horizontally centred under the icon"
        );
    }

    /// Where in the bar the pointer stood vertically must not change the
    /// height.
    ///
    /// This shows exactly when the menu is opened twice: hung at the pointer,
    /// the top edge would move by a few pixels. Omarchy's card never does
    /// that — it hangs at the bar, not at the mouse.
    #[test]
    fn the_height_does_not_depend_on_the_pointer_position() {
        let Some(mut s) = font(1.0) else {
            return;
        };

        let list = entries();
        let surface = (3072, 2048);

        let top = layout_with(&list, &mut s, 1.0, (2400.0, 2.0), Some(BAR_TOP), surface);
        let bottom = layout_with(&list, &mut s, 1.0, (2400.0, 24.0), Some(BAR_TOP), surface);

        assert_eq!(top.rect.y, bottom.rect.y);
        assert_eq!(top.rect.x, bottom.rect.x);
    }

    /// A bar at the bottom edge makes the menu open upwards.
    #[test]
    fn a_bar_at_the_bottom_opens_the_menu_upwards() {
        let Some(mut s) = font(1.0) else {
            return;
        };

        let list = entries();
        let bar = LayerArea {
            x: 0.0,
            y: 2022.0,
            width: 3072.0,
            height: 26.0,
        };

        let a = layout_with(
            &list,
            &mut s,
            1.0,
            (2400.0, 2035.0),
            Some(bar),
            (3072, 2048),
        );

        let margin = Style::default().margin as i32;

        assert_eq!(
            a.rect.y + a.rect.height,
            bar.y as i32 - margin,
            "the bottom edge belongs right above the bar"
        );
    }

    /// A vertical bar on the left pushes the menu to the right, and
    /// vertically it is centred on the pointer.
    #[test]
    fn a_vertical_bar_pushes_the_menu_aside() {
        let Some(mut s) = font(1.0) else {
            return;
        };

        let list = entries();
        let bar = LayerArea {
            x: 0.0,
            y: 0.0,
            width: 28.0,
            height: 2048.0,
        };

        let a = layout_with(&list, &mut s, 1.0, (14.0, 1000.0), Some(bar), (3072, 2048));

        let margin = Style::default().margin as i32;

        assert_eq!(a.rect.x, bar.width as i32 + margin);
        assert_eq!(a.rect.y, 1000 - a.rect.height / 2);
    }

    /// If the icon sits at the right end of the bar, the menu stays inside.
    ///
    /// `PopupCard` clamps to `[margin, window.width - popupWidth - margin]`.
    /// Without that clamp the card of an icon at the right edge would hang
    /// half off the screen — and tray icons are on the right.
    #[test]
    fn at_the_right_end_of_the_bar_the_menu_stays_inside() {
        let Some(mut s) = font(1.0) else {
            return;
        };

        let list = entries();
        let a = layout_with(
            &list,
            &mut s,
            1.0,
            (3060.0, 13.0),
            Some(BAR_TOP),
            (3072, 2048),
        );

        let margin = Style::default().margin as i32;

        assert_eq!(a.rect.x + a.rect.width, 3072 - margin);
        assert!(a.rect.x >= margin);
    }

    /// A short menu is exactly as wide as Omarchy's: `Style.space(232)`.
    ///
    /// And a long one grows instead of becoming unreadable — the one
    /// deliberate deviation from the original, see `Layout::compute`.
    #[test]
    fn a_short_menu_has_omarchys_width_a_long_one_grows() {
        let Some(mut s) = font(1.0) else {
            return;
        };

        let short = vec![
            Entry::Item {
                text: "Quit".into(),
                enabled: true,
                action: Action::Quit,
            },
            Entry::Separator,
            Entry::Item {
                text: "More".into(),
                enabled: true,
                action: Action::Brain,
            },
        ];

        let a = layout(&short, &mut s, 1.0, (700.0, 20.0), (1920, 1080));

        assert_eq!(
            a.rect.width,
            Style::default().target_width as i32,
            "a short menu must have Omarchy's 232, not less"
        );

        let long = vec![Entry::Item {
            text: "Clean up relay (process runs without switch)".into(),
            enabled: true,
            action: Action::Off,
        }];

        let b = layout(&long, &mut s, 1.0, (700.0, 20.0), (1920, 1080));

        assert!(
            b.rect.width > a.rect.width,
            "the long row must make the box wider ({} vs {})",
            b.rect.width,
            a.rect.width
        );
    }

    /// The highlight spans the **whole** row, from content edge to content
    /// edge — `anchors.fill: parent` in `Tray.qml`.
    ///
    /// An inset highlight is the difference that gives a menu away at once
    /// when placed side by side with Omarchy's.
    #[test]
    fn the_highlight_spans_the_whole_row() {
        let Some(mut s) = font(1.0) else {
            return;
        };

        let list = entries();
        let a = layout(&list, &mut s, 1.0, (700.0, 20.0), (1920, 1080));

        let mut without = vec![0u32; a.pixel()];
        a.paint(&mut without, &list, &mut s, None);

        let mut with = vec![0u32; a.pixel()];
        a.paint(&mut with, &list, &mut s, Some(4));

        let (_, top, height) = *a.rows.iter().find(|(i, _, _)| *i == 4).expect("row");

        let content_left = (a.border + a.padding).round() as i32;
        let content_right = a.rect.width - content_left;

        // In the vertical middle of the row the highlight is present across
        // the full width, even with rounded corners.
        let y = top + height / 2;
        let differs = |x: i32| {
            let i = (y * a.rect.width + x) as usize;
            with[i] != without[i]
        };

        assert!(differs(content_left), "the left edge is missing");
        assert!(differs(content_right - 1), "the right edge is missing");
        assert!(
            !differs(content_left - 1),
            "the highlight runs into the padding"
        );
    }

    /// The separator line is inset and exactly one logical pixel thick.
    ///
    /// `Style.space(10)` left and right, `height: 1` — on a scaled screen
    /// that is `scale` device pixels, not one.
    ///
    /// Measured at scale 2, because there it is unambiguous what must come
    /// out: at 1.25 one logical pixel rounds to one, and the test could not
    /// tell a fixed 1 from the conversion.
    #[test]
    fn the_separator_is_inset_and_one_logical_pixel_thick() {
        let Some(mut s) = font(2.0) else {
            return;
        };

        let list = entries();
        let a = layout(&list, &mut s, 2.0, (700.0, 20.0), (1920, 1080));

        let mut buffer = vec![0u32; a.pixel()];
        a.paint(&mut buffer, &list, &mut s, None);

        // Entry 2 is the first separator.
        assert!(matches!(list[2], Entry::Separator));
        let (_, top, height) = *a.rows.iter().find(|(i, _, _)| *i == 2).expect("row");

        let content_left = (a.border + a.padding).round() as i32;
        let line_x = content_left + a.separator_indent.round() as i32;

        // The background of this row, for comparison: far left, where no
        // line may be.
        let ground = buffer[((top + height / 2) * a.rect.width + content_left) as usize];

        let mut thickness = 0;

        for y in top..top + height {
            if buffer[(y * a.rect.width + line_x) as usize] != ground {
                thickness += 1;
            }
        }

        assert_eq!(thickness, 2, "1 logical pixel at scale 2 → 2 device");

        // And nothing in the indent.
        for y in top..top + height {
            assert_eq!(
                buffer[(y * a.rect.width + content_left) as usize],
                ground,
                "the separator runs into the indent"
            );
        }
    }

    /// Every clickable item is hit in its own row.
    ///
    /// This is the test that catches the most dangerous mistake: a click that
    /// lands one row off and hits "Quit tray" where "Open log" was.
    #[test]
    fn every_item_is_hit_in_its_own_row() {
        let Some(mut s) = font(1.0) else {
            return;
        };

        let list = entries();
        let a = layout(&list, &mut s, 1.0, (1800.0, 20.0), (1920, 1080));

        let centre_x = f64::from(a.rect.width / 2);

        for (i, e) in list.iter().enumerate() {
            let (_, top, height) = a.rows.iter().find(|(j, _, _)| *j == i).expect("row");
            let y = f64::from(top + height / 2);

            let hit = a.hit(&list, centre_x, y);

            if e.clickable() {
                assert_eq!(hit, Some(i), "entry {i} ({:?})", e.text());
            } else {
                assert_eq!(hit, None, "entry {i} ({:?})", e.text());
            }
        }
    }

    /// A point beside the box hits nothing — and that is how the menu closes.
    #[test]
    fn beside_the_box_hits_nothing() {
        let Some(mut s) = font(1.0) else {
            return;
        };

        let list = entries();
        let a = layout(&list, &mut s, 1.0, (1800.0, 20.0), (1920, 1080));

        for (x, y) in [
            (-1.0, 10.0),
            (f64::from(a.rect.width) + 1.0, 10.0),
            (10.0, -1.0),
            (10.0, f64::from(a.rect.height) + 1.0),
        ] {
            assert_eq!(a.hit(&list, x, y), None, "({x},{y})");
        }
    }

    /// The box stays on the screen — in every corner, at every scale, on
    /// every size.
    ///
    /// The case that demands it: the icon often sits at the top **right**,
    /// and a left-aligned box would be half outside there. The other three
    /// corners and a bar at the bottom are checked too — and 1.25, a common
    /// laptop setting.
    #[test]
    fn the_box_stays_on_the_screen() {
        let list = entries();

        for (sw, sh) in [
            (1920, 1080),
            (3072, 2048),
            (1536, 864),
            (1366, 768),
            (800, 600),
        ] {
            for scale in [1.0, 1.25, 1.5, 2.0] {
                let Some(mut s) = font(scale) else {
                    return;
                };

                for (mx, my) in [
                    (sw - 30, 11),
                    (20, 11),
                    (sw - 30, sh - 11),
                    (20, sh - 11),
                    (sw / 2, sh / 2),
                    (0, 0),
                    (sw - 1, sh - 1),
                ] {
                    let a = layout(
                        &list,
                        &mut s,
                        scale,
                        (f64::from(mx), f64::from(my)),
                        (sw, sh),
                    );

                    let at = format!("{sw}x{sh}@{scale}, pointer ({mx},{my}): {:?}", a.rect);

                    assert!(a.rect.x >= 0 && a.rect.y >= 0, "off left/top — {at}");

                    // The check against the surface belongs in LOGICAL units:
                    // that is what Wayland sees, and there it is decided
                    // whether something gets cut off.
                    let (lx, ly, lw, lh) = a.logical();

                    assert!(lx >= 0 && ly >= 0, "logically off left/top — {at}");
                    assert!(lx + lw <= sw, "logically off right ({lx}+{lw}>{sw}) — {at}");
                    assert!(
                        ly + lh <= sh,
                        "logically off bottom ({ly}+{lh}>{sh}) — {at}"
                    );
                }
            }
        }
    }

    /// With a bar at the top edge the box hangs BELOW the pointer — and with a
    /// bar at the bottom edge above it.
    #[test]
    fn the_box_flips_up_when_there_is_no_room_below() {
        let Some(mut s) = font(1.0) else {
            return;
        };

        let list = entries();

        let top = layout(&list, &mut s, 1.0, (1800.0, 14.0), (1920, 1080));
        assert!(top.rect.y > 14, "below the pointer: {:?}", top.rect);

        let bottom = layout(&list, &mut s, 1.0, (1800.0, 1070.0), (1920, 1080));
        assert!(
            bottom.rect.y + bottom.rect.height < 1070,
            "above the pointer: {:?}",
            bottom.rect
        );
    }

    /// With the pointer on the right, the box is flipped to the left —
    /// otherwise it would stick to the edge and not be at its icon.
    #[test]
    fn top_right_the_box_hangs_under_its_icon() {
        let Some(mut s) = font(1.0) else {
            return;
        };

        let list = entries();
        let a = layout(&list, &mut s, 1.0, (1890.0, 11.0), (1920, 1080));
        let (lx, _, lw, _) = a.logical();

        // The right edge is close to the pointer, not at the screen edge …
        assert!(
            lx + lw >= 1880 && lx + lw <= 1914,
            "right edge at {}",
            lx + lw
        );
        // … and the left one far to the left of it.
        assert!(lx < 1890 - 100, "left edge at {lx}");
    }

    /// The box is fully painted inside — no transparent hole.
    ///
    /// Transparent pixels are allowed where they belong: in the four rounded
    /// corners. Nowhere else, because a menu you can see the desktop through
    /// cannot be read.
    #[test]
    fn the_box_has_no_hole() {
        let Some(mut s) = font(1.0) else {
            return;
        };

        let list = entries();
        let a = layout(&list, &mut s, 1.0, (700.0, 20.0), (1920, 1080));

        let mut buffer = vec![0u32; a.pixel()];
        a.paint(&mut buffer, &list, &mut s, Some(3));

        let corner = (a.radius.ceil() as i32).max(1);

        for y in 0..a.rect.height {
            for x in 0..a.rect.width {
                let in_corner = (x < corner || x >= a.rect.width - corner)
                    && (y < corner || y >= a.rect.height - corner);

                if in_corner {
                    continue;
                }

                let alpha = buffer[(y * a.rect.width + x) as usize] >> 24;

                assert!(alpha > 0, "hole at ({x},{y}), alpha {alpha}");
            }
        }
    }

    /// The highlight lies in the row under the pointer.
    #[test]
    fn the_highlight_stays_in_its_row() {
        let Some(mut s) = font(1.0) else {
            return;
        };

        let list = entries();
        let a = layout(&list, &mut s, 1.0, (700.0, 20.0), (1920, 1080));

        let mut without = vec![0u32; a.pixel()];
        a.paint(&mut without, &list, &mut s, None);

        // Entry 4 is "… from now for 30 min".
        let (_, top, height) = *a.rows.iter().find(|(i, _, _)| *i == 4).expect("row");

        let mut with = vec![0u32; a.pixel()];
        a.paint(&mut with, &list, &mut s, Some(4));

        let mut changed_in_row = 0usize;
        let mut changed_elsewhere = 0usize;

        for y in 0..a.rect.height {
            for x in 0..a.rect.width {
                let i = (y * a.rect.width + x) as usize;

                if with[i] == without[i] {
                    continue;
                }

                if y >= top && y < top + height {
                    changed_in_row += 1;
                } else {
                    changed_elsewhere += 1;
                }
            }
        }

        assert!(changed_in_row > 100, "{changed_in_row} pixels");
        assert_eq!(changed_elsewhere, 0, "the highlight runs out of its row");
    }

    /// The longest label sets the width — and then fits into it.
    ///
    /// Sounds obvious and once was not: width and room were computed from the
    /// same number, once with `round` downwards. The row that had set the box
    /// width came out as "Connected to AI Brain (lapto…".
    #[test]
    fn the_longest_row_fits_into_its_own_box() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let Some(mut s) = font(scale) else {
                return;
            };

            let list = vec![
                Entry::Line("Connected to AI Brain (laptop)".into()),
                Entry::Line("Relay off".into()),
                Entry::Item {
                    text: "Quit tray".into(),
                    enabled: true,
                    action: Action::Quit,
                },
            ];

            let a = layout(&list, &mut s, scale, (900.0, 20.0), (1920, 1080));
            let room = a.rect.width as f32 - 2.0 * (a.border + a.padding) - a.check_column;

            for e in &list {
                let t = e.text().expect("text");
                assert_eq!(elide(t, room, &mut s), t, "elided at scale {scale}: {t}");
            }
        }
    }

    /// An overlong row does not blow up the box.
    #[test]
    fn a_long_error_row_is_elided() {
        let Some(mut s) = font(1.0) else {
            return;
        };

        let long = "Error: ".to_string() + &"very long reason ".repeat(30);
        let list = vec![Entry::Line(long.clone())];

        let a = layout(&list, &mut s, 1.0, (400.0, 20.0), (1920, 1080));

        assert!(
            (a.rect.width as f32) <= MAX_WIDTH_LOGICAL + 1.0,
            "box {} pixels wide",
            a.rect.width
        );

        let room = a.rect.width as f32 - 2.0 * (a.border + a.padding) - a.check_column;
        let shortened = elide(&long, room, &mut s);

        assert!(s.width(&shortened) <= room, "does not fit into {room}");
        assert!(shortened.ends_with('…'));
        assert!(shortened.starts_with("Error: "));
    }

    /// A set check mark looks different from an empty one.
    ///
    /// What is counted is the difference between both images, not a colour:
    /// which hue comes out depends on the theme — THAT a check mark is there
    /// must not. And it has to lie in its column: a "check mark" that lands
    /// on the label would also be a difference.
    #[test]
    fn a_set_check_mark_is_visible() {
        let Some(mut s) = font(1.0) else {
            return;
        };

        let paint = |checked: bool, s: &mut Typeface| -> (Vec<u32>, Layout) {
            let list = vec![Entry::Check {
                text: "Live relay".into(),
                checked,
                enabled: true,
                action: Action::Toggle,
            }];

            let a = layout(&list, s, 1.0, (300.0, 20.0), (1920, 1080));

            let mut buffer = vec![0u32; a.pixel()];
            a.paint(&mut buffer, &list, s, None);

            (buffer, a)
        };

        let (with, a) = paint(true, &mut s);
        let (without, _) = paint(false, &mut s);

        let column_end = (a.border + a.padding + a.check_column).round() as i32;

        let mut changed_in_column = 0usize;
        let mut changed_beside = 0usize;

        for y in 0..a.rect.height {
            for x in 0..a.rect.width {
                let i = (y * a.rect.width + x) as usize;

                if with[i] == without[i] {
                    continue;
                }

                if x < column_end {
                    changed_in_column += 1;
                } else {
                    changed_beside += 1;
                }
            }
        }

        assert!(
            changed_in_column > 20,
            "only {changed_in_column} pixels differ in the check column"
        );
        assert_eq!(
            changed_beside, 0,
            "the check mark paints outside its column"
        );
    }

    /// Keyboard navigation skips separators, info rows and greyed-out items —
    /// and wraps around.
    #[test]
    fn the_keyboard_only_visits_clickable_items() {
        let list = entries();

        let clickable: Vec<usize> = list
            .iter()
            .enumerate()
            .filter(|(_, e)| e.clickable())
            .map(|(i, _)| i)
            .collect();

        assert_eq!(clickable, vec![3, 4, 7], "the fixture has changed");

        let mut at = Layout::first_clickable(&list, false);
        assert_eq!(at, Some(3));

        for expected in [4, 7, 3, 4] {
            at = Layout::next_clickable(&list, at, false);
            assert_eq!(at, Some(expected));
        }

        let mut at = Layout::first_clickable(&list, true);
        assert_eq!(at, Some(7));

        for expected in [4, 3, 7] {
            at = Layout::next_clickable(&list, at, true);
            assert_eq!(at, Some(expected));
        }

        // A menu without a single clickable item does not exist — but if it
        // did, there must be no endless loop here.
        let text_only = vec![Entry::Line("nothing".into()), Entry::Separator];
        assert_eq!(Layout::first_clickable(&text_only, false), None);
        assert_eq!(Layout::next_clickable(&text_only, Some(0), false), None);
    }
}
