//! mini delay: a stereo delay that goes from clean digital ping-pong to dark, dirty tape echo,
//! with a live view of the echoes over time.

mod dsp;

use mini_plug::egui::{pos2, vec2, Align2, CornerRadius, Pos2, Rect, Stroke};
use mini_plug::mini_ui::kit::{bold, font};
use mini_plug::mini_ui::{plot, theme};
use mini_plug::{egui, Control, Group, Info, Kit, ParamDef, Plugin, Preset, Unit};

pub use dsp::{Delay, Mode};

pub mod param {
    pub const TIME_L: usize = 0;
    pub const TIME_R: usize = 1;
    pub const SYNC: usize = 2;
    pub const NOTE_L: usize = 3;
    pub const NOTE_R: usize = 4;
    pub const LINK: usize = 5;
    pub const FEEDBACK: usize = 6;
    pub const MODE: usize = 7;
    pub const WIDTH: usize = 8;
    pub const LOW_CUT: usize = 9;
    pub const HIGH_CUT: usize = 10;
    pub const DRIVE: usize = 11;
    pub const MODULATION: usize = 12;
    pub const DUCKING: usize = 13;
    pub const MIX: usize = 14;
    pub const OUTPUT: usize = 15;
}

const NOTES: &[&str] = &["1/64", "1/32", "1/16T", "1/16", "1/16D", "1/8T", "1/8", "1/8D", "1/4T", "1/4", "1/4D", "1/2", "1/2D", "1 bar"];

pub static PARAMS: [ParamDef; 17] = [
    ParamDef::log("time_l", "Time L", 1.0, 2000.0, 375.0, Unit::Ms),
    ParamDef::log("time_r", "Time R", 1.0, 2000.0, 375.0, Unit::Ms),
    ParamDef::toggle("sync", "Sync", true),
    ParamDef::choice("note_l", "Note L", NOTES, 7),
    ParamDef::choice("note_r", "Note R", NOTES, 7),
    ParamDef::toggle("link", "Link L/R", true).short("Link"),
    ParamDef::linear("feedback", "Feedback", 0.0, 100.0, 40.0, Unit::Percent),
    ParamDef::choice("mode", "Mode", &["Normal", "Ping-pong", "Cross"], 1),
    ParamDef::linear("width", "Width", 0.0, 100.0, 100.0, Unit::Percent),
    ParamDef::log("low_cut", "Low Cut", 20.0, 2000.0, 150.0, Unit::Hz),
    ParamDef::log("high_cut", "High Cut", 500.0, 20000.0, 6000.0, Unit::Hz),
    ParamDef::linear("drive", "Drive", 0.0, 100.0, 0.0, Unit::Percent),
    ParamDef::linear("modulation", "Modulation", 0.0, 100.0, 0.0, Unit::Percent),
    ParamDef::linear("ducking", "Ducking", 0.0, 100.0, 0.0, Unit::Percent),
    ParamDef::linear("mix", "Mix", 0.0, 100.0, 25.0, Unit::Percent),
    ParamDef::linear("output", "Output", -24.0, 12.0, 0.0, Unit::Db).bipolar(),
    ParamDef::BYPASS,
];

static PRESETS: [Preset; 5] = [
    Preset { name: "Quarter echo", values: &[("sync", 1.0), ("note_l", 9.0), ("note_r", 9.0), ("mode", 0.0), ("feedback", 35.0)] },
    Preset { name: "Ping-pong 1/8D", values: &[] },
    Preset { name: "Slapback", values: &[("sync", 0.0), ("time_l", 95.0), ("time_r", 95.0), ("mode", 0.0), ("feedback", 8.0), ("high_cut", 4500.0), ("mix", 30.0)] },
    Preset { name: "Dub tape", values: &[("sync", 1.0), ("note_l", 7.0), ("note_r", 7.0), ("mode", 1.0), ("feedback", 72.0), ("high_cut", 2400.0), ("low_cut", 300.0), ("drive", 45.0), ("modulation", 30.0), ("mix", 35.0)] },
    Preset { name: "Wide doubler", values: &[("sync", 0.0), ("link", 0.0), ("time_l", 12.0), ("time_r", 23.0), ("mode", 0.0), ("feedback", 0.0), ("mix", 40.0)] },
];

pub struct MiniDelay;

#[derive(Default)]
pub struct View {
    level: f32,
    last_hit: f64,
    /// (seconds since the hit, wet L, wet R), recorded while the playhead runs.
    trace: Vec<(f32, f32, f32)>,
}

