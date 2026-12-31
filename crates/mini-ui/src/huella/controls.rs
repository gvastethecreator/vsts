use super::*;
use mini_core::Kind;
pub(super) const INK: Color32 = Color32::from_gray(236);
pub(super) const SOFT: Color32 = Color32::from_gray(172);
pub(super) const DIM: Color32 = Color32::from_gray(94);
pub(super) const DARK: Color32 = Color32::from_gray(30);
pub(super) const BLACK: Color32 = Color32::BLACK;
pub(super) const WHITE: Color32 = Color32::WHITE;
pub(super) const GREEN: Color32 = Color32::from_rgb(82, 203, 125);
/// The right channel next to the left one.
pub(super) const SIDE: Color32 = Color32::from_gray(140);
/// Measured amounts: reduction, even harmonics and live levels.
pub(super) const GOLD: Color32 = Color32::from_rgb(222, 206, 68);

pub(super) struct Canvas {
    pub p: Painter,
    pub bounds: Rect,
    pub scale: f32,
    pub es: bool,
}
impl Canvas {
    pub fn new(ui: &Ui, es: bool) -> Self {
        let bounds = ui.max_rect();
        Self { p: ui.painter().clone(), bounds, scale: (bounds.width() / 720.).min(bounds.height() / 450.), es }
    }
    pub fn at(&self, x: f32, y: f32) -> Pos2 {
        self.bounds.min + vec2(self.bounds.width() * x / 720., self.bounds.height() * y / 450.)
    }
    pub fn rect(&self, x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect::from_min_max(self.at(x, y), self.at(x + w, y + h))
    }
    pub fn tr<'a>(&self, en: &'a str, es: &'a str) -> &'a str {
        if self.es {
            es
        } else {
            en
        }
    }
    pub fn text(&self, at: Pos2, align: Align2, s: &str, sz: f32, c: Color32, heavy: bool) -> Rect {
        let font = if heavy { bold(sz * self.scale) } else { font(sz * self.scale) };
        self.p.text(at, align, s, font, c)
    }
    pub fn label(&self, x: f32, y: f32, s: &str, sz: f32, c: Color32) {
        self.text(self.at(x, y), Align2::LEFT_CENTER, s, sz, c, false);
    }
    pub fn line(&self, a: Pos2, b: Pos2, w: f32, c: Color32) {
        self.p.line_segment([a, b], Stroke::new(self.scale * w, c));
    }
    pub fn focus(&self, r: &Response) {
        self.focus_on(r, false);
    }
    /// A lit control is as bright as the focus bar, so the bar moves just below it.
    pub fn focus_on(&self, r: &Response, lit: bool) {
        if r.has_focus() {
            let rect = r.rect.translate(vec2(0., if lit { 4. } else { 0. }));
            self.p.rect_filled(Rect::from_min_max(rect.left_bottom() - vec2(0., 2.), rect.right_bottom()), 0, WHITE);
        }
    }
    pub fn respond(&self, ui: &Ui, key: &str, rect: Rect) -> Response {
        let r = ui.interact(rect, ui.scope_id().with(key), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        if r.clicked() {
            r.request_focus()
        }
        r
    }
    pub fn button(&self, ui: &Ui, key: &str, rect: Rect, label: &str, on: bool) -> bool {
        let r = self.respond(ui, key, rect);
        if on || r.hovered() {
            self.p.rect_filled(rect, 3, if on { INK } else { DARK });
        }
        self.text(rect.center(), Align2::CENTER_CENTER, label, 11., if on { BLACK } else { INK }, true);
        self.focus_on(&r, on);
        r.clicked()
    }
    pub fn pin(&self, at: Pos2, n: Option<usize>, on: bool) {
        self.p.circle_filled(at, 10.8 * self.scale, BLACK);
        self.p.circle_filled(at, 8.1 * self.scale, if on { WHITE } else { DIM });
        if let Some(n) = n {
            self.text(at, Align2::CENTER_CENTER, &n.to_string(), 10., if on { BLACK } else { WHITE }, true);
        } else {
            self.p.circle_filled(at, 3.4 * self.scale, BLACK);
        }
    }
    pub fn local(&self, n: f32, digits: usize) -> String {
        self.number(&format!("{n:.digits$}"))
    }
    /// A formatted number as people write it: no idle zeros, a true minus, the language's mark.
    pub fn number(&self, s: &str) -> String {
        let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.') } else { s };
        let s = if s == "-0" { "0" } else { s };
        s.replace('-', "−").replace('.', if self.es { "," } else { "." })
    }
}

pub(super) fn key_step(ui: &Ui, r: &Response, k: &Kit, i: usize) {
    if !r.has_focus() {
        return;
    }
    let def = &k.shared.defs[i];
    ui.memory_mut(|m| {
        m.set_focus_lock_filter(r.id, egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() })
    });
    let (change, shift, now) = ui.input(|ctx| {
        let sign = if ctx.key_pressed(Key::ArrowRight) || ctx.key_pressed(Key::ArrowUp) {
            1.
        } else if ctx.key_pressed(Key::ArrowLeft) || ctx.key_pressed(Key::ArrowDown) {
            -1.
        } else {
            0.
        };
        (sign, ctx.modifiers.shift, ctx.time)
    });
    if change != 0. {
        let step = if def.steps() > 0 {
            1. / def.steps() as f32
        } else if shift {
            0.001
        } else {
            0.01
        };
        k.step(i, (k.shared.params.get(i) + change * step).clamp(0., 1.), now);
        r.request_focus();
    }
    if ui.input(|c| c.key_pressed(Key::Home) || c.key_pressed(Key::End)) {
        k.set(i, if ui.input(|c| c.key_pressed(Key::Home)) { 0. } else { 1. });
    }
}

