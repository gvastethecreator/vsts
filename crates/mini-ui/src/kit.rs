//! The shared editor kit (spec 54): header with presets, A/B and undo; knobs, steps and LED
//! keys bound to parameters; titled groups; IN/OUT meters; the resize handle.
//!
//! Every edit applies to the shared parameters at once and reaches the host as a gesture.
//! Parameter names stay in English (they are automation names); other text is Spanish.

use std::f32::consts::PI;

use crate::egui::{self, pos2, vec2, Align2, Color32, CornerRadius, FontFamily, FontId, Key, Pos2, Rect, Sense, Shape, Stroke, Ui};
use mini_core::{Kind, Preset, Shared, Surface, Theme};

use crate::theme::{alpha, mix, Palette};

/// The host side of parameter edits (VST3 component handler, CLAP event queue, or nothing).
pub trait HostEdits {
    fn begin(&self, index: usize);
    fn perform(&self, index: usize, normalized: f32);
    fn end(&self, index: usize);
    /// Asks the host for a new logical editor size. True when accepted.
    fn resize(&self, _width: u32, _height: u32) -> bool {
        true
    }
}

/// No host: previews and tests.
impl HostEdits for () {
    fn begin(&self, _: usize) {}
    fn perform(&self, _: usize, _: f32) {}
    fn end(&self, _: usize) {}
}

pub const MIN_SIZE: (u32, u32) = (640, 400);
pub const MAX_SIZE: (u32, u32) = (960, 600);
pub const DEFAULT_SIZE: (u32, u32) = (720, 450);
const HEADER: f32 = 38.0;
/// Pixels of vertical drag for a knob's full range.
const DRAG_RANGE: f32 = 160.0;
const STEPS_WIDTH: f32 = 150.0;

/// What sets one plugin's editor apart: its name, accent and presets.
pub struct Brand {
    /// The word after "mini" ("reverb").
    pub name: &'static str,
    /// Accent for dark and for light.
    pub accent: (u32, u32),
    pub presets: &'static [Preset],
}

/// A control in a group.
#[derive(Clone, Copy)]
pub enum Control {
    Knob(usize),
    /// A time knob that shows its note parameter while the sync toggle is on. With `follow`
    /// (link toggle, leader time, leader note) it locks to the leader while the link is on.
    Synced { time: usize, sync: usize, note: usize, follow: Option<(usize, usize, usize)> },
    /// A segmented row for a short list.
    Steps(usize),
    /// Room of this width for something the plugin draws itself; [`Kit::groups`] returns its rect.
    Slot(f32),
}

/// A titled group of controls. `toggles` sit as LED keys in the heading.
pub struct Group<'a> {
    pub title: &'a str,
    pub controls: &'a [Control],
    pub toggles: &'a [(usize, &'a str)],
}

/// The editor's regions, from [`Kit::layout`].
pub struct Layout {
    pub view: Rect,
    pub side: Rect,
    pub groups: Rect,
}

pub fn font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}

pub struct Kit<'a> {
    pub shared: &'a Shared,
    pub host: &'a dyn HostEdits,
    pub pal: Palette,
    pub brand: &'a Brand,
    /// Knob diameter for this window size (36 or 46).
    pub knob_size: f32,
}

impl<'a> Kit<'a> {
    pub fn new(shared: &'a Shared, host: &'a dyn HostEdits, brand: &'a Brand, width: f32) -> Self {
        Self { shared, host, pal: Palette::new(shared.theme(), shared.surface(), brand.accent), brand, knob_size: if width >= 860.0 { 46.0 } else { 36.0 } }
    }

    // ------------------------------------------------------------------ values and gestures

    pub fn plain(&self, index: usize) -> f32 {
        self.shared.defs[index].to_plain(self.shared.params.get(index))
    }

    pub fn on(&self, index: usize) -> bool {
        self.plain(index) >= 0.5
    }

    fn values(&self) -> Vec<f32> {
        (0..self.shared.defs.len()).map(|i| self.shared.params.get(i)).collect()
    }

    fn memory(&self) -> std::sync::MutexGuard<'_, mini_core::EditorMemory> {
        self.shared.memory.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Starts an undo entry (if none is open) and the host gesture.
    pub fn begin(&self, index: usize) {
        let values = self.values();
        let mut m = self.memory();
        if m.pending.is_none() {
            m.pending = Some(values);
        }
        drop(m);
        self.host.begin(index);
    }

    pub fn perform(&self, index: usize, normalized: f32) {
        self.shared.params.set(index, normalized);
        self.host.perform(index, self.shared.params.get(index));
    }

