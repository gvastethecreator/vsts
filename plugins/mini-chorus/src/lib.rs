//! mini chorus: a BBD-style chorus (1 to 4 voices), a jet flanger and a vibrato, with each
//! voice's delay over time and the comb filter of the moment.

mod dsp;

use mini_plug::mini_ui::huella::{Effect, Huella, Lens, Panel};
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

/// One side of the effect at this moment, for the comb view.
#[derive(Clone, Copy)]
struct Side {
    voices: usize,
    phases: [f32; MAX_VOICES],
    delays: [f32; MAX_VOICES],
    gains: [f32; MAX_VOICES],
    feedback: f32,
    mix: f32,
    /// Prewarped High Cut.
    cut: f32,
    rate: f32,
}

impl Side {
    /// Side 0 is L, 1 is R. `live` holds the delays of this instant in ms, 0 before any audio.
    fn new(values: &[f32], rate: f32, side: usize, live: [f32; MAX_VOICES]) -> Self {
        use param::*;
        let voices = dsp::voices(values);
        let mode = Mode::from_plain(values[MODE]);
        let delay = mode.delay_ms(values[DELAY]);
        let (depth, spread) = (values[DEPTH] / 100., values[SPREAD] / 100.);
        let stereo = side as f32 * values[STEREO_PHASE] / 360.;
        let phases = std::array::from_fn(|v| {
            let offset = if mode == Mode::Vibrato { 0. } else { v as f32 / voices as f32 };
            offset + stereo
        });
        Self {
            voices,
            phases,
            delays: std::array::from_fn(|v| {
                if live[v] > 0. {
                    live[v]
                } else {
                    let lfo = dsp::initial_lfo(values[LFO_SHAPE] as usize, phases[v]);
                    voice_delay(delay, depth, spread, v, lfo)
                }
            }),
            gains: std::array::from_fn(|v| {
                let pan = dsp::PANS[voices - 1][v] * spread * if side == 0 { -1. } else { 1. };
                (1. + pan).min(1.) / (voices as f32).sqrt()
            }),
            feedback: values[FEEDBACK] / 100. * dsp::FEEDBACK_MAX,
            mix: values[MIX] / 100.,
            cut: (std::f32::consts::PI * (values[HIGH_CUT] / rate).min(0.49)).tan(),
            rate,
        }
    }

    /// Response in dB: the panned voices, the loop through voice 1, High Cut and Mix.
    fn db(&self, freq: f32) -> f32 {
        use std::f32::consts::{PI, TAU};
        let mul = |a: (f32, f32), b: (f32, f32)| (a.0 * b.0 - a.1 * b.1, a.0 * b.1 + a.1 * b.0);
        let turn = |ms: f32| ((TAU * freq * 0.001 * ms).cos(), -(TAU * freq * 0.001 * ms).sin());
        let o = (PI * (freq / self.rate).min(0.49)).tan() / self.cut;
        let low = (1. / (1. + o * o), -o / (1. + o * o));
        let voices = (0..self.voices).fold((0., 0.), |sum: (f32, f32), v| {
            let (re, im) = turn(self.delays[v]);
            (sum.0 + self.gains[v] * re, sum.1 + self.gains[v] * im)
        });
        let back = mul(low, turn(self.delays[0]));
        let (dr, di) = (1. - self.feedback * back.0, -self.feedback * back.1);
        let size = dr * dr + di * di;
        let wet = mul(mul(mul(low, low), voices), (dr / size, -di / size));
        let (re, im) = (1. - self.mix + self.mix * wet.0, self.mix * wet.1);
        10. * (re * re + im * im).max(1e-9).log10()
    }
}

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
        let hz = dsp::rate_hz(&values, kit.tempo());
        let voices = dsp::voices(&values);
        let rate = kit.shared.sample_rate();
        let sides: [Side; 2] = std::array::from_fn(|side| {
            Side::new(&values, rate, side, std::array::from_fn(|v| kit.shared.telemetry.meters[side * 4 + v].get()))
        });
        let mode = Mode::from_plain(values[MODE]);
        let delay = mode.delay_ms(values[DELAY]);
        let centers_ms = std::array::from_fn(|v| voice_delay(delay, 0., values[SPREAD] / 100., v, 1.));
        view.show::<Chorus>(kit,ui,Panel{
            effect: Effect::Chorus {
                sync: SYNC,
                hz,
                voices,
                shape: values[LFO_SHAPE] as usize,
                centers_ms,
                sweep: dsp::SWEEP * (values[DEPTH] / 100.),
                phases: sides.map(|s| s.phases),
            },
            lens:Lens::Comb{response:Box::new(move |side:usize,freq:f32| sides[side].db(freq))},
            axes:[if kit.on(SYNC){NOTE}else{RATE},DEPTH], quick:[DELAY,VOICES,MIX,OUTPUT],
            icon:include_bytes!("../../../crates/mini-ui/assets/chorus.png"),
            hint: match mode {
                Mode::Chorus => ["Spread the voices", "Separá las voces"],
                Mode::Flanger => ["Flanger", "Flanger"],
                Mode::Vibrato => ["Vibrato", "Vibrato"],
            },
            title:["Chorus","Chorus"],
            story:["Voices adds slightly delayed copies of the sound. Depth controls how far each copy drifts in time.","Voces agrega copias del sonido con un pequeño retardo. Profundidad controla cuánto se desplaza cada una en el tiempo."],
        });
    }
}

