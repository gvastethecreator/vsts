//! mini chorus: a BBD-style chorus (1 to 4 voices), a jet flanger and a vibrato, with each
//! voice's delay over time and the comb filter of the moment.

mod dsp;

use std::collections::VecDeque;

use mini_plug::egui::{pos2, vec2, Align2, Pos2, Rect, Shape as EShape, Stroke};
use mini_plug::mini_ui::kit::{bold, font};
use mini_plug::mini_ui::{plot, theme};
use mini_plug::{egui, Control, Group, Info, Kit, ParamDef, Plugin, Preset, Unit};

pub use dsp::{comb_db, voice_delay, Chorus, Mode, MAX_VOICES};

pub mod param {
    pub const MODE: usize = 0;
    pub const RATE: usize = 1;
    pub const SYNC: usize = 2;
    pub const NOTE: usize = 3;
    pub const DEPTH: usize = 4;
    pub const LFO_SHAPE: usize = 5;
    pub const STEREO_PHASE: usize = 6;
    pub const VOICES: usize = 7;
    pub const DELAY: usize = 8;
    pub const SPREAD: usize = 9;
    pub const FEEDBACK: usize = 10;
    pub const HIGH_CUT: usize = 11;
    pub const MIX: usize = 12;
    pub const OUTPUT: usize = 13;
}

const NOTES: &[&str] = &["1/16", "1/16D", "1/8T", "1/8", "1/8D", "1/4T", "1/4", "1/4D", "1/2", "1/2D", "1 bar", "2 bars", "4 bars"];

pub static PARAMS: [ParamDef; 15] = [
    ParamDef::choice("mode", "Mode", &["Chorus", "Flanger", "Vibrato"], 0),
    ParamDef::log("rate", "Rate", 0.01, 10.0, 0.8, Unit::Hz),
    ParamDef::toggle("sync", "Sync", false),
    ParamDef::choice("note", "Note", NOTES, 10),
    ParamDef::linear("depth", "Depth", 0.0, 100.0, 50.0, Unit::Percent),
    ParamDef::choice("lfo_shape", "LFO Shape", &["Sine", "Triangle", "Random"], 0).labels(&["Sin", "Tri", "Rnd"]).short("Shape"),
    ParamDef::linear("stereo_phase", "Stereo Phase", 0.0, 180.0, 90.0, Unit::Degrees).short("Phase"),
    ParamDef::choice("voices", "Voices", &["1", "2", "3", "4"], 1),
    ParamDef::log("delay", "Delay", 0.1, 40.0, 7.0, Unit::Ms),
    ParamDef::linear("spread", "Spread", 0.0, 100.0, 70.0, Unit::Percent),
    ParamDef::linear("feedback", "Feedback", -100.0, 100.0, 0.0, Unit::Percent).bipolar(),
    ParamDef::log("high_cut", "High Cut", 1000.0, 20000.0, 12000.0, Unit::Hz),
    ParamDef::linear("mix", "Mix", 0.0, 100.0, 50.0, Unit::Percent),
    ParamDef::linear("output", "Output", -24.0, 12.0, 0.0, Unit::Db).bipolar(),
    ParamDef::BYPASS,
];

static PRESETS: [Preset; 5] = [
    Preset { name: "Classic chorus", values: &[] },
    Preset { name: "Wide 4-voice", values: &[("voices", 3.0), ("depth", 60.0), ("spread", 100.0), ("rate", 0.4), ("delay", 12.0), ("mix", 50.0)] },
    Preset { name: "Jet flanger", values: &[("mode", 1.0), ("voices", 0.0), ("delay", 2.0), ("depth", 80.0), ("rate", 0.12), ("feedback", 70.0), ("mix", 50.0)] },
    Preset { name: "Metallic flange", values: &[("mode", 1.0), ("voices", 0.0), ("delay", 1.2), ("depth", 60.0), ("sync", 1.0), ("note", 4.0), ("feedback", -80.0), ("mix", 50.0)] },
    Preset { name: "Vibrato", values: &[("mode", 2.0), ("voices", 0.0), ("delay", 4.0), ("depth", 40.0), ("rate", 5.5), ("mix", 100.0)] },
];

