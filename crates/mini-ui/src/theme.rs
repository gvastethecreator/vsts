//! The family look: spec 54's dark and light tokens, one accent per plugin, and the four surface
//! styles of miniplay's `surface.rs` (Flat, Relief, Console, Layers).

use std::time::{Duration, Instant};

use crate::egui::{epaint::Shadow, pos2, Color32, CornerRadius, Painter, Rect, Stroke, StrokeKind};
use mini_core::{Surface, Theme};

#[derive(Clone, Copy)]
pub struct Palette {
    pub light: bool,
    pub surface: Surface,
    pub bg: Color32,
    pub panel: Color32,
    pub panel2: Color32,
    pub well: Color32,
    pub line: Color32,
    pub line2: Color32,
    pub ink: Color32,
    pub mute: Color32,
    pub faint: Color32,
    pub accent: Color32,
    pub warn: Color32,
}

pub fn rgb(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// Linear mix in sRGB (close to the prototype's oklab `color-mix` for small amounts).
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let m = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8;
    Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}

pub fn alpha(c: Color32, a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (a.clamp(0.0, 1.0) * 255.0) as u8)
}

/// Windows' app theme (AppsUseLightTheme), read at most every two seconds.
fn system_light() -> bool {
    use std::sync::Mutex;
    static CACHE: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, light)) = *cache {
        if at.elapsed() < Duration::from_secs(2) {
            return light;
        }
    }
    let light = read_apps_use_light_theme().unwrap_or(false);
    *cache = Some((Instant::now(), light));
    light
}

fn read_apps_use_light_theme() -> Option<bool> {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
    let key: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize\0".encode_utf16().collect();
    let name: Vec<u16> = "AppsUseLightTheme\0".encode_utf16().collect();
    let mut value: u32 = 0;
    let mut size = 4u32;
    let status = unsafe { RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), (&mut value as *mut u32).cast(), &mut size) };
    (status == 0).then_some(value != 0)
}

impl Palette {
    /// `accent` is the plugin's (dark, light) pair.
    pub fn new(theme: Theme, surface: Surface, accent: (u32, u32)) -> Self {
        let light = match theme {
            Theme::Dark => false,
            Theme::Light => true,
            Theme::System => system_light(),
        };
        if light {
            Self {
                light,
                surface,
                bg: rgb(0xe9ebef),
                panel: rgb(0xfbfbfc),
                panel2: rgb(0xf1f2f5),
                well: rgb(0xe2e5ea),
                line: rgb(0xd5d8de),
                line2: rgb(0xbfc4cc),
                ink: rgb(0x1b1d21),
                mute: rgb(0x5c626c),
                faint: rgb(0x9aa0a9),
                accent: rgb(accent.1),
                warn: rgb(0xb98207),
            }
        } else {
            Self {
                light,
                surface,
                bg: rgb(0x0d0e10),
                panel: rgb(0x1b1d21),
                panel2: rgb(0x24272c),
                well: rgb(0x111215),
                line: rgb(0x2a2d33),
                line2: rgb(0x3a3e46),
                ink: rgb(0xe8e9ec),
                mute: rgb(0x8b9099),
                faint: rgb(0x5b6069),
                accent: rgb(accent.0),
                warn: rgb(0xf5b532),
            }
        }
    }

    pub fn accent_fill(&self, a: f32) -> Color32 {
        alpha(self.accent, a)
    }

    fn drop(&self) -> Color32 {
        if self.light { alpha(Color32::BLACK, 0.1) } else { alpha(Color32::BLACK, 0.55) }
    }

    fn highlight(&self) -> Color32 {
        if self.light { alpha(Color32::WHITE, 0.9) } else { alpha(Color32::WHITE, 0.08) }
    }

    /// The window background.
    pub fn page(&self, p: &Painter, rect: Rect) {
        let top = match self.surface {
            Surface::Flat => self.bg,
            Surface::Relief => mix(self.bg, Color32::WHITE, 0.08),
            Surface::Console => mix(self.bg, Color32::WHITE, 0.12),
            Surface::Layers => mix(self.bg, self.accent, 0.13),
        };
        let bottom = match self.surface {
            Surface::Console => mix(self.bg, Color32::WHITE, 0.06),
            _ => self.bg,
        };
        gradient(p, rect, top, bottom);
    }

