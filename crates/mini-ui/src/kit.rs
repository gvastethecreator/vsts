//! Shared parameter gestures, preset history, A/B and host window sizing.

use crate::egui::{self, pos2, vec2, Align2, Color32, FontFamily, FontId, Pos2, Rect, Sense, Stroke, Ui};
use mini_core::{Preset, Shared};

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

pub fn font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}

pub struct Kit<'a> {
    pub shared: &'a Shared,
    pub host: &'a dyn HostEdits,
    pub presets: &'static [Preset],
}

impl<'a> Kit<'a> {
    pub fn plain(&self, index: usize) -> f32 {
        self.shared.defs[index].to_plain(self.shared.params.get(index))
    }

    pub fn on(&self, index: usize) -> bool {
        self.plain(index) >= 0.5
    }

    /// Host tempo. 120 until the first processed block, the same default as the engine.
    pub fn tempo(&self) -> f32 {
        let bpm = self.shared.telemetry.tempo.get();
        if bpm > 0. {
            bpm
        } else {
            120.
        }
    }

    fn values(&self) -> Vec<f32> {
        (0..self.shared.defs.len()).map(|i| self.shared.params.get(i)).collect()
    }

    pub(crate) fn memory(&self) -> std::sync::MutexGuard<'_, mini_core::EditorMemory> {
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
                record(&mut m, before);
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
    /// The next wheel or arrow step starts its own undo entry.
    fn apply(&self, values: &[f32]) {
        self.memory().last_step = None;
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
        record(&mut self.memory(), before);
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
        for &(key, plain) in self.presets[index].values {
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

    pub(crate) fn modified(&self, preset: usize) -> bool {
        let want = self.preset_values(preset);
        let bypass = self.shared.bypass_index();
        (0..want.len()).any(|i| i != bypass && (self.shared.params.get(i) - want[i]).abs() > 1e-4)
    }

    /// Every parameter at its factory value.
    pub(crate) fn initial(&self) -> bool {
        let at_default =
            |(i, d): (usize, &mini_core::ParamDef)| (self.shared.params.get(i) - d.default_normalized()).abs() <= 1e-4;
        self.shared.defs.iter().enumerate().filter(|(i, _)| *i != self.shared.bypass_index()).all(at_default)
    }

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
        let (scroll, (fine, now)) = (notches(ui), ui.input(|i| (i.modifiers.shift, i.time)));
        if scroll != 0.0 {
            let unit = if fine { 0.005 } else { 0.03 };
            let value = (self.shared.params.get(index) + scroll * unit).clamp(0.0, 1.0);
            self.step(index, value, now);
        }
    }

    /// The corner handle. Returns the wanted logical size while dragging.
    pub fn resize_handle(&self, ui: &mut Ui) -> Option<(u32, u32)> {
        let full = ui.max_rect();
        let corner = Rect::from_min_max(full.max - vec2(18.0, 18.0), full.max);
        let r = ui.interact(corner, ui.scope_id().with("resize"), Sense::drag()).on_hover_cursor(egui::CursorIcon::ResizeNwSe);
        let p = ui.painter();
        for k in 0..3 {
            let o = 4.0 + k as f32 * 4.0;
            p.line_segment(
                [pos2(full.right() - o - 4.0, full.bottom() - 4.0), pos2(full.right() - 4.0, full.bottom() - o - 4.0)],
                Stroke::new(1.0_f32, Color32::from_gray(96)),
            );
        }
        let id = ui.scope_id().with("resize-size");
        if r.drag_started() {
            ui.data_mut(|d| d.insert_temp(id, full.size()));
        }
        if r.dragged() {
            let size: egui::Vec2 = ui.data(|d| d.get_temp(id).unwrap_or(full.size())) + r.drag_delta();
            ui.data_mut(|d| d.insert_temp(id, size));
            let w = (size.x.round() as u32).clamp(MIN_SIZE.0, MAX_SIZE.0);
            let h = (size.y.round() as u32).clamp(MIN_SIZE.1, MAX_SIZE.1);
            p.text(full.max - vec2(24.0, 24.0), Align2::RIGHT_BOTTOM, format!("{w} × {h}"), font(11.0), Color32::from_gray(185));
            return Some((w, h));
        }
        None
    }
}

/// Adds an undo entry to the current slot, keeping the latest 200.
fn record(m: &mut mini_core::EditorMemory, before: Vec<f32>) {
    let slot = m.slot;
    m.undo[slot].push(before);
    if m.undo[slot].len() > 200 {
        m.undo[slot].remove(0);
    }
    m.redo[slot].clear();
}

/// Wheel notches in this frame, up positive. A touchpad sends fractions of one.
/// Egui's smoothed scroll spreads a notch over many frames and turns sideways with Shift.
pub(crate) fn notches(ui: &Ui) -> f32 {
    ui.input(|i| {
        let notch = |e: &egui::Event| match e {
            egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta, .. } => delta.y / 50.0,
            egui::Event::MouseWheel { delta, .. } => delta.y,
            _ => 0.0,
        };
        i.events.iter().map(notch).sum()
    })
}

/// Clamps a logical size into the allowed range.
pub fn constrain((w, h): (u32, u32)) -> (u32, u32) {
    (w.clamp(MIN_SIZE.0, MAX_SIZE.0), h.clamp(MIN_SIZE.1, MAX_SIZE.1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mini_core::{ParamDef, Unit};

    static DEFS: [ParamDef; 2] = [ParamDef::linear("a", "A", 0.0, 1.0, 0.0, Unit::None), ParamDef::BYPASS];

    #[test]
    fn a_step_right_after_undo_can_be_undone() {
        let shared = Shared::new(&DEFS);
        let kit = Kit { shared: &shared, host: &(), presets: &[] };
        kit.step(0, 0.2, 0.0);
        kit.undo();
        kit.step(0, 0.4, 0.1);
        kit.undo();
        assert_eq!(shared.params.get(0), 0.0);
        kit.redo();
        assert_eq!(shared.params.get(0), 0.4, "redo returns the new step, not the one before it");
    }
}
