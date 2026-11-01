//! mini reverb: a dense, smooth algorithmic hall with a live view of its decay and stereo field.

mod dsp;

use mini_plug::egui::{pos2, vec2, Align2, Pos2, Rect, Shape, Stroke};
use mini_plug::mini_ui::kit::{bold, font};
use mini_plug::mini_ui::{plot, theme};
use mini_plug::{egui, Control, Group, Info, Kit, ParamDef, Plugin, Preset, Unit};

pub use dsp::Reverb;

pub mod param {
    pub const SIZE: usize = 0;
    pub const DECAY: usize = 1;
    pub const PREDELAY: usize = 2;
    pub const PREDELAY_SYNC: usize = 3;
    pub const PREDELAY_NOTE: usize = 4;
    pub const DIFFUSION: usize = 5;
    pub const LOW_CUT: usize = 6;
    pub const HIGH_CUT: usize = 7;
    pub const DAMPING: usize = 8;
    pub const WIDTH: usize = 9;
    pub const MOD_DEPTH: usize = 10;
    pub const MOD_RATE: usize = 11;
    pub const DUCKING: usize = 12;
    pub const FREEZE: usize = 13;
    pub const MIX: usize = 14;
    pub const OUTPUT: usize = 15;
}

const NOTES: &[&str] = &["1/64", "1/32", "1/16T", "1/16", "1/16D", "1/8T", "1/8", "1/8D", "1/4T", "1/4"];

pub static PARAMS: [ParamDef; 17] = [
    ParamDef::linear("size", "Size", 0.0, 100.0, 50.0, Unit::Percent),
    ParamDef::log("decay", "Decay", 0.1, 20.0, 2.2, Unit::Seconds),
    ParamDef::linear("predelay", "Pre-delay", 0.0, 250.0, 12.0, Unit::Ms),
    ParamDef::toggle("predelay_sync", "Pre-delay Sync", false).short("Sync"),
    ParamDef::choice("predelay_note", "Pre-delay Note", NOTES, 1).short("Pre-delay"),
    ParamDef::linear("diffusion", "Diffusion", 0.0, 100.0, 80.0, Unit::Percent),
    ParamDef::log("low_cut", "Low Cut", 20.0, 1000.0, 120.0, Unit::Hz),
    ParamDef::log("high_cut", "High Cut", 1000.0, 20000.0, 9000.0, Unit::Hz),
    ParamDef::linear("damping", "Damping", 0.0, 100.0, 45.0, Unit::Percent),
    ParamDef::linear("width", "Width", 0.0, 200.0, 100.0, Unit::Percent),
    ParamDef::linear("mod_depth", "Mod Depth", 0.0, 100.0, 20.0, Unit::Percent).short("Depth"),
    ParamDef::log("mod_rate", "Mod Rate", 0.05, 5.0, 0.6, Unit::Hz).short("Rate"),
    ParamDef::linear("ducking", "Ducking", 0.0, 100.0, 0.0, Unit::Percent),
    ParamDef::toggle("freeze", "Freeze", false),
    ParamDef::linear("mix", "Mix", 0.0, 100.0, 30.0, Unit::Percent),
    ParamDef::linear("output", "Output", -24.0, 12.0, 0.0, Unit::Db).bipolar(),
    ParamDef::BYPASS,
];

static PRESETS: [Preset; 5] = [
    Preset { name: "Room", values: &[("size", 25.0), ("decay", 0.7), ("predelay", 4.0), ("diffusion", 70.0), ("damping", 55.0), ("high_cut", 7000.0), ("mix", 22.0)] },
    Preset { name: "Hall", values: &[("size", 75.0), ("decay", 3.4), ("predelay", 24.0), ("diffusion", 85.0), ("damping", 40.0), ("mix", 28.0)] },
    Preset { name: "Plate bright", values: &[("size", 45.0), ("decay", 1.8), ("predelay", 8.0), ("diffusion", 100.0), ("damping", 15.0), ("high_cut", 16000.0), ("low_cut", 250.0), ("mix", 25.0)] },
    Preset { name: "Ambient wash", values: &[("size", 100.0), ("decay", 12.0), ("predelay", 40.0), ("diffusion", 90.0), ("damping", 50.0), ("width", 160.0), ("mod_depth", 60.0), ("mod_rate", 0.3), ("mix", 45.0)] },
    Preset { name: "Dub space", values: &[("size", 60.0), ("decay", 2.6), ("predelay_sync", 1.0), ("predelay_note", 6.0), ("damping", 60.0), ("high_cut", 5000.0), ("low_cut", 300.0), ("ducking", 45.0), ("mix", 35.0)] },
];

pub struct MiniReverb;

#[derive(Default)]
pub struct View {
    scope: Vec<f32>,
    /// Input level follower and the time of the last hit, for the dot on the tail.
    level: f32,
    last_hit: f64,
}

