//! The font for the menu window: find it, load it, rasterize glyphs.
//!
//! ## Why `fc-match` and not a font crate
//!
//! We want **the bar's font**, not just any font. Omarchy binds the bar to
//! `monospace` and resolves the name with exactly this call
//! (`Commons/Style.qml`: `fc-match -f "%{family[0]}" monospace`). Asking the
//! same question another way gets another answer — and a menu in a different
//! font than the bar above it looks like a foreign program.
//!
//! With `%{file}`, `fc-match` returns the path directly. A crate that scans
//! all font directories itself would need a few dozen milliseconds every time
//! the menu opens — and `fontconfig` is on every machine with a desktop.
//!
//! **It still works without `fc-match`**: then a short list of well-known
//! paths is tried. If no font is found at all, the window reports it — a menu
//! of empty boxes would be worse than a line in the log.
//!
//! ## What does NOT happen here
//!
//! No text shaping (no harfbuzz), no ligatures, no bidirectional text. The
//! labels are short menu texts in a monospace font; there the width of a
//! word is the sum of its glyph advances. Extend this when a label needs it,
//! not before.

use std::collections::HashMap;

/// A rasterized glyph.
struct Glyph {
    width: usize,
    height: usize,
    /// Coverage per pixel, 0 to 255.
    coverage: Vec<u8>,
    /// Offset from the pen position, in pixels.
    left: i32,
    top: i32,
    advance: f32,
}

pub struct Typeface {
    font: fontdue::Font,
    /// Font size in **device** pixels, not logical ones.
    size: f32,
    /// Rasterized glyphs, by character. A menu repeats its letters a lot;
    /// rasterizing each one once is the whole trick.
    cache: HashMap<char, Glyph>,
    /// From the baseline up to the top of the capitals.
    ascent: f32,
    /// From the baseline down (as a positive value).
    descent: f32,
}

impl Typeface {
    /// Loads the bar's font at `size` (device pixels).
    pub fn load(size: f32) -> Result<Self, String> {
        let path = find_font().ok_or("No font found (fontconfig?).")?;

        let bytes = std::fs::read(&path)
            .map_err(|e| format!("Font {} not readable: {e}", path.display()))?;

        let font = fontdue::Font::from_bytes(bytes, fontdue::FontSettings::default())
            .map_err(|e| format!("Font {} unparsable: {e}", path.display()))?;

        let metrics = font.horizontal_line_metrics(size).ok_or_else(|| {
            format!(
                "Font {} has no horizontal metrics — is it a \
                 vertical font?",
                path.display()
            )
        })?;

        Ok(Self {
            font,
            size,
            cache: HashMap::new(),
            ascent: metrics.ascent,
            // `descent` is negative downwards.
            descent: -metrics.descent,
        })
    }

    /// The baseline for a row that starts at `top` and is `row_height`
    /// high — vertically centred.
    ///
    /// Computed from the font's metrics, not as a factor on the font size:
    /// how much lies above and below the baseline differs from font to font,
    /// and a factor that fits `JetBrainsMono` sets `DejaVu` slightly too high.
    pub fn baseline(&self, top: f32, row_height: f32) -> f32 {
        let height = self.ascent + self.descent;

        top + (row_height - height) / 2.0 + self.ascent
    }

    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_possible_wrap,
        reason = "a glyph bitmap is a few dozen pixels high"
    )]
    fn glyph(&mut self, c: char) -> &Glyph {
        self.cache.entry(c).or_insert_with(|| {
            let (metrics, coverage) = self.font.rasterize(c, self.size);

            Glyph {
                width: metrics.width,
                height: metrics.height,
                coverage,
                left: metrics.xmin,
                // `ymin` counts upwards from the baseline. For drawing we
                // need the distance of the box's top edge from the baseline,
                // positive downwards.
                top: -(metrics.height as i32 + metrics.ymin),
                advance: metrics.advance_width,
            }
        })
    }

    /// How wide is this text, in device pixels?
    pub fn width(&mut self, text: &str) -> f32 {
        text.chars().map(|c| self.glyph(c).advance).sum()
    }

    /// Does this font have the glyph — or would an empty box come out?
    ///
    /// ## Why the question is asked at all
    ///
    /// Omarchy's tray menu sets the check mark as a glyph: `""` from the
    /// Nerd Font range. On an Omarchy install the font is
    /// "`JetBrainsMono` Nerd Font", which has it — and then it is **exactly**
    /// the check mark every other menu of the bar shows.
    ///
    /// On a machine without a Nerd Font the same code point is unassigned.
    /// `fontdue` then rasterizes the replacement glyph, which in most fonts
    /// is an **empty box** — next to "Live relay" that reads like an unset
    /// check mark. Exactly wrong, and silently wrong.
    ///
    /// So we ask instead of hoping: if the font has the glyph, Omarchy's check
    /// mark is used; if not, `paint::draw_check` draws two strokes.
    /// `lookup_glyph_index` returns 0 for an unassigned character — in every
    /// TrueType font that is the `.notdef` glyph, so also the index you do
    /// NOT want.
    pub fn has_glyph(&self, c: char) -> bool {
        self.font.lookup_glyph_index(c) != 0
    }

    /// Writes `text` with its baseline at `baseline` and left edge at `x`,
    /// calling `put(x, y, coverage)` for every pixel.
    ///
    /// A callback rather than a buffer: the drawing code knows the buffer,
    /// the font only knows glyphs. That way the same row can be written into
    /// a window buffer or counted in a test.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        clippy::cast_possible_wrap,
        reason = "pixel positions within one output and glyph bitmaps of a few dozen \
                  pixels, far below 2^23"
    )]
    pub fn draw_text<F: FnMut(i32, i32, u8)>(
        &mut self,
        text: &str,
        x: f32,
        baseline: f32,
        mut put: F,
    ) {
        let mut pen = x;

        for c in text.chars() {
            // Read and copy the entry briefly, because `put` writes to the
            // buffer meanwhile and `self` should not stay borrowed.
            let (width, height, left, top, advance) = {
                let g = self.glyph(c);
                (g.width, g.height, g.left, g.top, g.advance)
            };

            if width > 0 && height > 0 {
                let x0 = (pen + left as f32).round() as i32;
                let y0 = (baseline + top as f32).round() as i32;

                // Fetch again: nobody touched the cache between the two
                // blocks, but the borrow checker does not know that.
                let coverage = &self.cache[&c].coverage;

                for gy in 0..height {
                    for gx in 0..width {
                        let d = coverage[gy * width + gx];

                        if d > 0 {
                            put(x0 + gx as i32, y0 + gy as i32, d);
                        }
                    }
                }
            }

            pen += advance;
        }
    }
}