    /// Ends the host gesture and records the undo entry when something changed.
    pub fn end(&self, index: usize) {
        self.host.end(index);
        let values = self.values();
        let mut m = self.memory();
        if let Some(before) = m.pending.take() {
            if before != values {
                let slot = m.slot;
                m.undo[slot].push(before);
                if m.undo[slot].len() > 200 {
                    m.undo[slot].remove(0);
                }
                m.redo[slot].clear();
            }
        }
        m.last_step = None;
    }

    /// A complete edit (clicks, resets, typed values).
    pub fn set(&self, index: usize, normalized: f32) {
        self.begin(index);
        self.perform(index, normalized);
        self.end(index);
    }

    /// A wheel or arrow step. Steps on one parameter within 600 ms join one undo entry.
    pub fn step(&self, index: usize, normalized: f32, now: f64) {
        let joined = matches!(self.memory().last_step, Some((i, t)) if i == index && now - t < 0.6);
        if joined {
            self.host.begin(index);
            self.perform(index, normalized);
            self.host.end(index);
        } else {
            self.set(index, normalized);
        }
        self.memory().last_step = Some((index, now));
    }

    /// Moves every parameter to `values` (normalized), reporting each change to the host.
    fn apply(&self, values: &[f32]) {
        for (i, &v) in values.iter().enumerate() {
            if i != self.shared.bypass_index() && (self.shared.params.get(i) - v).abs() > 1e-7 {
                self.host.begin(i);
                self.perform(i, v);
                self.host.end(i);
            }
        }
    }

    /// Applies `values` as one undoable step.
    fn apply_as_edit(&self, values: &[f32]) {
        let before = self.values();
        self.apply(values);
        let mut m = self.memory();
        let slot = m.slot;
        m.undo[slot].push(before);
        m.redo[slot].clear();
    }

    pub fn undo(&self) {
        let now = self.values();
        let prev = {
            let mut m = self.memory();
            let slot = m.slot;
            let prev = m.undo[slot].pop();
            if prev.is_some() {
                m.redo[slot].push(now);
            }
            prev
        };
        if let Some(prev) = prev {
            self.apply(&prev);
        }
    }

    pub fn redo(&self) {
        let now = self.values();
        let next = {
            let mut m = self.memory();
            let slot = m.slot;
            let next = m.redo[slot].pop();
            if next.is_some() {
                m.undo[slot].push(now);
            }
            next
        };
        if let Some(next) = next {
            self.apply(&next);
        }
    }

    /// Switches to A (0) or B (1); each keeps its own values and history.
    pub fn select_slot(&self, slot: usize) {
        let now = self.values();
        let target = {
            let mut m = self.memory();
            if m.slot == slot {
                return;
            }
            m.slot = slot;
            m.other.replace(now.clone()).unwrap_or(now)
        };
        self.apply(&target);
    }

    /// Copies A's values into B.
    pub fn copy_a_to_b(&self) {
        let now = self.values();
        let mut m = self.memory();
        if m.slot == 0 {
            m.other = Some(now);
        } else if let Some(a) = m.other.clone() {
            drop(m);
            self.apply_as_edit(&a);
        }
    }

    /// A preset's values: the defaults with the preset's plain values over them.
    pub fn preset_values(&self, index: usize) -> Vec<f32> {
        let mut values: Vec<f32> = self.shared.defs.iter().map(|d| d.default_normalized()).collect();
        values[self.shared.bypass_index()] = self.shared.params.get(self.shared.bypass_index());
        for &(key, plain) in self.brand.presets[index].values {
            if let Some(i) = self.shared.index_of(key) {
                values[i] = self.shared.defs[i].to_normalized(plain);
            }
        }
        values
    }

    pub fn load_preset(&self, index: usize) {
        let values = self.preset_values(index);
        self.apply_as_edit(&values);
        self.memory().preset = Some(index);
    }

    fn modified(&self, preset: usize) -> bool {
        let want = self.preset_values(preset);
        let bypass = self.shared.bypass_index();
        (0..want.len()).any(|i| i != bypass && (self.shared.params.get(i) - want[i]).abs() > 1e-4)
    }

    // ------------------------------------------------------------------ frame

    /// Paints the page and the editor card, draws the header, and splits the body so the
    /// groups get the rows they need and the live view the rest.
    pub fn layout(&self, ui: &mut Ui, groups: &[Group]) -> Layout {
        let full = ui.max_rect();
        let p = ui.painter().clone();
        self.pal.page(&p, full);
        let card = full.shrink(6.0);
        self.pal.card(&p, card, 10);
        let header = Rect::from_min_size(card.min, vec2(card.width(), HEADER));
        self.header(ui, header.shrink2(vec2(10.0, 0.0)));
        let body = Rect::from_min_max(pos2(card.left() + 10.0, header.bottom()), card.max - vec2(10.0, 10.0));
        let side = Rect::from_min_max(pos2(body.right() - 62.0, body.top()), body.max);
        let rows = self.flow(groups, side.left() - 8.0 - body.left()).len() as f32;
        let view_h = (body.height() - rows * self.row_height() - (rows - 1.0).max(0.0) * 6.0 - 10.0).max(110.0).round();
        let view = Rect::from_min_max(body.min, pos2(side.left() - 8.0, body.top() + view_h));
        let groups = Rect::from_min_max(pos2(body.left(), view.bottom() + 10.0), pos2(side.left() - 8.0, body.bottom()));
        Layout { view, side, groups }
    }

