//! The measured views that open beside the main drawing.
use super::super::probe::{Measure, Test, COLUMNS};
use super::*;

/// Columns of the comb view, and steps inside each one.
const COMB: usize = 79;
const TEETH: usize = 14;

impl Print {
    /// Keeps the open view's measurement up to date. Runs nothing while the view is closed.
    pub fn measure<D: Dsp>(&mut self, k: &Kit, p: &Panel, now: f64) {
        if !self.lens {
            return;
        }
        match p.lens {
            Lens::Space { freeze, predelay, fixed, .. } => {
                if self.span <= 0. {
                    self.span = tail_span(k.plain(p.axes[0]));
                }
                let test = Test::Impulse { span: self.span, predelay, freeze: k.on(freeze).then_some(freeze) };
                self.probe.update::<D>(k.shared, now, test, fixed);
            }
            Lens::Harmonics { fixed } => self.probe.update::<D>(k.shared, now, Test::Tone, fixed),
            _ => {}
        }
    }

    /// Reverb's response to one impulse, in dB. Time runs as a square root, so the pre-delay and
    /// the reflections stay readable next to the whole tail.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn space(&mut self, ui: &Ui, c: &Canvas, rect: Rect, k: &Kit, p: &Panel, t: &Tape, r: &Response, reduced: bool) {
        let Lens::Space { predelay, freeze, .. } = p.lens else { return };
        let x = p.axes[0];
        let decay = k.plain(x);
        if !r.dragged() {
            self.span = tail_span(decay);
        }
        let span = self.span;
        let height = |db: f32| (db + 72.) / 84.;
        let at = |u: f32, v: f32| pos2(rect.left() + rect.width() * u, rect.bottom() - rect.height() * v);
        let along = |seconds: f32| (seconds / span).max(0.).sqrt();
        let geom = c.p.with_clip_rect(rect);
        for db in [0., -30., -60.] {
            c.line(at(0., height(db)), at(1., height(db)), 0.7, Color32::from_gray(if db == -60. { 70 } else { 34 }));
        }
        if let Some(Measure::Impulse { span: measured, peak, tail, high }) = &self.probe.measure {
            if *measured == span {
                let column = |j: usize| (j as f32 + 0.5) / COLUMNS as f32;
                for (j, &db) in peak.iter().enumerate().filter(|(_, &db)| db > -72.) {
                    let early = column(j).powi(2) * span < predelay + 0.15;
                    let color = if early { Color32::from_gray(150) } else { Color32::from_gray(52) };
                    geom.line_segment([at(column(j), 0.), at(column(j), height(db))], Stroke::new(1.1 * c.scale, color));
                }
                let trace = |levels: &[f32; COLUMNS]| -> Vec<Pos2> {
                    let audible = levels.iter().enumerate().filter(|(_, &db)| db > -100.);
                    audible.map(|(j, &db)| at(column(j), height(db))).collect()
                };
                dashed(&geom, &trace(high), 1.2 * c.scale, SOFT);
                geom.add(Shape::line(trace(tail), Stroke::new(1.9 * c.scale, WHITE)));
                // Where the last hit is on its way down, by the clock of the recorded input.
                let since = t.hits.last().map(|&h| (t.len() - h.min(t.len())) as f32 / t.rate + predelay);
                if let Some(s) = since.filter(|&s| s < span && t.selected.is_none() && !reduced) {
                    let j = ((along(s) * COLUMNS as f32) as usize).min(COLUMNS - 1);
                    if tail[j] > -72. {
                        c.p.circle_filled(at(column(j), height(tail[j])), 3.2 * c.scale, GOLD);
                    }
                }
            }
        }
        if k.on(freeze) {
            // Drawn by hand, so the sign keeps the weight of the plot.
            let center = at(0.95, 0.96);
            let loop_ = (0..=48).map(|i| {
                let a = TAU * i as f32 / 48.;
                center + vec2(9. * a.sin(), 4.5 * (2. * a).sin()) * c.scale
            });
            c.p.add(Shape::line(loop_.collect(), Stroke::new(1.6 * c.scale, WHITE)));
        }
        let legend = at(0.4, 0.96);
        c.line(legend, legend + vec2(6. * c.scale, 0.), 1.2, SOFT);
        c.line(legend + vec2(9. * c.scale, 0.), legend + vec2(15. * c.scale, 0.), 1.2, SOFT);
        c.text(legend + vec2(20. * c.scale, 0.), Align2::LEFT_CENTER, "> 4 kHz", 9., SOFT, false);
        // Decay is the time to fall 60 dB. The handle sits where the measured tail should cross.
        let pin = rect.shrink(3. * c.scale).clamp(at(along(predelay + decay), height(-60.)));
        for db in [0., -30., -60.] {
            // The handle marks -60 dB itself when it reaches the label.
            if db > -60. || pin.x < rect.right() - 30. * c.scale {
                c.text(at(1., height(db)) - vec2(0., 7. * c.scale), Align2::RIGHT_CENTER, &c.local(db, 0), 9., SOFT, false);
            }
        }
        c.line(pin, pos2(pin.x, rect.bottom()), 0.8, SOFT);
        c.pin(pin, None, true);
        let times: &[f32] = if span == 4. {
            &[0., 0.1, 0.5, 1., 2., 4.]
        } else if span == 10. {
            &[0., 0.2, 1., 2.5, 5., 10.]
        } else {
            &[0., 0.5, 2., 5., 10., 20.]
        };
        for (i, &s) in times.iter().enumerate() {
            let a = at(along(s), 0.) + vec2(0., 4. * c.scale);
            c.line(a, a + vec2(0., 5. * c.scale), 0.8, DIM);
            let align = match i {
                0 => Align2::LEFT_CENTER,
                5 => Align2::RIGHT_CENTER,
                _ => Align2::CENTER_CENTER,
            };
            let text = if i == 5 { format!("{} s", c.local(s, 1)) } else { c.local(s, 1) };
            c.text(a + vec2(0., 16. * c.scale), align, &text, 9.5, SOFT, false);
        }
        k.drag_xy(ui, r, Some(x), None, |pt| {
            let u = ((pt.x - rect.left()) / rect.width()).clamp(0., 1.);
            (k.shared.defs[x].to_normalized(u * u * span - predelay), 0.)
        });
    }

    /// The measured view beside the main drawing.
    pub(super) fn side(&mut self, ui: &Ui, c: &Canvas, k: &Kit, p: &Panel, t: &Tape) {
        let rect = c.rect(534., 95., 158., 162.);
        let at = |u: f32, v: f32| pos2(rect.left() + rect.width() * u, rect.bottom() - rect.height() * v);
        let geom = c.p.with_clip_rect(rect);
        let quiet = Color32::from_gray(40);
        match &p.lens {
            Lens::None => {}
            Lens::Space { width, .. } => {
                let r = pad(ui, c, rect);
                let center = rect.center();
                let radius = rect.width().min(rect.height()) * 0.5;
                for d in [-1., 1.] {
                    c.line(center - vec2(d, 1.) * radius * 0.707, center + vec2(d, 1.) * radius * 0.707, 0.8, quiet);
                }
                // Left and right turn 45 degrees: mono stands up, a wide tail spreads out.
                let n = t.display_len();
                let window = if t.selected.is_some() { n.min(t.rate as usize) } else { n.min((t.rate * 0.1) as usize) };
                let start = if t.selected.is_some() { 0 } else { n - window };
                let step = (window / 900).max(1);
                let (mut most, mut ll, mut rr, mut lr) = (0f32, 0f32, 0f32, 0f32);
                for i in (start..start + window).step_by(step) {
                    let [a, b] = t.output(i);
                    most = most.max(a.abs()).max(b.abs());
                    ll += a * a;
                    rr += b * b;
                    lr += a * b;
                }
                if most > 0.0003 {
                    let mut cloud = egui::Mesh::default();
                    let dot = vec2(1.3, 1.3) * c.scale;
                    for i in (start..start + window).step_by(step) {
                        let [a, b] = t.output(i);
                        let offset = vec2(b - a, -a - b) * radius * 0.5 / most;
                        let age = 0.35 + 0.65 * (i - start) as f32 / window as f32;
                        let shade = Color32::from_white_alpha((210. * age) as u8);
                        cloud.add_colored_rect(Rect::from_center_size(center + offset, dot), shade);
                    }
                    geom.add(Shape::mesh(cloud));
                }
                let value = k.shared.params.get(*width);
                for d in [-1., 1.] {
                    let mark = center + vec2(d * value * (radius - 3. * c.scale), 0.);
                    let bright = r.hovered() || r.dragged() || r.has_focus();
                    c.line(mark - vec2(0., 8. * c.scale), mark + vec2(0., 8. * c.scale), 2.5, if bright { WHITE } else { SOFT });
                }
                let foot = rect.bottom() + 20. * c.scale;
                c.text(pos2(rect.left(), foot), Align2::LEFT_CENTER, c.tr("L", "I"), 9.5, SOFT, false);
                c.text(pos2(rect.right(), foot), Align2::RIGHT_CENTER, c.tr("R", "D"), 9.5, SOFT, false);
                let text = if r.hovered() || r.dragged() || r.has_focus() {
                    let def = &k.shared.defs[*width];
                    format!("{} {}", translate(c, def.name), def.text(value))
                } else if most > 0.0003 {
                    let together = lr / (ll * rr).sqrt().max(1e-12);
                    format!("{} {}", c.tr("Correlation", "Correlación"), c.local(together, 2))
                } else {
                    String::new()
                };
                c.text(pos2(center.x, foot), Align2::CENTER_CENTER, &text, 9.5, INK, false);
                k.drag_xy(ui, &r, Some(*width), None, |pt| ((pt.x - center.x).abs() / radius, 0.));
                key_step(ui, &r, k, *width);
                k.wheel(ui, &r, *width);
            }
            Lens::Transfer { curve, knee } => {
                let r = pad(ui, c, rect);
                let [threshold, ratio] = p.axes;
                let u = k.shared.params.get(threshold);
                let half = knee / 120.;
                geom.rect_filled(Rect::from_min_max(at((u - half).max(0.), 1.), at((u + half).min(1.), 0.)), 0, DARK);
                c.line(at(0., 0.), at(1., 1.), 0.8, DIM);
                dashed(&geom, &[at(u, 0.), at(u, 1.)], c.scale, SOFT);
                let path = curve.iter().enumerate().map(|(i, db)| at(i as f32 / 120., 1. + db / 60.)).collect();
                geom.add(Shape::line(path, Stroke::new(1.9 * c.scale, WHITE)));
                // Input and output of the same moment. The detector holds its peaks, so against it a
                // fading sound would seem to lose level. The curve leaves out the Output gain.
                if t.selected.is_none() && !t.monitor.playing() {
                    let recent = if t.fresh { t.recent(0.035) } else { [0.; 2] };
                    for (held, peak) in self.level.iter_mut().zip(recent) {
                        let above = 80. + 20. * peak.max(0.0001).log10();
                        *held = (*held - 1.2).max(above);
                    }
                    let trim = k.shared.index_of("output").map_or(0., |i| k.plain(i));
                    let [input, output] = [self.level[0] - 80., self.level[1] - 80. - trim];
                    if input > -60. {
                        geom.circle_filled(at(1. + input / 60., 1. + output / 60.), 3.6 * c.scale, GOLD);
                    }
                }
                ticks(c, rect, &["−60", "−30", "0 dB"]);
                k.drag_xy(ui, &r, Some(threshold), None, |pt| ((pt.x - rect.left()) / rect.width(), 0.));
                key_step(ui, &r, k, threshold);
                k.wheel(ui, &r, ratio);
            }
            Lens::Harmonics { .. } => {
                let wave = Rect::from_min_max(rect.min, at(1., 0.62));
                c.line(wave.left_center(), wave.right_center(), 0.7, DIM);
                let Some(Measure::Tone { hz, cycle, harmonics, thd }) = &self.probe.measure else { return };
                let most = cycle.iter().flatten().fold(0.001f32, |m, v| m.max(v.abs()));
                for (side, color, w) in [(0, SIDE, 1.2), (1, WHITE, 1.9)] {
                    let path = cycle.iter().enumerate().map(|(j, v)| {
                        let u = j as f32 / (cycle.len() - 1) as f32;
                        pos2(wave.left() + wave.width() * u, wave.center().y - v[side] / most * wave.height() * 0.47)
                    });
                    c.p.add(Shape::line(path.collect(), Stroke::new(w * c.scale, color)));
                }
                c.text(at(0., 0.54), Align2::LEFT_CENTER, &format!("{} Hz · −12 dBFS", c.local(*hz, 0)), 9., SOFT, false);
                c.text(at(1., 0.54), Align2::RIGHT_CENTER, &format!("THD {} %", c.local(*thd, 1)), 9., INK, true);
                for (h, db) in harmonics.iter().enumerate() {
                    let u = (h as f32 + 0.5) / 10.;
                    let v = (1. + db / 72.).clamp(0., 1.) * 0.46;
                    let bar = 0.028;
                    c.p.rect_filled(Rect::from_min_max(at(u - bar, 0.46), at(u + bar, 0.)), 0, Color32::from_gray(20));
                    // Even harmonics come from an uneven curve: Bias or the Tube shape.
                    let color = if h % 2 == 0 { INK } else { GOLD };
                    c.p.rect_filled(Rect::from_min_max(at(u - bar, v), at(u + bar, 0.)), 0, color);
                    let foot = pos2(at(u, 0.).x, rect.bottom() + 20. * c.scale);
                    c.text(foot, Align2::CENTER_CENTER, &(h + 1).to_string(), 9., if h % 2 == 0 { SOFT } else { GOLD }, false);
                }
            }
            Lens::Comb { response } => {
                let height = |db: f32| (db + 42.) / 60.;
                c.line(at(0., height(0.)), at(1., height(0.)), 0.7, DIM);
                for (side, color, w) in [(1, SIDE, 1.1), (0, WHITE, 1.7)] {
                    for j in 0..COMB {
                        // Teeth narrower than a column become its full range, so none go missing.
                        let (mut low, mut high) = (f32::MAX, f32::MIN);
                        for i in 0..=TEETH {
                            let u = (j as f32 + i as f32 / TEETH as f32) / COMB as f32;
                            let db = response(side, 100. * 100f32.powf(u));
                            low = low.min(db);
                            high = high.max(db);
                        }
                        let u = (j as f32 + 0.5) / COMB as f32;
                        geom.line_segment(
                            [at(u, height(low)), at(u, height(high)) - vec2(0., c.scale)],
                            Stroke::new(w * c.scale, color),
                        );
                    }
                }
                // Outside the plot: with Feedback the comb can reach any height beside its line.
                for (text, y) in [("0", 0.), ("dB", 10.)] {
                    c.text(at(0., height(0.)) + vec2(-3., y) * c.scale, Align2::RIGHT_CENTER, text, 9., SOFT, false);
                }
                ticks(c, rect, &["100", "1k", "10k Hz"]);
            }
        }
    }
}

/// Seconds across the decay views.
pub(super) fn tail_span(decay: f32) -> f32 {
    // Leave room past the handle, so a drag can always reach the next range.
    if decay <= 3.7 {
        4.
    } else if decay <= 9.3 {
        10.
    } else {
        20.
    }
}

/// The side view as a second handle for the parameter it shows.
fn pad(ui: &Ui, c: &Canvas, rect: Rect) -> Response {
    let r = ui
        .interact(rect, ui.scope_id().with("lens-pad"), Sense::click_and_drag())
        .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
    if r.clicked() || r.drag_started() {
        r.request_focus();
    }
    c.focus(&r);
    r
}
