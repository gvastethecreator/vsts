//! mini saturation: tape, tube, soft and hard clip, and a wavefolder, oversampled, with the
//! transfer curve, one cycle in and out, and the harmonics it makes.

mod dsp;

use mini_plug::egui::{pos2, vec2, Align2, CornerRadius, Pos2, Rect, Stroke};
use mini_plug::mini_ui::kit::{bold, font};
use mini_plug::mini_ui::{plot, theme};
use mini_plug::{egui, Control, Group, Info, Kit, ParamDef, Plugin, Preset, Unit};

pub use dsp::{auto_gain, transfer, Saturation, Shape};

pub mod param {
    pub const DRIVE: usize = 0;
    pub const SHAPE: usize = 1;
    pub const BIAS: usize = 2;
    pub const AUTO_GAIN: usize = 3;
    pub const TONE: usize = 4;
    pub const LOW_CUT: usize = 5;
    pub const OVERSAMPLING: usize = 6;
    pub const MIX: usize = 7;
    pub const OUTPUT: usize = 8;
}

pub static PARAMS: [ParamDef; 10] = [
    ParamDef::linear("drive", "Drive", 0.0, 36.0, 6.0, Unit::Db),
    ParamDef::choice("shape", "Shape", &["Tape", "Tube", "Soft Clip", "Hard Clip", "Fold"], 0).labels(&["Tape", "Tube", "Soft", "Hard", "Fold"]),
    ParamDef::linear("bias", "Bias", -100.0, 100.0, 0.0, Unit::Percent).bipolar(),
    ParamDef::toggle("auto_gain", "Auto Gain", true).short("Auto gain"),
    ParamDef::linear("tone", "Tone", -100.0, 100.0, 0.0, Unit::Percent).bipolar(),
    ParamDef::log("low_cut", "Low Cut", 20.0, 500.0, 20.0, Unit::Hz),
    ParamDef::choice("oversampling", "Oversampling", &["Off", "2×", "4×", "8×"], 2),
    ParamDef::linear("mix", "Mix", 0.0, 100.0, 100.0, Unit::Percent),
    ParamDef::linear("output", "Output", -24.0, 12.0, 0.0, Unit::Db).bipolar(),
    ParamDef::BYPASS,
];

static PRESETS: [Preset; 5] = [
    Preset { name: "Tape warmth", values: &[("shape", 0.0), ("drive", 8.0), ("tone", -15.0)] },
    Preset { name: "Tube glow", values: &[("shape", 1.0), ("drive", 12.0), ("bias", 30.0)] },
    Preset { name: "Soft clip safe", values: &[("shape", 2.0), ("drive", 4.0), ("oversampling", 2.0)] },
    Preset { name: "Fuzz", values: &[("shape", 3.0), ("drive", 30.0), ("bias", 10.0), ("tone", 20.0), ("low_cut", 120.0), ("mix", 85.0)] },
    Preset { name: "Wavefolder", values: &[("shape", 4.0), ("drive", 18.0), ("tone", -20.0), ("mix", 70.0)] },
];

pub struct MiniSaturation;

#[derive(Default)]
pub struct View {
    scratch: Vec<f32>,
    swing: f32,
    /// Harmonic levels (dB re the fundamental) and the settings they were computed for.
    harmonics: [f32; 10],
    key: Option<(usize, f32, f32)>,
}

