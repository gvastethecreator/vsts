//! mini filter: an analog-style multimode filter (state-variable at 12 dB/oct, transistor ladder
//! at 24 and 48 dB/oct) with Drive, an LFO and an envelope follower, over a live spectrum.

mod dsp;

use mini_plug::egui::{pos2, vec2, Align2, CursorIcon, Rect, Sense, Shape, Stroke};
use mini_plug::mini_ui::kit::{bold, font};
use mini_plug::mini_ui::spectrum::Analyzer;
use mini_plug::mini_ui::{plot, theme};
use mini_plug::{egui, Control, Group, Info, Kit, ParamDef, Plugin, Preset, Unit};

pub use dsp::{response_db, Filter, Slope, Type};

pub mod param {
    pub const TYPE: usize = 0;
    pub const SLOPE: usize = 1;
    pub const CUTOFF: usize = 2;
    pub const RESONANCE: usize = 3;
    pub const DRIVE: usize = 4;
    pub const LFO_RATE: usize = 5;
    pub const LFO_SYNC: usize = 6;
    pub const LFO_NOTE: usize = 7;
    pub const LFO_SHAPE: usize = 8;
    pub const LFO_AMOUNT: usize = 9;
    pub const ENV_AMOUNT: usize = 10;
    pub const ENV_ATTACK: usize = 11;
    pub const ENV_RELEASE: usize = 12;
    pub const MIX: usize = 13;
    pub const OUTPUT: usize = 14;
}

const NOTES: &[&str] = &["1/16", "1/16D", "1/8T", "1/8", "1/8D", "1/4T", "1/4", "1/4D", "1/2", "1/2D", "1 bar", "2 bars", "4 bars"];

pub static PARAMS: [ParamDef; 16] = [
    ParamDef::choice("type", "Type", &["Low-pass", "Band-pass", "High-pass", "Notch"], 0).labels(&["LP", "BP", "HP", "Notch"]),
    ParamDef::choice("slope", "Slope", &["12 dB/oct", "24 dB/oct", "48 dB/oct"], 1).labels(&["12", "24", "48"]),
    ParamDef::log("cutoff", "Cutoff", 20.0, 20000.0, 1200.0, Unit::Hz),
    ParamDef::linear("resonance", "Resonance", 0.0, 100.0, 25.0, Unit::Percent),
    ParamDef::linear("drive", "Drive", 0.0, 24.0, 0.0, Unit::Db),
    ParamDef::log("lfo_rate", "LFO Rate", 0.01, 20.0, 0.5, Unit::Hz).short("Rate"),
    ParamDef::toggle("lfo_sync", "LFO Sync", false).short("Sync"),
    ParamDef::choice("lfo_note", "LFO Note", NOTES, 10).short("Note"),
    ParamDef::choice("lfo_shape", "LFO Shape", &["Sine", "Triangle", "Saw", "Square", "Random"], 0).labels(&["Sin", "Tri", "Saw", "Sq", "Rnd"]).short("Shape"),
    ParamDef::linear("lfo_amount", "LFO Amount", -100.0, 100.0, 0.0, Unit::Percent).short("Amount").bipolar(),
    ParamDef::linear("env_amount", "Env Amount", -100.0, 100.0, 0.0, Unit::Percent).short("Amount").bipolar(),
    ParamDef::log("env_attack", "Env Attack", 0.1, 200.0, 5.0, Unit::Ms).short("Attack"),
    ParamDef::log("env_release", "Env Release", 5.0, 2000.0, 150.0, Unit::Ms).short("Release"),
    ParamDef::linear("mix", "Mix", 0.0, 100.0, 100.0, Unit::Percent),
    ParamDef::linear("output", "Output", -24.0, 12.0, 0.0, Unit::Db).bipolar(),
    ParamDef::BYPASS,
];

