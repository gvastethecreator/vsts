use super::*;
#[derive(Default)]
pub(super) struct Cast {
    faces: Option<[TextureHandle; 2]>,
    motion: [f32; 8],
    last: f64,
}
struct Stage<'a> {
    p: Painter,
    origin: Pos2,
    scale: f32,
    faces: &'a [TextureHandle; 2],
}
impl Stage<'_> {
    fn at(&self, x: f32, y: f32) -> Pos2 {
        self.origin + vec2(x, y) * self.scale
    }
    fn line(&self, a: (f32, f32), b: (f32, f32), w: f32, col: Color32) {
        self.p.line_segment([self.at(a.0, a.1), self.at(b.0, b.1)], Stroke::new(w * self.scale, col));
    }
    fn oval(&self, x: f32, y: f32, w: f32, h: f32, col: Color32) {
        self.p.add(Shape::ellipse_filled(self.at(x, y), vec2(w, h) * self.scale, col));
    }
    fn slab(&self, x: f32, y: f32, w: f32, h: f32, r: f32, col: Color32) {
        self.p.rect_filled(Rect::from_min_size(self.at(x, y), vec2(w, h) * self.scale), r * self.scale, col);
    }
    fn path(&self, pts: impl IntoIterator<Item = (f32, f32)>, w: f32, col: Color32) {
        self.p.add(Shape::line(pts.into_iter().map(|(x, y)| self.at(x, y)).collect(), Stroke::new(w * self.scale, col)));
    }
    fn arc(&self, x: f32, y: f32, w: f32, h: f32, stroke: f32, col: Color32) {
        self.path(
            (0..=36).map(|j| {
                let a = std::f32::consts::PI * j as f32 / 36.;
                (x - w * a.cos(), y - h * a.sin())
            }),
            stroke,
            col,
        );
    }
    fn note(&self, x: f32, y: f32, f: f32, col: Color32) {
        self.oval(x, y, 4.6 * f, 2.9 * f, col);
        self.path(
            [(x + 3. * f, y), (x + 4.6 * f, y - 13. * f), (x + 10. * f, y - 9. * f), (x + 9.5 * f, y - 6. * f)],
            2. * f,
            col,
        );
        self.path([(x + 4. * f, y - 11. * f), (x + 9. * f, y - 8. * f)], 3. * f, col);
    }
    fn face(&self, x: f32, y: f32, h: f32, voice: f32, angle: f32, opacity: f32) {
        let h = h * self.scale;
        let w = h * 432. / 356.;
        let center = self.at(x, y) - vec2(0., h / 2.);
        let mut mesh = egui::Mesh::with_texture(self.faces[usize::from(voice > 0.24)].id());
        let flip = angle.is_sign_negative();
        let uv = if flip { Rect::from_min_max(pos2(1., 0.), pos2(0., 1.)) } else { Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)) };
        mesh.add_rect_with_uv(Rect::from_center_size(center, vec2(w, h)), uv, Color32::from_gray((255. * opacity.min(1.)) as u8));
        let rot = egui::emath::Rot2::from_angle(angle);
        for v in &mut mesh.vertices {
            v.pos = center + rot * (v.pos - center);
        }
        self.p.add(Shape::mesh(mesh));
    }
}
impl Cast {
    pub fn draw(&mut self, ui: &Ui, c: &Canvas, k: &Kit, p: &Panel, t: &Tape, reduced: bool) {
        let faces = self.faces.get_or_insert_with(|| {
            [
                texture(ui, "rest", include_bytes!("../../assets/rest.png")),
                texture(ui, "sing", include_bytes!("../../assets/sing.png")),
            ]
        });
        let rect = c.rect(26., 105., 310., 174.);
        let scale = (rect.width() / 160.).min(rect.height() / 90.);
        let s = Stage { p: c.p.with_clip_rect(rect), origin: rect.center() - vec2(80., 45.) * scale, scale, faces };
        let off = k.on(k.shared.bypass_index());
        if off || reduced {
            self.motion.fill(0.);
        }
        if off {
            s.face(80., 74., 58., 0., 0., 1.);
            return;
        }
        let now = ui.input(|i| i.time);
        let tick = now - self.last >= 0.031 && !reduced;
        if tick {
            self.last = now
        }
        let active = if t.activity > 0.0005 { (t.activity * 3.).min(1.) } else { 0. };
        let q = &mut self.motion;
        if tick {
            q[0] += (active - q[0]) * 0.48;
        }
        let level = q[0];
        let y = k.shared.params.get(p.axes[1]);
        let x = k.shared.params.get(p.axes[0]);
        match p.effect {
            Effect::Reverb { .. } => {
                let rear = 52. - y * 14.;
                let h = 48. - 16. * y;
                for (i, d) in [-1., -0.44, 0.44, 1.].into_iter().enumerate() {
                    let a = if i == 0 || i == 3 { 70. } else { 66. };
                    s.line((80. + d * a, 82.), (80. + d * 16., rear + 13.), 1.05, DIM);
                }
                for j in (0..4).rev() {
                    let f = j as f32 / 3.;
                    let width = 69. - f * (35. + 14. * y);
                    let yy = rear + f * 8.;
                    let floor = 78. - f * 19.;
                    let v = if j == 0 { level } else { q[j] };
                    if tick {
                        q[j + 1] += (v - q[j + 1]) * (0.34 - x * 0.24);
                    }
                    let col = Color32::from_gray((216. - f * 150. + v * 60.) as u8);
                    s.arc(80., yy, width, h * (1. - f * 0.66) + v * 2., 2.1 - 0.5 * f, col);
                    for d in [-1., 1.] {
                        let a = 80. + d * width;
                        s.line((a, yy), (a, floor), 1.9, col);
                        for yy in [yy, floor] {
                            s.slab(a - 5., yy - 1.2, 10., 2.4, 1., col);
                        }
                    }
                }
                s.face(80., 79. - level * 3., 50. - 22. * y, level, 0., 1.);
            }
            Effect::Filter { .. } => {
                let fc = k.shared.telemetry.meters[0].get();
                let edge = if !reduced && t.fresh && fc > 0. { k.shared.defs[p.axes[0]].to_normalized(fc) } else { x };
                let u = 84. + (edge - 0.5) * 39.;
                let y0 = 34. - level * 3.;
                let w = 32. + y * 12.;
                s.line((u, 6.), (u, 14.), 2.35, WHITE);
                s.arc(u + 3., 70., 7., -7., 2.6, INK);
                s.oval(u, y0, w, 22., WHITE);
                s.slab(u - w - 1., y0, 2. * w + 2., 24., 0., BLACK);
                s.line((u, y0), (u - 4., 70.), 2.6, INK);
                for j in 0..4 {
                    s.oval(u - w + w * (j as f32 * 0.5 + 0.25), y0 + 1., w * 0.25, 4.8, BLACK);
                }
                for d in [-1., 1.] {
                    s.path(
                        (0..=16).map(|j| {
                            let a = j as f32 / 16.;
                            (u + d * w * 0.5 * (a * 1.57).sin(), y0 - 22. + 22. * a)
                        }),
                        1.35,
                        BLACK,
                    );
                }
                for (j, (a, b, g)) in [(22., 38., 1.18), (44., 18., 0.8), (136., 43., 1.)].into_iter().enumerate() {
                    let energy = t.levels[j].min(1.);
                    if tick {
                        q[j + 1] += (energy - q[j + 1]) * 0.48;
                    }
                    s.note(a, b - 8. * q[j + 1], g, if j == 1 { SOFT } else { WHITE });
                }
                for j in 0..3 {
                    let a = 13. + 9. * j as f32;
                    let v = 50. + 5. * (j % 2) as f32 + 5. * level;
                    s.line((a, v), (a - 3., v + 6.), 1.6, SOFT);
                }
                s.face(60., 84. - level * 4., 41., level, 0.08 * level, 1.);
            }
            Effect::Compressor => {
                let meter = &k.shared.telemetry.meters[0];
                let gain = meter.get();
                meter.set(0.);
                if tick {
                    q[1] = ((gain / 10.).min(1.) * 0.72 + q[1] * 0.28).max(q[1] * 0.8);
                }
                let v = q[1];
                let top = 7. + (1. - x) * 7. + 12. * v;
                for a in [31., 129.] {
                    s.slab(a - 3.5, top, 7., 79. - top, 1., DIM);
                    s.slab(a - 2., top, 4., 79. - top, 0., BLACK);
                    let pts: Vec<_> = (0..=10)
                        .map(|j| (a + if j % 2 == 0 { 7.5 } else { -7.5 }, top + 10. + (67. - top) * j as f32 / 10.))
                        .collect();
                    s.path(pts.clone(), 4.6, BLACK);
                    s.path(pts, 2.45, WHITE);
                }
                s.slab(73., top - 6., 14., 10., 1.8, WHITE);
                s.slab(75., top - 4., 10., 6., 0., BLACK);
                s.slab(20., top, 120., 9., 2., WHITE);
                for j in 0..14 {
                    let v = 26. + j as f32 * 8.;
                    s.line((v, top + 7.5), (v + 3.8, top + 1.5), 1.5, BLACK);
                }
                s.slab(19., 78., 122., 6., 1.6, INK);
                let rise = 62. + v * 8.;
                s.slab(48., rise, 64., 5., 2., SOFT);
                for d in [-1., 1.] {
                    s.line((80. + d * 13., rise + 4.), (80. + d * 17., 78.), 2., DIM);
                }
                s.face(80., rise - 1.5, 37. - 2. * y, level, 0.075 * v, 1.);
            }
            Effect::Equalizer { gains, enabled, .. } => {
                let selected = p.axes[0] / 6;
                s.slab(7., 79., 146., 6., 2., SOFT);
                let mut perch = (0., 0.);
                for i in 0..6 {
                    let a = 20. + i as f32 * 24.;
                    if tick {
                        let band = (k.plain(6 * i + 2) / t.rate * 2048.) as usize;
                        let mut real = 0.;
                        let mut imag = 0.;
                        for j in 0..2048.min(t.len()) {
                            let v = t.sample(t.len() - 1 - j)[2];
                            let (si, co) = (std::f32::consts::TAU * band as f32 * j as f32 / 2048.).sin_cos();
                            real += v * co;
                            imag += v * si;
                        }
                        q[i + 1] += ((real.hypot(imag) / 44.).min(1.) * level - q[i + 1]) * 0.56;
                    }
                    let top = if enabled[i] { (56. - gains[i] * 0.9 - 7. * q[i + 1]).clamp(43., 69.) } else { 64. };
                    let color = if i == selected {
                        WHITE
                    } else if enabled[i] {
                        SOFT
                    } else {
                        DIM
                    };
                    s.slab(a - 9., top, 18., 82. - top, 2., color);
                    s.slab(a - 7., top, 14., 80. - top, 1., BLACK);
                    s.oval(a, top, 9.6, 4., color);
                    s.oval(a, top, 7.4, 2., BLACK);
                    s.line((a + 3.4, top + 4.), (a + 3.4, 77.), 2., color);
                    s.line((a - 4., top + 11.), (a + 3., top + 11.), 1.6, color);
                    if i == selected {
                        perch = (a, top - 2. - level * 3.);
                    }
                }
                s.note(if selected < 3 { 115. } else { 37. }, 43. - 6. * level, 0.85, DIM);
                s.face(perch.0.clamp(22., 138.), perch.1, 33., level, level * 0.07, 1.);
            }
            Effect::Saturation { .. } => {
                let heat = (t.levels[0] - t.levels[2]).abs().min(1.) * x;
                if tick {
                    q[1] = q[1] * 0.72 + heat * 0.28;
                }
                let lift = (x * level + q[1]).min(1.);
                for a in [43., 108.] {
                    s.slab(a, 78., 7., 6., 1., WHITE);
                }
                s.slab(32., 45., 94., 36., 10., WHITE);
                s.slab(34.5, 47.5, 89., 31., 8., BLACK);
                s.slab(42., 50., 73., 4., 2., SOFT);
                s.face(78. + (y - 0.5) * 11., 59. - lift * 12., 42., level, 0.12 * y, 1.);
                s.slab(38., 54., 76., 20., 4., BLACK);
                s.slab(33., 56., 69., 24., 6., WHITE);
                for j in 0..4 {
                    s.slab(43. + j as f32 * 6., 63., 2.7, 8., 1., BLACK);
                }
                s.slab(105., 57., 1.6, 19., 1., SOFT);
                s.oval(114., 67., 5., 5., WHITE);
                s.line((114., 67.), (110. + 8. * x, 64.), 1.3, BLACK);
                s.slab(127., 55., 2., 19., 0., SOFT);
                s.slab(123., 55. + x * 11. - lift * 7., 14., 5., 1.8, WHITE);
                for j in 0..2 {
                    s.path(
                        (0..16).map(|i| {
                            let f = i as f32;
                            (32. + j as f32 * 8. + (f * 0.43).sin() * 1.65, 42. - f - 5. * j as f32 - lift * 5.)
                        }),
                        1.9,
                        DIM,
                    );
                }
                let r = 2.3 + 4. * lift;
                s.line((112. - r, 27.), (112. + r, 27.), 1.1, INK);
                s.line((112., 27. - r), (112., 27. + r), 1.1, INK);
            }
            Effect::Chorus { voices, .. } => {
                s.slab(78.6, 57., 2.8, 25., 1., INK);
                s.slab(69., 80., 22., 4., 2., INK);
                s.arc(80., 54., 13., -12., 2.35, WHITE);
                for a in [67., 93.] {
                    s.line((a, 46.), (a, 55.), 2.35, WHITE);
                }
                s.slab(72., 35., 16., 24., 6., WHITE);
                for j in 0..4 {
                    s.slab(74., 39. + j as f32 * 4., 12., 1.9, 1., BLACK);
                }
                for j in (0..voices).rev() {
                    let d = if j % 2 == 0 { 1. } else { -1. };
                    let back = j > 1;
                    let v = k.shared.telemetry.meters[j].get() / k.plain(p.quick[0]).max(0.01);
                    if tick {
                        q[j + 1] += ((v - 0.8) * level - q[j + 1]) * 0.4;
                    }
                    let x = 80. + d * ((if back { 41. } else { 29. }) + y * 6. + q[j + 1] * 12.);
                    let base = if back { 43. } else { 82. };
                    s.face(
                        x,
                        base - level * (4. + q[j + 1] * 5.),
                        if back { 28. } else { 37. },
                        level - q[j + 1],
                        d * (0.001 + level * 0.08),
                        if back { 0.79 } else { 1. },
                    );
                }
                s.note(67., 29. - 6. * level, 1., WHITE);
                s.note(90., 19. - level * 3., 0.75, SOFT);
            }
            Effect::Delay { ms, .. } => {
                let sep = ((1. + ms[0] / 95.).log2() / 4.).min(1.);
                let feedback = k.plain(p.axes[1]) * 0.01;
                let xs = [31., 81. + sep * 3.4, 116. + sep * 5.4, 142. + sep * 5.8];
                let sizes = [47., 29., 17. + feedback * 7., 11. + feedback * 5.];
                for i in (0..4).rev() {
                    if i > 1 && feedback < 0.01 || i > 0 && k.plain(p.quick[2]) == 0. {
                        continue;
                    }
                    let j = i as f32;
                    if tick {
                        let lag = (j * ms[0] * 0.001 * t.rate) as usize;
                        let mut v = 0f32;
                        if t.fresh && lag < t.len() {
                            let end = t.len() - lag;
                            for m in (end.saturating_sub((0.04 * t.rate) as usize)..end).step_by(8) {
                                let [a, b, ..] = t.sample(m);
                                v = v.max(a.abs()).max(b.abs());
                            }
                        }
                        let wet = k.shared.telemetry.meters[1].get();
                        if i > 0 {
                            v *= ((wet * 6.).min(1.) + active).min(1.) * feedback.powi(i as i32 - 1);
                        }
                        q[i + 1] += ((v * 4.).min(1.) - q[i + 1]) * 0.45;
                    }
                    let f = q[i + 1];
                    let h = sizes[i];
                    let x = xs[i];
                    let base = 78. - j * 12.;
                    let y = base - f * (7. + j * 1.6);
                    s.oval(x - 4., base + 3., h * 0.28 * (1. - 0.34 * f), 1.2, DIM);
                    s.face(
                        x,
                        y,
                        h,
                        f,
                        if i == 0 { 0.094 * f } else { 0.11 * f },
                        if i == 0 { 1. } else { 0.78 - j * 0.14 + feedback * 0.23 + f * 0.6 },
                    );
                    if i > 0 && f > 0.15 {
                        let dx = x - h * 0.34;
                        let dy = y - h * 0.87;
                        s.line((dx - 1., dy), (dx - 3. - f * 2., dy - 4.), 1.6, WHITE);
                        s.line((dx + 2., dy - 1.), (dx + 2. - f, dy - 6.), 1.6, WHITE);
                    }
                }
                for r in [10., 16.] {
                    let pts = (0..16)
                        .map(|j| {
                            let a = j as f32 * 0.103;
                            s.at(57. + r * a.sin(), 28. - r * a.cos())
                        })
                        .collect();
                    s.p.add(Shape::line(pts, Stroke::new(2. * scale, if q[1] > 0.2 { WHITE } else { DIM })));
                }
            }
        }
    }
}
