mod lens;
mod route;

use super::probe::Probe;
use super::*;
use lens::tail_span;
use route::Route;
use std::f32::consts::TAU;

#[derive(Default)]
pub(super) struct Print {
    pub band: Option<usize>,
    pub solo: bool,
    pub analyze: Option<usize>,
    reduction: f32,
    /// Delay of each voice over time, L in 0..4 and R in 4..8.
    oscillation: std::collections::VecDeque<(f64, [f32; 8])>,
    spectrum: Option<Box<[crate::spectrum::Analyzer; 2]>>,
    span: f32,
    right: bool,
    envelope: [f32; 32],
    /// Whether the measured view is open. The window remembers it, the session does not.
    lens: bool,
    probe: Probe,
    /// Input and output level in dB above -80, for the transfer view.
    level: [f32; 2],
    /// Handle minus pointer when a drag starts, in points across and in value up. Grabbing
    /// a handle off its centre must not move it.
    hold: [f32; 2],
    /// Passes through L and R of the echo under the pointer.
    passes: [f32; 2],
}

impl Print {
    pub fn show(&mut self, ui: &Ui, c: &Canvas, k: &Kit, p: &Panel, t: &Tape, reduced: bool) {
        let off = k.on(k.shared.bypass_index());
        // Bypass draws only the input, so there is nothing to measure beside it.
        let lens = match p.lens {
            _ if off => None,
            Lens::None => None,
            Lens::Space { .. } => Some(c.tr("Space", "Espacio")),
            Lens::Transfer { .. } => Some(c.tr("Curve", "Curva")),
            Lens::Harmonics { .. } => Some(c.tr("Harmonics", "Armónicos")),
            Lens::Comb { .. } => Some(c.tr("Comb", "Peine")),
        };
        if let Some(label) = lens {
            if c.button(ui, "lens", c.rect(619., 67., 74., 21.), label, self.lens) {
                self.lens = !self.lens;
            }
        }
        let open = self.lens && lens.is_some();
        // The main drawing gives up part of its width. Its gesture stays the same.
        let slide = if reduced {
            f32::from(u8::from(open))
        } else {
            ui.ctx().animate_bool_with_time(ui.scope_id().with("lens-slide"), open, 0.18)
        };
        let rect = c.rect(222., 95., 470. - 180. * slide, 162.);
        let mut hint = if off { "Bypass" } else { p.hint[c.es as usize] };
        let timing;
        if let Effect::Chorus { centers_ms, .. } = p.effect {
            if !off && centers_ms[0] < k.plain(p.quick[0]) {
                timing = format!("{hint}  ·  {} {} ms", c.tr("Effective delay", "Retardo efectivo"), c.local(centers_ms[0], 2));
                hint = &timing;
            }
        }
        if !off && matches!(p.effect, Effect::Equalizer { .. }) {
            let band = self.band.unwrap_or(2);
            let kind = &k.shared.defs[band * 6 + 1];
            let kind = translate(c, &kind.text(k.shared.params.get(band * 6 + 1))).to_owned();
            c.label(222., 78., &format!("{} {} / 6  ·  {}", hint, band + 1, kind), 11., INK);
        } else {
            c.label(222., 78., hint, 11., INK);
        }
        let tag = if let Some(i) = t.selected {
            format!("{} {:02} / {:02}", c.tr("Hit", "Golpe"), i + 1, t.hits.len())
        } else if t.whole {
            c.tr("Whole phrase", "Frase entera").into()
        } else {
            c.tr("Live", "En vivo").into()
        };
        c.text(c.at(if lens.is_some() { 609. } else { 693. }, 78.), Align2::RIGHT_CENTER, &tag, 10., SOFT, false);
        let r = ui
            .interact(c.rect(220., 90., 475. - 180. * slide, 199.), ui.scope_id().with("print"), Sense::click_and_drag())
            .on_hover_cursor(egui::CursorIcon::Grab);
        if r.clicked() || r.drag_started() {
            r.request_focus();
        }
        c.focus(&r);
        if off {
            wave(c, rect, t, true);
            return;
        }
        let [mut x, y] = p.axes;
        let norm = |pt: Pos2| ((pt.x - rect.left()) / rect.width(), 1. - (pt.y - rect.top()) / rect.height());
        let at = |u: f32, v: f32| pos2(rect.left() + rect.width() * u, rect.bottom() - rect.height() * v);
        let a = k.shared.params.get(x);
        let b = k.shared.params.get(y);
        let db = |v: f32| 20. * v.max(0.0001).log10();
        let point = |pt: Pos2| c.pin(rect.shrink(3. * c.scale).clamp(pt), None, true);
        let geom = c.p.with_clip_rect(rect);
        if slide > 0. {
            let mut painter = c.p.clone();
            painter.set_opacity(slide * slide);
            self.side(ui, &Canvas { p: painter, ..*c }, k, p, t);
        }
        match p.effect {
            Effect::Reverb { .. } if open => self.space(ui, c, rect, k, p, t, &r, reduced),
            Effect::Reverb { .. } => {
                let v = k.plain(x);
                if !r.dragged() {
                    self.span = tail_span(v);
                }
                let span = self.span;
                let n = (span * t.rate) as usize;
                let rows = 22;
                let width: usize = 156;
                let step = (n / width).max(1);
                // Complete columns of history. A full one also closes the last column.
                let heard = match (t.display_len() / step).min(width + 1) {
                    n if n == width => n + 1,
                    n => n,
                };
                let mut top = [0.; 157];
                let mut energy_map = [[0f32; 157]; 22];
                for (row, band) in energy_map.iter_mut().enumerate() {
                    for (j, v) in band.iter_mut().enumerate() {
                        let start = j * step + step * row / rows;
                        let end = (start + step / rows).min(t.display_len());
                        for i in (start..end).step_by(6) {
                            let [l, r] = t.output(i);
                            *v = v.max(l.abs()).max(r.abs());
                        }
                    }
                }
                // One ridge per phase of the output waveform. Hide the part behind the next ridge.
                for row in 0..rows {
                    let mut line = Vec::with_capacity(width + 1);
                    let live = Stroke::new(c.scale, Color32::from_gray(225 - row as u8 * 3));
                    // Time with nothing recorded is not silence. It keeps only the dim shape of Size.
                    let empty = Stroke::new(c.scale, Color32::from_gray(58));
                    for j in 0..=width {
                        if j == heard && !line.is_empty() {
                            geom.add(Shape::line(std::mem::take(&mut line), live));
                        }
                        let ridge = &energy_map[row];
                        let last = heard.saturating_sub(1).min(width - 1);
                        let energy = if j < heard {
                            ridge[j.min(last)] * 0.55 + ridge[j.saturating_sub(1)] * 0.2 + ridge[(j + 1).min(last)] * 0.25
                        } else {
                            0.
                        };
                        let z = row as f32 / (rows - 1) as f32;
                        // Logarithmic up to full scale, so loud peaks keep their shape.
                        let level = (1. + 400. * energy.min(1.)).ln() / 401f32.ln();
                        let h = 0.015 + z * (0.42 + 0.27 * b) + 0.46 * level * (1. - z * 0.37);
                        let pos = at(j as f32 / width as f32, h);
                        if h >= top[j] {
                            line.push(pos);
                            top[j] = h;
                        } else if !line.is_empty() {
                            line.push(at(j as f32 / width as f32, top[j]));
                            geom.add(Shape::line(std::mem::take(&mut line), if j < heard { live } else { empty }));
                        }
                    }
                    geom.add(Shape::line(line, if heard > width { live } else { empty }));
                }
                let pin = at(v / span, 0.08 + 0.84 * b);
                c.line(at(v / span, 0.), pin, 0.8, SOFT);
                point(pin);
                ticks(
                    c,
                    rect,
                    if span == 4. {
                        &["0", "1 s", "2 s", "3 s", "4 s"]
                    } else if span == 10. {
                        &["0", "2.5 s", "5 s", "7.5 s", "10 s"]
                    } else {
                        &["0", "5 s", "10 s", "15 s", "20 s"]
                    },
                );
                k.drag_xy(ui, &r, Some(x), Some(y), |pt| {
                    let (u, v) = norm(pt);
                    (k.shared.defs[x].to_normalized(u * span), (v - 0.08) / 0.84)
                });
            }
            Effect::Compressor => {
                let meter = &k.shared.telemetry.meters[0];
                let gr = meter.get();
                meter.set(0.);
                self.reduction = (self.reduction - 0.55).max(gr);
                let n = if t.selected.is_some() { (0.5 * t.rate) as usize } else { t.window() };
                let recorded = if t.selected.is_some() { n } else { t.len() };
                let column = |j: usize| j * n / 172..(j + 1) * n / 172;
                let reduction: [f32; 172] = std::array::from_fn(|j| t.reduction_peak(column(j)));
                let highest = reduction.iter().copied().fold(0., f32::max);
                let full = [12., 24., 36., 48.].into_iter().find(|&db| highest <= db).unwrap_or(60.);
                for (j, diff) in reduction.into_iter().enumerate() {
                    let (mut first, mut last) = (0f32, 0f32);
                    let span = column(j);
                    if span.start >= recorded {
                        break;
                    }
                    for i in span.step_by(4) {
                        let [l, r, ..] = t.source(i);
                        let [o, p] = t.output(i);
                        first = first.max(l.abs()).max(r.abs());
                        last = last.max(o.abs()).max(p.abs());
                    }
                    let peak = |v: f32, col| {
                        let u = j as f32 / 172.;
                        c.line(at(u, 0.), at(u, 0.74 * (1. + db(v) / 60.).clamp(0., 1.)), 1.65, col);
                    };
                    peak(first, DIM);
                    peak(last, INK);
                    let u = j as f32 / 172.;
                    c.line(at(u, 0.855), at(u, 0.85 - 0.11 * (diff / full).min(1.)), 1.45, GOLD);
                }
                let name = c.tr("REDUCTION", "REDUCCIÓN");
                let gr = if t.selected.is_some() { highest } else { self.reduction };
                c.text(at(0., 0.945), Align2::LEFT_CENTER, &format!("{}   {} dB", name, c.local(-gr, 1)), 10., INK, true);
                c.text(at(1., 0.945), Align2::RIGHT_CENTER, &format!("0–{full:.0} dB"), 9., SOFT, false);
                c.line(at(0., a * 0.74), at(1., a * 0.74), 1., SOFT);
                point(at(b, a * 0.74));
                if t.selected.is_some() {
                    ticks(c, rect, &["0", "125", "250", "375", "500 ms"]);
                } else {
                    ticks(c, rect, &["0", "1", "2", "3", "4 s"]);
                }
                k.drag_xy(ui, &r, Some(y), Some(x), |pt| {
                    let (u, v) = norm(pt);
                    (u, v / 0.74)
                });
            }
            Effect::Filter { curve, base, cutoff, sweep, kind, .. } => {
                self.spectrum(c, k, rect, t, 3, 124);
                let trace = |curve: &[f32; 257]| -> Vec<Pos2> {
                    curve.iter().enumerate().map(|(i, db)| at(i as f32 / 256., 0.75 + db / 72.)).collect()
                };
                let place = |curve: &[f32; 257], hz: f32| {
                    let u = k.shared.defs[x].to_normalized(hz);
                    at(u, (0.75 + curve[(u * 256.) as usize] / 72.).clamp(0.04, 0.93))
                };
                if let Some(base) = &base {
                    dashed(&geom, &trace(base), 1.1 * c.scale, SOFT);
                    // How far the LFO and the envelope can take the cutoff, and where it is now.
                    let [low, high] = sweep.map(|hz| at(k.shared.defs[x].to_normalized(hz), 1.01));
                    let now = place(&curve, cutoff);
                    c.line(low, high, 2., DIM);
                    c.line(pos2(now.x, low.y - 3. * c.scale), pos2(now.x, low.y + 3. * c.scale), 2.5, GOLD);
                    c.p.circle_filled(now, 3.2 * c.scale, GOLD);
                }
                geom.add(Shape::line(trace(&curve), Stroke::new(1.75 * c.scale, WHITE)));
                let d = k.shared.defs[kind];
                c.label(226., 106., translate(c, &d.text(k.shared.params.get(kind))), 11., SOFT);
                let pin = place(base.as_ref().unwrap_or(&curve), k.plain(x));
                c.line(at(a, 1.), pin, 0.85, SOFT);
                point(pin);
                // The handle follows the curve, not Resonance, so vertical moves are relative.
                let height = |pt: Pos2| (norm(pt).1 - 0.1) / 0.8;
                if let Some(pt) = pressed(ui, &r) {
                    self.hold[1] = b - height(pt);
                }
                let hold = self.hold[1];
                k.drag_xy(ui, &r, Some(x), Some(y), |pt| (norm(pt).0, height(pt) + hold));
            }
            Effect::Equalizer { curve, band, gains, enabled, movable } => {
                self.spectrum(c, k, rect, t, self.analyze.unwrap_or(2), 215);
                c.line(at(0., 0.5), at(1., 0.5), 0.7, Color32::from_gray(58));
                let alone: Vec<_> = band.iter().enumerate().map(|(i, db)| at(i as f32 / 256., 0.5 + db / 48.)).collect();
                let on = enabled[self.band.unwrap_or(2)];
                crate::plot::fill_under(&geom, &alone, at(0., 0.5).y, Color32::from_white_alpha(if on { 34 } else { 12 }));
                if on {
                    geom.add(Shape::line(alone, Stroke::new(c.scale, SOFT)));
                } else {
                    dashed(&geom, &alone, c.scale, DIM);
                }
                let path: Vec<_> = curve.iter().enumerate().map(|(i, db)| at(i as f32 / 256., 0.5 + db / 48.)).collect();
                geom.add(Shape::line(path, Stroke::new(1.75 * c.scale, WHITE)));
                c.label(226., 104., "+24", 10., SOFT);
                c.p.rect_filled(c.rect(222., 242., 27., 15.), 0, Color32::from_black_alpha(185));
                c.label(226., 250., "−24", 10., SOFT);
                let pins: [Pos2; 6] = std::array::from_fn(|i| {
                    rect.shrink(4.).clamp(at(k.shared.params.get(i * 6 + 2), 0.5 + if movable[i] { gains[i] / 48. } else { 0. }))
                });
                if r.drag_started() || r.clicked() {
                    if let Some(pt) = ui.input(|i| i.pointer.press_origin()).or(r.interact_pointer_pos()) {
                        let idx = (0..6).min_by(|&i, &j| pins[i].distance(pt).total_cmp(&pins[j].distance(pt))).unwrap();
                        self.band = Some(idx);
                        if r.double_clicked() && movable[idx] {
                            let gain = 6 * idx + 3;
                            k.set(gain, k.shared.defs[gain].to_normalized(0.));
                        }
                    }
                }
                let sel = self.band.unwrap_or(2);
                for i in (0..6).filter(|&i| i != sel).chain([sel]) {
                    if enabled[i] {
                        c.pin(pins[i], Some(i + 1), i == sel);
                        continue;
                    }
                    // A band that is off goes dark and keeps its number. Selected, it gets a white rim.
                    c.p.circle_filled(pins[i], 10.8 * c.scale, BLACK);
                    c.p.circle_filled(pins[i], 8.1 * c.scale, if i == sel { WHITE } else { DARK });
                    if i == sel {
                        c.p.circle_filled(pins[i], 6.7 * c.scale, BLACK);
                    }
                    let ink = if i == sel { WHITE } else { SOFT };
                    c.text(pins[i], Align2::CENTER_CENTER, &(i + 1).to_string(), 10., ink, true);
                }
                let scale = k.plain(p.quick[1]) * 0.01;
                k.drag_xy(ui, &r, Some(sel * 6 + 2), (movable[sel] && scale > 0.).then_some(sel * 6 + 3), |pt| {
                    let (u, v) = norm(pt);
                    (u, (v - 0.5) / scale.max(0.001) + 0.5)
                });
                key_step(ui, &r, k, sel * 6 + 2);
                k.wheel(ui, &r, sel * 6 + 4);
                return;
            }
            Effect::Saturation { curve } => {
                for (u, v) in [((0., 0.), (1., 1.)), ((0., 0.5), (1., 0.5)), ((0.5, 0.), (0.5, 1.))] {
                    c.line(at(u.0, u.1), at(v.0, v.1), 0.7, DIM);
                }
                let line: Vec<_> = curve.iter().enumerate().map(|(i, v)| at(i as f32 / 256., 0.5 + v * 0.46)).collect();
                let n = t.display_len();
                // The curve glows only where the input swings.
                let swing = if t.selected.is_some() {
                    (0..n).step_by(8).map(|i| t.source(i)[0].abs().max(t.source(i)[1].abs())).fold(0., f32::max)
                } else {
                    t.levels[0].max(t.levels[1])
                }
                .min(1.);
                let reach = (swing * 128.) as usize;
                if reach > 0 {
                    for (w, g) in [(8., 30), (4., 85)] {
                        let part = line[128 - reach..=128 + reach].to_vec();
                        geom.add(Shape::line(part, Stroke::new(w * c.scale, Color32::from_white_alpha(g))));
                    }
                    for side in [-0.5, 0.5] {
                        let foot = at(0.5 + side * swing, 0.);
                        c.line(foot, foot - vec2(0., 6. * c.scale), 2., GOLD);
                    }
                }
                geom.add(Shape::line(line, Stroke::new(1.65 * c.scale, Color32::from_white_alpha(242))));
                // Anchor both views to the same recent attack, even in the gap between hits.
                let start = if t.selected.is_some() {
                    0
                } else {
                    t.hits
                        .iter()
                        .rev()
                        .copied()
                        .find(|&i| i + 1800 <= n && n - i < (t.rate * 0.6) as usize)
                        .unwrap_or_else(|| n.saturating_sub(1800))
                };
                for j in 0..124 {
                    let (mut pre, mut post) = (0f32, 0f32);
                    for i in start + j * 12..start + (j + 1) * 12 {
                        pre = pre.max(t.source(i)[0].abs());
                        post = post.max(t.output(i)[0].abs());
                    }
                    for (u, v, f) in [(0., 0.76, pre), (0.735, 0.26, post)] {
                        let u = u + j as f32 * 0.0021;
                        let h = (f * 0.31).clamp(0.003, 0.15);
                        c.line(at(u, v - h), at(u, v + h), 0.9, SOFT);
                    }
                }
                c.label(224., 104., c.tr("IN", "ENT"), 10., SOFT);
                c.text(at(1., 0.), Align2::RIGHT_BOTTOM, c.tr("OUT", "SAL"), 10., SOFT, false);
                ticks(c, rect, &["−1", "", c.tr("Input", "Entrada"), "", "+1"]);
                point(at(a, b));
                k.drag_xy(ui, &r, Some(x), Some(y), norm);
            }
            Effect::Chorus { voices, hz, shape, centers_ms, sweep, phases, .. } => {
                let now = ui.input(|i| i.time);
                if t.fresh && !reduced {
                    self.oscillation.push_back((now, std::array::from_fn(|j| k.shared.telemetry.meters[j].get())));
                    while self.oscillation.front().is_some_and(|v| v.0 < now - 4.) || self.oscillation.len() > 512 {
                        self.oscillation.pop_front();
                    }
                }
                let height = |ms: f32| 0.5 + (ms / centers_ms[0] - 0.68) * 0.69;
                if shape == 2 && (reduced || self.oscillation.is_empty()) {
                    // A random LFO has no fixed path. Show the range it moves in.
                    for center in &centers_ms[..voices] {
                        let range = Rect::from_min_max(at(0., height(*center)), at(1., height(center * (1. - sweep))));
                        geom.rect_filled(range, 0, Color32::from_white_alpha(22));
                    }
                }
                // R first and dashed, L over it.
                for slot in (0..voices).map(|v| v + 4).chain(0..voices) {
                    let (v, right) = (slot % 4, slot > 3);
                    let points: Vec<_> = self
                        .oscillation
                        .iter()
                        .filter(|(_, ms)| ms[slot] > 0.)
                        .map(|(time, ms)| at(1. - (now - time) as f32 / 4., height(ms[slot])))
                        .collect();
                    if !reduced && points.len() > 1 {
                        if right {
                            dashed(&geom, &points, 1.1 * c.scale, SIDE);
                        } else {
                            for (w, g) in [(12., 15), (6., 25), (1.8, 235)] {
                                geom.add(Shape::line(points.clone(), Stroke::new(w * c.scale, Color32::from_white_alpha(g))));
                            }
                        }
                    }
                    if shape == 2 {
                        continue;
                    }
                    // Continue the LFO back over the part that has no history yet.
                    let end = if reduced {
                        1.
                    } else {
                        self.oscillation.front().map_or(1., |p| (1. - (now - p.0) as f32 / 4.).clamp(0., 1.))
                    };
                    if end <= 0. {
                        continue;
                    }
                    let half = 0.5 * sweep;
                    let center = centers_ms[v];
                    let first = if reduced { None } else { self.oscillation.front().map(|(_, ms)| ms[slot]) };
                    let phase = match first.filter(|&ms| ms > 0. && half > 0.) {
                        Some(ms) => {
                            let lfo = (1. - (1. - ms / center) / half).clamp(-1., 1.);
                            let phase = if shape == 0 { lfo.asin() / TAU } else { lfo * 0.25 };
                            if self.oscillation.get(1).is_some_and(|next| next.1[slot] < ms) {
                                0.5 - phase
                            } else {
                                phase
                            }
                        }
                        None => phases[usize::from(right)][v] - if shape == 0 { 0. } else { 0.25 },
                    };
                    let path: Vec<_> = (0..=260)
                        .map(|i| {
                            let u = end * i as f32 / 260.;
                            let sine = ((phase + (u - end) * 4. * hz) * TAU).sin();
                            let lfo = if shape == 0 { sine } else { sine.asin() * 4. / TAU };
                            at(u, height(center * (1. - half * (1. - lfo))))
                        })
                        .collect();
                    if right {
                        dashed(&geom, &path, c.scale, DIM);
                    } else {
                        geom.add(Shape::line(path, Stroke::new(1.25 * c.scale, if reduced { INK } else { DIM })));
                    }
                }
                c.text(at(0.005, 0.95), Align2::LEFT_CENTER, c.tr("L", "I"), 10., INK, true);
                c.text(at(0.005, 0.95) + vec2(12. * c.scale, 0.), Align2::LEFT_CENTER, c.tr("R", "D"), 10., SIDE, true);
                ticks(c, rect, &["0", "1", "2", "3", "4 s"]);
                point(at(a, b));
                k.drag_xy(ui, &r, Some(x), Some(y), norm);
            }

            Effect::Delay { ms, link, sync, right, mode } => {
                let split = !k.on(link);
                if !r.dragged() {
                    self.span = if t.whole {
                        4000.
                    } else {
                        match ms[0].max(ms[1]) {
                            a if a < 25. => 125.,
                            a if a < 120. => 500.,
                            a if a < 280. => 1250.,
                            a if a < 680. => 2250.,
                            // R answers after both times in Ping-pong.
                            _ if split && mode == 1 => 4000f32.max((ms[0] + ms[1]) * 1.1),
                            a => 4000f32.max(a * 1.1),
                        }
                    }
                }
                let feedback = if k.plain(p.quick[2]) == 0. { 0. } else { k.plain(y) * 0.01 };
                let route = Route::new(c, rect, self.span, ms, mode, !split, feedback, k.plain(p.quick[1]) * 0.01);
                if r.drag_started() || r.clicked() {
                    let origin = ui.input(|i| i.pointer.press_origin()).or(r.interact_pointer_pos());
                    let echo = origin.filter(|_| !t.whole).and_then(|pt| {
                        route.taps.iter().min_by(|a, b| route.at(a).distance(pt).total_cmp(&route.at(b).distance(pt)))
                    });
                    self.passes = echo.map_or([1., 0.], |tap| tap.passes);
                    self.right = split && echo.is_some_and(|tap| tap.side == 1);
                    let grip = echo.zip(origin).map_or(0., |(tap, pt)| route.at(tap).x - pt.x);
                    self.hold[0] = if grip.abs() < route.height { grip } else { 0. };
                }
                if self.right && split {
                    x = right
                }
                if t.whole {
                    wave(c, rect, t, false);
                    let handle = pos2(
                        rect.left() + rect.width() * (ms[usize::from(self.right && split)] / self.span).min(1.),
                        rect.center().y,
                    );
                    c.line(pos2(handle.x, rect.top()), pos2(handle.x, rect.bottom()), 1., INK);
                    c.pin(handle, None, true);
                } else {
                    let beat = k.on(sync).then(|| 60000. / k.tempo());
                    self.echoes(c, rect, t, k, p, &route, right, beat, reduced);
                }
                let height = |pt: Pos2| 1. - (pt.y - rect.top()) / rect.height();
                if let Some(pt) = pressed(ui, &r) {
                    self.hold[1] = b - height(pt);
                }
                let ([grip, hold], own, passes) = (self.hold, usize::from(self.right && split), self.passes);
                let def = &k.shared.defs[x];
                let to_time = |pt: Pos2| {
                    let ms = if t.whole {
                        (pt.x - rect.left()) / rect.width() * self.span
                    } else {
                        // A later echo sums several passes. Solve for the time this drag sets.
                        let time = (pt.x + grip - route.start) / route.width * self.span;
                        if split {
                            (time - passes[1 - own] * ms[1 - own]) / passes[own].max(1.)
                        } else {
                            time / (passes[0] + passes[1]).max(1.)
                        }
                    };
                    let best = if def.steps() == 0 {
                        ms
                    } else {
                        let err = |n: u32| (mini_core::choice_beats(def, n as f32) * 60000. / k.tempo() - ms).abs();
                        (0..=def.steps()).min_by(|&a, &b| err(a).total_cmp(&err(b))).unwrap() as f32
                    };
                    (def.to_normalized(best), height(pt) + hold)
                };
                k.drag_xy(ui, &r, Some(x), Some(y), to_time);
            }
        }
        key_step(ui, &r, k, x);
        k.wheel(ui, &r, y);
    }

