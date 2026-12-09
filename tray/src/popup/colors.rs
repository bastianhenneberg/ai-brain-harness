//! Colours and sizes of the menu window — taken from the theme, not invented.
//!
//! ## Where they come from
//!
//! Omarchy keeps the current theme under
//! `~/.local/state/omarchy/current/theme/` (a link to the chosen theme).
//! Three files matter here:
//!
//! | File | What |
//! |---|---|
//! | `<theme>/shell.toml` | the **surfaces**: `[bar]`, `[popups]`, `[controls]`, `[font]`, `[spacing]`, `[hyprland]` |
//! | `<theme>/colors.toml` | the base tones `shell.toml` refers to |
//! | `~/.config/omarchy/shell.toml` | the **user overlay** that survives every theme switch |
//!
//! The overlay matters: `omarchy display text size` writes exactly there,
//! namely `[font] base-size`. Omarchy derives **all** sizes from it — font
//! steps *and* spacing (`scale-with-font`). Reading only the theme file
//! draws a normal-sized menu next to an enlarged bar on a machine with a
//! larger text size. So the theme is read first and the overlay on top —
//! the same order as in `Commons/Color.qml` (`mergeShell`).
//!
//! ## Which numbers Omarchy's tray menu really uses
//!
//! Read off `Ui/PopupCard.qml` and `plugins/bar/widgets/Tray.qml`
//! (Omarchy 4.0.4-1, quickshell 0.3.1):
//!
//! | Place | Omarchy | here |
//! |---|---|---|
//! | Card padding | `Style.space(8)` | [`Style::padding`] |
//! | Border | `foreground` @ 0.45, `max(1, space(2))` | [`Style::border`], [`Style::border_width`] |
//! | Radius | `Style.cornerRadius` = Hyprland's `decoration:rounding` | [`Style::radius`] |
//! | Row | `Style.space(30)` | [`Style::line_height`] |
//! | Hover | `hoverFillFor(fg, fg)`, radius `max(2, radius)` | [`Style::selection`], [`Style::hover_radius`] |
//! | Separator | row `space(11)`, 1 px, inset `space(10)`, `popups.border` × 0.45 | [`Style::separator_height`] … |
//! | Check column | `space(22)`, text from `space(28)` | [`Style::check_column`], [`Style::text_indent`] |
//! | Font | `Style.font.bodySmall` = `round(base-size × 0.917)` | [`Style::font_size`] |
//! | Disabled | whole row `opacity: 0.45` | [`Style::disabled_opacity`] |
//! | Target width | `space(232)` | [`Style::target_width`] |
//!
//! **Important and surprising at first sight:** the tray menu sets `padding`
//! and the row height as *literals* (`Style.space(8)`, `Style.space(30)`),
//! not through the tokens `[spacing] popup-padding` and `popup-row-height`.
//! A theme that changes those tokens does **not** change Omarchy's tray
//! menu — so it must not change ours either; reading `popup-row-height`
//! would move the menu away from the bar it hangs off. What does come
//! through is `[spacing] scale` and `[font] base-size`: via `space()` both
//! enter every one of these numbers.
//!
//! ## Why a small reader of our own instead of the `toml` crate
//!
//! All we need is `[section]` plus `key = value` — no arrays, no nested
//! tables, no multi-line strings. A crate plus `serde` derive costs more
//! than it gives; these thirty lines do exactly that and, on a foreign file,
//! fall back to the defaults instead of failing.
//!
//! **Without a theme it still looks right.** Every value has a default
//! (a dark close to Tokyo Night), and a missing theme is the normal case on
//! every machine that is not Omarchy — waybar, KDE, GNOME.
//!
//! ## A theme switch is picked up by itself
//!
//! Nothing watches a file here. The menu window is its own process that
//! starts fresh on every click and calls [`Style::from_theme`]: there is no
//! state that could go stale. `omarchy theme set` swaps the content of
//! `current/theme` (the path stays the same), so the next opening reads the
//! new theme. A watcher would be effort for a case the design already covers.

use std::collections::HashMap;

/// A colour as drawn: premultiplied ARGB only comes when painting, here the
/// channels are kept separately.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    /// 0.0 invisible to 1.0 opaque.
    pub a: f32,
}

impl Color {
    pub const fn new(r: u8, g: u8, b: u8, a: f32) -> Self {
        Self { r, g, b, a }
    }

