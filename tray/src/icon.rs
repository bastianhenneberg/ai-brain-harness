//! The icon is drawn by us, not taken from the icon theme.
//!
//! ## Why not `icon_name`
//!
//! Theme icons (`network-offline`, `network-transmit-receive`) are less code
//! and look fine under a light theme; under a dark Omarchy theme they came
//! out **dark on dark** and could not be found. A theme provides a shape, but
//! no promise about the contrast to the bar.
//!
//! The obvious way out would be to detect the theme
//! (`~/.local/state/omarchy/current/`) and keep two icon sets. That solves
//! Omarchy and nothing else: KDE, GNOME and every bar with a translucent
//! background stay open, and macOS and Windows have no Omarchy theme at all.
//!
//! So we draw ourselves, with **both** contrast edges: inside the state's
//! colour, around it a white rim, around that a dark edge. On a dark bar the
//! white rim carries, on a light bar the dark edge. No theme knowledge
//! needed, and the same image also goes to the macOS and Windows bars.
//!
//! ## What the shape says
//!
//! * **Colour**: the connection: grey without credentials, blue connected,
//!   green transmitting, yellow on its way, red failing.
//! * **Fill**: the live relay: filled means on, hollow means off.
//!
//! Two statements in one icon, without text. Which colour means what is also
//! in the menu: the icon is the shortcut, not the only source.

use crate::ansicht::Farbe;

/// A drawn icon, RGBA, 8 bits per channel, not premultiplied.
pub struct Bild {
    pub kante: u32,
    pub rgba: Vec<u8>,
}

impl Bild {
    /// The same image as ARGB32 in network byte order, as
    /// `StatusNotifierItem` wants it.
    pub fn argb(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.rgba.len());

        for p in self.rgba.as_chunks::<4>().0 {
            out.extend_from_slice(&[p[3], p[0], p[1], p[2]]);
        }

        out
    }
}

/// How finely to smooth. 4×4 samples per pixel are enough at a 22 pixel
/// edge and cost nothing noticeable: drawing only happens when the state
/// changes.
const SAMPLES: u32 = 4;

/// The rings, from outside in, as a fraction of the edge length.
const R_EDGE: f32 = 0.48;
const R_RIM: f32 = 0.44;
const R_COLOUR: f32 = 0.40;
const R_HOLE: f32 = 0.26;

#[expect(
    clippy::cast_precision_loss,
    reason = "pixel coordinates are below the icon edge, a few dozen pixels"
)]
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "every channel is clamped to 0..=255 right before the cast"
)]
pub fn zeichnen(farbe: Farbe, gefuellt: bool, kante: u32) -> Bild {
    let (fr, fg, fb) = farbe.rgb();
    let centre = kante as f32 / 2.0;
    let k = kante as f32;

    let mut rgba = Vec::with_capacity((kante * kante * 4) as usize);

    for y in 0..kante {
        for x in 0..kante {
            // Sum premultiplied, otherwise an edge with alpha 0 pulls its
            // colour (black) into the mix.
            let mut sum = [0.0f32; 3];
            let mut alpha = 0.0f32;

            for py in 0..SAMPLES {
                for px in 0..SAMPLES {
                    let fx = x as f32 + (px as f32 + 0.5) / SAMPLES as f32;
                    let fy = y as f32 + (py as f32 + 0.5) / SAMPLES as f32;
                    let r = ((fx - centre).powi(2) + (fy - centre).powi(2)).sqrt() / k;

                    let (pr, pg, pb, pa) = layer(r, (fr, fg, fb), gefuellt);

                    sum[0] += f32::from(pr) * pa;
                    sum[1] += f32::from(pg) * pa;
                    sum[2] += f32::from(pb) * pa;
                    alpha += pa;
                }
            }

            let samples = (SAMPLES * SAMPLES) as f32;

            if alpha <= 0.0 {
                rgba.extend_from_slice(&[0, 0, 0, 0]);
                continue;
            }

            rgba.extend_from_slice(&[
                (sum[0] / alpha).round().clamp(0.0, 255.0) as u8,
                (sum[1] / alpha).round().clamp(0.0, 255.0) as u8,
                (sum[2] / alpha).round().clamp(0.0, 255.0) as u8,
                (alpha / samples * 255.0).round().clamp(0.0, 255.0) as u8,
            ]);
        }
    }

    Bild { kante, rgba }
}