    fn spectrum(&mut self, c: &Canvas, k: &Kit, rect: Rect, t: &Tape, mode: usize, count: usize) {
        let analyzers = self.spectrum.get_or_insert_with(Default::default);
        let bar = rect.width() / count as f32;
        for (j, analyzer) in analyzers.iter_mut().enumerate() {
            if mode & (1 << j) == 0 {
                continue;
            }
            if t.selected.is_some() {
                analyzer.samples(t.rate, |i| if j == 0 { t.source(i)[0] } else { t.output(i)[0] });
            } else {
                analyzer.update(if j == 0 { &k.shared.telemetry.input } else { &k.shared.telemetry.output }, t.rate);
            }
            let points = analyzer.points(rect, t.rate, -3., -92.);
            for i in 0..count {
                let a = i * points.len() / count;
                let z = (i + 1) * points.len() / count;
                let h = points[a..z.max(a + 1)].iter().fold(rect.bottom(), |v, q| v.min(q.y));
                let x = rect.left() + i as f32 * bar;
                c.line(
                    pos2(x, rect.bottom()),
                    pos2(x, h),
                    bar * 0.67 / c.scale,
                    if j == 0 {
                        Color32::from_gray(52)
                    } else if count > 180 {
                        DIM
                    } else {
                        SOFT
                    },
                );
                if j == 1 && count < 180 && h < rect.bottom() - 4. {
                    c.line(pos2(x, h + 3. * c.scale), pos2(x, h), 1.8, WHITE);
                }
            }
        }
        ticks(c, rect, &["20", "63", "200", "630", "2k", "6.3k", "20k Hz"]);
    }