    /// The same colour with a different opacity.
    ///
    /// **Replaces** the opacity instead of multiplying it — exactly like
    /// `Util.alpha` in `Commons/Util.qml`, where every `*-alpha` of the theme
    /// comes from. Multiplying would fade a theme with a translucent default
    /// a second time.
    pub fn with_alpha(self, a: f32) -> Self {
        Self { a, ..self }
    }

    /// The same colour, faded by `factor` — for what Omarchy does with
    /// `opacity` on a whole row.
    pub fn faded(self, factor: f32) -> Self {
        Self {
            a: (self.a * factor).clamp(0.0, 1.0),
            ..self
        }
    }

    /// `#rrggbb`, `#rgb` or `#rrggbbaa`.
    ///
    /// Also `rgba(1a1b26ff)` — Hyprland writes colours that way, and
    /// `shell.toml` allows it for borders including gradients. Of a gradient
    /// we take the first tone: a gradient on a 2-pixel border is not what
    /// this window depends on.
    pub fn parse(value: &str) -> Option<Self> {
        let value = value.trim().trim_matches('"').trim();

        if let Some(rest) = value
            .strip_prefix("rgba(")
            .or_else(|| value.strip_prefix("rgb("))
        {
            let inner = rest.split(')').next()?.trim();
            return Self::from_hex(inner);
        }

        // A gradient: "#aaa #bbb 45deg" or "rgba(…) rgba(…) 45deg".
        let first = value.split_whitespace().next()?;

        Self::from_hex(first.trim_start_matches('#'))
    }

    fn from_hex(h: &str) -> Option<Self> {
        let h = h.trim().trim_start_matches('#');
        let byte = |i: usize| u8::from_str_radix(h.get(i..i + 2)?, 16).ok();

        match h.len() {
            3 => {
                let nibble = |i: usize| u8::from_str_radix(h.get(i..=i)?, 16).ok().map(|v| v * 17);
                Some(Self::new(nibble(0)?, nibble(1)?, nibble(2)?, 1.0))
            }
            6 => Some(Self::new(byte(0)?, byte(2)?, byte(4)?, 1.0)),
            8 => Some(Self::new(
                byte(0)?,
                byte(2)?,
                byte(4)?,
                f32::from(byte(6)?) / 255.0,
            )),
            _ => None,
        }
    }
}

/// Everything the window needs for drawing. All sizes are **logical**.
#[derive(Clone, Debug)]
pub struct Style {
    pub background: Color,
    pub border: Color,
    pub text: Color,
    /// The info rows at the top (connection, live link, status) — our
    /// addition, Omarchy's tray menu has none.
    pub text_dim: Color,
    pub separator: Color,
    /// The fill under the item the pointer is on.
    pub selection: Color,
    /// Font size = `Style.font.bodySmall`.
    pub font_size: f32,
    /// Height of a clickable row = `Style.space(30)`.
    pub line_height: f32,
    /// Height of an info row — see [`Style::text_dim`].
    pub info_height: f32,
    /// Height of the row whose middle holds the separator line = `space(11)`.
    pub separator_height: f32,
    /// Inset of the separator line from the content edge = `space(10)`.
    pub separator_indent: f32,
    /// Space between border and content = `space(8)`.
    pub padding: f32,
    /// Width of the column left of the text that holds the check mark = `space(22)`.
    pub check_column: f32,
    /// Where the text starts, from the content edge = `space(28)`.
    pub text_indent: f32,
    pub border_width: f32,
    /// Card radius = Hyprland's `decoration:rounding`.
    pub radius: f32,
    /// Radius of the hover fill = `max(2, radius)`.
    pub hover_radius: f32,
    /// The width of Omarchy's tray menu = `space(232)`.
    ///
    /// Omarchy's height cap (`space(420)`) is deliberately **not** here: it
    /// is needed there because a foreign program can register a menu with
    /// fifty items, and the card has a scroll bar for that. Our list is known
    /// and just under three hundred pixels tall; a cap without a scroll bar
    /// would cut items off instead of keeping them reachable.
    pub target_width: f32,
    /// Distance to the bar and the screen edge = Hyprland's
    /// `general:gaps_out` halved (`Style.gapsOut`).
    pub margin: f32,
    /// Opacity of a disabled row.
    pub disabled_opacity: f32,
}

