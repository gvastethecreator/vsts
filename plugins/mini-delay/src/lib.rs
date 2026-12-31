//! mini delay: a stereo delay that goes from clean digital ping-pong to dark, dirty tape echo,
//! with a live view of the echoes over time.

mod dsp;

use mini_plug::{egui,Info,Kit,ParamDef,Plugin,Preset,Unit};
use mini_plug::mini_ui::huella::{Huella,Effect,Lens,Panel};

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
    type View = Huella;

    fn tail(p: &[f32], rate: f32) -> u32 {
        let fb = p[param::FEEDBACK] / 100.0;
        if fb >= 0.995 {
            return u32::MAX;
        }
        // The host can ask before transport starts. Bound the selected notes at the slowest tempo.
        let (l, r) = dsp::times_ms(p, dsp::MIN_SYNC_BPM);
        let wobble = dsp::MAX_WOBBLE_MS * p[param::MODULATION] / 100.0;
        // Two high-pass and two low-pass poles. Their peak gain is at the geometric
        // mean of the prewarped cutoffs, so even the strongest repeat loses some level.
        let warp = |i: usize| (std::f32::consts::PI * (p[i] / rate).min(0.49)).tan();
        let gain = fb / (1.0 + warp(param::LOW_CUT) / warp(param::HIGH_CUT)).powi(2);
        let repeats = if gain > 0.0 { (-4.5 / gain.log10()).floor() } else { 0.0 };
        // Include the first echo and allow the 20 Hz high-pass pair to settle after the last.
        (((repeats + 1.0) * (l.max(r) + wobble) * 0.001 + 0.11) * rate).ceil() as u32
    }

    fn editor(view: &mut Huella, kit: &Kit, ui: &mut egui::Ui) {
        use param::*;
        let mut params = [0.; PARAMS.len()];
        kit.shared.plain_values(&mut params);
        let (l, r) = dsp::times_ms(&params, kit.tempo());
        let (left, right) = if kit.on(SYNC) { (NOTE_L, NOTE_R) } else { (TIME_L, TIME_R) };
        view.show::<Delay>(
            kit,
            ui,
            Panel {
                effect: Effect::Delay { ms: [l, r], link: LINK, sync: SYNC, right, mode: kit.plain(MODE) as usize },
                lens: Lens::None,
                axes: [left, FEEDBACK],
                quick: [HIGH_CUT, WIDTH, MIX, OUTPUT],
                icon: include_bytes!("../../../crates/mini-ui/assets/delay.png"),
                hint: ["Drag an echo", "Arrastrá un eco"],
                title: ["Stereo delay", "Delay estéreo"],
                story: [
                    "Time sets the gap between echoes. Turn up Feedback to hear more repeats before the sound fades.",
                    "Tiempo separa los ecos. Subí el retorno para escuchar más repeticiones antes de que se apaguen.",
                ],
            },
        );
    }
}

mini_plug::export!(MiniDelay);