impl Plugin for MiniSaturation {
    const INFO: Info = Info {
        name: c"mini saturation",
        clap_id: c"dev.gvaste.mini.saturation",
        vst3_id: *b"GvasteMiniSatur1",
        description: c"Oversampled tape, tube, clip and fold saturation",
        clap_features: &[c"audio-effect", c"distortion", c"stereo"],
        vst3_category: "Fx|Distortion",
        short_name: "saturation",
        accent: (0xff8a3d, 0xc85a12),
    };
    const PARAMS: &'static [ParamDef] = &PARAMS;
    const PRESETS: &'static [Preset] = &PRESETS;
    const CARD: &'static [&'static str] = &["drive", "bias", "tone", "mix", "output", "shape"];
    type Dsp = Saturation;
    type View = View;

    fn latency(_params: &[f32], _rate: f32) -> u32 {
        dsp::latency_samples()
    }

    fn editor(view: &mut View, kit: &Kit, ui: &mut egui::Ui) {
        use param::*;
        let groups = [
            Group { title: "Drive", controls: &[Control::Steps(SHAPE), Control::Knob(DRIVE), Control::Knob(BIAS)], toggles: &[(AUTO_GAIN, "Auto gain")] },
            Group { title: "Tono", controls: &[Control::Knob(TONE), Control::Knob(LOW_CUT)], toggles: &[] },
            Group { title: "Calidad", controls: &[Control::Steps(OVERSAMPLING)], toggles: &[] },
        ];
        let layout = kit.layout(ui, &groups);
        let p = ui.painter().clone();
        kit.pal.screen(&p, layout.view);
        let inner = layout.view.shrink2(vec2(12.0, 10.0));
        let side = inner.height().min(inner.width() * 0.42);
        let curve = Rect::from_min_size(inner.min, vec2(side, inner.height()));
        let right = Rect::from_min_max(pos2(curve.right() + 16.0, inner.top()), inner.max);
        let scope = Rect::from_min_max(right.min, pos2(right.right(), right.top() + right.height() * 0.5 - 6.0));
        let bars = Rect::from_min_max(pos2(right.left(), scope.bottom() + 12.0), right.max);
        read_swing(view, kit);
        transfer_view(view, kit, &p, curve);
        cycle_view(view, kit, &p, scope);
        harmonics_view(view, kit, &p, bars);
        kit.side(ui, layout.side, MIX, OUTPUT);
        kit.groups(ui, layout.groups, &groups);
    }
}

struct Settings {
    shape: Shape,
    drive: f32,
    bias: f32,
    gain: f32,
}

fn settings(kit: &Kit) -> Settings {
    let (shape, drive, bias) = (Shape::from_plain(kit.plain(param::SHAPE)), kit.plain(param::DRIVE), kit.plain(param::BIAS));
    let gain = if kit.on(param::AUTO_GAIN) { auto_gain(shape, drive, bias) } else { 1.0 };
    Settings { shape, drive, bias, gain }
}

impl Settings {
    fn out(&self, x: f32) -> f32 {
        transfer(self.shape, self.drive, self.bias, x) * self.gain
    }
}

/// How far the input swings now (peak of the last 1024 samples, with a slow fall).
fn read_swing(view: &mut View, kit: &Kit) {
    view.scratch.resize(1024, 0.0);
    let t = &kit.shared.telemetry;
    t.input[0].latest(&mut view.scratch);
    let peak = view.scratch.iter().fold(0.0f32, |m, v| m.max(v.abs()));
    view.swing = if peak > view.swing { peak } else { (view.swing * 0.94).max(peak) };
}

/// The transfer curve: Drive makes it steeper, Bias asymmetric. The band is the input's swing,
/// the dot the latest sample; the curve glows harder the more it saturates.
fn transfer_view(view: &View, kit: &Kit, p: &egui::Painter, rect: Rect) {
    let pal = kit.pal;
    let s = settings(kit);
    let size = rect.width().min(rect.height());
    let plot = Rect::from_center_size(rect.center(), vec2(size, size)).shrink(2.0);
    let x = |v: f32| plot.center().x + plot.width() / 2.0 * v.clamp(-1.0, 1.0);
    let y = |v: f32| plot.center().y - plot.height() / 2.0 * v.clamp(-1.0, 1.0);
    for v in [-0.5, 0.5] {
        p.line_segment([pos2(x(v), plot.top()), pos2(x(v), plot.bottom())], Stroke::new(1.0_f32, pal.line));
        p.line_segment([pos2(plot.left(), y(v)), pos2(plot.right(), y(v))], Stroke::new(1.0_f32, pal.line));
    }
    p.line_segment([pos2(plot.left(), y(0.0)), pos2(plot.right(), y(0.0))], Stroke::new(1.0_f32, pal.line2));
    p.line_segment([pos2(x(0.0), plot.top()), pos2(x(0.0), plot.bottom())], Stroke::new(1.0_f32, pal.line2));
    if view.swing > 0.001 {
        let band = Rect::from_min_max(pos2(x(-view.swing), plot.top()), pos2(x(view.swing), plot.bottom()));
        p.rect_filled(band, CornerRadius::ZERO, pal.accent_fill(0.08));
    }
    let points: Vec<Pos2> = (0..=160).map(|i| {
        let v = -1.0 + 2.0 * i as f32 / 160.0;
        pos2(x(v), y(s.out(v)))
    }).collect();
    let heat = (s.drive / 36.0).clamp(0.0, 1.0);
    plot::line(p, points.clone(), 2.0 + 8.0 * heat, theme::alpha(pal.accent, 0.10 + 0.25 * heat));
    plot::line(p, points, 2.2, pal.accent);
    let mut latest = [0.0f32];
    kit.shared.telemetry.input[0].latest(&mut latest);
    if view.swing > 0.001 {
        p.circle_filled(pos2(x(latest[0]), y(s.out(latest[0]))), 4.0, pal.ink);
    }
    p.text(pos2(plot.left() + 4.0, plot.top() + 2.0), Align2::LEFT_TOP, format!("{} · {}", PARAMS[param::SHAPE].text(kit.shared.params.get(param::SHAPE)), PARAMS[param::DRIVE].text(kit.shared.params.get(param::DRIVE))), bold(11.0), pal.accent);
}