impl Default for Style {
    /// The default when there is no theme.
    ///
    /// Deliberately not black on white: the tray lives in a bar, and bars are
    /// dark in the vast majority of cases. A light window on a dark screen
    /// is the worse mistake — the same point as with the icon ("dark on
    /// dark", see `symbol.rs`).
    ///
    /// The sizes are Omarchy's numbers at `base-size = 12` and
    /// `scale = 1.0`, i.e. what `space(px)` gives there without a theme.
    fn default() -> Self {
        let fg = Color::new(0xa9, 0xb1, 0xd6, 1.0);

        Self {
            background: Color::new(0x1a, 0x1b, 0x26, 1.0),
            border: fg.with_alpha(BORDER_ALPHA),
            text: fg,
            text_dim: fg.with_alpha(0.65),
            separator: Color::new(0x7a, 0xa2, 0xf7, 1.0).with_alpha(SEPARATOR_ALPHA),
            selection: fg.with_alpha(0.08),
            font_size: 11.0,
            line_height: 30.0,
            info_height: 22.0,
            separator_height: 11.0,
            separator_indent: 10.0,
            padding: 8.0,
            check_column: 22.0,
            text_indent: 28.0,
            border_width: 2.0,
            radius: 0.0,
            hover_radius: 2.0,
            target_width: 232.0,
            margin: 5.0,
            disabled_opacity: DISABLED_OPACITY,
        }
    }
}

/// The opacity Omarchy's tray menu draws its border with.
///
/// Literally in `Tray.qml`: `borderColor: Qt.rgba(fg.r, fg.g, fg.b, 0.45)`.
/// That is **not** `Color.popups.border` — the tray menu overrides it on
/// purpose. Taking `popups.border` (an opaque blue in the Tokyo Night theme)
/// gives a border no other flyout of the bar has.
const BORDER_ALPHA: f32 = 0.45;

/// The opacity of the separator line — `opacity: 0.45` on a rectangle in
/// `Color.popups.border`.
const SEPARATOR_ALPHA: f32 = 0.45;

/// `opacity: 0.45` on a whole disabled row.
const DISABLED_OPACITY: f32 = 0.45;

impl Style {
    /// Read the style from the running theme.
    ///
    /// Never fails: whatever is missing stays at the default. A menu that
    /// does not open at all because of an unreadable theme file would be the
    /// worse trade — this is only about colours.
    pub fn from_theme() -> Self {
        let values = ThemeValues::read();
        let mut style = Self::from_values(&values);

        // Radius and gap come from Hyprland, not from the theme — just like
        // in Omarchy (`Style.cornerRadius` from `decoration:rounding`,
        // `Style.gapsOut` from `general:gaps_out`, halved). A theme can bring
        // Hyprland's rounding, but the running value is what counts:
        // `omarchy toggle window-gaps` changes it without a theme switch.
        if let Some(r) = super::hyprland::rounding() {
            style.radius = r.clamp(0.0, 64.0);
            style.hover_radius = style.radius.max(2.0);
        }

        if let Some(l) = super::hyprland::gaps_out() {
            style.margin = l.clamp(0.0, 64.0);
        }

        style
    }