    fn header(&self, ui: &mut Ui, rect: Rect) {
        let pal = self.pal;
        let cy = rect.center().y;
        let p = ui.painter().clone();
        let mini = p.layout_no_wrap("mini".into(), bold(16.0), pal.accent);
        let w = mini.size().x;
        p.galley(pos2(rect.left(), cy - mini.size().y / 2.0), mini, pal.accent);
        let name = p.layout_no_wrap(self.brand.name.into(), bold(16.0), pal.ink);
        let logo_end = rect.left() + w + 4.0 + name.size().x;
        p.galley(pos2(rect.left() + w + 4.0, cy - name.size().y / 2.0), name, pal.ink);

        // Preset box: ◀ name • ▶, the name opens the list.
        let x0 = (rect.left() + 110.0).max(logo_end + 16.0);
        let preset = self.memory().preset;
        let pbox = Rect::from_min_size(pos2(x0, cy - 12.0), vec2(200.0, 24.0));
        self.pal.screen(&p, pbox);
        let count = self.brand.presets.len();
        if count > 0 {
            let prev = Rect::from_min_size(pbox.min, vec2(22.0, 24.0));
            let next = Rect::from_min_size(pos2(pbox.right() - 22.0, pbox.top()), vec2(22.0, 24.0));
            for (r, dir, tip) in [(prev, -1.0f32, "Preset anterior"), (next, 1.0, "Preset siguiente")] {
                let resp = ui.interact(r, ui.id().with(("preset-step", dir as i32)), Sense::click()).on_hover_text(tip);
                if resp.clicked() {
                    let i = match preset {
                        Some(i) => (i as isize + dir as isize).rem_euclid(count as isize) as usize,
                        None => if dir > 0.0 { 0 } else { count - 1 },
                    };
                    self.load_preset(i);
                }
                let c = r.center();
                let color = if resp.hovered() { pal.ink } else { pal.mute };
                p.add(Shape::convex_polygon(vec![c + vec2(3.0 * dir, 0.0), c + vec2(-2.5 * dir, -4.0), c + vec2(-2.5 * dir, 4.0)], color, Stroke::NONE));
            }
            let name_rect = Rect::from_min_max(pos2(prev.right(), pbox.top()), pos2(next.left(), pbox.bottom()));
            let resp = ui.interact(name_rect, ui.id().with("preset-name"), Sense::click()).on_hover_text("Elegir preset");
            let modified = preset.is_some_and(|i| self.modified(i));
            let label = preset.map_or("Sin preset", |i| self.brand.presets[i].name);
            p.text(pos2(name_rect.left() + 4.0, cy), Align2::LEFT_CENTER, label, font(12.5), if preset.is_some() { pal.ink } else { pal.mute });
            if modified {
                p.circle_filled(pos2(name_rect.right() - 6.0, cy), 2.5, pal.accent);
            }
            let popup = ui.id().with("preset-list");
            if resp.clicked() {
                ui.memory_mut(|m| m.toggle_popup(popup));
            }
            egui::popup::popup_below_widget(ui, popup, &resp, egui::PopupCloseBehavior::CloseOnClick, |ui| {
                ui.set_min_width(name_rect.width());
                for (i, item) in self.brand.presets.iter().enumerate() {
                    if ui.selectable_label(preset == Some(i), item.name).clicked() {
                        self.load_preset(i);
                    }
                }
            });
        }

        // A, B, A→B, undo, redo.
        let slot = self.memory().slot;
        let mut x = pbox.right() + 10.0;
        let mut key = |w: f32, id: &str, tip: &str, selected: bool| {
            let r = Rect::from_min_size(pos2(x, cy - 12.0), vec2(w, 24.0));
            x += w + 4.0;
            let resp = ui.interact(r, ui.id().with(id), Sense::click()).on_hover_text(tip);
            self.pal.key(&p, r, resp.hovered());
            if selected {
                p.rect_stroke(r, CornerRadius::same(5), Stroke::new(1.5_f32, pal.accent), egui::StrokeKind::Inside);
            }
            (r, resp.clicked())
        };
        let (a, a_click) = key(24.0, "slot-a", "Ajuste A", slot == 0);
        let (b, b_click) = key(24.0, "slot-b", "Ajuste B", slot == 1);
        let (copy, copy_click) = key(38.0, "copy-ab", "Copiar A en B", false);
        let (undo, undo_click) = key(26.0, "undo", "Deshacer (Ctrl+Z)", false);
        let (redo, redo_click) = key(26.0, "redo", "Rehacer (Ctrl+Y)", false);
        for (r, text, on) in [(a, "A", slot == 0), (b, "B", slot == 1), (copy, "A→B", false)] {
            p.text(r.center(), Align2::CENTER_CENTER, text, bold(11.5), if on { pal.accent } else { pal.mute });
        }
        for (r, dir) in [(undo, -1.0f32), (redo, 1.0)] {
            let c = r.center();
            let pts: Vec<Pos2> = (0..=10).map(|i| {
                let a = PI * (0.15 + 0.85 * i as f32 / 10.0);
                c + vec2(dir * a.cos() * 5.0, -a.sin() * 4.0 + 2.0)
            }).collect();
            let tip = pts[0];
            p.add(Shape::line(pts, Stroke::new(1.5_f32, pal.mute)));
            p.add(Shape::convex_polygon(vec![tip + vec2(0.0, -3.5), tip + vec2(-dir * 3.5, 0.5), tip + vec2(dir * 1.5, 1.5)], pal.mute, Stroke::NONE));
        }
        if a_click {
            self.select_slot(0);
        }
        if b_click {
            self.select_slot(1);
        }
        if copy_click {
            self.copy_a_to_b();
        }
        let (z, y) = ui.input(|i| (i.modifiers.command && i.key_pressed(Key::Z), i.modifiers.command && i.key_pressed(Key::Y)));
        if undo_click || z {
            self.undo();
        }
        if redo_click || y {
            self.redo();
        }

        // Bypass LED at the right: lit while the effect is on.
        let bypass = self.shared.bypass_index();
        let on = !self.on(bypass);
        let led = Rect::from_center_size(pos2(rect.right() - 12.0, cy), vec2(24.0, 24.0));
        let resp = ui.interact(led, ui.id().with("bypass"), Sense::click()).on_hover_text(if on { "Efecto activo. Clic para puentear." } else { "Puenteado. Clic para activar." });
        if resp.clicked() {
            self.set(bypass, if on { 1.0 } else { 0.0 });
        }
        self.pal.key(&p, led, resp.hovered());
        if on {
            p.circle_filled(led.center(), 7.0, alpha(pal.accent, 0.25));
        }
        p.circle_filled(led.center(), 4.0, if on { pal.accent } else { pal.faint });

        // Theme and surface live in a right-click menu on the header.
        let header_resp = ui.interact(rect, ui.id().with("header"), Sense::click());
        header_resp.context_menu(|ui| {
            ui.label("Tema");
            for (theme, name) in [(Theme::System, "Sistema"), (Theme::Dark, "Oscuro"), (Theme::Light, "Claro")] {
                if ui.radio(self.shared.theme() == theme, name).clicked() {
                    self.shared.set_theme(theme);
                }
            }
            ui.separator();
            ui.label("Superficie");
            for (surface, name) in [(Surface::Flat, "Plano"), (Surface::Relief, "Relieve"), (Surface::Console, "Consola"), (Surface::Layers, "Capas")] {
                if ui.radio(self.shared.surface() == surface, name).clicked() {
                    self.shared.set_surface(surface);
                }
            }
        });
    }