    #[allow(clippy::too_many_arguments)]
    fn echoes(
        &mut self,
        c: &Canvas,
        rect: Rect,
        t: &Tape,
        k: &Kit,
        p: &Panel,
        route: &Route,
        right: usize,
        beat: Option<f32>,
        reduced: bool,
    ) {
        let pos = t.selected.or_else(|| t.hits.iter().rposition(|&h| t.len().saturating_sub(h) > (t.rate * 0.035) as usize));
        if t.fresh && !reduced || t.selected.is_some() || self.envelope.iter().all(|&a| a == 0.) {
            let begin = pos.map_or_else(|| t.len().saturating_sub((t.rate * 0.15) as usize), |i| t.hits[i]);
            let n = t.len().saturating_sub(begin).min((t.rate * 0.23) as usize);
            let mut env = [0f32; 32];
            for j in (0..n).step_by(4) {
                let [l, r, ..] = t.sample(begin + j);
                let v = &mut env[j * 32 / n];
                *v = v.max(l.abs()).max(r.abs());
            }
            if env.iter().any(|&v| v > 0.0001) || t.activity < 0.0005 {
                self.envelope = env;
            }
        }
        let peak = self.envelope.into_iter().fold(0f32, f32::max);
        let mix = k.plain(p.quick[2]) * 0.01;
        let print = c.p.with_clip_rect(rect.expand(3.));
        let hair = Color32::from_gray(49);
        if let Some(beat) = beat {
            // The host's grid, counted from the hit. A bar is every fourth beat.
            let step = route.width * beat / route.span;
            if step > 5. {
                let count = ((rect.right() - route.start) / step) as usize;
                for n in 1..=count {
                    let x = route.start + step * n as f32;
                    let shade = Color32::from_gray(if n % 4 == 0 { 72 } else { 32 });
                    print.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], Stroke::new(0.8 * c.scale, shade));
                }
            }
        }
        for lane in 0..if route.lanes { 2 } else { 1 } {
            let y = if route.lanes { route.row(lane) } else { rect.center().y };
            c.line(pos2(rect.left(), y), pos2(rect.right(), y), 0.65, hair);
            if route.lanes {
                let name = if lane == 0 { c.tr("L", "I") } else { c.tr("R", "D") };
                c.text(pos2(rect.left(), y), Align2::LEFT_CENTER, name, 9., INK, true);
            }
        }
        if route.lanes && route.mode > 0 {
            // Follow the sound as it swaps sides on every pass.
            for first in 0..if route.mode == 2 { 2 } else { 1 } {
                let mut from = pos2(route.start, route.row(first));
                for tap in route.taps.iter().filter(|tap| tap.first == first && route.visible(tap)) {
                    let to = route.at(tap);
                    c.line(from, to, 0.8, Color32::from_gray(64));
                    from = to;
                }
            }
        }
        // With several echoes inside one probe window, the same transient would count twice.
        let measured =
            route.shortest >= 80. && (route.linked || route.mode != 2) && t.selected.is_some() && !t.monitor.preview.is_empty();
        let observe = |ms: f32, side: usize| {
            let sample = (ms * 0.001 * t.rate) as usize;
            let mut most = 0f32;
            for i in (sample..(sample + (t.rate * 0.08) as usize).min(t.display_len())).step_by(3) {
                let lr = t.output(i);
                most = most.max(if route.lanes { lr[side].abs() } else { lr[0].abs().max(lr[1].abs()) });
            }
            most / peak.max(0.0001)
        };
        let dry = if t.difference { mix } else { 1. - mix };
        for lane in 0..if route.lanes { 2 } else { 1 } {
            let center = pos2(route.start, if route.lanes { route.row(lane) } else { rect.center().y });
            let gain = if measured && dry > 0. { observe(0., lane) } else { dry };
            self.disc(c, &print, rect, center, route, gain, peak, SOFT);
        }
        let unit = beat.map_or("ms", |_| c.tr("beats", "pulsos"));
        c.text(c.at(693., 278.), Align2::RIGHT_CENTER, unit, 9., SOFT, false);
        let label = |x: f32, text: &str, color: Color32, heavy: bool| {
            let a = pos2(x, rect.bottom() + 5. * c.scale);
            c.line(a, a + vec2(0., 4. * c.scale), 0.7, SOFT);
            c.text(a + vec2(0., 16. * c.scale), Align2::CENTER_CENTER, text, 9.5, color, heavy);
        };
        label(route.start, c.tr("IN", "ENT"), SOFT, false);
        let mut last = route.start;
        for tap in &route.taps {
            if !route.visible(tap) {
                continue;
            }
            let center = route.at(tap);
            // Both sides of a shared echo come from the same time. Width narrows the wet sides.
            let model = mix * tap.gain * if route.lanes { 0.5 + 0.5 * route.spread } else { 1. };
            let gain = if measured && model > 0. { observe(tap.ms, tap.side.min(1)) } else { model };
            let first = tap.passes[0] + tap.passes[1] == 1.;
            let color = if first { WHITE } else { INK };
            self.disc(c, &print, rect, center, route, gain, peak, color);
            let end = rect.right() - if beat.is_some() { 40. } else { 22. } * c.scale;
            if center.x - last > 35. * c.scale && center.x < end {
                let text = match beat {
                    // The first echo is the note itself. Later ones count beats from the hit.
                    Some(_) if first => {
                        let note = if tap.passes[1] == 1. && !route.linked { right } else { p.axes[0] };
                        translate(c, &k.shared.defs[note].text(k.shared.params.get(note))).to_owned()
                    }
                    Some(beat) => c.local(tap.ms / beat, 2),
                    None => c.local(tap.ms, usize::from(tap.ms < 10.)),
                };
                label(center.x, &text, color, first);
                last = center.x;
            }
        }
        for (side, tap) in route.handles().into_iter().enumerate() {
            if let Some(tap) = tap {
                let mut at = route.at(tap);
                at.x = at.x.min(rect.right() - 9.);
                c.pin(at, None, route.linked || self.right == (side == 1));
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn disc(&self, c: &Canvas, print: &Painter, rect: Rect, center: Pos2, route: &Route, gain: f32, peak: f32, color: Color32) {
        let height = route.height;
        let power = if peak < 0.0001 { 0. } else { (gain / 0.55).clamp(0., 1.1).powf(0.58) };
        let radius = height * power;
        if radius <= 2. {
            return;
        }
        let aspect = (rect.width() * 0.098 / height).clamp(0.3, 0.72);
        let grooves = (radius / (4. * c.scale)).round().clamp(4., 18.) as usize;
        let count = if route.taps.len() > 8 { 48 } else { 80 };
        for g in (0..=grooves).rev() {
            let size = if g == grooves { 1. } else { 0.21 + 0.76 * g as f32 / grooves as f32 };
            let points = (0..count)
                .map(|m| {
                    let angle = TAU * (m as f32 / count as f32 - 0.25);
                    let env = self.envelope[m * 32 / count] / peak;
                    let f = size * radius * (1. + (env - 0.14) * (0.035 + 0.06 * (1. - size)));
                    let dy = f * angle.sin();
                    center + vec2(aspect * f * angle.cos() - dy * 0.19, dy)
                })
                .collect();
            let line = Stroke::new(
                if g % 4 == 0 || g == grooves { 1.15 * c.scale } else { 0.83 * c.scale },
                color.gamma_multiply(if g % 4 == 0 || g == grooves { 1. } else { 0.74 }),
            );
            if g == 0 || g == grooves {
                print.add(Shape::convex_polygon(points, BLACK, line));
            } else {
                print.add(Shape::closed_line(points, line));
            }
        }
        for m in 0..128 {
            let s = self.envelope[m / 4] * 0.75 + self.envelope[(m / 4 + 1) % 32] * 0.25;
            let a = TAU * (m as f32 / 128. - 0.25);
            let v = vec2(aspect * a.cos() - a.sin() * 0.19, a.sin()) * radius;
            let level = s / peak;
            print.line_segment(
                [center + v * 0.25, center + v * (0.27 + 0.55 * level)],
                Stroke::new(0.82 * c.scale, color.gamma_multiply(0.45 + level * 0.5)),
            );
            print.line_segment([center + v * 0.9, center + v * (0.91 + 0.18 * level)], Stroke::new(0.82 * c.scale, color));
        }
        print.circle_filled(center, 2.2 * c.scale, color);
    }
}

/// Where the pointer went down, on the frame its drag starts.
fn pressed(ui: &Ui, r: &Response) -> Option<Pos2> {
    r.drag_started().then(|| ui.input(|i| i.pointer.press_origin()).or(r.interact_pointer_pos())).flatten()
}

fn dashed(p: &Painter, points: &[Pos2], width: f32, color: Color32) {
    p.extend(Shape::dashed_line(points, Stroke::new(width, color), 4.5 * width.max(1.), 3.5 * width.max(1.)));
}

fn wave(c: &Canvas, rect: Rect, t: &Tape, only_input: bool) {
    let n = t.window();
    let w = rect.width() / 240.;
    // Stop where the history does. A selected hit fills the window once it is rendered.
    for j in (0..240).take_while(|j| j * n / 240 < t.display_len()) {
        let (mut a, mut b) = (0f32, 0f32);
        for i in (j * n / 240..(j + 1) * n / 240).step_by(5) {
            a = a.max(t.source(i)[0].abs());
            b = b.max(t.output(i)[0].abs());
        }
        let x = rect.left() + j as f32 * w;
        for (v, col) in [(a, if only_input { INK } else { DIM }), (b, INK)].into_iter().take(if only_input { 1 } else { 2 }) {
            let h = (v * rect.height() * 0.57).clamp(0.45, rect.height() / 2.);
            c.line(pos2(x, rect.center().y - h), pos2(x, rect.center().y + h), 1.1, col);
        }
    }
    ticks(c, rect, &["0", "1", "2", "3", "4 s"]);
}
fn ticks(c: &Canvas, rect: Rect, labels: &[&str]) {
    for (i, s) in labels.iter().enumerate() {
        let s = if c.es { s.replace('.', ",") } else { (*s).to_owned() };
        let a = pos2(rect.left() + rect.width() * i as f32 / (labels.len() - 1) as f32, rect.bottom() + 4. * c.scale);
        c.line(a, a + vec2(0., 5. * c.scale), 0.8, DIM);
        c.text(
            a + vec2(0., 16. * c.scale),
            if i == 0 {
                Align2::LEFT_CENTER
            } else if i + 1 == labels.len() {
                Align2::RIGHT_CENTER
            } else {
                Align2::CENTER_CENTER
            },
            &s,
            9.5,
            SOFT,
            false,
        );
    }
}