    /// The same style, but from a ready set of values — so the computation
    /// can be tested without a theme file on disk.
    fn from_values(values: &ThemeValues) -> Self {
        let mut style = Self::default();

        // ## The size computation, line by line from `Commons/Style.qml`
        //
        //   fontScale  = base-size / 12
        //   eff        = [spacing] scale × (scale-with-font ? fontScale : 1)
        //   space(px)  = max(1, round(px × eff))
        //   fontPx(m)  = max(1, round(base-size × m))
        //
        // `base-size` is the one number everything depends on. Only a floor
        // of 1 pixel, no ceiling: Omarchy deliberately has none ("if the
        // shell gets ridiculous, that's their call"), and a cap here would
        // mean a normal-sized menu next to a huge bar.
        let base = values
            .number("font", "base-size")
            .filter(|v| v.is_finite())
            .map_or(12.0, |v| v.max(1.0));

        let font_factor = base / 12.0;

        let with_font = values.flag("spacing", "scale-with-font").unwrap_or(true);

        let spacing_factor = values
            .number("spacing", "scale")
            .filter(|v| v.is_finite() && *v >= 0.0)
            .unwrap_or(1.0)
            * if with_font { font_factor } else { 1.0 };

        let space = |px: f32| (px * spacing_factor).round().max(1.0);
        let font_px = |factor: f32| (base * factor).round().max(1.0);

        style.font_size = values
            .number("font", "body-small")
            .filter(|v| v.is_finite() && *v > 0.0)
            .map_or_else(|| font_px(0.917), f32::round);

        style.line_height = space(30.0);
        style.info_height = space(22.0);
        style.separator_height = space(11.0);
        style.separator_indent = space(10.0);
        style.padding = space(8.0);
        style.check_column = space(22.0);
        style.text_indent = space(28.0);
        style.border_width = space(2.0).max(1.0);
        style.target_width = space(232.0);

        // ## The colours
        //
        // In Omarchy the menu text is the **bar** foreground (`Tray.qml`:
        // `root.foreground` → `bar.foreground` → `Color.bar.text`), not
        // `popups.text`. In the bundled themes both are the same tone; a
        // theme may separate them, and then our menu belongs to the bar it
        // drops from.
        let foreground = values
            .color("bar", "text")
            .or_else(|| values.color("popups", "text"))
            .unwrap_or(style.text);

        style.text = foreground;
        style.text_dim = foreground.with_alpha(0.65);
        style.border = foreground.with_alpha(BORDER_ALPHA);

        if let Some(f) = values.color("popups", "background") {
            style.background =
                f.with_alpha(values.number("popups", "background-alpha").unwrap_or(1.0));
        }

        // The separator is `Color.popups.border` at 0.45 — and `popups.border`
        // is itself a reference ("hyprland.active-border") with its own
        // alpha. The theme's opacity drops out because in Qt `opacity` sits on
        // the drawn rectangle; so we set it directly.
        if let Some(f) = values.color("popups", "border") {
            style.separator = f.with_alpha(SEPARATOR_ALPHA);
        }

        // The hover fill: `Style.hoverFillFor(fg, fg)` — colour from
        // `[controls] hover-cursor-color` (default: the foreground), opacity
        // from `[controls] hover-cursor-fill-alpha` (default 0.08). It is the
        // same token every bar button uses on hover; not
        // `menu.selected-background`, which is the *selection* colour in the
        // launcher — a different state.
        style.selection = values
            .color("controls", "hover-cursor-color")
            .or_else(|| values.color("style", "hover-cursor-color"))
            .unwrap_or(foreground)
            .with_alpha(
                values
                    .number("controls", "hover-cursor-fill-alpha")
                    .or_else(|| values.number("style", "hover-cursor-fill-alpha"))
                    .unwrap_or(0.08)
                    .clamp(0.0, 1.0),
            );

        style
    }
}

/// The values from `shell.toml`, theme and user overlay merged.
struct ThemeValues {
    values: HashMap<(String, String), String>,
}

impl ThemeValues {
    /// The theme first, then `~/.config/omarchy/shell.toml` on top.
    ///
    /// The order is that of `Color.mergeShell()`: user keys win, so a setting
    /// like the text size survives a theme switch.
    fn read() -> Self {
        let mut values = HashMap::new();

        if let Some(dir) = theme_dir() {
            values.extend(read_toml(&dir.join("shell.toml")));
        }

        if let Some(file) = user_shell() {
            values.extend(read_toml(&file));
        }

        Self { values }
    }

    #[cfg(test)]
    fn from_text(theme: &str, user: &str) -> Self {
        let mut values = parse_toml(theme);
        values.extend(parse_toml(user));

        Self { values }
    }

    /// Get the raw value and resolve a reference once.
    ///
    /// `shell.toml` refers to another key in the same file with
    /// "hyprland.active-border". Resolving once is enough; there are no
    /// chains there, and there must be no loop.
    fn raw(&self, section: &str, key: &str) -> Option<String> {
        let value = self.values.get(&(section.to_string(), key.to_string()))?;
        let raw = value.trim().trim_matches('"').to_string();

        if raw.starts_with('#') || raw.starts_with("rgb") {
            return Some(raw);
        }

        if let Some((s, k)) = raw.split_once('.') {
            if let Some(target) = self.values.get(&(s.to_string(), k.to_string())) {
                return Some(target.trim().trim_matches('"').to_string());
            }
        }

        Some(raw)
    }

