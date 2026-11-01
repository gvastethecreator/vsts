//! Controls bound to parameters, and the editor frame (background, header, theme and power).
//! Every edit applies to the shared parameters at once and is reported to the host as a gesture.

use std::f32::consts::PI;
use std::sync::atomic::Ordering;

use crate::egui::{pos2, vec2, Align2, Color32, CornerRadius, FontFamily, FontId, Pos2, Rect, Sense, Shape, Stroke, Ui};
use mini_core::Shared;

use crate::Palette;

/// The host side of parameter edits (VST3 component handler, CLAP event queue, or nothing).
pub trait HostEdits {
    fn begin(&self, index: usize);
    fn perform(&self, index: usize, normalized: f32);
    fn end(&self, index: usize);
}

/// No host: previews and tests.
impl HostEdits for () {
    fn begin(&self, _: usize) {}
    fn perform(&self, _: usize, _: f32) {}
    fn end(&self, _: usize) {}
}

pub const HEADER: f32 = 40.0;
const KNOB: f32 = 52.0;
const SWEEP: f32 = 1.5 * PI;

pub struct Kit<'a> {
    pub shared: &'a Shared,
    pub host: &'a dyn HostEdits,
    pub pal: Palette,
}

pub fn font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}

impl<'a> Kit<'a> {
    pub fn new(shared: &'a Shared, host: &'a dyn HostEdits, accent: u32) -> Self {
        Self { shared, host, pal: Palette::new(shared.light.load(Ordering::Relaxed), accent) }
    }

    /// Plain value of a parameter.
    pub fn plain(&self, index: usize) -> f32 {
        self.shared.defs[index].to_plain(self.shared.params.get(index))
    }

    /// A complete edit gesture (clicks, wheel steps, resets).
    pub fn set(&self, index: usize, normalized: f32) {
        self.host.begin(index);
        self.shared.params.set(index, normalized);
        self.host.perform(index, self.shared.params.get(index));
        self.host.end(index);
    }

    /// Paints the background and header, and returns the body area below it.
    pub fn frame(&self, ui: &mut Ui, title: &str) -> Rect {
        let full = ui.max_rect();
        let p = ui.painter();
        p.rect_filled(full, CornerRadius::ZERO, self.pal.bg);
        let header = Rect::from_min_size(full.min, vec2(full.width(), HEADER));
        p.circle_filled(pos2(header.left() + 20.0, header.center().y), 5.0, self.pal.accent);
        p.text(pos2(header.left() + 34.0, header.center().y), Align2::LEFT_CENTER, title, bold(15.0), self.pal.ink);

        // Power (bypass) at the far right, theme switch beside it.
        let bypass = self.shared.bypass_index();
        let power = Rect::from_center_size(pos2(header.right() - 24.0, header.center().y), vec2(28.0, 28.0));
        let on = self.plain(bypass) < 0.5;
        let r = ui.interact(power, ui.id().with("power"), Sense::click()).on_hover_text(if on { "Effect on. Click to bypass." } else { "Bypassed. Click to turn on." });
        if r.clicked() {
            self.set(bypass, if on { 1.0 } else { 0.0 });
        }
        let color = if on { self.pal.accent_ink } else { self.pal.quiet };
        let p = ui.painter();
        if r.hovered() {
            p.circle_filled(power.center(), 14.0, self.pal.raised);
        }
        let c = power.center();
        let arc: Vec<Pos2> = (0..=24).map(|i| {
            let a = -PI / 2.0 + 0.7 + (2.0 * PI - 1.4) * i as f32 / 24.0;
            c + vec2(a.cos(), a.sin()) * 7.0
        }).collect();
        p.add(Shape::line(arc, Stroke::new(1.8_f32, color)));
        p.line_segment([c + vec2(0.0, -9.0), c + vec2(0.0, -2.5)], Stroke::new(1.8_f32, color));

        let theme = Rect::from_center_size(pos2(header.right() - 58.0, header.center().y), vec2(28.0, 28.0));
        let r = ui.interact(theme, ui.id().with("theme"), Sense::click()).on_hover_text(if self.pal.light { "Switch to dark" } else { "Switch to light" });
        if r.clicked() {
            self.shared.light.store(!self.pal.light, Ordering::Relaxed);
        }
        let p = ui.painter();
        if r.hovered() {
            p.circle_filled(theme.center(), 14.0, self.pal.raised);
        }
        // Half-filled disc: the usual light/dark sign.
        let c = theme.center();
        p.circle_stroke(c, 7.0, Stroke::new(1.6_f32, self.pal.quiet));
        let half: Vec<Pos2> = (0..=16).map(|i| {
            let a = -PI / 2.0 + PI * i as f32 / 16.0;
            c + vec2(a.cos(), a.sin()) * 7.0
        }).collect();
        p.add(Shape::convex_polygon(half, self.pal.quiet, Stroke::NONE));

        Rect::from_min_max(pos2(full.left(), header.bottom()), full.max)
    }

    /// A rounded panel for a live view or a control group.
    pub fn panel(&self, ui: &Ui, rect: Rect) {
        ui.painter().rect_filled(rect, CornerRadius::same(12), self.pal.panel);
    }

