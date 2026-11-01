//! mini reverb: a dense, smooth algorithmic reverb with a live view of its decay and stereo field.

mod dsp;

use std::collections::VecDeque;

use mini_plug::egui::{pos2, vec2, Align2, Pos2, Rect, Stroke};
use mini_plug::mini_ui::plot;
use mini_plug::{egui, Info, Kind, Kit, ParamDef, Plugin, Unit};

pub use dsp::Reverb;

pub mod param {
    pub const MIX: usize = 0;
    pub const DECAY: usize = 1;
    pub const SIZE: usize = 2;
    pub const PREDELAY: usize = 3;
    pub const HIGH_CUT: usize = 4;
    pub const LOW_CUT: usize = 5;
    pub const WIDTH: usize = 6;
    pub const MODULATION: usize = 7;
    pub const DIFFUSION: usize = 8;
}

static PARAMS: [ParamDef; 10] = [
    ParamDef { key: "mix", name: "Mix", unit: Unit::Percent, kind: Kind::Linear { min: 0.0, max: 100.0 }, default: 30.0 },
    ParamDef { key: "decay", name: "Decay", unit: Unit::Seconds, kind: Kind::Log { min: 0.2, max: 20.0 }, default: 2.4 },
    ParamDef { key: "size", name: "Size", unit: Unit::Percent, kind: Kind::Linear { min: 0.0, max: 100.0 }, default: 65.0 },
    ParamDef { key: "predelay", name: "Pre-delay", unit: Unit::Ms, kind: Kind::Linear { min: 0.0, max: 250.0 }, default: 12.0 },
    ParamDef { key: "high_cut", name: "High Cut", unit: Unit::Hz, kind: Kind::Log { min: 1000.0, max: 20000.0 }, default: 7000.0 },
    ParamDef { key: "low_cut", name: "Low Cut", unit: Unit::Hz, kind: Kind::Log { min: 20.0, max: 1000.0 }, default: 120.0 },
    ParamDef { key: "width", name: "Width", unit: Unit::Percent, kind: Kind::Linear { min: 0.0, max: 100.0 }, default: 100.0 },
    ParamDef { key: "modulation", name: "Modulation", unit: Unit::Percent, kind: Kind::Linear { min: 0.0, max: 100.0 }, default: 25.0 },
    ParamDef { key: "diffusion", name: "Diffusion", unit: Unit::Percent, kind: Kind::Linear { min: 0.0, max: 100.0 }, default: 75.0 },
    ParamDef::BYPASS,
];

pub struct MiniReverb;

#[derive(Default)]
pub struct View {
    /// (time, wet peak) samples for the live level trace.
    history: VecDeque<(f64, f32)>,
    scope: Vec<f32>,
}

impl Plugin for MiniReverb {
    const INFO: Info = Info {
        name: c"mini reverb",
        clap_id: c"dev.gvaste.mini.reverb",
        vst3_id: *b"GvasteMiniReverb",
        description: c"Smooth algorithmic reverb",
        clap_features: &[c"audio-effect", c"reverb", c"stereo"],
        vst3_category: "Fx|Reverb",
        accent: 0x2196f3,
        size: (700, 400),
    };
    const PARAMS: &'static [ParamDef] = &PARAMS;
    type Dsp = Reverb;
    type View = View;

    fn tail(p: &[f32], rate: f32) -> u32 {
        // -90 dB is 1.5 decay times; add the pre-delay and the diffusers.
        ((p[param::PREDELAY] * 0.001 + p[param::DECAY] * 1.5 + 0.1) * rate) as u32
    }