mini_plug::export!(MiniChorus);

#[cfg(test)]
mod tests {
    use super::*;
    use mini_plug::mini_core::{Ctx, Dsp, Telemetry};

    /// The comb view repeats the pans and filters of the processor. They must not drift apart.
    #[test]
    fn comb_view_matches_the_processor() {
        let rate = 48000.0;
        let mut p: Vec<f32> = PARAMS.iter().map(|d| d.default).collect();
        for (i, v) in [(param::VOICES, 3.0), (param::DEPTH, 0.0), (param::FEEDBACK, 50.0), (param::HIGH_CUT, 6000.0)] {
            p[i] = v;
        }
        // Compare the idle view to the impulse response, including a compressed Flanger delay.
        for (mode, delay, expected) in [(0.0, 2.0, 2.0), (1.0, 7.0, 3.4)] {
            p[param::MODE] = mode;
            p[param::DELAY] = delay;
            let mut out = [vec![0.0f32; 16384], vec![0.0f32; 16384]];
            out[0][0] = 1.0;
            out[1][0] = 1.0;
            let telemetry = Telemetry::default();
            let [left, right] = &mut out;
            Chorus::new(rate).process(&p, left, right, &Ctx { tempo: 120.0, telemetry: &telemetry, audition: 0, latency: 0 });
            for (side, audio) in out.iter().enumerate() {
                let view = Side::new(&p, rate, side, [0.0; MAX_VOICES]);
                assert!((view.delays[0] - expected).abs() < 1e-5);
                let live = std::array::from_fn(|v| telemetry.meters[side * MAX_VOICES + v].get());
                assert_eq!(Side::new(&p, rate, side, live).delays, live);
                for freq in [130.0f32, 410.0, 730.0, 1290.0, 2510.0] {
                    let (mut re, mut im) = (0.0f64, 0.0f64);
                    for (i, &x) in audio.iter().enumerate() {
                        let a = std::f64::consts::TAU * f64::from(freq) * i as f64 / f64::from(rate);
                        re += f64::from(x) * a.cos();
                        im -= f64::from(x) * a.sin();
                    }
                    let measured = 10.0 * (re * re + im * im).log10();
                    assert!((measured - f64::from(view.db(freq))).abs() < 0.5, "mode {mode}, side {side}, {freq} Hz: {measured} dB");
                }
            }
        }

        // Vibrato starts every voice on one triangle per side. The first sample advances
        // the phase by one step from the idle view, less than 0.001 ms at this rate.
        p[param::MODE] = 2.0;
        p[param::DEPTH] = 50.0;
        p[param::LFO_SHAPE] = 1.0;
        let telemetry = Telemetry::default();
        let ctx = Ctx { tempo: 120.0, telemetry: &telemetry, audition: 0, latency: 0 };
        Chorus::new(rate).process(&p, &mut [0.0], &mut [0.0], &ctx);
        for side in 0..2 {
            let view = Side::new(&p, rate, side, [0.0; MAX_VOICES]);
            for v in 0..view.voices {
                let first = telemetry.meters[side * MAX_VOICES + v].get();
                assert!((view.delays[v] - first).abs() < 0.001, "side {side}, voice {v}");
            }
        }
    }
}
