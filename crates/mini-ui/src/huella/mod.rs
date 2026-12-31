//! Huella: one black, resizable, keyboard-accessible instrument per effect.
mod controls;
mod drawing;
mod monitor;
mod probe;
mod scene;
mod tape;

use crate::{
    kit::{bold, font},
    Kit,
};
use controls::*;
use egui::{self, pos2, vec2, Align2, Color32, Key, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, TextureHandle, Ui};
use mini_core::Dsp;
use tape::Tape;
use windows_sys::core::{w, PCWSTR};
use windows_sys::Win32::System::Registry::{RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_DWORD, RRF_RT_REG_DWORD};

/// Logarithmic sampling shared by the EQ and filter response curves.
pub fn frequency(i: usize) -> f32 {
    20. * 1000f32.powf(i as f32 / 256.)
}

#[derive(Clone, Copy)]
pub enum Effect {
    Reverb {
        sync: usize,
        freeze: usize,
    },
    /// `curve` is the response right now. `base` is the one the knobs set, when modulation moves it.
    /// `sweep` holds the lowest and highest cutoff the modulation can reach, in Hz.
    Filter {
        curve: [f32; 257],
        base: Option<[f32; 257]>,
        cutoff: f32,
        sweep: [f32; 2],
        kind: usize,
        sync: usize,
    },
    Compressor,
    Saturation {
        curve: [f32; 257],
    },
    /// Voice 1 sets the effective delay scale. Each voice sweeps down by a fraction of its
    /// own center. Initial phases are in cycles, indexed by channel then voice.
    Chorus {
        sync: usize,
        hz: f32,
        voices: usize,
        shape: usize,
        centers_ms: [f32; 4],
        sweep: f32,
        phases: [[f32; 4]; 2],
    },
    /// `band` is the response of the selected band alone.
    Equalizer {
        curve: [f32; 257],
        band: [f32; 257],
        gains: [f32; 6],
        enabled: [bool; 6],
        movable: [bool; 6],
    },
    /// `mode` is 0 for Normal, 1 for Ping-pong and 2 for Cross.
    Delay {
        ms: [f32; 2],
        link: usize,
        sync: usize,
        right: usize,
        mode: usize,
    },
}

/// A measured view beside the main drawing. It opens on demand and starts closed.
pub enum Lens {
    None,
    /// Impulse response and stereo field. `predelay` is in seconds. `fixed` holds the plain
    /// values that leave only the wet signal in the measurement.
    Space {
        width: usize,
        freeze: usize,
        predelay: f32,
        fixed: &'static [(usize, f32)],
    },
    /// Static output level in dB for inputs from -60 to 0 dB.
    Transfer {
        curve: [f32; 121],
        knee: f32,
    },
    /// One cycle and harmonics of a test tone.
    Harmonics {
        fixed: &'static [(usize, f32)],
    },
    /// Response in dB right now for a side (0 L, 1 R) and a frequency. Only called while open.
    Comb {
        response: Box<dyn Fn(usize, f32) -> f32>,
    },
}
pub struct Panel {
    pub effect: Effect,
    pub lens: Lens,
    pub axes: [usize; 2],
    pub quick: [usize; 4],
    pub icon: &'static [u8],
    pub hint: [&'static str; 2],
    pub title: [&'static str; 2],
    pub story: [&'static str; 2],
}

#[derive(Default, PartialEq, Eq)]
enum Page {
    #[default]
    Main,
    More,
    About,
    Presets,
}

#[derive(Default)]
pub struct Huella {
    page: Page,
    fields: Fields,
    tape: Tape,
    es: bool,
    logo: Option<TextureHandle>,
    cast: scene::Cast,
    print: drawing::Print,
    return_focus: bool,
    reduced: bool,
    checked: f64,
    still: bool,
}

fn texture(ui: &Ui, label: &str, png: &[u8]) -> TextureHandle {
    let mut reader = png::Decoder::new(std::io::Cursor::new(png)).read_info().expect("bundled artwork");
    let mut rgba = vec![0u8; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut rgba).expect("RGBA");
    let img = egui::ColorImage::from_rgba_unmultiplied([info.width as usize, info.height as usize], &rgba);
    ui.ctx().load_texture(label, img, egui::TextureOptions::LINEAR)
}

fn reduce_motion() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION};
    let mut animate: i32 = 1;
    // GET only. The editor never changes a system setting.
    unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&mut animate as *mut i32).cast(), 0) };
    animate == 0
}