/// One cycle of a sine at the current swing: input in gray, output in the accent color.
fn cycle_view(view: &View, kit: &Kit, p: &egui::Painter, rect: Rect) {
    let pal = kit.pal;
    let s = settings(kit);
    let amp = view.swing.max(0.1);
    let mid = rect.center().y;
    let h = rect.height() / 2.0 - 2.0;
    p.line_segment([pos2(rect.left(), mid), pos2(rect.right(), mid)], Stroke::new(1.0_f32, pal.line));
    // Both waves scaled together to fill the height.
    let sample = |i: usize| (std::f32::consts::TAU * i as f32 / 96.0).sin() * amp;
    let top = (0..=96).fold(amp, |m, i| m.max(s.out(sample(i)).abs())).max(1e-6);
    let wave = |f: &dyn Fn(f32) -> f32| -> Vec<Pos2> {
        (0..=96).map(|i| pos2(rect.left() + rect.width() * i as f32 / 96.0, mid - h * f(sample(i)) / top)).collect()
    };
    plot::line(p, wave(&|v| v), 1.4, theme::alpha(pal.mute, 0.8));
    plot::line(p, wave(&|v| s.out(v)), 2.0, pal.accent);
    p.text(pos2(rect.right(), rect.top()), Align2::RIGHT_TOP, "entrada / salida", font(9.5), pal.faint);
}

/// Harmonics 1 to 10 of the test sine: odd ones in the accent color, even ones in amber.
fn harmonics_view(view: &mut View, kit: &Kit, p: &egui::Painter, rect: Rect) {
    let pal = kit.pal;
    let s = settings(kit);
    let key = (s.shape as usize, s.drive, s.bias);
    if view.key != Some(key) {
        view.key = Some(key);
        const N: usize = 512;
        let y: Vec<f32> = (0..N).map(|i| transfer(s.shape, s.drive, s.bias, dsp::TEST_LEVEL * (std::f32::consts::TAU * i as f32 / N as f32).sin())).collect();
        let level = |h: usize| {
            let (mut re, mut im) = (0.0f32, 0.0f32);
            for (i, v) in y.iter().enumerate() {
                let a = std::f32::consts::TAU * (h * i) as f32 / N as f32;
                re += v * a.cos();
                im -= v * a.sin();
            }
            re.hypot(im).max(1e-9)
        };
        let fundamental = level(1);
        for h in 0..10 {
            view.harmonics[h] = 20.0 * (level(h + 1) / fundamental).log10();
        }
    }
    let base = rect.bottom() - 14.0;
    let w = rect.width() / 10.0;
    for (h, &db) in view.harmonics.iter().enumerate() {
        let t = ((db + 80.0) / 80.0).clamp(0.0, 1.0);
        let cx = rect.left() + w * (h as f32 + 0.5);
        let bar = Rect::from_min_max(pos2(cx - w * 0.28, base - (base - rect.top() - 4.0) * t), pos2(cx + w * 0.28, base));
        let color = if h % 2 == 0 { pal.accent } else { pal.warn };
        if t > 0.0 {
            p.rect_filled(bar, CornerRadius::same(2), color);
        }
        p.text(pos2(cx, base + 2.0), Align2::CENTER_TOP, format!("{}", h + 1), font(9.5), pal.faint);
    }
}

mini_plug::export!(MiniSaturation);
