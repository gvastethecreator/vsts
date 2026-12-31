//! mini saturation: tape, tube, soft and hard clip, and a wavefolder, oversampled, with the
//! transfer curve, one cycle in and out, and the harmonics it makes.

mod dsp;

use mini_plug::mini_ui::huella::{Effect, Huella, Lens, Panel};
use mini_plug::{egui, Info, Kit, ParamDef, Plugin, Preset, Unit};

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
    type View = Huella;

    fn latency(_params: &[f32], _rate: f32) -> u32 {
        dsp::latency_samples()
    }

    fn editor(view: &mut Huella, kit: &Kit, ui: &mut egui::Ui) {
        use param::*;
        let shape = Shape::from_plain(kit.plain(SHAPE));
        let (drive, bias) = (kit.plain(DRIVE), kit.plain(BIAS));
        let gain = if kit.on(AUTO_GAIN) { auto_gain(shape, drive, bias) } else { 1. };
        let curve = std::array::from_fn(|i| transfer(shape, drive, bias, i as f32 / 128. - 1.) * gain);
        view.show::<Saturation>(kit,ui,Panel{
            effect:Effect::Saturation{curve},
            lens:Lens::Harmonics{fixed:&[(OUTPUT,0.)]},
            axes:[DRIVE,BIAS], quick:[TONE,LOW_CUT,MIX,OUTPUT],
            icon:include_bytes!("../../../crates/mini-ui/assets/saturation.png"),
            hint:["Bend the wave","Doblá la onda"],
            title:["Saturation","Saturación"],
            story:["Drive pushes the signal into distortion. Bias makes the two halves of the wave bend differently. The toaster follows that change.","Impulso empuja la señal hacia la distorsión. Asimetría dobla cada mitad de la onda de forma distinta. La tostadora sigue ese cambio."],
        });
    }
}

mini_plug::export!(MiniSaturation);