    fn editor(view: &mut View, kit: &Kit, ui: &mut egui::Ui, body: Rect) {
        let pad = 10.0;
        let views = Rect::from_min_max(body.min + vec2(pad, 4.0), pos2(body.right() - pad, body.top() + 214.0));
        let field = Rect::from_min_max(pos2(views.right() - 214.0, views.top()), views.max);
        let decay = Rect::from_min_max(views.min, pos2(field.left() - 8.0, views.bottom()));
        kit.panel(ui, decay);
        kit.panel(ui, field);
        decay_view(view, kit, ui, decay.shrink(12.0));
        field_view(view, kit, ui, field.shrink(12.0));
        let knobs = Rect::from_min_max(pos2(body.left() + pad, views.bottom() + 8.0), pos2(body.right() - pad, body.bottom() - pad));
        kit.panel(ui, knobs);
        let row: Vec<(usize, bool)> = (0..9).map(|i| (i, false)).collect();
        kit.knob_row(ui, knobs.shrink2(vec2(4.0, 12.0)), &row);
    }
}

/// Magnitude of the in-loop one-pole low-pass at `freq`.
fn damping_gain(freq: f32, cutoff: f32, rate: f32) -> f32 {
    let w = |f: f32| (std::f32::consts::PI * (f / rate).min(0.49)).tan();
    1.0 / (1.0 + (w(freq) / w(cutoff)).powi(2)).sqrt()
}

/// The decay model (low and high frequencies) over a live trace of the wet level.
fn decay_view(view: &mut View, kit: &Kit, ui: &mut egui::Ui, rect: Rect) {
    let pal = kit.pal;
    let p = ui.painter_at(rect.expand(4.0));
    let (decay, pre) = (kit.plain(param::DECAY), kit.plain(param::PREDELAY) * 0.001);
    let rate = kit.shared.sample_rate();
    let span = (pre + decay * 1.15).max(0.6);
    let plot = Rect::from_min_max(rect.min + vec2(0.0, 18.0), rect.max - vec2(0.0, 14.0));
    let x = |t: f32| plot.left() + plot.width() * (t / span).clamp(0.0, 1.0);
    let y = |db: f32| plot::db_y(plot, db, 0.0, -66.0);
    for db in [-20.0, -40.0, -60.0] {
        p.line_segment([pos2(plot.left(), y(db)), pos2(plot.right(), y(db))], Stroke::new(1.0_f32, pal.track));
    }
    let step = if span > 8.0 { 2.0 } else if span > 3.0 { 1.0 } else if span > 1.2 { 0.5 } else { 0.2 };
    let mut t = step;
    while t < span {
        p.line_segment([pos2(x(t), plot.top()), pos2(x(t), plot.bottom())], Stroke::new(1.0_f32, pal.track));
        p.text(pos2(x(t), plot.bottom() + 2.0), Align2::CENTER_TOP, format!("{t:.1} s"), mini_plug::mini_ui::egui::FontId::proportional(10.0), pal.quiet);
        t += step;
    }

    // Live wet level, newest at the right, over the same span of wall time.
    let now = ui.input(|i| i.time);
    view.history.push_back((now, kit.shared.telemetry.meters[1].get()));
    while view.history.front().is_some_and(|&(t, _)| now - t > f64::from(span)) {
        view.history.pop_front();
    }
    let trace: Vec<Pos2> = view.history.iter().map(|&(t, v)| pos2(x(span - (now - t) as f32), y(mini_dsp::gain_to_db(v).max(-66.0)))).collect();
    plot::fill_under(&p, &trace, plot.bottom(), mini_plug::mini_ui::Palette::mix(pal.panel, pal.second, 0.35));

    // Model: flat until the pre-delay, then 60 dB per decay time; high frequencies fall faster.
    let size = dsp::size_scale(kit.plain(param::SIZE));
    let mean_ms = dsp::MEAN_LINE_MS * size;
    let loop_db = |g: f32| -20.0 * g.log10();
    let g = dsp::loop_gain(mean_ms * 0.001 * rate, decay, rate);
    let hf = 8000.0f32.min(rate * 0.45);
    let g_hf = g * damping_gain(hf, kit.plain(param::HIGH_CUT), rate);
    let decay_hf = decay * loop_db(g) / loop_db(g_hf);
    for (rt, color, width) in [(decay_hf, pal.quiet, 1.5), (decay, pal.accent_ink, 2.0)] {
        let curve: Vec<Pos2> = (0..=64).map(|i| {
            let t = pre + (span - pre) * i as f32 / 64.0;
            pos2(x(t), y(-60.0 * (t - pre) / rt))
        }).collect();
        if rt == decay {
            plot::fill_under(&p, &curve, plot.bottom(), pal.accent_fill(0.18));
        }
        plot::line(&p, curve, width, color);
    }
    p.line_segment([pos2(x(0.0), y(0.0)), pos2(x(pre), y(0.0))], Stroke::new(2.0_f32, pal.accent_ink));
    kit.caption(ui, rect.min, "Decay");
    let summary = format!("{}   {:.0} kHz {:.2} s", PARAMS[param::DECAY].text(kit.shared.params.get(param::DECAY)), hf / 1000.0, decay_hf);
    p.text(pos2(rect.right(), rect.top()), Align2::RIGHT_TOP, summary, mini_plug::mini_ui::egui::FontId::proportional(11.0), pal.quiet);
}