    // ------------------------------------------------------------------ controls

    /// A knob in `cell`: name above, value below (click it to type). Vertical drag (Shift for
    /// fine), wheel, arrow keys, double-click to reset.
    pub fn knob(&self, ui: &mut Ui, cell: Rect, index: usize) {
        self.knob_as(ui, cell, index, None);
    }

    /// A knob that may be locked: it then shows `shown` (the value it follows), dimmed, and
    /// ignores input.
    pub fn knob_as(&self, ui: &mut Ui, cell: Rect, index: usize, locked: Option<usize>) {
        if let Some(shown) = locked {
            let def = &self.shared.defs[index];
            let value = self.shared.params.get(shown);
            let pal = self.pal;
            let p = ui.painter();
            let size = self.knob_size;
            p.text(pos2(cell.center().x, cell.top() + 6.0), Align2::CENTER_CENTER, def.short, font(11.5), pal.faint);
            let center = pos2(cell.center().x, cell.top() + 14.0 + size / 2.0);
            let radius = size / 2.0;
            p.circle_filled(center, radius - 5.0, alpha(pal.panel2, 0.6));
            let start = 0.75 * PI;
            let at = start + 1.5 * PI * value;
            let arc: Vec<Pos2> = (0..=24).map(|i| center + vec2((start + (at - start) * i as f32 / 24.0).cos(), (start + (at - start) * i as f32 / 24.0).sin()) * (radius - 1.5)).collect();
            p.add(Shape::line(arc, Stroke::new(2.5_f32, alpha(pal.accent, 0.4))));
            p.text(pos2(center.x, center.y + radius + 9.0), Align2::CENTER_CENTER, self.shared.defs[shown].text(value), font(12.0), pal.faint);
            ui.interact(Rect::from_center_size(center, vec2(size, size)), ui.id().with(("locked", index)), Sense::hover()).on_hover_text("Vinculado");
            return;
        }
        let def = &self.shared.defs[index];
        let size = self.knob_size;
        let pal = self.pal;
        let p = ui.painter().clone();
        p.text(pos2(cell.center().x, cell.top() + 6.0), Align2::CENTER_CENTER, def.short, font(11.5), pal.mute);
        let center = pos2(cell.center().x, cell.top() + 14.0 + size / 2.0);
        let hit = Rect::from_center_size(center, vec2(size + 6.0, size + 6.0));
        let id = ui.id().with(("knob", def.key));
        let r = ui.interact(hit, id, Sense::click_and_drag());
        let mut value = self.shared.params.get(index);
        let (fine, now) = ui.input(|i| (i.modifiers.shift, i.time));
        let stepped = def.steps() > 0;
        if r.drag_started() {
            self.begin(index);
            ui.data_mut(|d| d.insert_temp(id.with("acc"), value));
        }
        if r.dragged() {
            let delta = -r.drag_delta().y / DRAG_RANGE * if fine { 0.1 } else { 1.0 };
            let acc: f32 = ui.data(|d| d.get_temp(id.with("acc")).unwrap_or(value)) + delta;
            ui.data_mut(|d| d.insert_temp(id.with("acc"), acc.clamp(0.0, 1.0)));
            let target = acc.clamp(0.0, 1.0);
            let target = if stepped { def.to_normalized(def.to_plain(target)) } else { target };
            if target != value {
                value = target;
                self.perform(index, value);
            }
        }
        if r.drag_stopped() {
            self.end(index);
        }
        if r.clicked() {
            r.request_focus();
        }
        if r.double_clicked() {
            value = def.default_normalized();
            self.set(index, value);
        }
        let unit = if stepped { 1.0 / def.steps() as f32 } else if fine { 0.002 } else { 0.02 };
        if r.hovered() && !r.dragged() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll != 0.0 {
                value = (value + scroll.signum() * unit).clamp(0.0, 1.0);
                self.step(index, value, now);
            }
        }
        if r.has_focus() {
            let (up, down) = ui.input(|i| (i.key_pressed(Key::ArrowUp) || i.key_pressed(Key::ArrowRight), i.key_pressed(Key::ArrowDown) || i.key_pressed(Key::ArrowLeft)));
            if up || down {
                value = (value + if up { unit } else { -unit }).clamp(0.0, 1.0);
                self.step(index, value, now);
            }
        }

