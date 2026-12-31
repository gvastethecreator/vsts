//! mini filter: an analog-style multimode filter (state-variable at 12 dB/oct, transistor ladder
//! at 24 and 48 dB/oct) with Drive, an LFO and an envelope follower, over a live spectrum.

mod dsp;

use mini_plug::mini_ui::huella::{Effect, Huella, Lens, Panel};
use mini_plug::{egui, Info, Kit, ParamDef, Plugin, Preset, Unit};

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
    type View = Huella;

    fn tail(p: &[f32], rate: f32) -> u32 {
        // The bilinear transform slows settling near both DC and Nyquist.
        let base = p[param::CUTOFF].min(dsp::max_cutoff(rate));
        let reach = ((p[param::LFO_AMOUNT].abs() * dsp::LFO_OCTAVES + p[param::ENV_AMOUNT].abs() * dsp::ENV_OCTAVES) / 100.0).exp2();
        let low = (base / reach).max(dsp::MIN_CUTOFF);
        let high = (base * reach).min(dsp::max_cutoff(rate));
        let slow = (std::f32::consts::TAU * low.min(rate * 0.5 - high) / rate).sin();
        let db60 = 3.0 * std::f32::consts::LN_10;
        let settling = match Slope::from_plain(p[param::SLOPE]) {
            Slope::Db12 => db60 * 2.0 * dsp::svf_q(p[param::RESONANCE]),
            Slope::Db24 | Slope::Db48 => {
                // Slowest pole of (1 + s)^4 + k. Allow 24 time constants for up to eight
                // coincident poles when resonance is off.
                let damping = 1.0 - (dsp::ladder_k(p[param::RESONANCE]) * 0.25).sqrt().sqrt();
                (db60 / damping).max(24.0)
            }
        };
        (settling / slow).ceil() as u32
    }

    fn editor(view: &mut Huella, kit: &Kit, ui: &mut egui::Ui) {
        use param::*;
        let kind = Type::from_plain(kit.plain(TYPE));
        let slope = Slope::from_plain(kit.plain(SLOPE));
        let fc = kit.shared.telemetry.meters[0].get();
        let (set, rate) = (kit.plain(CUTOFF), kit.shared.sample_rate());
        let (lfo, env) = (kit.plain(LFO_AMOUNT) / 100. * dsp::LFO_OCTAVES, kit.plain(ENV_AMOUNT) / 100. * dsp::ENV_OCTAVES);
        let moving = fc > 0. && (lfo != 0. || env != 0.);
        let cutoff = if moving { fc } else { set };
        let respond = |cutoff: f32| {
            std::array::from_fn(|i| {
                response_db(kind, slope, kit.plain(RESONANCE), cutoff, mini_plug::mini_ui::huella::frequency(i), rate)
            })
        };
        let reach = |octaves: f32| (set * octaves.exp2()).clamp(20., dsp::max_cutoff(rate).min(20000.));
        let sweep = [reach(env.min(0.) - lfo.abs()), reach(env.max(0.) + lfo.abs())];
        view.show::<Filter>(
            kit,
            ui,
            Panel {
                effect: Effect::Filter {
                    curve: respond(cutoff),
                    base: moving.then(|| respond(set)),
                    cutoff,
                    sweep,
                    kind: TYPE,
                    sync: LFO_SYNC,
                },
                lens: Lens::None,
                axes: [CUTOFF, RESONANCE],
                quick: [DRIVE, ENV_AMOUNT, MIX, OUTPUT],
                icon: include_bytes!("../../../crates/mini-ui/assets/filter.png"),
                hint: ["Sweep the sound", "Barré el sonido"],
                title: ["Resonant filter", "Filtro resonante"],
                story: [
                    "Cutoff moves the edge of the filter. Resonance brings out the frequencies right at that edge.",
                    "Corte mueve el límite del filtro. Resonancia realza las frecuencias cerca de ese límite.",
                ],
            },
        );
    }
}

mini_plug::export!(MiniFilter);