/// Vectorscope of the output (mid up, sides across) and the left/right correlation.
fn field_view(view: &mut View, kit: &Kit, ui: &mut egui::Ui, rect: Rect) {
    let pal = kit.pal;
    let p = ui.painter_at(rect.expand(4.0));
    let n = 2048;
    view.scope.resize(n * 2, 0.0);
    let (l, r) = view.scope.split_at_mut(n);
    kit.shared.telemetry.output[0].latest(l);
    kit.shared.telemetry.output[1].latest(r);
    let scope = Rect::from_center_size(rect.center() - vec2(0.0, 4.0), vec2(rect.height() - 34.0, rect.height() - 34.0));
    let c = scope.center();
    let radius = scope.width() * 0.5;
    p.circle_stroke(c, radius, Stroke::new(1.0_f32, pal.track));
    p.line_segment([c - vec2(radius, 0.0), c + vec2(radius, 0.0)], Stroke::new(1.0_f32, pal.track));
    p.line_segment([c - vec2(0.0, radius), c + vec2(0.0, radius)], Stroke::new(1.0_f32, pal.track));
    let peak = l.iter().chain(r.iter()).fold(1e-3f32, |m, s| m.max(s.abs()));
    let k = radius * 0.7 / peak.max(0.05);
    let points: Vec<Pos2> = l.iter().zip(r.iter()).map(|(&a, &b)| {
        let v = vec2((b - a) * 0.7071, -(a + b) * 0.7071) * k;
        let len = v.length();
        c + if len > radius { v * (radius / len) } else { v }
    }).collect();
    plot::line(&p, points, 1.0, pal.accent_fill(0.55));

    let (mut lr, mut ll, mut rr) = (0.0f32, 0.0f32, 0.0f32);
    for (&a, &b) in l.iter().zip(r.iter()) {
        lr += a * b;
        ll += a * a;
        rr += b * b;
    }
    let corr = if ll * rr > 1e-12 { lr / (ll * rr).sqrt() } else { 1.0 };
    let bar = Rect::from_min_max(pos2(rect.left() + 18.0, rect.bottom() - 6.0), pos2(rect.right() - 18.0, rect.bottom() - 2.0));
    p.rect_filled(bar, 2.0, pal.track);
    let at = bar.left() + bar.width() * (corr + 1.0) * 0.5;
    p.circle_filled(pos2(at, bar.center().y), 4.0, pal.accent);
    p.text(pos2(bar.left() - 4.0, bar.center().y), Align2::RIGHT_CENTER, "-", mini_plug::mini_ui::egui::FontId::proportional(11.0), pal.quiet);
    p.text(pos2(bar.right() + 4.0, bar.center().y), Align2::LEFT_CENTER, "+", mini_plug::mini_ui::egui::FontId::proportional(11.0), pal.quiet);
    kit.caption(ui, rect.min, "Stereo field");
}

mini_plug::export!(MiniReverb);