    /// A card: the editor's main panel and group backgrounds.
    pub fn card(&self, p: &Painter, rect: Rect, radius: u8) {
        let r = CornerRadius::same(radius);
        match self.surface {
            Surface::Flat => {
                p.rect(rect, r, self.panel, Stroke::new(1.0_f32, self.line), StrokeKind::Inside);
            }
            Surface::Relief => {
                p.add(Shadow { offset: [0, 5], blur: 15, spread: 0, color: self.drop() }.as_shape(rect, r));
                p.rect_filled(rect, r, mix(self.panel, Color32::WHITE, 0.025));
                p.line_segment([pos2(rect.left() + 6.0, rect.top() + 0.5), pos2(rect.right() - 6.0, rect.top() + 0.5)], Stroke::new(1.0_f32, self.highlight()));
            }
            Surface::Console => {
                p.add(Shadow { offset: [0, 2], blur: 3, spread: 0, color: self.drop() }.as_shape(rect, r));
                p.rect(rect, r, mix(self.panel, Color32::WHITE, 0.05), Stroke::new(1.0_f32, self.line2), StrokeKind::Inside);
                p.line_segment([pos2(rect.left() + 6.0, rect.top() + 1.5), pos2(rect.right() - 6.0, rect.top() + 1.5)], Stroke::new(1.0_f32, self.highlight()));
            }
            Surface::Layers => {
                p.add(Shadow { offset: [0, 10], blur: 28, spread: 0, color: self.drop() }.as_shape(rect, r));
                p.rect(rect, r, mix(self.panel, self.accent, 0.04), Stroke::new(2.0_f32, if self.light { alpha(Color32::BLACK, 0.04) } else { alpha(Color32::WHITE, 0.05) }), StrokeKind::Inside);
            }
        }
    }

    /// A screen: the well behind live views.
    pub fn screen(&self, p: &Painter, rect: Rect) {
        let r = CornerRadius::same(6);
        let fill = match self.surface {
            Surface::Console => mix(self.well, Color32::BLACK, if self.light { 0.08 } else { 0.2 }),
            Surface::Layers => mix(self.well, self.accent, 0.08),
            _ => self.well,
        };
        p.rect_filled(rect, r, fill);
        if matches!(self.surface, Surface::Relief | Surface::Console) {
            // Inset shadow along the top edge.
            let depth = if self.surface == Surface::Console { 6.0 } else { 4.0 };
            let shade = alpha(Color32::BLACK, if self.light { 0.12 } else { 0.5 });
            gradient(p, Rect::from_min_max(rect.min + crate::egui::vec2(3.0, 0.0), pos2(rect.right() - 3.0, rect.top() + depth)), shade, alpha(Color32::BLACK, 0.0));
        }
    }

    /// A key: buttons, steps and LED keys. `on` lifts it to the accent.
    pub fn key(&self, p: &Painter, rect: Rect, hovered: bool) {
        let r = CornerRadius::same(5);
        let fill = if hovered { mix(self.panel2, self.ink, 0.06) } else { self.panel2 };
        match self.surface {
            Surface::Flat => {
                p.rect(rect, r, fill, Stroke::new(1.0_f32, self.line2), StrokeKind::Inside);
            }
            Surface::Relief | Surface::Layers => {
                p.add(Shadow { offset: [0, 1], blur: 2, spread: 0, color: self.drop() }.as_shape(rect, r));
                p.rect_filled(rect, r, fill);
            }
            Surface::Console => {
                p.add(Shadow { offset: [0, 2], blur: 3, spread: 0, color: alpha(Color32::BLACK, if self.light { 0.2 } else { 0.6 }) }.as_shape(rect, r));
                p.rect_filled(rect, r, mix(fill, Color32::WHITE, 0.08));
                p.line_segment([pos2(rect.left() + 3.0, rect.top() + 0.5), pos2(rect.right() - 3.0, rect.top() + 0.5)], Stroke::new(1.0_f32, alpha(Color32::WHITE, 0.1)));
            }
        }
    }
}

/// A vertical gradient over `rect`.
pub fn gradient(p: &Painter, rect: Rect, top: Color32, bottom: Color32) {
    use crate::egui::epaint::Mesh;
    let mut mesh = Mesh::default();
    mesh.colored_vertex(rect.left_top(), top);
    mesh.colored_vertex(rect.right_top(), top);
    mesh.colored_vertex(rect.left_bottom(), bottom);
    mesh.colored_vertex(rect.right_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 3, 2);
    p.add(mesh);
}