impl Plugin for MiniDelay {
    const INFO: Info = Info {
        name: c"mini delay",
        clap_id: c"dev.gvaste.mini.delay",
        vst3_id: *b"GvasteMiniDelay1",
        description: c"Stereo tape and digital delay",
        clap_features: &[c"audio-effect", c"delay", c"stereo"],
        vst3_category: "Fx|Delay",
        short_name: "delay",
        accent: (0x3cc8e6, 0x0b84a5),
    };
    const PARAMS: &'static [ParamDef] = &PARAMS;
    const PRESETS: &'static [Preset] = &PRESETS;
    const CARD: &'static [&'static str] = &["time_l", "feedback", "high_cut", "ducking", "mix", "mode"];
    type Dsp = Delay;
    type View = View;

    fn tail(p: &[f32], rate: f32) -> u32 {
        let fb = p[param::FEEDBACK] / 100.0;
        if fb >= 0.995 {
            return u32::MAX;
        }
        // Repeats until -90 dB, at the longest time (synced notes at 60 BPM).
        let repeats = if fb > 1e-3 { -4.5 / fb.log10() } else { 0.0 };
        let (l, r) = dsp::times_ms(p, 60.0);
        (((repeats + 1.0) * l.max(r) * 0.001).min(120.0) * rate) as u32
    }

    fn editor(view: &mut View, kit: &Kit, ui: &mut egui::Ui) {
        use param::*;
        let groups = [
            Group {
                title: "Tiempo",
                controls: &[
                    Control::Synced { time: TIME_L, sync: SYNC, note: NOTE_L, follow: None },
                    Control::Synced { time: TIME_R, sync: SYNC, note: NOTE_R, follow: Some((LINK, TIME_L, NOTE_L)) },
                ],
                toggles: &[(SYNC, "Sync"), (LINK, "Link")],
            },
            Group { title: "Feedback", controls: &[Control::Knob(FEEDBACK), Control::Steps(MODE), Control::Knob(WIDTH)], toggles: &[] },
            Group { title: "Tono", controls: &[Control::Knob(LOW_CUT), Control::Knob(HIGH_CUT), Control::Knob(DRIVE), Control::Knob(MODULATION)], toggles: &[] },
            Group { title: "Dinámica", controls: &[Control::Knob(DUCKING)], toggles: &[] },
        ];
        let layout = kit.layout(ui, &groups);
        kit.pal.screen(ui.painter(), layout.view);
        timeline(view, kit, ui, layout.view.shrink2(vec2(12.0, 10.0)));
        kit.side(ui, layout.side, MIX, OUTPUT);
        kit.groups(ui, layout.groups, &groups);
    }
}

/// Echo times (seconds) and relative levels per lane for an impulse on both inputs.
fn echoes(mode: Mode, tl: f32, tr: f32, fb: f32, until: f32) -> [Vec<(f32, f32)>; 2] {
    let mut lanes = [vec![], vec![]];
    let mut add = |lane: usize, t: f32, level: f32| {
        if t <= until && level > 0.003 {
            lanes[lane].push((t, level));
        }
    };
    for k in 0..32 {
        let level = fb.powi(k as i32);
        match mode {
            Mode::Normal => {
                add(0, tl * (k + 1) as f32, level);
                add(1, tr * (k + 1) as f32, level);
            }
            Mode::PingPong | Mode::Cross => {
                // Repeat k sits on L for even k, starting from the left input.
                let (left_hops, right_hops) = ((k + 2) / 2, (k + 1) / 2);
                let t = tl * left_hops as f32 + tr * right_hops as f32;
                add(k % 2, t, level);
                if mode == Mode::Cross {
                    let t = tr * left_hops as f32 + tl * right_hops as f32;
                    add(1 - k % 2, t, level);
                }
            }
        }
    }
    lanes
}