/// The path to the bar's font.
///
/// `OMARCHY_MENU_FONT` first: Omarchy offers this variable for people who
/// want a different family in menus than in the bar (`Commons/Style.qml`).
/// Whoever set it means it.
fn find_font() -> Option<std::path::PathBuf> {
    // Without fontconfig: a handful of paths that exist on most Linux
    // machines. No search over the whole tree — a menu that walks directories
    // when it opens opens too slowly.
    const KNOWN_PATHS: [&str; 8] = [
        "/usr/share/fonts/TTF/JetBrainsMonoNerdFont-Regular.ttf",
        "/usr/share/fonts/TTF/DejaVuSansMono.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
        "/usr/share/fonts/dejavu/DejaVuSansMono.ttf",
        "/usr/share/fonts/liberation/LiberationMono-Regular.ttf",
        "/usr/share/fonts/truetype/liberation/LiberationMono-Regular.ttf",
        "/usr/share/fonts/TTF/DejaVuSans.ttf",
        "/usr/share/fonts/liberation/LiberationSans-Regular.ttf",
    ];

    let mut patterns: Vec<String> = Vec::new();

    if let Ok(own) = std::env::var("OMARCHY_MENU_FONT") {
        if !own.trim().is_empty() {
            patterns.push(own);
        }
    }

    patterns.push("monospace".to_string());
    patterns.push("sans-serif".to_string());

    for p in &patterns {
        if let Some(path) = fc_match(p) {
            return Some(path);
        }
    }

    KNOWN_PATHS
        .iter()
        .map(std::path::PathBuf::from)
        .find(|p| p.is_file())
}

fn fc_match(pattern: &str) -> Option<std::path::PathBuf> {
    let output = std::process::Command::new("fc-match")
        .args(["-f", "%{file}", pattern])
        .output()
        .ok()?;

    if !output.status.success() {
        return None;
    }

    let path = String::from_utf8_lossy(&output.stdout).trim().to_string();

    if path.is_empty() {
        return None;
    }

    let path = std::path::PathBuf::from(path);

    path.is_file().then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// On a system without a single font these tests do not run — they say
    /// nothing instead of failing. That is the state of a headless CI runner.
    fn font() -> Option<Typeface> {
        Typeface::load(16.0).ok()
    }

    #[test]
    fn a_longer_line_is_wider() {
        let Some(mut s) = font() else {
            return;
        };

        let short = s.width("AI Brain");
        let long = s.width("Open AI Brain");

        assert!(long > short, "{long} must be greater than {short}");
        assert!(short > 0.0);
        assert_eq!(s.width(""), 0.0);
    }

    /// Umlauts and the ellipsis show up in labels. A font that lacks them
    /// draws empty boxes — that should stand out.
    #[test]
    fn umlauts_and_ellipsis_are_drawn() {
        let Some(mut s) = font() else {
            return;
        };

        for c in ['ö', 'ä', 'ü', '…', 'L'] {
            let mut pixels = 0usize;
            s.draw_text(&c.to_string(), 0.0, 20.0, |_, _, d| {
                if d > 0 {
                    pixels += 1;
                }
            });

            assert!(pixels > 0, "{c} was not drawn");
        }
    }

    /// The baseline sits centred in its row — with room above and below.
    #[test]
    fn the_baseline_is_centred() {
        let Some(s) = font() else {
            return;
        };

        let b = s.baseline(100.0, 40.0);

        assert!(b > 100.0 + s.ascent - 1.0, "too high: {b}");
        assert!(b < 140.0, "below the row: {b}");
        // The room above and below is the same.
        let above = b - s.ascent - 100.0;
        let below = 140.0 - (b + s.descent);
        assert!((above - below).abs() < 0.01, "above {above}, below {below}");
    }

    /// The text lands where it belongs: right of the pen position and above
    /// the baseline.
    #[test]
    fn the_text_starts_at_the_pen_position() {
        let Some(mut s) = font() else {
            return;
        };

        let (mut min_x, mut max_y) = (i32::MAX, i32::MIN);

        // A word WITHOUT descenders: `g`, `p` or `j` rightly hang below the
        // baseline, and with such a word this check would test a wrong
        // expectation instead of the code.
        s.draw_text("AI Brain", 40.0, 100.0, |x, y, _| {
            min_x = min_x.min(x);
            max_y = max_y.max(y);
        });

        assert!(min_x >= 38, "left edge at {min_x}, expected from 40");
        assert!(max_y <= 101, "bottom edge at {max_y}, baseline was 100");

        // And with a descender it goes lower — otherwise the above proves
        // nothing.
        let mut lowest = i32::MIN;
        s.draw_text("g", 40.0, 100.0, |_, y, _| lowest = lowest.max(y));
        assert!(lowest > 101, "g only reaches {lowest}");
    }
}