/// Which colour lies at this distance (fraction of the edge)?
fn layer(r: f32, colour: (u8, u8, u8), filled: bool) -> (u8, u8, u8, f32) {
    let (fr, fg, fb) = colour;

    if r > R_EDGE {
        return (0, 0, 0, 0.0);
    }

    if r > R_RIM {
        // Dark edge: carries on a light bar.
        return (0x10, 0x14, 0x18, 0.62);
    }

    if r > R_COLOUR {
        // White rim: carries on a dark bar.
        return (0xff, 0xff, 0xff, 0.94);
    }

    if r > R_HOLE || filled {
        return (fr, fg, fb, 1.0);
    }

    // The hole stays empty: that tells "relay off" from "on" without using
    // up a second colour.
    (0, 0, 0, 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(b: &Bild, x: u32, y: u32) -> (u8, u8, u8, u8) {
        let i = ((y * b.kante + x) * 4) as usize;
        (b.rgba[i], b.rgba[i + 1], b.rgba[i + 2], b.rgba[i + 3])
    }

    #[test]
    fn size_fits() {
        let b = zeichnen(Farbe::Blau, false, 22);
        assert_eq!(b.rgba.len(), 22 * 22 * 4);
        assert_eq!(b.argb().len(), 22 * 22 * 4);
    }

    /// The centre tells on from off: that is all the fill does.
    #[test]
    fn hollow_has_a_hole_filled_does_not() {
        let hollow = zeichnen(Farbe::Blau, false, 22);
        let full = zeichnen(Farbe::Gruen, true, 22);

        assert_eq!(pixel(&hollow, 11, 11).3, 0);
        assert_eq!(pixel(&full, 11, 11).3, 255);
    }

    /// The state colour has to really reach the ring.
    #[test]
    fn the_ring_carries_the_colour() {
        let b = zeichnen(Farbe::Rot, false, 22);
        let (r, g, _, a) = pixel(&b, 11, 4); // distance ≈ 0.32 of the edge

        assert_eq!(a, 255);
        assert!(r > 200 && g < 120, "expected red, got ({r},{g})");
    }

    /// Both contrast edges have to be there, otherwise the icon is only
    /// visible on one of the two kinds of bar.
    ///
    /// The whole column through the centre is checked, not a computed pixel:
    /// at a layer boundary the smoothing mixes both colours, and a test
    /// pointing at a boundary measures the smoothing instead of the edge, and
    /// fails at the next shift of a radius without anything being broken.
    #[test]
    fn white_rim_and_dark_edge() {
        let b = zeichnen(Farbe::Blau, true, 44);
        let mut rim = false;
        let mut edge = false;

        for y in 0..22 {
            let (r, g, bl, a) = pixel(&b, 22, y);

            if r > 230 && g > 230 && bl > 230 && a > 200 {
                rim = true;
            }

            if r < 90 && g < 90 && bl < 90 && a > 80 {
                edge = true;
            }
        }

        assert!(rim, "no white rim: invisible on a dark bar");
        assert!(edge, "no dark edge: invisible on a light bar");
    }

    /// The outside has to stay transparent: an icon with a background box
    /// looks wrong in every bar.
    #[test]
    fn the_corners_stay_empty() {
        let b = zeichnen(Farbe::Gruen, true, 22);
        assert_eq!(pixel(&b, 0, 0).3, 0);
        assert_eq!(pixel(&b, 21, 21).3, 0);
    }

    #[test]
    fn argb_reorders_the_channels_correctly() {
        let b = Bild {
            kante: 1,
            rgba: vec![1, 2, 3, 4],
        };

        assert_eq!(b.argb(), vec![4, 1, 2, 3]);
    }
}