    /// A rotary knob with its name and value under it, centred in `rect`. Vertical drag (Shift
    /// for fine), wheel, double-click to reset. `bipolar` draws the arc from the centre.
    pub fn knob(&self, ui: &mut Ui, rect: Rect, index: usize, bipolar: bool) {
        let def = &self.shared.defs[index];
        let center = pos2(rect.center().x, rect.top() + KNOB / 2.0 + 4.0);
        let hit = Rect::from_center_size(center, vec2(KNOB + 8.0, KNOB + 8.0));
        let id = ui.id().with(def.key);
        let r = ui.interact(hit, id, Sense::click_and_drag());
        let mut value = self.shared.params.get(index);
        let fine = ui.input(|i| i.modifiers.shift);
        if r.drag_started() {
            self.host.begin(index);
        }
        if r.dragged() {
            let delta = -r.drag_delta().y / if fine { 1200.0 } else { 220.0 };
            if delta != 0.0 {
                value = (value + delta).clamp(0.0, 1.0);
                self.shared.params.set(index, value);
                self.host.perform(index, value);
            }
        }
        if r.drag_stopped() {
            self.host.end(index);
        }
        if r.double_clicked() {
            value = def.default_normalized();
            self.set(index, value);
        }
        if r.hovered() && !r.dragged() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll != 0.0 {
                value = (value + scroll.signum() * if fine { 0.002 } else { 0.02 }).clamp(0.0, 1.0);
                self.set(index, value);
            }
        }

        let p = ui.painter();
        let radius = KNOB / 2.0;
        p.circle_filled(center, radius - 7.0, if r.hovered() || r.dragged() { self.pal.track } else { self.pal.raised });
        let start = 0.75 * PI;
        let point = |a: f32, rad: f32| center + vec2(a.cos(), a.sin()) * rad;
        let arc = |from: f32, to: f32| -> Vec<Pos2> {
            let n = ((to - from).abs() * 12.0).ceil().max(2.0) as usize;
            (0..=n).map(|i| point(from + (to - from) * i as f32 / n as f32, radius - 2.0)).collect()
        };
        p.add(Shape::line(arc(start, start + SWEEP), Stroke::new(3.0_f32, self.pal.track)));
        let at = start + SWEEP * value;
        let from = if bipolar { start + SWEEP * 0.5 } else { start };
        if (at - from).abs() > 1e-3 {
            p.add(Shape::line(arc(from, at), Stroke::new(3.0_f32, self.pal.accent)));
        }
        p.line_segment([point(at, radius - 18.0), point(at, radius - 9.0)], Stroke::new(2.0_f32, self.pal.ink));

        let text_y = center.y + radius + 10.0;
        p.text(pos2(center.x, text_y), Align2::CENTER_CENTER, def.name, font(11.5), self.pal.quiet);
        p.text(pos2(center.x, text_y + 15.0), Align2::CENTER_CENTER, def.text(value), font(12.0), self.pal.ink);
    }

    /// Knobs spread evenly across `rect`.
    pub fn knob_row(&self, ui: &mut Ui, rect: Rect, knobs: &[(usize, bool)]) {
        let w = rect.width() / knobs.len() as f32;
        for (i, &(index, bipolar)) in knobs.iter().enumerate() {
            let cell = Rect::from_min_size(pos2(rect.left() + w * i as f32, rect.top()), vec2(w, rect.height()));
            self.knob(ui, cell, index, bipolar);
        }
    }

    /// A segmented switch for a choice parameter.
    pub fn choice(&self, ui: &mut Ui, rect: Rect, index: usize) {
        let def = &self.shared.defs[index];
        let mini_core::Kind::Choice(options) = def.kind else { return };
        let current = self.plain(index) as usize;
        let p = ui.painter();
        p.rect_filled(rect, CornerRadius::same(8), self.pal.raised);
        let w = rect.width() / options.len() as f32;
        for (i, option) in options.iter().enumerate() {
            let cell = Rect::from_min_size(pos2(rect.left() + w * i as f32, rect.top()), vec2(w, rect.height()));
            let r = ui.interact(cell, ui.id().with((def.key, i)), Sense::click());
            if r.clicked() && i != current {
                self.set(index, def.to_normalized(i as f32));
            }
            let p = ui.painter();
            let selected = i == current;
            if selected {
                p.rect_filled(cell.shrink(2.0), CornerRadius::same(6), self.pal.accent);
            } else if r.hovered() {
                p.rect_filled(cell.shrink(2.0), CornerRadius::same(6), self.pal.track);
            }
            let ink = if selected { on_accent(self.pal.accent) } else { self.pal.quiet };
            p.text(cell.center(), Align2::CENTER_CENTER, *option, font(11.5), ink);
        }
    }

    /// A labelled on/off pill for a toggle parameter.
    pub fn toggle(&self, ui: &mut Ui, rect: Rect, index: usize) {
        let def = &self.shared.defs[index];
        let on = self.plain(index) >= 0.5;
        let r = ui.interact(rect, ui.id().with(def.key), Sense::click());
        if r.clicked() {
            self.set(index, if on { 0.0 } else { 1.0 });
        }
        let p = ui.painter();
        p.rect_filled(rect, CornerRadius::same(8), if on { self.pal.accent } else if r.hovered() { self.pal.track } else { self.pal.raised });
        p.text(rect.center(), Align2::CENTER_CENTER, def.name, font(11.5), if on { on_accent(self.pal.accent) } else { self.pal.quiet });
    }

    /// A small caption in a view's corner.
    pub fn caption(&self, ui: &Ui, pos: Pos2, text: &str) {
        ui.painter().text(pos, Align2::LEFT_TOP, text, font(11.0), self.pal.quiet);
    }
}

/// Black or white text, whichever reads better on `fill`.
pub fn on_accent(fill: Color32) -> Color32 {
    let l = 0.2126 * f32::from(fill.r()) + 0.7152 * f32::from(fill.g()) + 0.0722 * f32::from(fill.b());
    if l > 150.0 { Color32::BLACK } else { Color32::WHITE }
}