#[derive(Default)]
pub(super) struct Fields {
    edit: Option<(usize, String, bool)>,
    pub dragging: Option<(usize, f32)>,
    menu: Option<usize>,
}
impl Fields {
    pub fn active(&self) -> bool {
        self.edit.is_some() || self.menu.is_some()
    }
    pub fn close(&mut self) {
        self.menu = None;
        self.edit = None;
    }
    pub fn field(&mut self, ui: &mut Ui, c: &Canvas, k: &Kit, i: usize, rect: Rect, caption: &str, big: bool) {
        let d = &k.shared.defs[i];
        let norm = k.shared.params.get(i);
        let id = ui.scope_id().with(("field", i));
        let (x, w, sz) = (rect.left(), rect.width(), c.scale);
        let s = d.text(norm);
        let (num, unit) = if let Some(ratio) = s.strip_suffix(":1") {
            (ratio, ":1")
        } else if d.steps() == 0 {
            s.split_once(' ').unwrap_or((&s, ""))
        } else {
            (s.as_str(), "")
        };
        let num = if d.steps() != 0 { translate(c, num).to_owned() } else { c.number(num) };
        let is_toggle = matches!(d.kind, Kind::Toggle);
        if is_toggle {
            let selected = k.on(i);
            // A switch weighs less than a slider in the detail grid.
            let rect = Rect::from_center_size(rect.center(), vec2(rect.width(), rect.height().min(28. * c.scale)));
            let r = c.respond(ui, d.key, rect);
            c.p.rect_filled(
                rect,
                3,
                if selected {
                    INK
                } else if r.hovered() {
                    DIM
                } else {
                    DARK
                },
            );
            c.text(rect.center(), Align2::CENTER_CENTER, caption, 11., if selected { BLACK } else { INK }, true);
            if r.clicked() {
                k.set(i, if selected { 0. } else { 1. })
            }
            c.focus_on(&r, selected);
            return;
        }
        let rail = Rect::from_min_max(pos2(x, rect.bottom() - 19. * sz), rect.max);
        let title = Rect::from_min_max(rect.min, pos2(rect.right(), rail.top()));
        let y = if big { title.top() + 7. * sz } else { title.center().y };
        let base = if big { title.top() + 18. * sz } else { title.top() };
        let edit = Rect::from_min_max(pos2(if big { x } else { x + 0.46 * w }, base), title.max);
        let text_r = c.text(pos2(x, y), Align2::LEFT_CENTER, caption, if big { 11. } else { 10.6 }, INK, false);
        let editing = self.edit.as_ref().is_some_and(|v| v.0 == i);
        if editing {
            let mut field = self.edit.take().unwrap();
            let valid = d.parse(&field.1.replace(',', ".").replace('−', "-"));
            c.p.rect_filled(edit, 3, DARK);
            let te = egui::TextEdit::singleline(&mut field.1)
                .id(id.with("input"))
                .font(font(if big { 25. * sz } else { 12. * sz }))
                .text_color(if valid.is_some() { WHITE } else { Color32::from_rgb(255, 140, 116) })
                .frame(egui::Frame::NONE)
                .align(Align2::RIGHT_CENTER);
            let r = ui.put(edit, te);
            if field.2 {
                r.request_focus();
                if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), r.id) {
                    state.cursor.set_char_range(Some(egui::text::CCursorRange::two(
                        egui::text::CCursor::new(0),
                        egui::text::CCursor::new(field.1.chars().count()),
                    )));
                    state.store(ui.ctx(), r.id);
                }
                field.2 = false;
                self.edit = Some(field);
            } else if ui.input(|ctx| ctx.key_pressed(Key::Escape)) {
                ui.memory_mut(|m| m.request_focus(id));
            } else if ui.input(|ctx| ctx.key_pressed(Key::Enter)) {
                // A keystroke and Enter can arrive in the same UI frame.
                if let Some(v) = d.parse(&field.1.replace(',', ".").replace('−', "-")) {
                    k.set(i, v);
                    ui.memory_mut(|m| m.request_focus(id));
                } else {
                    r.request_focus();
                    self.edit = Some(field);
                }
            } else if !r.lost_focus() {
                self.edit = Some(field);
            }
        } else {
            let click = ui
                .interact(if big { edit } else { title }, id.with("type"), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            let font_size = if big {
                54f32.min(220. / num.chars().count() as f32)
            } else if d.steps() > 0 {
                11.
            } else {
                16.
            };
            let unit_size = if big { 11. } else { 9. };
            let unit_w =
                if unit.is_empty() { 0. } else { c.p.layout_no_wrap(unit.into(), font(unit_size * sz), SOFT).size().x + 4. * sz };
            let center = (base + title.bottom()) / 2.;
            let available = if big { w - unit_w } else { title.right() - text_r.right() - unit_w - 3. * sz };
            let approx = c.p.layout_no_wrap(num.clone(), bold(font_size * sz), INK).size().x;
            let f = font_size * (available / approx.max(1.)).clamp(0.45, 1.);
            let value = c.text(
                pos2(if big { x } else { title.right() - unit_w }, center),
                if big { Align2::LEFT_CENTER } else { Align2::RIGHT_CENTER },
                &num,
                f,
                if click.hovered() { WHITE } else { INK },
                !big,
            );
            if !unit.is_empty() {
                c.text(pos2(value.right() + 4. * sz, center + f * sz * 0.25), Align2::LEFT_CENTER, unit, unit_size, SOFT, false);
            }
            c.focus(&click);
            if click.clicked() {
                if d.steps() > 0 {
                    self.menu = Some(i)
                } else {
                    self.edit = Some((i, s, true))
                }
            }
        }
        let r = ui.interact(rail, id, Sense::click_and_drag()).on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
        let left = rail.left() + 9. * sz;
        let right = rail.right() - 9. * sz;
        let y = rail.center().y;
        let knob = left + norm * (right - left);
        c.line(pos2(left, y), pos2(right, y), 2.7, Color32::from_gray(40));
        let zero = if d.bipolar { left + d.to_normalized(0.) * (right - left) } else { left };
        c.line(pos2(zero, y), pos2(knob, y), 2.7, if r.has_focus() { INK } else { DIM });
        c.p.rect_filled(
            Rect::from_center_size(pos2(knob, y), vec2(19., 12.) * sz),
            2,
            Color32::from_gray(if r.hovered() || r.dragged() { 86 } else { 52 }),
        );
        c.line(pos2(knob, y - 3.8 * sz), pos2(knob, y + 3.8 * sz), 1., INK);
        if r.drag_started() {
            k.begin(i);
            self.dragging = Some((i, norm));
            r.request_focus();
        }
        if let Some((_, raw)) = self.dragging.as_mut().filter(|(j, _)| r.dragged() && *j == i) {
            let delta = r.drag_delta();
            let factor = if ui.input(|ctx| ctx.modifiers.shift) { 0.12 } else { 1. };
            *raw = (*raw + (delta.x - delta.y) * factor / (right - left)).clamp(0., 1.);
            k.perform(i, *raw);
        }
        if r.drag_stopped() {
            self.dragging = None;
            k.end(i);
        }
        // Enter just committed the text field. Egui can also deliver that key
        // to the newly focused rail as a click in the same frame.
        if editing && ui.input(|input| input.key_pressed(Key::Enter) || input.key_pressed(Key::Escape)) {
            c.focus(&r);
            return;
        }
        if r.double_clicked() {
            k.set(i, d.default_normalized())
        } else if r.clicked() {
            r.request_focus();
            if let Some(p) = r.interact_pointer_pos() {
                k.set(i, ((p.x - left) / (right - left)).clamp(0., 1.))
            } else if d.steps() > 0 {
                self.menu = Some(i)
            } else {
                self.edit = Some((i, d.text(norm), true))
            }
        }
        key_step(ui, &r, k, i);
        let delta = crate::kit::notches(ui);
        if r.hovered() && delta != 0. {
            let step = if d.steps() > 0 {
                delta.signum() / d.steps() as f32
            } else if ui.input(|ctx| ctx.modifiers.shift) {
                delta * 0.001
            } else {
                delta * 0.01
            };
            k.step(i, (norm + step).clamp(0., 1.), ui.input(|ctx| ctx.time));
        }
        c.focus(&r);
    }
    pub fn options(&mut self, ui: &mut Ui, c: &Canvas, k: &Kit) {
        let Some(i) = self.menu else { return };
        let d = k.shared.defs[i];
        let Kind::Choice(labels) = d.kind else {
            self.menu = None;
            return;
        };
        let rows = labels.len().min(7);
        let cols = labels.len().div_ceil(rows);
        let width = 136. * cols as f32;
        let rect = c.rect(360. - width * 0.5, 225. - (rows as f32 * 14.), width, rows as f32 * 28.);
        egui::Area::new(ui.scope_id().with("choices")).order(egui::Order::Foreground).fixed_pos(c.bounds.min).show(
            ui.ctx(),
            |ui| {
                ui.set_min_size(c.bounds.size());
                ui.painter().rect_filled(c.bounds, 0, Color32::from_black_alpha(210));
                ui.painter().rect_filled(rect.expand(6.), 4, DARK);
                let layer = Canvas { p: ui.painter().clone(), ..*c };
                let bg = ui.interact(c.bounds, ui.scope_id().with("dismiss"), Sense::click());
                if bg.clicked() || ui.input(|ctx| ctx.key_pressed(Key::Escape)) {
                    self.menu = None;
                }
                for (j, label) in labels.iter().enumerate() {
                    let r = Rect::from_min_size(
                        rect.min
                            + vec2(
                                (j / rows) as f32 * rect.width() / cols as f32,
                                (j % rows) as f32 * rect.height() / rows as f32,
                            ),
                        vec2(rect.width() / cols as f32, rect.height() / rows as f32),
                    );
                    if layer.button(ui, label, r, translate(c, label), k.plain(i) as usize == j) {
                        k.set(i, d.to_normalized(j as f32));
                        self.menu = None;
                    }
                }
            },
        );
    }
}