        let radius = size / 2.0;
        p.circle_filled(center, radius - 5.0, if r.hovered() || r.dragged() { mix(pal.panel2, pal.ink, 0.08) } else { pal.panel2 });
        if self.pal.surface != Surface::Flat {
            p.circle_stroke(center, radius - 5.0, Stroke::new(1.0_f32, alpha(Color32::WHITE, if pal.light { 0.6 } else { 0.06 })));
        }
        let start = 0.75 * PI;
        let sweep = 1.5 * PI;
        let point = |a: f32, rad: f32| center + vec2(a.cos(), a.sin()) * rad;
        let arc = |from: f32, to: f32| -> Vec<Pos2> {
            let n = ((to - from).abs() * 10.0).ceil().max(2.0) as usize;
            (0..=n).map(|i| point(from + (to - from) * i as f32 / n as f32, radius - 1.5)).collect()
        };
        let width = if size > 40.0 { 3.0_f32 } else { 2.5 };
        p.add(Shape::line(arc(start, start + sweep), Stroke::new(width, pal.line2)));
        let at = start + sweep * value;
        let from = if def.bipolar { start + sweep * 0.5 } else { start };
        if (at - from).abs() > 1e-3 {
            p.add(Shape::line(arc(from, at), Stroke::new(width, pal.accent)));
        }
        p.line_segment([point(at, radius * 0.25), point(at, radius - 7.0)], Stroke::new(2.0_f32, pal.ink));
        if r.has_focus() {
            p.circle_stroke(center, radius + 2.0, Stroke::new(1.0_f32, alpha(pal.accent, 0.5)));
        }

