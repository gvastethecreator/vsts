//! miniplay's surfaces: neutral OKLCH grays at the same lightness levels the app uses, no
//! borders, 12 px corners, and one accent per plugin.

use crate::egui::Color32;

#[derive(Clone, Copy)]
pub struct Palette {
    pub light: bool,
    /// Window background (miniplay's card level).
    pub bg: Color32,
    /// Panels and live views (popover level).
    pub panel: Color32,
    /// Knob bodies and buttons (active level).
    pub raised: Color32,
    /// Knob tracks, grid lines (secondary level).
    pub track: Color32,
    pub ink: Color32,
    pub quiet: Color32,
    pub accent: Color32,
    /// The accent for thin lines and text on `panel` (darker in light mode for contrast).
    pub accent_ink: Color32,
    /// A second, contrasting series colour (dry signal, left channel, ...).
    pub second: Color32,
}

/// sRGB gray for an OKLCH lightness with no chroma.
fn gray(l: f32) -> Color32 {
    let linear = l * l * l;
    let srgb = if linear <= 0.003_130_8 { 12.92 * linear } else { 1.055 * linear.powf(1.0 / 2.4) - 0.055 };
    let v = (srgb.clamp(0.0, 1.0) * 255.0).round() as u8;
    Color32::from_rgb(v, v, v)
}

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let m = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8;
    Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}

impl Palette {
    pub fn new(light: bool, accent: u32) -> Self {
        let accent = Color32::from_rgb((accent >> 16) as u8, (accent >> 8) as u8, accent as u8);
        if light {
            Self {
                light,
                bg: gray(0.97),
                panel: gray(1.0),
                raised: gray(0.94),
                track: gray(0.87),
                ink: gray(0.23),
                quiet: gray(0.45),
                accent,
                accent_ink: mix(accent, Color32::BLACK, 0.3),
                second: gray(0.62),
            }
        } else {
            Self {
                light,
                bg: gray(0.135),
                panel: gray(0.17),
                raised: gray(0.21),
                track: gray(0.26),
                ink: gray(0.94),
                quiet: gray(0.66),
                accent,
                accent_ink: accent,
                second: gray(0.5),
            }
        }
    }

    /// The accent at `alpha` (0..1), for fills under curves.
    pub fn accent_fill(&self, alpha: f32) -> Color32 {
        Color32::from_rgba_unmultiplied(self.accent.r(), self.accent.g(), self.accent.b(), (alpha * 255.0) as u8)
    }

    pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
        mix(a, b, t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grays_follow_oklch_lightness() {
        assert_eq!(gray(0.0), Color32::from_rgb(0, 0, 0));
        assert_eq!(gray(1.0), Color32::from_rgb(255, 255, 255));
        // OKLCH L 0.5 is sRGB ~#636363.
        assert!((i32::from(gray(0.5).r()) - 0x63).abs() <= 1);
    }
}