pub(super) fn translate<'a>(c: &Canvas, s: &'a str) -> &'a str {
    if !c.es {
        return s;
    }
    match s {
        "Time L" => "Tiempo I",
        "Time R" => "Tiempo D",
        "Note L" => "Nota I",
        "Note R" => "Nota D",
        "Feedback" => "Retorno",
        "Mode" => "Modo",
        "Link L/R" => "Vincular",
        "Sync" => "Sincronía",
        "High Cut" => "Corte alto",
        "Low Cut" => "Corte bajo",
        "Width" => "Ancho",
        "Drive" => "Impulso",
        "Modulation" => "Modulación",
        "Ducking" => "Atenuación",
        "Mix" => "Mezcla",
        "Output" => "Salida",
        "Cross" => "Cruzado",
        "1 bar" => "1 compás",
        "2 bars" => "2 compases",
        "4 bars" => "4 compases",
        "Decay" => "Caída",
        "Size" => "Tamaño",
        "Pre-delay" => "Previa",
        "Pre-delay Note" => "Nota previa",
        "Pre-delay Sync" => "Sincronizar previa",
        "Damping" => "Absorción",
        "Diffusion" => "Difusión",
        "Freeze" => "Fijar",
        "Mod Depth" => "Prof. mod.",
        "Mod Rate" => "Vel. mod.",
        "Cutoff" => "Corte",
        "Resonance" => "Resonancia",
        "Env Amount" => "Envolvente",
        "Env Attack" => "Ataque env.",
        "Env Release" => "Caída env.",
        "LFO Rate" => "Vel. LFO",
        "LFO Sync" => "Sincronizar LFO",
        "LFO Amount" => "Nivel LFO",
        "LFO Note" => "Nota LFO",
        "LFO Shape" => "Forma LFO",
        "Type" => "Tipo",
        "Slope" => "Pendiente",
        "Low-pass" => "Paso bajo",
        "High-pass" => "Paso alto",
        "Band-pass" => "Paso banda",
        "Notch" => "Muesca",
        "Threshold" => "Umbral",
        "Ratio" => "Relación",
        "Knee" => "Rodilla",
        "Attack" => "Ataque",
        "Release" => "Relajación",
        "Auto Release" => "Relajación auto.",
        "Makeup" => "Compensación",
        "Auto Makeup" => "Compensación auto.",
        "Detection" => "Detección",
        "Peak" => "Pico",
        "Lookahead" => "Anticipo",
        "SC High-pass" => "Corte SC",
        "Stereo Link" => "Enlace estéreo",
        "Frequency" => "Frecuencia",
        "Gain" => "Ganancia",
        "Scale" => "Escala",
        "Bell" => "Campana",
        "High Shelf" => "Estante alto",
        "Low Shelf" => "Estante bajo",
        "On" => "Activa",
        "Bias" => "Asimetría",
        "Tone" => "Tono",
        "Shape" => "Forma",
        "Auto Gain" => "Ganancia auto.",
        "Oversampling" => "Sobremuestreo",
        "Tape" => "Cinta",
        "Tube" => "Válvula",
        "Soft Clip" => "Recorte suave",
        "Hard Clip" => "Recorte duro",
        "Fold" => "Pliegue",
        "Off" => "No",
        "Rate" => "Velocidad",
        "Note" => "Nota",
        "Depth" => "Profundidad",
        "Voices" => "Voces",
        "Delay" => "Retardo",
        "Spread" => "Dispersión",
        "Stereo Phase" => "Fase estéreo",
        "Sine" => "Seno",
        "Triangle" => "Triángulo",
        "Square" => "Cuadrada",
        "Saw" => "Sierra",
        "Random" => "Aleatoria",
        _ => s,
    }
}