pub struct MiniChorus;

/// Frames of delay history (about 4 s at 60 fps).
const HISTORY: usize = 240;

#[derive(Default)]
pub struct View {
    /// Voice delays per frame: L in 0..4, R in 4..8 (0 = no voice).
    history: VecDeque<[f32; 8]>,
}

impl Plugin for MiniChorus {
    const INFO: Info = Info {
        name: c"mini chorus",
        clap_id: c"dev.gvaste.mini.chorus",
        vst3_id: *b"GvasteMiniChorus",
        description: c"Chorus, flanger and vibrato",
        clap_features: &[c"audio-effect", c"chorus", c"flanger", c"stereo"],
        vst3_category: "Fx|Modulation",
        short_name: "chorus",
        accent: (0xe46ee0, 0xa83aa5),
    };
    const PARAMS: &'static [ParamDef] = &PARAMS;
    const PRESETS: &'static [Preset] = &PRESETS;
    const CARD: &'static [&'static str] = &["rate", "depth", "delay", "feedback", "mix", "mode"];
    type Dsp = Chorus;
    type View = View;

    fn tail(p: &[f32], rate: f32) -> u32 {
        // Feedback repeats until -60 dB at the longest voice delay.
        let fb = (p[param::FEEDBACK].abs() / 100.0 * dsp::FEEDBACK_MAX).max(1e-3);
        let repeats = (-3.0 / fb.log10()).max(1.0);
        let longest = p[param::DELAY] * 1.31 * 0.001;
        ((repeats * longest).min(10.0) * rate) as u32
    }

    fn editor(view: &mut View, kit: &Kit, ui: &mut egui::Ui) {
        use param::*;
        let groups = [
            Group { title: "Modo", controls: &[Control::Steps(MODE)], toggles: &[] },
            Group {
                title: "LFO",
                controls: &[Control::Steps(LFO_SHAPE), Control::Synced { time: RATE, sync: SYNC, note: NOTE, follow: None }, Control::Knob(DEPTH), Control::Knob(STEREO_PHASE)],
                toggles: &[(SYNC, "Sync")],
            },
            Group { title: "Voces", controls: &[Control::Steps(VOICES), Control::Knob(DELAY), Control::Knob(SPREAD)], toggles: &[] },
            Group { title: "Tono", controls: &[Control::Knob(FEEDBACK), Control::Knob(HIGH_CUT)], toggles: &[] },
        ];
        let layout = kit.layout(ui, &groups);
        let p = ui.painter().clone();
        kit.pal.screen(&p, layout.view);
        let m = &kit.shared.telemetry.meters;
        let now: [f32; 8] = std::array::from_fn(|i| m[i].get());
        view.history.push_back(now);
        while view.history.len() > HISTORY {
            view.history.pop_front();
        }
        let inner = layout.view.shrink2(vec2(12.0, 10.0));
        let split = inner.left() + inner.width() * 0.55;
        let voices = Rect::from_min_max(inner.min, pos2(split - 10.0, inner.bottom()));
        let comb = Rect::from_min_max(pos2(split + 10.0, inner.top()), inner.max);
        p.line_segment([pos2(split, inner.top() + 4.0), pos2(split, inner.bottom() - 4.0)], Stroke::new(1.0_f32, kit.pal.line));
        voices_view(view, kit, &p, voices);
        comb_view(&now, kit, &p, comb);
        kit.side(ui, layout.side, MIX, OUTPUT);
        kit.groups(ui, layout.groups, &groups);
    }
}

fn voice_color(kit: &Kit, v: usize) -> egui::Color32 {
    theme::mix(kit.pal.accent, kit.pal.ink, v as f32 * 0.18)
}