static PRESETS: [Preset; 5] = [
    Preset { name: "Warm low-pass", values: &[("type", 0.0), ("slope", 0.0), ("cutoff", 3500.0), ("resonance", 15.0), ("drive", 3.0)] },
    Preset { name: "DJ high-pass", values: &[("type", 2.0), ("slope", 1.0), ("cutoff", 30.0), ("resonance", 30.0)] },
    Preset { name: "Auto-wah", values: &[("type", 1.0), ("slope", 0.0), ("cutoff", 500.0), ("resonance", 60.0), ("env_amount", 70.0), ("env_attack", 3.0), ("env_release", 180.0)] },
    Preset { name: "Slow sweep", values: &[("type", 0.0), ("slope", 1.0), ("cutoff", 900.0), ("resonance", 45.0), ("lfo_sync", 1.0), ("lfo_note", 11.0), ("lfo_shape", 1.0), ("lfo_amount", 60.0)] },
    Preset { name: "Telephone", values: &[("type", 1.0), ("slope", 1.0), ("cutoff", 1500.0), ("resonance", 30.0), ("drive", 6.0)] },
];

pub struct MiniFilter;

#[derive(Default)]
pub struct View {
    input: Analyzer,
    output: Analyzer,
}

impl Plugin for MiniFilter {
    const INFO: Info = Info {
        name: c"mini filter",
        clap_id: c"dev.gvaste.mini.filter",
        vst3_id: *b"GvasteMiniFiltr1",
        description: c"Analog-style multimode filter with LFO and envelope",
        clap_features: &[c"audio-effect", c"filter", c"stereo"],
        vst3_category: "Fx|Filter",
        short_name: "filter",
        accent: (0xf2b33d, 0xa86d00),
    };
    const PARAMS: &'static [ParamDef] = &PARAMS;
    const PRESETS: &'static [Preset] = &PRESETS;
    const CARD: &'static [&'static str] = &["cutoff", "resonance", "lfo_amount", "env_amount", "mix", "type"];
    type Dsp = Filter;
    type View = View;

    fn tail(p: &[f32], rate: f32) -> u32 {
        // Ringing falls by 60 dB in about 2.2·Q / (π·f) at the lowest cutoff the modulation reaches.
        let q = if p[param::SLOPE] < 0.5 { dsp::svf_q(p[param::RESONANCE]) } else { 1.0 / (1.0 - dsp::ladder_k(p[param::RESONANCE]) / 4.0) };
        let reach = (p[param::LFO_AMOUNT].abs() / 100.0) * dsp::LFO_OCTAVES + (p[param::ENV_AMOUNT].abs() / 100.0) * dsp::ENV_OCTAVES;
        let low = (p[param::CUTOFF] * (-reach).exp2()).max(20.0);
        ((2.2 * q / (std::f32::consts::PI * low)).min(2.0) * rate) as u32
    }

    fn editor(view: &mut View, kit: &Kit, ui: &mut egui::Ui) {
        use param::*;
        let groups = [
            Group { title: "Filtro", controls: &[Control::Steps(TYPE), Control::Steps(SLOPE), Control::Knob(CUTOFF), Control::Knob(RESONANCE), Control::Knob(DRIVE)], toggles: &[] },
            Group {
                title: "LFO",
                controls: &[Control::Steps(LFO_SHAPE), Control::Synced { time: LFO_RATE, sync: LFO_SYNC, note: LFO_NOTE, follow: None }, Control::Knob(LFO_AMOUNT)],
                toggles: &[(LFO_SYNC, "Sync")],
            },
            Group { title: "Envolvente", controls: &[Control::Knob(ENV_AMOUNT), Control::Knob(ENV_ATTACK), Control::Knob(ENV_RELEASE)], toggles: &[] },
        ];
        let layout = kit.layout(ui, &groups);
        kit.pal.screen(ui.painter(), layout.view);
        response_view(view, kit, ui, layout.view.shrink2(vec2(12.0, 10.0)));
        kit.side(ui, layout.side, MIX, OUTPUT);
        kit.groups(ui, layout.groups, &groups);
    }
}

const TOP_DB: f32 = 24.0;
const BOTTOM_DB: f32 = -42.0;