    fn number(&self, section: &str, key: &str) -> Option<f32> {
        self.raw(section, key)?.parse::<f32>().ok()
    }

    fn color(&self, section: &str, key: &str) -> Option<Color> {
        Color::parse(&self.raw(section, key)?)
    }

    /// `true`/`1`/`yes`/`on` and their opposites — like `Style.boolToken`.
    fn flag(&self, section: &str, key: &str) -> Option<bool> {
        match self.raw(section, key)?.trim().to_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => Some(true),
            "false" | "0" | "no" | "off" => Some(false),
            _ => None,
        }
    }
}

/// The folder of the running theme — or nothing.
///
/// `Commons/Color.qml` builds the path as `$HOME/.local/state` plus
/// `/omarchy/current/theme`. We still honour `XDG_STATE_HOME`; whoever sets
/// it has a reason, and Omarchy only ignores it because it hard-codes the
/// path.
fn theme_dir() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            Some(
                std::path::PathBuf::from(std::env::var_os("HOME")?)
                    .join(".local")
                    .join("state"),
            )
        })?;

    let dir = base.join("omarchy").join("current").join("theme");

    dir.is_dir().then_some(dir)
}

/// `~/.config/omarchy/shell.toml` — the overlay that survives theme switches.
fn user_shell() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| Some(std::path::PathBuf::from(std::env::var_os("HOME")?).join(".config")))?;

    let file = base.join("omarchy").join("shell.toml");

    file.is_file().then_some(file)
}

/// `[section]` plus `key = value`, keyed by `(section, key)`.
///
/// Comments (`#`) and empty lines are dropped; values keep their quotes —
/// only the reader removes them, because a number has none.
fn read_toml(path: &std::path::Path) -> HashMap<(String, String), String> {
    let Ok(content) = std::fs::read_to_string(path) else {
        return HashMap::new();
    };

    parse_toml(&content)
}

fn parse_toml(content: &str) -> HashMap<(String, String), String> {
    let mut values = HashMap::new();
    let mut section = String::new();

    for line in content.lines() {
        let line = line.trim();

        if line.is_empty() || line.starts_with('#') {
            continue;
        }

        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name.trim().to_string();
            continue;
        }

        if let Some((key, value)) = line.split_once('=') {
            values.insert(
                (section.clone(), key.trim().to_string()),
                strip_comment(value).to_string(),
            );
        }
    }

    values
}