/// Each voice's delay over time: full line for L, dashed for R. The shape, rate, stereo phase
/// and the number of voices show in the lines.
fn voices_view(view: &View, kit: &Kit, p: &egui::Painter, rect: Rect) {
    let pal = kit.pal;
    let plot = Rect::from_min_max(rect.min + vec2(30.0, 2.0), rect.max - vec2(0.0, 14.0));
    let top = (kit.plain(param::DELAY) * 1.4).max(1.0);
    let y = |ms: f32| plot.bottom() - plot.height() * (ms / top).clamp(0.0, 1.0);
    for k in 1..=3 {
        let ms = top * k as f32 / 4.0;
        p.line_segment([pos2(plot.left(), y(ms)), pos2(plot.right(), y(ms))], Stroke::new(1.0_f32, pal.line));
        p.text(pos2(plot.left() - 4.0, y(ms)), Align2::RIGHT_CENTER, format!("{ms:.1}"), font(9.5), pal.faint);
    }
    p.text(pos2(plot.left() - 4.0, plot.bottom()), Align2::RIGHT_BOTTOM, "ms", font(9.5), pal.faint);
    let n = view.history.len();
    let x = |i: usize| plot.right() - plot.width() * (n - 1 - i) as f32 / (HISTORY - 1) as f32;
    for v in 0..MAX_VOICES {
        if view.history.back().is_none_or(|h| h[v] <= 0.0) {
            continue;
        }
        let color = voice_color(kit, v);
        let line = |side: usize| -> Vec<Pos2> { view.history.iter().enumerate().filter(|(_, h)| h[side * 4 + v] > 0.0).map(|(i, h)| pos2(x(i), y(h[side * 4 + v]))).collect() };
        plot::line(p, line(0), 1.8, color);
        let right = line(1);
        if right.len() >= 2 {
            p.add(EShape::dashed_line(&right, Stroke::new(1.4_f32, theme::alpha(color, 0.8)), 4.0, 3.0));
        }
    }
    let label = format!("{} · {}", PARAMS[param::MODE].text(kit.shared.params.get(param::MODE)), PARAMS[param::VOICES].text(kit.shared.params.get(param::VOICES)) + if kit.plain(param::VOICES) < 0.5 { " voz" } else { " voces" });
    p.text(pos2(plot.left() + 6.0, plot.top() + 2.0), Align2::LEFT_TOP, label, bold(11.0), pal.accent);
}

/// The comb filter of this moment (L voices); feedback sharpens the peaks like a flanger.
fn comb_view(now: &[f32; 8], kit: &Kit, p: &egui::Painter, rect: Rect) {
    let pal = kit.pal;
    let (top, bottom) = (12.0, -30.0);
    let plot = Rect::from_min_max(rect.min + vec2(22.0, 2.0), rect.max - vec2(0.0, 14.0));
    let y = |db: f32| plot::db_y(plot, db, top, bottom);
    plot::freq_grid(p, plot, &[6.0, 0.0, -12.0, -24.0], top, bottom, pal.line);
    for db in [6.0, 0.0, -12.0, -24.0] {
        p.text(pos2(plot.left() - 4.0, y(db)), Align2::RIGHT_CENTER, format!("{db:.0}"), font(9.5), pal.faint);
    }
    for (f, label) in [(100.0, "100"), (1000.0, "1k"), (10000.0, "10k")] {
        p.text(pos2(plot::freq_x(plot, f), plot.bottom() + 2.0), Align2::CENTER_TOP, label, font(9.5), pal.faint);
    }
    let delays: Vec<f32> = now[..MAX_VOICES].iter().copied().filter(|&d| d > 0.0).collect();
    if delays.is_empty() {
        return;
    }
    let (feedback, mix) = (kit.plain(param::FEEDBACK) / 100.0, kit.plain(param::MIX) / 100.0);
    let points: Vec<Pos2> = (0..=((plot.width() / 1.5) as usize)).map(|i| {
        let x = plot.left() + i as f32 * 1.5;
        pos2(x, y(comb_db(&delays, feedback, mix, plot::x_freq(plot, x))))
    }).collect();
    plot::fill_under(p, &points, plot.bottom(), pal.accent_fill(0.12));
    plot::line(p, points, 1.8, pal.accent);
}

mini_plug::export!(MiniChorus);