/// The language picked in any MINI editor, for this Windows user. Host sessions never hold it.
const LANGUAGE: (PCWSTR, PCWSTR) = (w!("Software\\GVASTE\\MINI"), w!("Spanish"));

/// The picked language or, before any pick, the language of Windows.
fn spanish() -> bool {
    use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;
    let (mut picked, mut size) = (0u32, 4u32);
    let data = (&mut picked as *mut u32).cast();
    unsafe {
        if RegGetValueW(HKEY_CURRENT_USER, LANGUAGE.0, LANGUAGE.1, RRF_RT_REG_DWORD, std::ptr::null_mut(), data, &mut size) == 0 {
            picked != 0
        } else {
            // The low ten bits name the language, whatever the country.
            GetUserDefaultUILanguage() & 0x3ff == 0x0a
        }
    }
}

fn remember_spanish(on: bool) {
    let picked = u32::from(on);
    unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, LANGUAGE.0, LANGUAGE.1, REG_DWORD, (&picked as *const u32).cast(), 4) };
}

impl Huella {
    pub fn band(&self) -> usize {
        self.print.band.unwrap_or(2)
    }
    pub fn show<D: Dsp>(&mut self, k: &Kit, ui: &mut Ui, panel: Panel) {
        let now = ui.input(|i| i.time);
        if self.logo.is_none() {
            self.es = spanish();
            self.still = k.memory().reduce_motion;
            self.logo = Some(texture(ui, "wordmark", panel.icon));
            self.checked = now - 2.;
        }
        if now - self.checked > 1. {
            self.reduced = reduce_motion();
            self.checked = now;
        }
        self.tape.read::<D>(k.shared, now);
        ui.style_mut().visuals.selection.bg_fill = Color32::from_gray(80);
        ui.style_mut().visuals.selection.stroke = Stroke::new(1., WHITE);
        let c = Canvas::new(ui, self.es);
        c.p.rect_filled(c.bounds, 0, BLACK);
        if !self.fields.active() {
            if ui.input(|i| i.key_pressed(Key::Escape)) {
                if self.page == Page::Main {
                    self.tape.stop();
                    self.tape.selected = None;
                    self.tape.difference = false;
                } else {
                    self.go(Page::Main);
                }
            }
            if ui.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, Key::Z)) {
                k.undo()
            }
            if ui.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, Key::Y)) {
                k.redo()
            }
        }
        if matches!(panel.effect, Effect::Equalizer { .. }) && !self.fields.active() {
            for (i, key) in [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6].into_iter().enumerate() {
                if ui.input(|raw| raw.key_pressed(key)) {
                    self.print.band = Some(i);
                }
            }
        }
        if self.page == Page::Main && !k.on(k.shared.bypass_index()) {
            self.print.measure::<D>(k, &panel, now);
        }
        self.header(ui, &c, k);
        match self.page {
            Page::About => self.about(ui, &c, k, &panel),
            Page::Main => self.instrument(ui, &c, k, &panel),
            Page::More => self.detail(ui, &c, k, &panel),
            Page::Presets => {
                for (j, p) in k.presets.iter().enumerate() {
                    if c.button(ui, p.name, c.rect(207., 83. + j as f32 * 48., 306., 39.), p.name, !k.modified(j)) {
                        k.load_preset(j);
                        self.go(Page::Main);
                    }
                }
            }
        }
        if matches!(panel.effect, Effect::Equalizer { .. }) {
            if self.page != Page::More {
                self.print.solo = false;
            }
            k.shared
                .audition
                .store(if self.print.solo { self.band() as u32 + 1 } else { 0 }, std::sync::atomic::Ordering::Relaxed);
        }
        self.transport::<D>(ui, &c, k);
        self.fields.options(ui, &c, k);
    }
    fn go(&mut self, to: Page) {
        self.fields.close();
        self.return_focus = to == Page::Main;
        self.page = to;
    }
    fn header(&mut self, ui: &Ui, c: &Canvas, k: &Kit) {
        let logo = self.logo.as_ref().unwrap();
        let h = 23f32.min(202. / logo.aspect_ratio()) * c.scale;
        let w = h * logo.aspect_ratio();
        let mark = Rect::from_min_size(c.at(26., 32.) - vec2(0., h * 0.5), vec2(w, h));
        c.p.image(logo.id(), mark, Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)), WHITE);
        let brand = c.respond(ui, "brand", mark.expand(4.)).on_hover_text(c.tr("About", "Acerca de"));
        if self.return_focus {
            brand.request_focus();
            self.return_focus = false;
        }
        c.focus(&brand);
        if brand.clicked() {
            self.go(if self.page == Page::About { Page::Main } else { Page::About });
        }
        let bypass = k.shared.bypass_index();
        let off = k.on(bypass);
        let x = if self.page == Page::Main { 680. } else { 583. };
        let power = c.respond(ui, "bypass", c.rect(x - 16., 16., 32., 32.)).on_hover_text("Bypass");
        let color = if off { DIM } else { GREEN };
        let center = power.rect.center();
        c.p.add(Shape::line(
            (0..=30)
                .map(|j| {
                    let a = -1.03 + j as f32 * 0.173;
                    center + vec2(a.cos(), a.sin()) * 6.7 * c.scale
                })
                .collect(),
            Stroke::new(c.scale * 1.4, color),
        ));
        c.line(center - vec2(0., 8. * c.scale), center, 1.5, color);
        c.focus(&power);
        if power.clicked() {
            k.set(bypass, if off { 0. } else { 1. });
            self.tape.stop();
        }
        if self.page != Page::Main {
            c.label(596., 32., "Bypass", 10., INK);
            if c.button(ui, "close", c.rect(642., 17., 60., 30.), c.tr("Close  ×", "Cerrar  ×"), false) {
                self.go(Page::Main);
            }
            return;
        }
        let (slot, preset, undo, redo) = {
            let m = k.memory();
            (m.slot, m.preset, !m.undo[m.slot].is_empty(), !m.redo[m.slot].is_empty())
        };
        let match_preset = (0..k.presets.len()).find(|&j| !k.modified(j));
        let initial = match_preset.is_none() && k.initial();
        let index = match_preset.or(preset).filter(|&j| j < k.presets.len() && !initial);
        let count = k.presets.len();
        let label = match index {
            Some(j) => format!("{}{}", k.presets[j].name, if match_preset.is_none() { "  •" } else { "" }),
            None if initial => c.tr("Default", "Inicial").into(),
            None => c.tr("Custom", "Personalizado").into(),
        };
        if c.button(ui, "prev", c.rect(239., 17., 24., 30.), "‹", false) {
            k.load_preset((index.unwrap_or(0) + count - 1) % count)
        }
        if c.button(ui, "presets", c.rect(264., 17., 162., 30.), &label, false) {
            self.go(Page::Presets)
        }
        if c.button(ui, "next", c.rect(427., 17., 24., 30.), "›", false) {
            k.load_preset(index.map_or(0, |j| (j + 1) % count))
        }
        for (j, name) in ["A", "B"].iter().enumerate() {
            if c.button(ui, name, c.rect(463. + 26. * j as f32, 20., 24., 24.), name, j == slot) {
                k.select_slot(j)
            }
        }
        if c.button(ui, "copy", c.rect(514., 17., 46., 30.), "A → B", false) {
            k.copy_a_to_b()
        }
        for (j, enabled) in [undo, redo].into_iter().enumerate() {
            let x = 579. + j as f32 * 25.;
            let dir = if j == 0 { 1. } else { -1. };
            let r = c
                .respond(ui, if j == 0 { "undo" } else { "redo" }, c.rect(x - 12., 18., 24., 28.))
                .on_hover_text(if j == 0 { c.tr("Undo", "Deshacer") } else { c.tr("Redo", "Rehacer") });
            let color = if enabled { INK } else { DIM };
            let a = c.at(x - 5. * dir, 30.);
            c.line(a, c.at(x - 2. * dir, 27.), 1., color);
            c.line(a, c.at(x - 2. * dir, 33.), 1., color);
            c.p.add(Shape::line(
                vec![
                    a,
                    c.at(x + 2. * dir, 30.),
                    c.at(x + 5. * dir, 32.),
                    c.at(x + 5. * dir, 35.),
                    c.at(x + 3. * dir, 37.),
                    c.at(x - 1. * dir, 37.),
                ],
                Stroke::new(c.scale, color),
            ));
            c.focus(&r);
            if r.clicked() && enabled {
                if j == 0 {
                    k.undo()
                } else {
                    k.redo()
                }
            }
        }
        if c.button(ui, "details", c.rect(621., 17., 41., 30.), c.tr("More", "Más"), false) {
            self.go(Page::More)
        }
    }
    fn instrument(&mut self, ui: &mut Ui, c: &Canvas, k: &Kit, p: &Panel) {
        let [x, y] = p.axes;
        let mut first = caption(c, k, x);
        let mut split = None;
        match p.effect {
            Effect::Delay { link, sync, right, .. } => {
                first = if k.on(link) { c.tr("Time", "Tiempo") } else { c.tr("Time L", "Tiempo I") };
                for (i, xx, s) in [(sync, 93., "Sync"), (link, 141., "Link")] {
                    if c.button(ui, s, c.rect(xx, 67., 46., 21.), s, k.on(i)) {
                        k.set(i, if k.on(i) { 0. } else { 1. });
                        self.fields.close();
                    }
                }
                if !k.on(link) {
                    split = Some(right);
                }
            }
            Effect::Reverb { sync, freeze } => {
                toggle(ui, c, k, sync, 87., 40., "Sync");
                toggle(ui, c, k, freeze, 129., 58., c.tr("Freeze", "Fijar"));
            }
            Effect::Chorus { sync, .. } => toggle(ui, c, k, sync, 141., 46., "Sync"),
            // `x` is the band's frequency, two places after its switch.
            Effect::Equalizer { .. } => toggle(ui, c, k, x - 2, 141., 46., c.tr("On", "Activa")),
            _ => {}
        }
        if let Some(r) = split {
            self.fields.field(ui, c, k, x, c.rect(26., 88., 161., 40.), first, false);
            self.fields.field(ui, c, k, r, c.rect(26., 132., 161., 40.), c.tr("Time R", "Tiempo D"), false);
        } else {
            self.fields.field(ui, c, k, x, c.rect(26., 71., 161., 101.), first, true);
        }
        self.fields.field(ui, c, k, y, c.rect(26., 182., 161., 45.), caption(c, k, y), false);
        self.meters(c);
        self.print.show(ui, c, k, p, &self.tape, self.reduced || self.still);
        for (n, i) in p.quick.into_iter().enumerate() {
            self.fields.field(ui, c, k, i, c.rect(26. + n as f32 * 174., 306., 146., 47.), caption(c, k, i), false);
        }
    }
    fn meters(&self, c: &Canvas) {
        for (j, label) in [c.tr("IN", "ENT"), c.tr("OUT", "SAL")].into_iter().enumerate() {
            let y = 247. + j as f32 * 19.;
            c.label(26., y, label, 9., INK);
            let mut db = -96f32;
            for n in 0..2 {
                let d = 20. * self.tape.levels[2 * j + n].max(0.00001).log10();
                db = db.max(d);
                let start = 53.;
                let end = start + 101. * ((d + 60.) / 60.).clamp(0., 1.);
                let v = y - 2.5 + n as f32 * 5.;
                c.line(c.at(start, v), c.at(154., v), 2.7, DARK);
                for (x, z, col) in [
                    (start, 129., GREEN),
                    (129., 144., Color32::from_rgb(218, 214, 93)),
                    (144., 154., Color32::from_rgb(245, 159, 83)),
                ] {
                    if end > x {
                        c.line(c.at(x, v), c.at(end.min(z), v), 2.7, col);
                    }
                }
            }
            c.text(c.at(187., y), Align2::RIGHT_CENTER, &if db < -75. { "–".into() } else { c.local(db, 1) }, 10., INK, true);
        }
        c.label(26., 283., "dBFS", 9., SOFT);
        for (x, v) in [(113., "−24"), (134., "−12"), (153., "0")] {
            c.text(c.at(x, 283.), Align2::CENTER_CENTER, v, 9., SOFT, false);
        }
    }
    fn bands(&mut self, ui: &Ui, c: &Canvas, x: f32, y: f32) {
        for i in 0..6 {
            let label = (i + 1).to_string();
            if c.button(ui, &label, c.rect(x + i as f32 * 34., y, 30., 30.), &label, self.band() == i) {
                self.fields.close();
                self.print.band = Some(i);
            }
        }
    }
    fn detail(&mut self, ui: &mut Ui, c: &Canvas, k: &Kit, p: &Panel) {
        let eq = matches!(p.effect, Effect::Equalizer { .. });
        let mut n = 0;
        if eq {
            c.label(26., 91., c.tr("Band", "Banda"), 12., INK);
            self.bands(ui, c, 90., 76.);
            if c.button(ui, "solo", c.rect(316., 76., 70., 30.), "Solo", self.print.solo) {
                self.print.solo = !self.print.solo;
            }
            c.label(407., 91., c.tr("Solo ends when you close this view.", "Solo termina al cerrar esta vista."), 11., SOFT);
            c.label(207., 265., c.tr("Spectrum", "Espectro"), 11., SOFT);
            for (j, label) in [c.tr("Off", "No"), "Pre", "Post", c.tr("Both", "Ambos")].into_iter().enumerate() {
                if c.button(ui, label, c.rect(360. + j as f32 * 55., 246., 52., 38.), label, self.print.analyze.unwrap_or(2) == j)
                {
                    self.print.analyze = Some(j);
                }
            }
            n = 4;
        }
        for (i, d) in k.shared.defs.iter().take(k.shared.bypass_index()).enumerate() {
            let hide = match p.effect {
                Effect::Delay { sync, .. } => {
                    matches!(d.key, "time_l" | "time_r") && k.on(sync) || matches!(d.key, "note_l" | "note_r") && !k.on(sync)
                }
                Effect::Reverb { sync, .. } => d.key == if k.on(sync) { "predelay" } else { "predelay_note" },
                Effect::Filter { sync, .. } => d.key == if k.on(sync) { "lfo_rate" } else { "lfo_note" },
                Effect::Chorus { sync, .. } => d.key == if k.on(sync) { "rate" } else { "note" },
                Effect::Equalizer { .. } => i < 36 && i / 6 != self.band(),
                _ => false,
            };
            if hide {
                continue;
            }
            let rect = c.rect(26. + (n % 4) as f32 * 171., 77. + (n / 4) as f32 * 56., 150., 46.);
            self.fields.field(ui, c, k, i, rect, caption(c, k, i), false);
            n += 1;
        }
        c.label(
            26.,
            329.,
            c.tr(
                "Click a value to type. Shift for fine control. Double-click a slider to reset.",
                "Tocá un valor para escribirlo. Shift afina el ajuste. Doble clic en la barra para restablecer.",
            ),
            11.,
            SOFT,
        );
    }
    fn about(&mut self, ui: &mut Ui, c: &Canvas, k: &Kit, p: &Panel) {
        self.cast.draw(ui, c, k, p, &self.tape, self.reduced || self.still);
        c.text(c.at(181., 307.), Align2::CENTER_CENTER, c.tr("Made by GVASTE", "Hecho por GVASTE"), 10., INK, true);
        c.text(c.at(181., 322.), Align2::CENTER_CENTER, "Windows  ·  VST3 / CLAP", 9., SOFT, false);
        c.text(c.at(379., 143.), Align2::LEFT_CENTER, p.title[c.es as usize], 23., INK, true);
        let body = c.p.layout(p.story[c.es as usize].to_owned(), font(12.4 * c.scale), SOFT, c.rect(379., 0., 315., 0.).width());
        c.p.galley(c.at(379., 164.), body, SOFT);
        let axes = match p.effect {
            Effect::Chorus { .. } => [p.quick[1], p.axes[1]],
            Effect::Reverb { .. } => [p.axes[1], p.axes[0]],
            _ => p.axes,
        };
        for (j, i) in axes.into_iter().enumerate() {
            if j == 0 && matches!(p.effect, Effect::Equalizer { .. }) {
                c.label(379., 234., c.tr("Band", "Banda"), 11., INK);
                self.bands(ui, c, 493., 218.);
                continue;
            }
            self.fields.field(ui, c, k, i, c.rect(379., 217. + j as f32 * 52., 315., 45.), caption(c, k, i), false);
        }
        if c.button(
            ui,
            "motion",
            c.rect(379., 325., 152., 26.),
            c.tr("Reduce motion", "Reducir movimiento"),
            self.still || self.reduced,
        ) && !self.reduced
        {
            self.still = !self.still;
            k.memory().reduce_motion = self.still;
        }
        // Named in the language it switches to, so either reader finds it.
        if c.button(ui, "lang", c.rect(541., 325., 84., 26.), c.tr("Español", "English"), false) {
            self.es = !self.es;
            remember_spanish(self.es);
            self.fields.close();
        }
    }
    fn transport<D: Dsp>(&mut self, ui: &Ui, c: &Canvas, k: &Kit) {
        let t = &mut self.tape;
        let r = c.respond(ui, "play", c.rect(25., 382., 40., 40.)).on_hover_text(c.tr(
            "Cue on the Windows output. Pause the host first.",
            "Escuchá por la salida de Windows. Antes, pausá el reproductor.",
        ));
        let at = r.rect.center();
        c.p.circle_filled(at, 18.5 * c.scale, if t.len() == 0 { DIM } else { INK });
        if t.monitor.playing() {
            for a in [-3., 3.] {
                c.line(at + vec2(a, -6.) * c.scale, at + vec2(a, 6.) * c.scale, 2.5, BLACK);
            }
        } else {
            c.p.add(Shape::convex_polygon(
                [(-4., -6.), (6., 0.), (-4., 6.)].map(|(x, y)| at + vec2(x, y) * c.scale).to_vec(),
                BLACK,
                Stroke::NONE,
            ));
        }
        c.focus(&r);
        if r.clicked() {
            if t.monitor.playing() {
                t.stop()
            } else {
                t.play::<D>(k.shared)
            }
        }
        let state = if t.monitor.failed {
            c.tr("No output", "Sin salida")
        } else if t.monitor.playing() {
            c.tr("Listening", "Escucha")
        } else if t.selected.is_some() {
            c.tr("Isolated", "Aislado")
        } else if t.len() == 0 {
            c.tr("No audio", "Sin audio")
        } else {
            c.tr("Input", "Entrada")
        };
        c.text(c.at(75., 394.), Align2::LEFT_CENTER, state, 12., INK, true);
        c.label(75., 413., &format!("{:.0} BPM · {} s", t.tempo, c.local(t.duration(), 1)), 10., SOFT);
        let lag = k.shared.telemetry.latency.load(std::sync::atomic::Ordering::Relaxed);
        if lag > 0 {
            let ms = lag as f32 * 1000. / k.shared.sample_rate();
            c.label(75., 428., &format!("{} {} ms", c.tr("Latency", "Latencia"), c.local(ms, 1)), 10., SOFT);
        }
        c.label(193., 381., c.tr("Pick a hit to isolate", "Elegí un golpe para aislar"), 10., SOFT);
        if c.button(ui, "all", c.rect(498., 372., 96., 20.), c.tr("Whole phrase", "Frase entera"), t.whole) {
            t.whole = t.selected.is_some() || !t.whole;
            t.selected = None;
            t.stop();
        }
        let wave = c.rect(193., 394., 401., 36.);
        let r = c.respond(ui, "tape", wave);
        let select = |t: &Tape, pos: usize| t.hits.partition_point(|&h| h <= pos).saturating_sub(1);
        if !t.hits.is_empty() {
            let choice = if r.clicked() {
                let f = r.interact_pointer_pos().map(|pt| (pt.x - wave.left()) / wave.width()).unwrap_or(0.);
                Some(select(t, (t.len() as f32 * f) as usize))
            } else if r.has_focus() && ui.input(|i| i.key_pressed(Key::ArrowRight)) {
                Some((t.selected.map_or(0, |i| i + 1)) % t.hits.len())
            } else if r.has_focus() && ui.input(|i| i.key_pressed(Key::ArrowLeft)) {
                Some((t.selected.unwrap_or(0) + t.hits.len() - 1) % t.hits.len())
            } else {
                None
            };
            if let Some(i) = choice {
                t.selected = if t.selected == Some(i) && r.clicked() { None } else { Some(i) };
                t.whole = false;
                r.request_focus();
                if t.selected.is_some() || t.monitor.playing() {
                    t.render::<D>(k.shared, t.monitor.playing())
                } else {
                    t.stop();
                }
            }
        }
        let range = t.range();
        if t.selected.is_some() && t.len() != 0 {
            let x = |i: usize| wave.left() + wave.width() * i as f32 / t.len() as f32;
            c.p.rect_filled(Rect::from_min_max(pos2(x(range.start), wave.top()), pos2(x(range.end), wave.bottom())), 2, DARK);
        }
        let peak = t.bins.iter().copied().fold(0.025, f32::max);
        for (i, v) in t.bins.iter().enumerate() {
            let fraction = i as f32 / tape::BINS as f32;
            let x = wave.left() + fraction * wave.width();
            let h = (wave.height() * 0.46 * v / peak).max(0.45);
            let col = if t.len() == 0 {
                DIM
            } else if range.contains(&((fraction * t.len() as f32) as usize)) {
                INK
            } else {
                DIM
            };
            c.line(pos2(x, wave.center().y - h), pos2(x, wave.center().y + h), 1.05, col);
        }
        if t.monitor.playing() && !self.reduced && !self.still {
            // The cue starts at the selected hit. It rests at the end while the tail rings out.
            let at = (range.start + t.position()).min(range.end);
            let x = wave.left() + wave.width() * at as f32 / t.len().max(1) as f32;
            c.line(pos2(x, wave.top()), pos2(x, wave.bottom()), 1.5, WHITE);
        }
        c.focus(&r);
        let delta = c.rect(615., 380., 79., 45.);
        c.p.rect_filled(delta, 3, Color32::from_gray(24));
        let r = c.respond(ui, "difference", delta);
        if t.difference || r.hovered() {
            c.p.rect_filled(delta, 3, if t.difference { INK } else { DARK });
        }
        let tone = if t.difference { BLACK } else { INK };
        c.text(c.at(654.5, 412.), Align2::CENTER_CENTER, c.tr("Difference", "Diferencia"), 10., tone, true);
        for (j, h) in [2., 5., 8., 3., 1.5, 4., 6., 3., 1.].into_iter().enumerate() {
            let x = 646.5 + j as f32 * 2.;
            c.line(c.at(x, 394. - h * 0.7), c.at(x, 394. + h * 0.7), 1., tone);
        }
        c.focus_on(&r, t.difference);
        if r.clicked() {
            t.difference = !t.difference;
            if t.monitor.playing() {
                t.play::<D>(k.shared)
            }
        }
    }
}
fn toggle(ui: &Ui, c: &Canvas, k: &Kit, i: usize, x: f32, w: f32, label: &str) {
    if c.button(ui, k.shared.defs[i].key, c.rect(x, 67., w, 21.), label, k.on(i)) {
        k.set(i, if k.on(i) { 0. } else { 1. });
    }
}
fn caption<'a>(c: &Canvas, k: &'a Kit, i: usize) -> &'a str {
    let def = &k.shared.defs[i];
    let name = if def.name.starts_with("Band ") { ["On", "Type", "Frequency", "Gain", "Q", "Slope"][i % 6] } else { def.name };
    translate(c, name)
}
