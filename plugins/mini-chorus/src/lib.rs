//! mini chorus: a BBD-style chorus (1 to 4 voices), a jet flanger and a vibrato, with each
//! voice's delay over time and the comb filter of the moment.

mod dsp;

use mini_plug::mini_ui::huella::{Effect, Huella, Panel};
use mini_plug::{egui, Info, Kit, ParamDef, Plugin, Preset, Unit};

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
    type View = Huella;

    fn tail(p: &[f32], rate: f32) -> u32 {
        // Feedback repeats until -60 dB at the longest voice delay.
        let fb = (p[param::FEEDBACK].abs() / 100.0 * dsp::FEEDBACK_MAX).max(1e-3);
        let repeats = (-3.0 / fb.log10()).max(1.0);
        let longest = p[param::DELAY] * 1.31 * 0.001;
        ((repeats * longest).min(10.0) * rate) as u32
    }

    fn editor(view: &mut Huella, kit: &Kit, ui: &mut egui::Ui) {
        use param::*;
        let mut values = [0.; PARAMS.len()];
        kit.shared.plain_values(&mut values);
        let hz = dsp::rate_hz(&values, kit.shared.telemetry.tempo.get().max(1.));
        let voices = dsp::voices(&values);
        view.show::<Chorus>(kit,ui,Panel{
            effect:Effect::Chorus{sync:SYNC,hz,voices,shape:kit.plain(LFO_SHAPE) as usize},
            axes:[if kit.on(SYNC){NOTE}else{RATE},DEPTH], quick:[DELAY,VOICES,MIX,OUTPUT],
            icon:include_bytes!("../../../crates/mini-ui/assets/chorus.png"),
            hint:["Spread the voices","Separá las voces"],
            title:["Chorus","Chorus"],
            story:["Voices adds slightly delayed copies of the sound. Depth controls how far each copy drifts in time.","Voces agrega copias del sonido con un pequeño retardo. Profundidad controla cuánto se desplaza cada una en el tiempo."],
        });
    }
}

mini_plug::export!(MiniChorus);