/// The response curve over the live spectrum (gray in, accent out). The handle is Cutoff
/// (across) and Resonance (up); the wheel changes Resonance. When the LFO or the envelope move
/// the cutoff, the curve follows and a dashed curve stays at the base cutoff.
fn response_view(view: &mut View, kit: &Kit, ui: &mut egui::Ui, rect: Rect) {
    use param::*;
    let pal = kit.pal;
    let rate = kit.shared.sample_rate();
    let p = ui.painter_at(rect.expand(6.0));
    let plot = Rect::from_min_max(rect.min + vec2(24.0, 2.0), rect.max - vec2(0.0, 14.0));
    let y = |db: f32| plot::db_y(plot, db, TOP_DB, BOTTOM_DB);

    plot::freq_grid(&p, plot, &[12.0, 0.0, -12.0, -24.0, -36.0], TOP_DB, BOTTOM_DB, pal.line);
    for db in [12.0, 0.0, -12.0, -24.0, -36.0] {
        p.text(pos2(plot.left() - 4.0, y(db)), Align2::RIGHT_CENTER, format!("{db:.0}"), font(9.5), pal.faint);
    }
    for (f, label) in [(100.0, "100"), (1000.0, "1k"), (10000.0, "10k")] {
        p.text(pos2(plot::freq_x(plot, f), plot.bottom() + 2.0), Align2::CENTER_TOP, label, font(9.5), pal.faint);
    }

    let t = &kit.shared.telemetry;
    view.input.update(&t.input, rate);
    view.output.update(&t.output, rate);
    view.input.draw(&p, plot, rate, -10.0, -100.0, theme::alpha(pal.ink, 0.07));
    view.output.draw(&p, plot, rate, -10.0, -100.0, pal.accent_fill(0.22));

    let kind = Type::from_plain(kit.plain(TYPE));
    let slope = Slope::from_plain(kit.plain(SLOPE));
    let (cutoff, reso) = (kit.plain(CUTOFF), kit.plain(RESONANCE));
    let live = match t.meters[0].get() {
        fc if fc > 0.0 => fc,
        _ => cutoff,
    };
    let curve = |fc: f32| -> Vec<egui::Pos2> {
        let mut x = plot.left();
        let mut out = vec![];
        while x <= plot.right() + 0.5 {
            out.push(pos2(x, y(response_db(kind, slope, reso, fc, plot::x_freq(plot, x), rate))));
            x += 2.0;
        }
        out
    };
    if (live - cutoff).abs() > cutoff * 0.02 {
        p.add(Shape::dashed_line(&curve(cutoff), Stroke::new(1.2_f32, theme::alpha(pal.ink, 0.35)), 4.0, 3.0));
    }
    let main = curve(live);
    plot::fill_under(&p, &main, plot.bottom(), pal.accent_fill(0.07));
    plot::line(&p, main, 2.2, pal.accent);

    // The live cutoff on the curve, and the handle.
    let fx = plot::freq_x(plot, live);
    p.circle_filled(pos2(fx, y(response_db(kind, slope, reso, live, live, rate)).clamp(plot.top(), plot.bottom())), 3.0, pal.ink);
    let handle = pos2(plot::freq_x(plot, cutoff), plot.top() + plot.height() * (0.1 + 0.8 * (1.0 - reso / 100.0)));
    let r = ui.interact(plot, ui.scope_id().with("filter-view"), Sense::click_and_drag());
    let hot = r.hovered() || r.dragged();
    p.circle_filled(handle, if hot { 9.0 } else { 7.0 }, theme::alpha(pal.accent, 0.25));
    p.circle_filled(handle, 6.0, pal.accent);
    p.circle_stroke(handle, 6.0, Stroke::new(1.5_f32, pal.ink));
    let label = format!("{} · Res {:.0} %", PARAMS[CUTOFF].text(kit.shared.params.get(CUTOFF)), reso);
    let lx = handle.x.clamp(plot.left() + 60.0, plot.right() - 60.0);
    p.text(pos2(lx, handle.y - 12.0), Align2::CENTER_BOTTOM, label, bold(11.0), pal.ink);

    kit.drag_xy(ui, &r, Some(CUTOFF), Some(RESONANCE), |pos| {
        let cutoff = PARAMS[CUTOFF].to_normalized(plot::x_freq(plot, pos.x.clamp(plot.left(), plot.right())));
        let reso = 1.0 - (((pos.y - plot.top()) / plot.height()) - 0.1) / 0.8;
        (cutoff, reso)
    });
    kit.wheel(ui, &r, RESONANCE);
    if hot {
        ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
    }
}

mini_plug::export!(MiniFilter);