impl Plugin for MiniReverb {
    const INFO: Info = Info {
        name: c"mini reverb",
        clap_id: c"dev.gvaste.mini.reverb",
        vst3_id: *b"GvasteMiniReverb",
        description: c"Smooth algorithmic hall and plate reverb",
        clap_features: &[c"audio-effect", c"reverb", c"stereo"],
        vst3_category: "Fx|Reverb",
        short_name: "reverb",
        accent: (0x8f8cff, 0x5250d4),
    };
    const PARAMS: &'static [ParamDef] = &PARAMS;
    const PRESETS: &'static [Preset] = &PRESETS;
    const CARD: &'static [&'static str] = &["size", "decay", "predelay", "damping", "width", "mix"];
    type Dsp = Reverb;
    type View = View;

    fn tail(p: &[f32], rate: f32) -> u32 {
        if p[param::FREEZE] >= 0.5 {
            return u32::MAX;
        }
        // -90 dB is 1.5 decay times; add the longest pre-delay (synced at 60 BPM) and the diffusers.
        ((dsp::predelay_ms(p, 60.0) * 0.001 + p[param::DECAY] * 1.5 + 0.1) * rate) as u32
    }

    fn editor(view: &mut View, kit: &Kit, ui: &mut egui::Ui) {
        use param::*;
        let groups = [
            Group { title: "Espacio", controls: &[Control::Knob(SIZE), Control::Knob(DECAY), Control::Synced { time: PREDELAY, sync: PREDELAY_SYNC, note: PREDELAY_NOTE, follow: None }, Control::Knob(DIFFUSION)], toggles: &[(PREDELAY_SYNC, "Sync")] },
            Group { title: "Tono", controls: &[Control::Knob(LOW_CUT), Control::Knob(HIGH_CUT), Control::Knob(DAMPING)], toggles: &[] },
            Group { title: "Estéreo y movimiento", controls: &[Control::Knob(WIDTH), Control::Knob(MOD_DEPTH), Control::Knob(MOD_RATE)], toggles: &[] },
            Group { title: "Dinámica", controls: &[Control::Knob(DUCKING)], toggles: &[(FREEZE, "Freeze")] },
        ];
        let layout = kit.layout(ui, &groups);
        let p = ui.painter().clone();
        kit.pal.screen(&p, layout.view);
        let field_w = (layout.view.height() - 8.0).min(layout.view.width() * 0.4);
        let field = Rect::from_min_max(pos2(layout.view.right() - field_w, layout.view.top()), layout.view.max);
        let decay = Rect::from_min_max(layout.view.min, pos2(field.left(), layout.view.bottom()));
        decay_view(view, kit, ui, decay.shrink2(vec2(12.0, 10.0)));
        p.line_segment([pos2(field.left(), field.top() + 8.0), pos2(field.left(), field.bottom() - 8.0)], Stroke::new(1.0_f32, kit.pal.line));
        field_view(view, kit, ui, field.shrink(10.0));
        kit.side(ui, layout.side, MIX, OUTPUT);
        kit.groups(ui, layout.groups, &groups);
    }
}

