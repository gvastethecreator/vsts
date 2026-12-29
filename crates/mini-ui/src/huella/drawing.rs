use super::*;
use std::f32::consts::TAU;

#[derive(Default)]
pub(super) struct Print {
    pub band: Option<usize>,
    pub solo: bool,
    pub analyze: Option<usize>,
    reduction: f32,
    oscillation: std::collections::VecDeque<(f64, [f32; 4])>,
    spectrum: Option<Box<[crate::spectrum::Analyzer; 2]>>,
    span: f32,
    right: bool,
    envelope: [f32; 32],
}

impl Print {
    pub fn show(&mut self, ui: &Ui, c: &Canvas, k: &Kit, p: &Panel, t: &Tape, reduced: bool) {
        let rect = c.rect(222., 95., 470., 162.);
        let off = k.on(k.shared.bypass_index());
        let hint = if off { "Bypass" } else { p.hint[c.es as usize] };
        if !off && matches!(p.effect, Effect::Equalizer { .. }) {
            c.label(222., 78., &format!("{} {} / 6", hint, self.band.unwrap_or(2) + 1), 11., INK);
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
        c.text(c.at(693., 78.), Align2::RIGHT_CENTER, &tag, 10., SOFT, false);
        let r = ui
            .interact(c.rect(220., 90., 475., 199.), ui.scope_id().with("print"), Sense::click_and_drag())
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
        match p.effect {
            Effect::Reverb { .. } => {
                let v = k.plain(x);
                let span = if v <= 4. {
                    4.
                } else if v <= 10. {
                    10.
                } else {
                    20.
                };
                let n = (span * t.rate) as usize;
                let rows = 22;
                let width: usize = 156;
                let mut top = [0.; 157];
                let mut energy_map = [[0f32; 157]; 22];
                for (row, band) in energy_map.iter_mut().enumerate() {
                    for (j, v) in band.iter_mut().enumerate() {
                        let step = n / width;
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
                    for j in 0..=width {
                        let ridge = &energy_map[row];
                        let energy = ridge[j] * 0.55 + ridge[j.saturating_sub(1)] * 0.2 + ridge[(j + 1).min(width)] * 0.25;
                        let z = row as f32 / (rows - 1) as f32;
                        let h = 0.015 + z * (0.42 + 0.27 * b) + (energy * 1.65).sqrt().min(0.46) * (1. - z * 0.37);
                        let pos = at(j as f32 / width as f32, h);
                        if h >= top[j] {
                            line.push(pos);
                            top[j] = h;
                        } else if !line.is_empty() {
                            line.push(at(j as f32 / width as f32, top[j]));
                            geom.add(Shape::line(std::mem::take(&mut line), Stroke::new(c.scale, INK)));
                        }
                    }
                    geom.add(Shape::line(line, Stroke::new(c.scale, Color32::from_gray(225 - row as u8 * 3))));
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
                let n = if t.selected.is_some() { (0.5 * t.rate) as usize } else { t.display_len() };
                let mut highest = 0f32;
                for j in 0..172 {
                    let (mut first, mut last) = (0f32, 0f32);
                    for i in (j * n / 172..(j + 1) * n / 172).step_by(4) {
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
                    let diff = if t.selected.is_some() {
                        t.monitor.meter.get(j * n / 172 / 512).copied().unwrap_or(0.)
                    } else if first > 0.001 {
                        (db(first) - db(last)).max(0.)
                    } else {
                        0.
                    };
                    highest = highest.max(diff);
                    let u = j as f32 / 172.;
                    c.line(at(u, 0.855), at(u, 0.85 - (diff * 0.016).min(0.11)), 1.45, Color32::from_rgb(222, 206, 68));
                }
                let name = c.tr("REDUCTION", "REDUCCIÓN");
                let gr = if t.selected.is_some() { highest } else { self.reduction };
                c.text(at(0., 0.945), Align2::LEFT_CENTER, &format!("{}   {} dB", name, c.local(-gr, 1)), 10., INK, true);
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
            Effect::Filter { curve, cutoff, kind, .. } => {
                self.spectrum(c, k, rect, t, 3, 124);
                let path: Vec<_> = curve.iter().enumerate().map(|(i, db)| at(i as f32 / 256., 0.75 + db / 72.)).collect();
                geom.add(Shape::line(path, Stroke::new(1.75 * c.scale, WHITE)));
                let d = k.shared.defs[kind];
                c.label(226., 103., translate(c, &d.text(k.shared.params.get(kind))), 11., SOFT);
                let u = k.shared.defs[x].to_normalized(cutoff).clamp(0., 1.);
                let pin = at(u, (0.75 + curve[(u * 256.) as usize] / 72.).clamp(0.04, 0.93));
                c.line(at(u, 1.), pin, 0.85, SOFT);
                point(pin);
                k.drag_xy(ui, &r, Some(x), Some(y), |pt| {
                    let (u, v) = norm(pt);
                    (u, (v - 0.1) / 0.8)
                });
            }
            Effect::Equalizer { curve, gains, enabled, movable } => {
                self.spectrum(c, k, rect, t, self.analyze.unwrap_or(2), 215);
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
                        if r.double_clicked() {
                            k.set(6 * idx, if enabled[idx] { 0. } else { 1. });
                        }
                    }
                }
                let sel = self.band.unwrap_or(2);
                for i in (0..6).filter(|&i| i != sel).chain([sel]) {
                    c.pin(pins[i], Some(i + 1), i == sel);
                    if !enabled[i] {
                        c.line(
                            pins[i] - vec2(5., -5.) * c.scale,
                            pins[i] + vec2(5., -5.) * c.scale,
                            1.,
                            if i == sel { BLACK } else { WHITE },
                        );
                    }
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
                for (w, g) in [(8., 30), (4., 85), (1.65, 242)] {
                    geom.add(Shape::line(line.clone(), Stroke::new(w * c.scale, Color32::from_white_alpha(g))));
                }
                let n = t.display_len();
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
                c.text(at(1., 0.), Align2::RIGHT_BOTTOM, c.tr("OUT", "SAL"), 10., SOFT, true);
                ticks(c, rect, &["−1", "", c.tr("Input", "Entrada"), "", "+1"]);
                point(at(a, b));
                k.drag_xy(ui, &r, Some(x), Some(y), norm);
            }
            Effect::Chorus { voices, hz, shape, .. } => {
                let now = ui.input(|i| i.time);
                if t.fresh && !reduced {
                    self.oscillation.push_back((now, std::array::from_fn(|j| k.shared.telemetry.meters[j].get())));
                    while self.oscillation.front().is_some_and(|v| v.0 < now - 4.) || self.oscillation.len() > 512 {
                        self.oscillation.pop_front();
                    }
                }
                let delay = k.plain(p.quick[0]).max(0.01);
                for v in 0..voices {
                    let points: Vec<_> = self
                        .oscillation
                        .iter()
                        .map(|(time, ms)| at(1. - (now - time) as f32 / 4., 0.5 + (ms[v] / delay - 0.68) * 0.69))
                        .collect();
                    if !reduced && !points.is_empty() {
                        for (w, g) in [(12., 15), (6., 25), (1.8, 235)] {
                            geom.add(Shape::line(points.clone(), Stroke::new(w * c.scale, Color32::from_white_alpha(g))));
                        }
                    }
                    if shape != 2 {
                        let end = if reduced {
                            1.
                        } else {
                            self.oscillation.front().map_or(1., |p| (1. - (now - p.0) as f32 / 4.).clamp(0., 1.))
                        };
                        let mut phase;
                        if let Some((_, first)) = self.oscillation.front() {
                            let start = ((first[v] / delay - 1.) / (0.475 * b.max(0.01))) + 1.;
                            phase = start.clamp(-1., 1.).asin() / TAU;
                            if self.oscillation.get(1).is_some_and(|next| next.1[v] < first[v]) {
                                phase = 0.5 - phase;
                            }
                        } else {
                            phase = v as f32 / voices as f32;
                        }
                        let path = (0..=260)
                            .map(|i| {
                                let u = end * i as f32 / 260.;
                                let h = ((phase + (u - end) * 4. * hz) * TAU).sin();
                                at(
                                    u,
                                    0.5 + (0.32 - 0.475 * b + 0.475 * b * if shape == 0 { h } else { h.asin() * 4. / TAU })
                                        * 0.69,
                                )
                            })
                            .collect();
                        geom.add(Shape::line(path, Stroke::new(1.25 * c.scale, DIM)));
                    }
                }
                ticks(c, rect, &["0", "1", "2", "3", "4 s"]);
                point(at(a, b));
                k.drag_xy(ui, &r, Some(x), Some(y), norm);
            }

            Effect::Delay { ms, link, right, .. } => {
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
                            a => 4000f32.max(a * 1.1),
                        }
                    }
                }
                if r.drag_started() || r.clicked() {
                    self.right = split && r.interact_pointer_pos().is_some_and(|at| at.y > rect.center().y);
                }
                if self.right && split {
                    x = right
                }
                let start = rect.left() + rect.width() * 0.114;
                let width = rect.width() * 0.847;
                let dt = ms[0];
                if t.whole {
                    wave(c, rect, t, false);
                    let handle = pos2(rect.left() + rect.width() * (dt / self.span).min(1.), rect.center().y);
                    c.line(pos2(handle.x, rect.top()), pos2(handle.x, rect.bottom()), 1., INK);
                    c.pin(handle, None, true);
                } else {
                    self.echoes(c, rect, t, k, p, ms, split, reduced);
                }
                let def = &k.shared.defs[x];
                let to_time = |pt: Pos2| {
                    let v = if t.whole { (pt.x - rect.left()) / rect.width() } else { (pt.x - start) / width };
                    let ms = v * self.span;
                    let best = if def.steps() == 0 {
                        ms
                    } else {
                        let err = |n: u32| (mini_core::choice_beats(def, n as f32) * 60000. / t.tempo - ms).abs();
                        (0..=def.steps()).min_by(|&a, &b| err(a).total_cmp(&err(b))).unwrap() as f32
                    };
                    (def.to_normalized(best), 1. - (pt.y - rect.top()) / rect.height())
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

    fn echoes(&mut self, c: &Canvas, rect: Rect, t: &Tape, k: &Kit, p: &Panel, ms: [f32; 2], split: bool, reduced: bool) {
        let start = rect.left() + rect.width() * 0.114;
        let width = rect.width() * 0.847;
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
        let feedback = k.plain(p.axes[1]) * 0.01;
        let mix = k.plain(p.quick[2]) * 0.01;
        let print = c.p.with_clip_rect(rect.expand(3.));
        let mut last_label = rect.left() - 100.;
        for (ch, dt) in ms.into_iter().enumerate().take(if split { 2 } else { 1 }) {
            let height = rect.height() * if split { 0.205 } else { 0.418 };
            let y = rect.center().y + if split { (ch as f32 - 0.5) * rect.height() * 0.49 } else { 0. };
            c.line(pos2(rect.left(), y), pos2(rect.right(), y), 0.65, Color32::from_gray(49));
            let interval = width * dt / self.span;
            let count = if feedback == 0. || mix == 0. { 1 } else { ((self.span / dt.max(1.)).floor() as usize).clamp(1, 10) };
            let gap = (width / interval).min(10.);
            for j in 0..=count {
                let x = start + interval * j as f32;
                if x >= rect.right() - rect.width() * 0.051 && j > 1 {
                    break;
                }
                let pan = if split {
                    0.
                } else if j % 2 == 1 {
                    -1.
                } else if j > 0 {
                    1.
                } else {
                    0.
                };
                let center = pos2(x, y + pan * height * 0.105);
                let gain = if j == 0 {
                    if t.difference {
                        mix
                    } else {
                        1. - mix
                    }
                } else {
                    mix * feedback.powi(j as i32 - 1)
                };
                // A probe spanning two echoes would measure the same transient twice.
                // For overlapping repeats, scale the input by the delay's tap gains.
                let gain = if dt >= 80. && gain > 0. && t.selected.is_some() && !t.monitor.preview.is_empty() {
                    let sample = (dt * j as f32 * 0.001 * t.rate) as usize;
                    let mut observed = 0f32;
                    for i in (sample..(sample + (t.rate * 0.08) as usize).min(t.display_len())).step_by(3) {
                        let lr = t.output(i);
                        observed = observed.max(if split { lr[ch].abs() } else { lr[0].abs().max(lr[1].abs()) });
                    }
                    observed / peak.max(0.0001)
                } else {
                    gain
                };
                let power = if peak < 0.0001 { 0. } else { (gain / 0.55).clamp(0., 1.1).powf(0.58) };
                let radius = height * power;
                let color = if j == 0 {
                    SOFT
                } else if j == 1 {
                    WHITE
                } else {
                    INK
                };
                if radius > 2. {
                    let aspect = (rect.width() * 0.098 / height).clamp(0.3, 0.72);
                    let grooves = (radius / (4. * c.scale)).round().clamp(4., 18.) as usize;
                    let count = if gap > 8. { 48 } else { 80 };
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
                        print.line_segment(
                            [center + v * 0.9, center + v * (0.91 + 0.18 * level)],
                            Stroke::new(0.82 * c.scale, color),
                        );
                    }
                    print.circle_filled(center, 2.2 * c.scale, color);
                }
                if ch == 0 && x - last_label > 35. * c.scale && x < rect.right() - 22. * c.scale {
                    let tag = if j == 0 { c.tr("IN", "ENT").to_owned() } else { format!("{:.0}", dt * j as f32) };
                    let a = pos2(x, rect.bottom() + 5. * c.scale);
                    c.line(a, a + vec2(0., 4. * c.scale), 0.7, SOFT);
                    c.text(a + vec2(0., 16. * c.scale), Align2::CENTER_CENTER, &tag, 9.5, color, j == 1);
                    last_label = x;
                }
            }
            let at = pos2((start + interval).min(rect.right() - 9.), y - if split { 0. } else { height * 0.105 });
            c.pin(at, None, !split || self.right == (ch == 1));
            if split {
                c.text(
                    pos2(rect.left(), y),
                    Align2::LEFT_CENTER,
                    if ch == 0 { c.tr("L", "I") } else { c.tr("R", "D") },
                    9.,
                    INK,
                    true,
                );
            }
        }
        c.label(675., 278., "ms", 9., SOFT);
    }
}
fn wave(c: &Canvas, rect: Rect, t: &Tape, only_input: bool) {
    let n = t.display_len();
    let w = rect.width() / 240.;
    for j in 0..240 {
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
            s,
            9.5,
            SOFT,
            false,
        );
    }
}