/// The timeline from the last hit: beat grid, L and R lanes with an echo bar per repeat, the
/// real wet output behind them while the playhead passes.
fn timeline(view: &mut View, kit: &Kit, ui: &mut egui::Ui, rect: Rect) {
    let pal = kit.pal;
    let p = ui.painter_at(rect.expand(6.0));
    let tempo = match kit.shared.telemetry.meters[2].get() {
        t if t > 0.0 => t,
        _ => 120.0,
    };
    let values: Vec<f32> = (0..PARAMS.len()).map(|i| kit.plain(i)).collect();
    let (tl, tr) = dsp::times_ms(&values, tempo);
    let (tl, tr) = (tl * 0.001, tr * 0.001);
    let fb = values[param::FEEDBACK] / 100.0;
    let mode = Mode::from_plain(values[param::MODE]);
    let beat = 60.0 / tempo;
    let repeats = if fb > 0.01 { (-2.3 / fb.log10()).min(12.0) } else { 1.0 };
    let span = (tl.max(tr) * (repeats + 1.5)).clamp(beat * 2.0, beat * 16.0);
    let plot = Rect::from_min_max(rect.min + vec2(18.0, 2.0), rect.max - vec2(0.0, 14.0));
    let x = |t: f32| plot.left() + plot.width() * (t / span).clamp(0.0, 1.0);
    let lane_h = plot.height() / 2.0;
    let lanes = [Rect::from_min_size(plot.min, vec2(plot.width(), lane_h)), Rect::from_min_size(plot.min + vec2(0.0, lane_h), vec2(plot.width(), lane_h))];

    // Beat and bar grid with labels.
    let mut b = 0;
    while b as f32 * beat <= span {
        let bar = b % 4 == 0;
        let gx = x(b as f32 * beat);
        p.line_segment([pos2(gx, plot.top()), pos2(gx, plot.bottom())], Stroke::new(1.0_f32, if bar { pal.line2 } else { pal.line }));
        if bar && b > 0 {
            p.text(pos2(gx, plot.bottom() + 2.0), Align2::CENTER_TOP, format!("{}", b / 4 + 1), font(9.5), pal.faint);
        } else if b > 0 && span < beat * 6.0 {
            p.text(pos2(gx, plot.bottom() + 2.0), Align2::CENTER_TOP, format!("{}.{}", b / 4 + 1, b % 4 + 1), font(9.5), pal.faint);
        }
        b += 1;
    }
    p.line_segment([pos2(plot.left(), plot.center().y), pos2(plot.right(), plot.center().y)], Stroke::new(1.0_f32, pal.line));
    for (lane, label) in lanes.iter().zip(["L", "R"]) {
        p.text(pos2(rect.left(), lane.center().y), Align2::LEFT_CENTER, label, bold(10.0), pal.faint);
    }

    // Hits restart the playhead and the recorded trace.
    let now = ui.input(|i| i.time);
    let input = kit.shared.telemetry.meters[0].get();
    if input > 0.02 && input > view.level * 2.0 {
        view.last_hit = now;
        view.trace.clear();
    }
    view.level = input.max(view.level * 0.9);
    let since = (now - view.last_hit) as f32;
    let t = &kit.shared.telemetry;
    if since <= span {
        view.trace.push((since, t.meters[3].get(), t.meters[4].get()));
    }
    // The real wet output, scaled to the lane height.
    let scale = view.trace.iter().fold(0.05f32, |m, &(_, a, b)| m.max(a).max(b));
    for (c, lane) in lanes.iter().enumerate() {
        let points: Vec<Pos2> = view.trace.iter().map(|&(s, a, b)| pos2(x(s), lane.bottom() - 2.0 - (lane.height() - 8.0) * ([a, b][c] / scale).min(1.0))).collect();
        plot::fill_under(&p, &points, lane.bottom() - 2.0, theme::alpha(pal.mute, 0.25));
    }

    // Echo bars: as tall as the feedback leaves them.
    for (c, lane) in lanes.iter().enumerate() {
        for &(et, level) in &echoes(mode, tl, tr, fb, span)[c] {
            let h = (lane.height() - 8.0) * level;
            let bar = Rect::from_min_max(pos2(x(et) - 2.5, lane.bottom() - 2.0 - h), pos2(x(et) + 2.5, lane.bottom() - 2.0));
            p.rect_filled(bar, CornerRadius::same(2), if since >= et { pal.accent } else { theme::alpha(pal.accent, 0.55) });
        }
    }
    p.line_segment([pos2(x(0.0), plot.top()), pos2(x(0.0), plot.bottom())], Stroke::new(2.0_f32, pal.ink));
    if since < span {
        p.line_segment([pos2(x(since), plot.top()), pos2(x(since), plot.bottom())], Stroke::new(1.0_f32, theme::alpha(pal.accent, 0.8)));
    }
    let label = if values[param::SYNC] >= 0.5 { PARAMS[param::NOTE_L].text(kit.shared.params.get(param::NOTE_L)) } else { PARAMS[param::TIME_L].text(kit.shared.params.get(param::TIME_L)) };
    p.text(pos2(plot.right() - 4.0, plot.top() + 2.0), Align2::RIGHT_TOP, format!("{label} · {:.0} BPM", tempo), bold(11.5), pal.accent);
}

mini_plug::export!(MiniDelay);