        // Value: click to type ("1.2k", "350 ms").
        let value_rect = Rect::from_center_size(pos2(center.x, center.y + radius + 9.0), vec2(cell.width().min(78.0), 16.0));
        let edit_id = id.with("edit");
        let editing: Option<String> = ui.data(|d| d.get_temp(edit_id));
        match editing {
            Some(mut text) => {
                let resp = ui.put(value_rect, egui::TextEdit::singleline(&mut text).font(font(12.0)).horizontal_align(egui::Align::Center).frame(true));
                resp.request_focus();
                let (enter, escape) = ui.input(|i| (i.key_pressed(Key::Enter), i.key_pressed(Key::Escape)));
                if enter {
                    if let Some(v) = def.parse(&text) {
                        self.set(index, v);
                    }
                    ui.data_mut(|d| d.remove::<String>(edit_id));
                } else if escape || resp.lost_focus() {
                    ui.data_mut(|d| d.remove::<String>(edit_id));
                } else {
                    ui.data_mut(|d| d.insert_temp(edit_id, text));
                }
            }
            None => {
                let resp = ui.interact(value_rect, id.with("value"), Sense::click()).on_hover_text("Clic para escribir el valor");
                if resp.clicked() {
                    ui.data_mut(|d| d.insert_temp(edit_id, def.text(value).replace(" %", "")));
                }
                p.text(value_rect.center(), Align2::CENTER_CENTER, def.text(value), font(12.0), pal.ink);
            }
        }
    }

    // ------------------------------------------------------------------ live-view gestures

    /// A drag on a live view that edits two parameters at once. `at` turns the pointer position
    /// into normalized (x, y) values; `None` leaves that axis alone. One undo entry per drag.
    pub fn drag_xy(&self, ui: &Ui, r: &egui::Response, x: Option<usize>, y: Option<usize>, at: impl Fn(Pos2) -> (f32, f32)) {
        let axes = [x, y];
        if r.drag_started() {
            for i in axes.into_iter().flatten() {
                self.begin(i);
            }
        }
        if r.dragged() {
            if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                let (vx, vy) = at(pos);
                for (i, v) in axes.into_iter().zip([vx, vy]) {
                    if let Some(i) = i {
                        let v = v.clamp(0.0, 1.0);
                        if (self.shared.params.get(i) - v).abs() > 1e-6 {
                            self.perform(i, v);
                        }
                    }
                }
            }
        }
        if r.drag_stopped() {
            for i in axes.into_iter().flatten() {
                self.end(i);
            }
        }
    }

    /// The mouse wheel over a live view steps one parameter (Shift for fine steps).
    pub fn wheel(&self, ui: &Ui, r: &egui::Response, index: usize) {
        if !r.hovered() {
            return;
        }
        let (scroll, fine, now) = ui.input(|i| (i.smooth_scroll_delta.y, i.modifiers.shift, i.time));
        if scroll != 0.0 {
            let unit = if fine { 0.005 } else { 0.03 };
            let value = (self.shared.params.get(index) + scroll.signum() * unit).clamp(0.0, 1.0);
            self.step(index, value, now);
        }
    }

    /// Height a knob cell needs.
    pub fn knob_height(&self) -> f32 {
        self.knob_size + 36.0
    }

    /// A segmented row for a choice parameter.
    pub fn steps(&self, ui: &mut Ui, rect: Rect, index: usize) {
        let def = &self.shared.defs[index];
        let Kind::Choice(_) = def.kind else { return };
        let current = self.plain(index) as usize;
        if let Some(i) = self.segments(ui, rect, ui.id().with(def.key), def.step_labels(), current) {
            self.set(index, def.to_normalized(i as f32));
        }
    }

    /// A segmented row of `labels` with `current` lit. Returns the clicked other option.
    pub fn segments(&self, ui: &mut Ui, rect: Rect, id: egui::Id, labels: &[&str], current: usize) -> Option<usize> {
        let pal = self.pal;
        let p = ui.painter().clone();
        pal.screen(&p, rect);
        let weights: Vec<f32> = labels.iter().map(|o| o.chars().count() as f32 + 3.0).collect();
        let total: f32 = weights.iter().sum();
        let mut left = rect.left();
        let mut picked = None;
        for (i, option) in labels.iter().enumerate() {
            let w = rect.width() * weights[i] / total;
            let cell = Rect::from_min_size(pos2(left, rect.top()), vec2(w, rect.height())).shrink(2.0);
            left += w;
            let r = ui.interact(cell, id.with(i), Sense::click());
            if r.clicked() && i != current {
                picked = Some(i);
            }
            if i == current {
                p.rect_filled(cell, CornerRadius::same(4), pal.accent);
            } else if r.hovered() {
                pal.key(&p, cell, true);
            }
            let ink = if i == current { crate::on_accent(pal.accent) } else { pal.mute };
            p.text(cell.center(), Align2::CENTER_CENTER, *option, font(11.5), ink);
        }
        picked
    }

    /// Width a segmented row of `labels` needs in a group.
    pub fn segments_width(labels: &[&str]) -> f32 {
        labels.iter().map(|o| o.chars().count() as f32 * 6.2 + 14.0).sum::<f32>() + 12.0
    }

    /// A small key with an LED, for a toggle parameter.
    pub fn led_key(&self, ui: &mut Ui, rect: Rect, index: usize, label: &str) {
        let on = self.on(index);
        let r = ui.interact(rect, ui.id().with(("led", index)), Sense::click()).on_hover_text(self.shared.defs[index].name);
        if r.clicked() {
            self.set(index, if on { 0.0 } else { 1.0 });
        }
        let p = ui.painter();
        self.pal.key(p, rect, r.hovered());
        let led = pos2(rect.left() + 9.0, rect.center().y);
        if on {
            p.circle_filled(led, 5.0, alpha(self.pal.accent, 0.3));
        }
        p.circle_filled(led, 3.0, if on { self.pal.accent } else { self.pal.faint });
        p.text(pos2(rect.left() + 17.0, rect.center().y), Align2::LEFT_CENTER, label, font(11.0), if on { self.pal.ink } else { self.pal.mute });
    }

    fn led_width(label: &str) -> f32 {
        22.0 + label.chars().count() as f32 * 6.2
    }

    fn steps_width(&self, index: usize) -> f32 {
        let def = &self.shared.defs[index];
        match def.kind {
            Kind::Choice(_) => Self::segments_width(def.step_labels()),
            _ => STEPS_WIDTH,
        }
    }

    fn row_height(&self) -> f32 {
        22.0 + self.knob_height()
    }

    fn cell_width(&self) -> f32 {
        self.knob_size + 26.0
    }

    fn group_width(&self, g: &Group) -> f32 {
        let controls: f32 = g.controls.iter().map(|c| match *c {
            Control::Steps(i) => self.steps_width(i),
            Control::Slot(w) => w,
            _ => self.cell_width(),
        }).sum();
        let title = g.title.chars().count() as f32 * 7.0 + g.toggles.iter().map(|(_, l)| Self::led_width(l) + 6.0).sum::<f32>() + 8.0;
        controls.max(title)
    }

    /// Group x offsets per row for a given width.
    fn flow(&self, groups: &[Group], width: f32) -> Vec<Vec<f32>> {
        let mut rows: Vec<Vec<f32>> = vec![vec![]];
        let mut x = 0.0;
        for g in groups {
            let w = self.group_width(g);
            if x > 0.0 && x + w > width {
                rows.push(vec![]);
                x = 0.0;
            }
            rows.last_mut().unwrap().push(x);
            x += w + 18.0;
        }
        rows
    }

    /// Lays groups left to right, wrapping into a new row when one does not fit.
    /// Draws the groups and returns the rects of their [`Control::Slot`]s, in order.
    pub fn groups(&self, ui: &mut Ui, rect: Rect, groups: &[Group]) -> Vec<Rect> {
        let mut slots = vec![];
        let pal = self.pal;
        let cell_w = self.cell_width();
        let row_h = self.row_height();
        let rows = self.flow(groups, rect.width());
        let places = rows.iter().enumerate().flat_map(|(r, xs)| xs.iter().map(move |&x| (r, x)));
        for (g, (row, gx)) in groups.iter().zip(places) {
            let (x, y) = (rect.left() + gx, rect.top() + row as f32 * (row_h + 6.0));
            let p = ui.painter().clone();
            if x > rect.left() {
                p.line_segment([pos2(x - 9.0, y + 2.0), pos2(x - 9.0, y + row_h - 4.0)], Stroke::new(1.0_f32, pal.line));
            }
            p.text(pos2(x, y + 8.0), Align2::LEFT_CENTER, g.title.to_uppercase(), bold(10.5), pal.mute);
            let mut tx = x + g.title.chars().count() as f32 * 7.0 + 8.0;
            for &(index, label) in g.toggles {
                let r = Rect::from_min_size(pos2(tx, y), vec2(Self::led_width(label), 17.0));
                self.led_key(ui, r, index, label);
                tx = r.right() + 6.0;
            }
            let mut cx = x;
            for c in g.controls {
                match *c {
                    Control::Knob(i) => {
                        self.knob(ui, Rect::from_min_size(pos2(cx, y + 22.0), vec2(cell_w, self.knob_height())), i);
                        cx += cell_w;
                    }
                    Control::Synced { time, sync, note, follow } => {
                        let synced = self.on(sync);
                        let i = if synced { note } else { time };
                        let locked = follow.filter(|&(link, _, _)| self.on(link)).map(|(_, lt, ln)| if synced { ln } else { lt });
                        self.knob_as(ui, Rect::from_min_size(pos2(cx, y + 22.0), vec2(cell_w, self.knob_height())), i, locked);
                        cx += cell_w;
                    }
                    Control::Steps(i) => {
                        let w = self.steps_width(i);
                        let r = Rect::from_min_size(pos2(cx, y + 22.0 + self.knob_height() / 2.0 - 12.0), vec2(w - 12.0, 24.0));
                        self.steps(ui, r, i);
                        cx += w;
                    }
                    Control::Slot(w) => {
                        slots.push(Rect::from_min_size(pos2(cx, y + 22.0), vec2(w - 12.0, self.knob_height())));
                        cx += w;
                    }
                }
            }
        }
        slots
    }

    /// IN/OUT peak meters with fall-off, then the Mix and Output knobs.
    pub fn side(&self, ui: &mut Ui, rect: Rect, mix_index: usize, output_index: usize) {
        let pal = self.pal;
        let p = ui.painter().clone();
        let meters_h = (rect.height() - 2.0 * self.knob_height()).clamp(40.0, 150.0);
        let id = ui.id().with("meters");
        let now = ui.input(|i| i.time);
        let (mut held, last): ([f32; 2], f64) = ui.data(|d| d.get_temp(id).unwrap_or(([0.0; 2], now)));
        let dt = (now - last).clamp(0.0, 0.2) as f32;
        for (i, label) in ["IN", "OUT"].iter().enumerate() {
            let peak = mini_dsp_db(self.shared.telemetry.take_peak(i));
            held[i] = peak.max(held[i] - 24.0 * dt);
            let bar = Rect::from_min_size(pos2(rect.left() + 14.0 + i as f32 * 22.0, rect.top() + 4.0), vec2(8.0, meters_h - 20.0));
            pal.screen(&p, bar);
            let t = ((held[i] + 60.0) / 60.0).clamp(0.0, 1.0);
            if t > 0.0 {
                let fill = Rect::from_min_max(pos2(bar.left() + 1.5, bar.bottom() - bar.height() * t), pos2(bar.right() - 1.5, bar.bottom() - 1.0));
                p.rect_filled(fill, CornerRadius::same(2), if held[i] > -0.1 { pal.warn } else { pal.accent });
            }
            p.text(pos2(bar.center().x, bar.bottom() + 8.0), Align2::CENTER_CENTER, *label, font(9.5), pal.mute);
        }
        ui.data_mut(|d| d.insert_temp(id, (held, now)));
        let w = rect.width();
        self.knob(ui, Rect::from_min_size(pos2(rect.left(), rect.top() + meters_h), vec2(w, self.knob_height())), mix_index);
        self.knob(ui, Rect::from_min_size(pos2(rect.left(), rect.top() + meters_h + self.knob_height()), vec2(w, self.knob_height())), output_index);
    }

    /// The corner handle. Returns the wanted logical size while dragging.
    pub fn resize_handle(&self, ui: &mut Ui) -> Option<(u32, u32)> {
        let full = ui.max_rect();
        let corner = Rect::from_min_max(full.max - vec2(18.0, 18.0), full.max);
        let r = ui.interact(corner, ui.id().with("resize"), Sense::drag()).on_hover_cursor(egui::CursorIcon::ResizeNwSe);
        let p = ui.painter();
        for k in 0..3 {
            let o = 4.0 + k as f32 * 4.0;
            p.line_segment([pos2(full.right() - o - 4.0, full.bottom() - 4.0), pos2(full.right() - 4.0, full.bottom() - o - 4.0)], Stroke::new(1.0_f32, self.pal.faint));
        }
        let id = ui.id().with("resize-size");
        if r.drag_started() {
            ui.data_mut(|d| d.insert_temp(id, full.size()));
        }
        if r.dragged() {
            let size: egui::Vec2 = ui.data(|d| d.get_temp(id).unwrap_or(full.size())) + r.drag_delta();
            ui.data_mut(|d| d.insert_temp(id, size));
            let w = (size.x.round() as u32).clamp(MIN_SIZE.0, MAX_SIZE.0);
            let h = (size.y.round() as u32).clamp(MIN_SIZE.1, MAX_SIZE.1);
            p.text(full.max - vec2(24.0, 24.0), Align2::RIGHT_BOTTOM, format!("{w} × {h}"), font(11.0), self.pal.mute);
            return Some((w, h));
        }
        None
    }
}

fn mini_dsp_db(gain: f32) -> f32 {
    20.0 * gain.max(1e-6).log10()
}

/// Clamps a logical size into the allowed range.
pub fn constrain((w, h): (u32, u32)) -> (u32, u32) {
    (w.clamp(MIN_SIZE.0, MAX_SIZE.0), h.clamp(MIN_SIZE.1, MAX_SIZE.1))
}
