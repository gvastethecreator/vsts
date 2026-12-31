//! mini reverb: a dense, smooth algorithmic hall with a live view of its decay and stereo field.

mod dsp;

use mini_plug::mini_ui::huella::{Effect, Huella, Lens, Panel};
use mini_plug::{egui, Info, Kit, ParamDef, Plugin, Preset, Unit};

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
    type View = Huella;

    fn tail(p: &[f32], rate: f32) -> u32 {
        if p[param::FREEZE] >= 0.5 {
            return u32::MAX;
        }
        // Tail queries have no tempo. Allow the longest selected pre-delay, -90 dB and diffusion.
        let pre = dsp::predelay_ms(p, dsp::MIN_SYNC_BPM) / 1000.0;
        ((pre + p[param::DECAY] * 1.5 + 0.1) * rate).ceil() as u32
    }

    fn editor(view: &mut Huella, kit: &Kit, ui: &mut egui::Ui) {
        use param::*;
        let mut values = [0.; PARAMS.len()];
        kit.shared.plain_values(&mut values);
        let predelay = dsp::predelay_ms(&values, kit.tempo()) * 0.001;
        view.show::<Reverb>(
            kit,
            ui,
            Panel {
                effect: Effect::Reverb { sync: PREDELAY_SYNC, freeze: FREEZE },
                // The measurement hears only the wet path at unity.
                lens: Lens::Space { width: WIDTH, freeze: FREEZE, predelay, fixed: &[(MIX, 100.), (OUTPUT, 0.), (DUCKING, 0.)] },
                axes: [DECAY, SIZE],
                quick: [if kit.on(PREDELAY_SYNC) { PREDELAY_NOTE } else { PREDELAY }, DAMPING, MIX, OUTPUT],
                icon: include_bytes!("../../../crates/mini-ui/assets/reverb.png"),
                hint: ["Stretch the tail", "Estirá la cola"],
                title: ["Reverb", "Reverb"],
                story: [
                    "Size sets the scale of the room. Decay controls how long the sound lingers after the last note.",
                    "Tamaño define las dimensiones de la sala. Caída controla cuánto dura el sonido después de la última nota.",
                ],
            },
        );
    }
}

mini_plug::export!(MiniReverb);