/// Cut off a comment after the value — but not a colour.
///
/// ## The trap
///
/// A plain `value.split('#').next()` is exactly wrong in a file full of
/// colours: `"#1a1b26"` becomes `"`. Every theme colour would become
/// unreadable — **silently**, because `Color::parse` then returns `None` and
/// `Style::from_theme` falls back to the default. The menu would work and look
/// the same in every theme.
///
/// Two rules, both read off `shell.toml`:
///
/// * If the value is quoted, it ends at the closing quote — whatever follows
///   is a comment.
/// * Otherwise a `#` only starts a comment if **whitespace precedes** it.
///   An unquoted `#1a1b26` stays intact, and `0.9   # with comment` loses its
///   comment.
fn strip_comment(value: &str) -> &str {
    let value = value.trim();

    if let Some(rest) = value.strip_prefix('"') {
        if let Some(end) = rest.find('"') {
            // The quotes stay; only the reader removes them, because a
            // number has none.
            return &value[..end + 2];
        }
    }

    // `false`, not `true`: a `#` at the start of the VALUE is a colour. A
    // comment line starts with `#`, but the reader dropped those before
    // getting here — this is only what stood right of the `=`.
    let mut after_space = false;

    for (i, c) in value.char_indices() {
        if c == '#' && after_space {
            return value[..i].trim_end();
        }

        after_space = c.is_whitespace();
    }

    value
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The colour stays intact, the comment goes.
    ///
    /// This check is why `strip_comment` is a function of its own: a
    /// `split('#')` inside the reader looked right and would have swallowed
    /// every theme colour.
    #[test]
    fn a_comment_is_dropped_a_colour_is_not() {
        assert_eq!(strip_comment(" \"#111222\" "), "\"#111222\"");
        assert_eq!(strip_comment(" \"#111222\"  # Kommentar"), "\"#111222\"");
        assert_eq!(strip_comment("#111222"), "#111222");
        assert_eq!(strip_comment("#111222 # weg"), "#111222");
        assert_eq!(strip_comment("0.9   # mit Kommentar"), "0.9");
        assert_eq!(strip_comment("1.0"), "1.0");
        assert_eq!(
            strip_comment("\"rgba(1a1b26ff) #aabbcc 45deg\""),
            "\"rgba(1a1b26ff) #aabbcc 45deg\""
        );
    }

    #[test]
    fn colours_in_every_notation() {
        assert_eq!(Color::parse("#1a1b26"), Some(Color::new(26, 27, 38, 1.0)));
        assert_eq!(
            Color::parse("  \"#1a1b26\" "),
            Some(Color::new(26, 27, 38, 1.0))
        );
        assert_eq!(Color::parse("#abc"), Some(Color::new(170, 187, 204, 1.0)));
        assert_eq!(
            Color::parse("rgba(1a1b26ff)"),
            Some(Color::new(26, 27, 38, 1.0))
        );

        // Translucent through the last two digits.
        let half = Color::parse("#1a1b2680").expect("eight digits");
        assert!((half.a - 0.5).abs() < 0.01, "{half:?}");

        // Of a gradient, the first tone.
        assert_eq!(
            Color::parse("#7aa2f7 #bb9af7 45deg"),
            Some(Color::new(0x7a, 0xa2, 0xf7, 1.0))
        );

        assert_eq!(Color::parse("hyprland.active-border"), None);
        assert_eq!(Color::parse(""), None);
    }

    #[test]
    fn the_small_reader_finds_section_and_key() {
        let file = std::env::temp_dir().join(format!(
            "ai-brain-tray-probe-{}-{}.toml",
            std::process::id(),
            "stil"
        ));

        std::fs::write(
            &file,
            "# Kopf\n\
             [popups]\n\
             background       = \"#111222\"\n\
             background-alpha = 0.9   # mit Kommentar\n\
             \n\
             [menu]\n\
             selected-text = \"#333444\"\n",
        )
        .expect("write");

        let values = read_toml(&file);
        let _ = std::fs::remove_file(&file);

        assert_eq!(
            values
                .get(&("popups".into(), "background".into()))
                .map(String::as_str),
            Some("\"#111222\"")
        );
        assert_eq!(
            values
                .get(&("popups".into(), "background-alpha".into()))
                .map(String::as_str),
            Some("0.9")
        );
        assert_eq!(
            values
                .get(&("menu".into(), "selected-text".into()))
                .map(String::as_str),
            Some("\"#333444\"")
        );
        // A key without a section would be a hit in "popups" — it is none.
        assert!(!values.contains_key(&(String::new(), "background".into())));
    }

    /// The default must be complete **without** a theme.
    ///
    /// Not a formality: on every machine that is not Omarchy there is no
    /// theme, and a window with a transparent background and invisible text
    /// would be the result there.
    #[test]
    fn without_a_theme_the_style_is_readable() {
        let s = Style::default();

        assert!(s.background.a > 0.9, "background must be opaque");
        assert!(s.text.a > 0.9, "text must be opaque");
        assert!(s.font_size >= 8.0 && s.line_height > s.font_size);
        // Text and background must not be the same tone.
        assert_ne!(
            (s.text.r, s.text.g, s.text.b),
            (s.background.r, s.background.g, s.background.b)
        );
    }

    /// The bundled Omarchy theme gives exactly the numbers in `Tray.qml`.
    ///
    /// This is the real proof of this module: not "some value arrives", but
    /// **the same** values as in quickshell. The numbers on the right are
    /// read off `Ui/PopupCard.qml` and `plugins/bar/widgets/Tray.qml`, at
    /// `base-size = 12` and `scale = 1.0`.
    #[test]
    fn the_omarchy_theme_gives_omarchys_sizes() {
        let theme = "\
            [bar]\n\
            text = \"#a9b1d6\"\n\
            [popups]\n\
            background = \"#1a1b26\"\n\
            background-alpha = 1.0\n\
            border = \"hyprland.active-border\"\n\
            border-alpha = 1.0\n\
            [hyprland]\n\
            active-border = \"#7aa2f7\"\n\
            [controls]\n\
            hover-cursor-color = \"#a9b1d6\"\n\
            hover-cursor-fill-alpha = 0.08\n\
            [spacing]\n\
            scale = 1.0\n\
            scale-with-font = true\n\
            [font]\n\
            base-size = 12\n";

        let s = Style::from_values(&ThemeValues::from_text(theme, ""));

        // Sizes: Style.space(px) at eff = 1.0, and bodySmall = 12 × 0.917.
        assert_eq!(s.font_size, 11.0, "font.bodySmall");
        assert_eq!(s.line_height, 30.0, "space(30)");
        assert_eq!(s.separator_height, 11.0, "space(11)");
        assert_eq!(s.separator_indent, 10.0, "space(10)");
        assert_eq!(s.padding, 8.0, "space(8)");
        assert_eq!(s.check_column, 22.0, "space(22)");
        assert_eq!(s.text_indent, 28.0, "space(28)");
        assert_eq!(s.border_width, 2.0, "max(1, space(2))");
        assert_eq!(s.target_width, 232.0, "space(232)");

        // Colours.
        assert_eq!(s.text, Color::new(0xa9, 0xb1, 0xd6, 1.0), "bar.text");
        assert_eq!(
            s.border,
            Color::new(0xa9, 0xb1, 0xd6, 0.45),
            "border is the foreground at 0.45, NOT popups.border"
        );
        assert_eq!(
            s.separator,
            Color::new(0x7a, 0xa2, 0xf7, 0.45),
            "separator is popups.border (the reference here) at 0.45"
        );
        assert_eq!(
            s.selection,
            Color::new(0xa9, 0xb1, 0xd6, 0.08),
            "hover is hover-cursor-color at hover-cursor-fill-alpha"
        );
        assert_eq!(s.background, Color::new(0x1a, 0x1b, 0x26, 1.0));
    }

    /// A larger text size scales font **and** spacing.
    ///
    /// `omarchy display text size` writes `[font] base-size` into the USER
    /// file, not the theme. Reading only the theme draws a normal-sized menu
    /// next to an enlarged bar.
    #[test]
    fn the_user_overlay_wins_and_scales() {
        let theme = "[font]\nbase-size = 12\n[spacing]\nscale = 1.0\nscale-with-font = true\n";
        let user = "[font]\nbase-size = 18\n";

        let s = Style::from_values(&ThemeValues::from_text(theme, user));

        // 18/12 = 1.5.
        assert_eq!(s.font_size, 17.0, "round(18 × 0.917)");
        assert_eq!(s.line_height, 45.0, "round(30 × 1.5)");
        assert_eq!(s.padding, 12.0, "round(8 × 1.5)");
        assert_eq!(s.check_column, 33.0, "round(22 × 1.5)");
        assert_eq!(s.border_width, 3.0, "round(2 × 1.5)");
    }

    /// `scale-with-font = false` separates the two factors again.
    #[test]
    fn spacing_can_detach_from_the_font() {
        let theme = "\
            [font]\nbase-size = 24\n\
            [spacing]\nscale = 1.0\nscale-with-font = false\n";

        let s = Style::from_values(&ThemeValues::from_text(theme, ""));

        assert_eq!(s.font_size, 22.0, "the font grows");
        assert_eq!(s.line_height, 30.0, "the spacing does not");
    }

    /// A theme that sets `[spacing] popup-row-height` must NOT change our
    /// menu — Omarchy's tray menu sets its row height as a literal and does
    /// not read the token.
    ///
    /// Reading the token looks like loyalty to the theme and is the
    /// opposite: a row height that reaches Omarchy's dropdowns but not its
    /// tray menu.
    #[test]
    fn popup_row_height_in_the_theme_has_no_effect() {
        let theme = "\
            [font]\nbase-size = 12\n\
            [spacing]\nscale = 1.0\npopup-row-height = 44\npopup-padding = 20\n";

        let s = Style::from_values(&ThemeValues::from_text(theme, ""));

        assert_eq!(s.line_height, 30.0);
        assert_eq!(s.padding, 8.0);
    }

    /// A set `[font] body-small` beats the derived step.
    #[test]
    fn a_pinned_font_step_wins() {
        let theme = "[font]\nbase-size = 12\nbody-small = 15\n";

        let s = Style::from_values(&ThemeValues::from_text(theme, ""));

        assert_eq!(s.font_size, 15.0);
    }
}