/// The decay envelope: pre-delay gap, early reflections, the tail (dashed: high frequencies),
/// and a dot running along it from the last hit.
fn decay_view(view: &mut View, kit: &Kit, ui: &mut egui::Ui, rect: Rect) {
    let pal = kit.pal;
    let p = ui.painter_at(rect.expand(6.0));
    let decay = kit.plain(param::DECAY);
    let pre = dsp::predelay_ms(&values(kit), 120.0) * 0.001;
    let freeze = kit.on(param::FREEZE);
    let span = if freeze { pre + 3.0 } else { (pre + decay * 1.2).clamp(0.6, 24.0) };
    let plot = Rect::from_min_max(rect.min + vec2(30.0, 4.0), rect.max - vec2(0.0, 14.0));
    let x = |t: f32| plot.left() + plot.width() * (t / span).clamp(0.0, 1.0);
    let y = |db: f32| plot::db_y(plot, db, 0.0, -66.0);
    for db in [0.0, -20.0, -40.0, -60.0] {
        p.line_segment([pos2(plot.left(), y(db)), pos2(plot.right(), y(db))], Stroke::new(1.0_f32, pal.line));
        p.text(pos2(plot.left() - 4.0, y(db)), Align2::RIGHT_CENTER, if db == 0.0 { "0 dB".to_owned() } else { format!("{db:.0}") }, font(9.5), pal.faint);
    }
    let step = [0.1, 0.2, 0.5, 1.0, 2.0, 5.0].into_iter().find(|s| span / s <= 7.0).unwrap_or(5.0);
    let mut t = step;
    while t < span {
        p.line_segment([pos2(x(t), plot.top()), pos2(x(t), plot.bottom())], Stroke::new(1.0_f32, pal.line));
        p.text(pos2(x(t), plot.bottom() + 3.0), Align2::CENTER_TOP, if step < 1.0 { format!("{:.0} ms", t * 1000.0) } else { format!("{t:.0} s") }, font(9.5), pal.faint);
        t += step;
    }

    // Early reflections: their count follows Diffusion, their spread follows Size.
    let size = dsp::size_scale(kit.plain(param::SIZE));
    let count = 3 + (kit.plain(param::DIFFUSION) / 12.0) as usize;
    for i in 0..count {
        let k = (i as f32 + 1.0) / count as f32;
        let t = pre + 0.004 + k * k * 0.07 * size;
        let level = -4.0 - 14.0 * k - 3.0 * ((i * 7 % 5) as f32 / 4.0);
        p.line_segment([pos2(x(t), plot.bottom()), pos2(x(t), y(level))], Stroke::new(1.5_f32, theme::alpha(pal.accent, 0.7)));
    }

    // Tail model: 60 dB per decay time; high frequencies decay with the Damping ratio.
    let hf_rt = decay * dsp::nyquist_ratio(kit.plain(param::DAMPING)).sqrt();
    let curve = |rt: f32| -> Vec<Pos2> {
        (0..=96).map(|i| {
            let t = pre + (span - pre) * i as f32 / 96.0;
            pos2(x(t), y(if freeze { -6.0 } else { -6.0 - 60.0 * (t - pre) / rt }))
        }).collect()
    };
    let main = curve(decay);
    plot::fill_under(&p, &main, plot.bottom(), pal.accent_fill(0.16));
    plot::line(&p, main.clone(), 2.0, pal.accent);
    if !freeze {
        p.add(Shape::dashed_line(&curve(hf_rt), Stroke::new(1.2_f32, pal.mute), 4.0, 3.0));
        let at = pre + hf_rt * 0.55;
        if at < span {
            p.text(pos2(x(at) - 6.0, y(-6.0 - 60.0 * 0.55) + 4.0), Align2::RIGHT_TOP, "Agudos", font(10.0), pal.mute);
        }
    }
    p.line_segment([pos2(x(0.0), y(-6.0)), pos2(x(pre), y(-6.0))], Stroke::new(1.0_f32, pal.faint));

    // Hits: a jump in the input level restarts the dot.
    let now = ui.input(|i| i.time);
    let input = kit.shared.telemetry.meters[0].get();
    if input > 0.02 && input > view.level * 2.0 {
        view.last_hit = now;
    }
    view.level = input.max(view.level * 0.9);
    let since = (now - view.last_hit) as f32;
    if since < span {
        let db = if since < pre { -6.0 } else if freeze { -6.0 } else { -6.0 - 60.0 * (since - pre) / decay };
        if db > -66.0 {
            p.circle_filled(pos2(x(since), y(db)), 4.0, pal.accent);
        }
    }
    let label = if freeze { "Decay ∞".to_owned() } else { format!("Decay {}", PARAMS[param::DECAY].text(kit.shared.params.get(param::DECAY))) };
    p.text(pos2(plot.right() - 4.0, plot.top() + 4.0), Align2::RIGHT_TOP, label, bold(11.5), pal.accent);
}

fn values(kit: &Kit) -> Vec<f32> {
    (0..PARAMS.len()).map(|i| kit.plain(i)).collect()
}

/// Goniometer of the output: mid up, sides across.
fn field_view(view: &mut View, kit: &Kit, ui: &mut egui::Ui, rect: Rect) {
    let pal = kit.pal;
    let p = ui.painter_at(rect.expand(4.0));
    let n = 1024;
    view.scope.resize(n * 2, 0.0);
    let (l, r) = view.scope.split_at_mut(n);
    kit.shared.telemetry.output[0].latest(l);
    kit.shared.telemetry.output[1].latest(r);
    let side = (rect.height() - 16.0).min(rect.width());
    let c = pos2(rect.center().x, rect.top() + side / 2.0);
    let radius = side / 2.0;
    p.circle_stroke(c, radius, Stroke::new(1.0_f32, pal.line));
    for a in [-45.0f32, 45.0, 0.0] {
        let d = vec2(a.to_radians().sin(), -a.to_radians().cos()) * radius;
        p.line_segment([c - d, c + d], Stroke::new(1.0_f32, pal.line));
    }
    p.line_segment([c - vec2(radius, 0.0), c + vec2(radius, 0.0)], Stroke::new(1.0_f32, pal.line));
    for (label, a) in [("L", -45.0f32), ("M", 0.0), ("R", 45.0)] {
        let d = vec2(a.to_radians().sin(), -a.to_radians().cos()) * (radius + 1.0);
        p.text(c + d, Align2::CENTER_BOTTOM, label, font(10.0), pal.faint);
    }
    let peak = l.iter().chain(r.iter()).fold(1e-3f32, |m, s| m.max(s.abs()));
    let k = radius * 0.8 / peak.max(0.05);
    for (&a, &b) in l.iter().zip(r.iter()).step_by(2) {
        let v = vec2((b - a) * 0.7071, -(a + b) * 0.7071) * k;
        let len = v.length();
        let v = if len > radius { v * (radius / len) } else { v };
        p.circle_filled(c + v, 1.1, pal.accent_fill(0.6));
    }
    p.text(pos2(c.x, rect.bottom()), Align2::CENTER_BOTTOM, format!("Width {}", PARAMS[param::WIDTH].text(kit.shared.params.get(param::WIDTH))), font(11.0), pal.mute);
}

mini_plug::export!(MiniReverb);
