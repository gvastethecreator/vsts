//! mini compressor: a clean feed-forward compressor that covers VCA bus "glue" and fast FET-style
//! punch, with its transfer curve, a level history and a gain-reduction meter.

mod dsp;

use mini_plug::mini_ui::huella::{Effect, Huella, Lens, Panel};
use mini_plug::{egui, Info, Kit, ParamDef, Plugin, Preset, Unit};

pub use dsp::{curve, Compressor};

pub mod param {
    pub const THRESHOLD: usize = 0;
    pub const RATIO: usize = 1;
    pub const KNEE: usize = 2;
    pub const ATTACK: usize = 3;
    pub const RELEASE: usize = 4;
    pub const AUTO_RELEASE: usize = 5;
    pub const MAKEUP: usize = 6;
    pub const AUTO_MAKEUP: usize = 7;
    pub const DETECTION: usize = 8;
    pub const LOOKAHEAD: usize = 9;
    pub const SC_HIGH_PASS: usize = 10;
    pub const STEREO_LINK: usize = 11;
    pub const MIX: usize = 12;
    pub const OUTPUT: usize = 13;
}

pub static PARAMS: [ParamDef; 15] = [
    ParamDef::linear("threshold", "Threshold", -60.0, 0.0, -18.0, Unit::Db),
    ParamDef::log("ratio", "Ratio", 1.0, 20.0, 4.0, Unit::Ratio),
    ParamDef::linear("knee", "Knee", 0.0, 24.0, 6.0, Unit::Db),
    ParamDef::log("attack", "Attack", 0.05, 200.0, 10.0, Unit::Ms),
    ParamDef::log("release", "Release", 5.0, 2000.0, 120.0, Unit::Ms),
    ParamDef::toggle("auto_release", "Auto Release", false).short("Auto"),
    ParamDef::linear("makeup", "Makeup", -12.0, 24.0, 0.0, Unit::Db),
    ParamDef::toggle("auto_makeup", "Auto Makeup", false).short("Auto"),
    ParamDef::choice("detection", "Detection", &["Peak", "RMS"], 0),
    ParamDef::linear("lookahead", "Lookahead", 0.0, 10.0, 0.0, Unit::Ms),
    ParamDef::log("sc_high_pass", "SC High-pass", 20.0, 500.0, 20.0, Unit::Hz).short("SC HPF"),
    ParamDef::linear("stereo_link", "Stereo Link", 0.0, 100.0, 100.0, Unit::Percent).short("Link"),
    ParamDef::linear("mix", "Mix", 0.0, 100.0, 100.0, Unit::Percent),
    ParamDef::linear("output", "Output", -24.0, 12.0, 0.0, Unit::Db).bipolar(),
    ParamDef::BYPASS,
];

static PRESETS: [Preset; 5] = [
    Preset { name: "Gentle glue", values: &[("threshold", -20.0), ("ratio", 2.0), ("knee", 12.0), ("attack", 30.0), ("auto_release", 1.0), ("auto_makeup", 1.0)] },
    Preset { name: "Vocal level", values: &[("threshold", -24.0), ("ratio", 4.0), ("knee", 6.0), ("attack", 5.0), ("release", 80.0), ("makeup", 6.0)] },
    Preset { name: "Drum punch", values: &[("threshold", -18.0), ("ratio", 6.0), ("knee", 3.0), ("attack", 25.0), ("release", 60.0), ("makeup", 4.0)] },
    Preset { name: "Limiter-ish", values: &[("threshold", -6.0), ("ratio", 20.0), ("knee", 0.0), ("attack", 0.1), ("release", 50.0), ("lookahead", 5.0)] },
    Preset { name: "Parallel smash", values: &[("threshold", -40.0), ("ratio", 10.0), ("knee", 0.0), ("attack", 1.0), ("release", 100.0), ("makeup", 12.0), ("mix", 35.0)] },
];

pub struct MiniCompressor;

impl Plugin for MiniCompressor {
    const INFO: Info = Info {
        name: c"mini compressor",
        clap_id: c"dev.gvaste.mini.compressor",
        vst3_id: *b"GvasteMiniComp01",
        description: c"Clean feed-forward compressor for glue and punch",
        clap_features: &[c"audio-effect", c"compressor", c"stereo"],
        vst3_category: "Fx|Dynamics",
        short_name: "compressor",
        accent: (0xf2685a, 0xc9402f),
    };
    const PARAMS: &'static [ParamDef] = &PARAMS;
    const PRESETS: &'static [Preset] = &PRESETS;
    const CARD: &'static [&'static str] = &["threshold", "ratio", "attack", "release", "makeup", "mix"];
    type Dsp = Compressor;
    type View = Huella;

    const LATENCY_PARAM: Option<usize> = Some(param::LOOKAHEAD);

    fn latency(params: &[f32], rate: f32) -> u32 {
        dsp::lookahead_samples(params, rate) as u32
    }

    fn editor(view: &mut Huella, kit: &Kit, ui: &mut egui::Ui) {
        use param::*;
        let mut values = [0.; PARAMS.len()];
        kit.shared.plain_values(&mut values);
        let (makeup, mix, knee) = (dsp::makeup_db(&values), values[MIX] / 100., values[KNEE]);
        // The static curve as it leaves the effect: makeup on the compressed part, then Mix.
        let transfer = std::array::from_fn(|i| {
            let x = i as f32 * 0.5 - 60.;
            let gain = curve(x, values[THRESHOLD], values[RATIO], knee) - x + makeup;
            x + 20. * (1. - mix + mix * 10f32.powf(gain / 20.)).log10()
        });
        view.show::<Compressor>(kit,ui,Panel{
            effect:Effect::Compressor,
            lens:Lens::Transfer{curve:transfer,knee},
            axes:[THRESHOLD,RATIO], quick:[ATTACK,RELEASE,MIX,OUTPUT],
            icon:include_bytes!("../../../crates/mini-ui/assets/compressor.png"),
            hint:["Press down the peaks","Bajá los picos"],
            title:["Compressor","Compresor"],
            story:["Threshold sets where compression starts. A higher ratio turns loud peaks down more. The press follows that reduction.","El umbral marca dónde empieza la compresión. Cuanto mayor es la relación, más baja la prensa cuando suenan los picos."],
        });
    }
}

mini_plug::export!(MiniCompressor);
