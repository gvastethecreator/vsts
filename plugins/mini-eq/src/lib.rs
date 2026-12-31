//! mini EQ: six analog-matched parametric bands over a live spectrum, with Scale as one macro
//! for the whole curve.

mod dsp;

use mini_plug::mini_ui::huella::{Effect, Huella, Lens, Panel};
use mini_plug::{egui, Info, Kit, ParamDef, Plugin, Preset, Unit};

pub use dsp::{analog_db, design, Band, BandType, Biquad, Eq, BANDS};

pub mod param {
    /// Field offsets inside a band; band `b` (0-based) starts at `b * 6`.
    pub const ON: usize = 0;
    pub const TYPE: usize = 1;
    pub const FREQ: usize = 2;
    pub const GAIN: usize = 3;
    pub const Q: usize = 4;
    pub const SLOPE: usize = 5;
    pub const SCALE: usize = 36;
    pub const MIX: usize = 37;
    pub const OUTPUT: usize = 38;
}

const TYPES: &[&str] = &["Low Cut", "Low Shelf", "Bell", "Notch", "High Shelf", "High Cut"];
const TYPE_LABELS: &[&str] = &["LC", "LS", "Bell", "Notch", "HS", "HC"];
const SLOPES: &[&str] = &["12 dB/oct", "24 dB/oct", "48 dB/oct"];
const SLOPE_LABELS: &[&str] = &["12", "24", "48"];

macro_rules! band {
    ($n:literal, $kind:expr, $freq:expr, $q:expr, $on:expr) => {
        [
            ParamDef::toggle(concat!("b", $n, "_on"), concat!("Band ", $n, " On"), $on).short("On"),
            ParamDef::choice(concat!("b", $n, "_type"), concat!("Band ", $n, " Type"), TYPES, $kind).labels(TYPE_LABELS).short("Type"),
            ParamDef::log(concat!("b", $n, "_freq"), concat!("Band ", $n, " Freq"), 20.0, 20000.0, $freq, Unit::Hz).short("Freq"),
            ParamDef::linear(concat!("b", $n, "_gain"), concat!("Band ", $n, " Gain"), -24.0, 24.0, 0.0, Unit::Db).short("Gain").bipolar(),
            ParamDef::log(concat!("b", $n, "_q"), concat!("Band ", $n, " Q"), 0.1, 18.0, $q, Unit::None).short("Q"),
            ParamDef::choice(concat!("b", $n, "_slope"), concat!("Band ", $n, " Slope"), SLOPES, 1).labels(SLOPE_LABELS).short("Slope"),
        ]
    };
}

const BAND_DEFS: [[ParamDef; 6]; BANDS] = [
    band!(1, 0, 30.0, 0.71, false),
    band!(2, 1, 100.0, 0.71, true),
    band!(3, 2, 400.0, 1.0, true),
    band!(4, 2, 2500.0, 1.0, true),
    band!(5, 4, 8000.0, 0.71, true),
    band!(6, 5, 18000.0, 0.71, false),
];

pub static PARAMS: [ParamDef; 40] = {
    let mut out = [ParamDef::BYPASS; 40];
    let mut i = 0;
    while i < 36 {
        out[i] = BAND_DEFS[i / 6][i % 6];
        i += 1;
    }
    out[param::SCALE] = ParamDef::linear("scale", "Scale", 0.0, 200.0, 100.0, Unit::Percent);
    out[param::MIX] = ParamDef::linear("mix", "Mix", 0.0, 100.0, 100.0, Unit::Percent);
    out[param::OUTPUT] = ParamDef::linear("output", "Output", -24.0, 12.0, 0.0, Unit::Db).bipolar();
    out
};

static PRESETS: [Preset; 5] = [
    Preset { name: "Flat", values: &[] },
    Preset { name: "Warmth", values: &[("b2_gain", 2.5), ("b2_freq", 120.0), ("b5_gain", -1.5), ("b5_freq", 10000.0)] },
    Preset { name: "Air & presence", values: &[("b4_gain", 2.0), ("b4_freq", 3000.0), ("b4_q", 0.8), ("b5_gain", 3.5), ("b5_freq", 12000.0), ("b1_on", 1.0), ("b1_freq", 35.0)] },
    Preset { name: "Mud cut", values: &[("b1_on", 1.0), ("b1_freq", 40.0), ("b3_gain", -4.0), ("b3_freq", 300.0), ("b3_q", 1.4)] },
    Preset { name: "Loudness smile", values: &[("b2_gain", 4.0), ("b2_freq", 80.0), ("b3_gain", -2.0), ("b3_freq", 1000.0), ("b3_q", 0.7), ("b4_gain", 0.0), ("b5_gain", 4.0), ("b5_freq", 10000.0)] },
];

pub struct MiniEq;

impl Plugin for MiniEq {
    const INFO: Info = Info {
        name: c"mini EQ",
        clap_id: c"dev.gvaste.mini.eq",
        vst3_id: *b"GvasteMiniEq0001",
        description: c"Six-band analog-matched parametric EQ",
        clap_features: &[c"audio-effect", c"equalizer", c"stereo"],
        vst3_category: "Fx|EQ",
        short_name: "EQ",
        accent: (0x5fd16f, 0x228a36),
    };
    const PARAMS: &'static [ParamDef] = &PARAMS;
    const PRESETS: &'static [Preset] = &PRESETS;
    const CARD: &'static [&'static str] = &["b2_gain", "b3_gain", "b4_gain", "b5_gain", "scale", "output"];
    type Dsp = Eq;
    type View = Huella;

    fn editor(view: &mut Huella, kit: &Kit, ui: &mut egui::Ui) {
        use param::*;
        let base = view.band() * 6;
        let mut values = [0.; PARAMS.len()];
        kit.shared.plain_values(&mut values);
        let rate = kit.shared.sample_rate();
        let bands: [Band; BANDS] = std::array::from_fn(|i| Band::from_params(&values, i));
        let gains = std::array::from_fn(|i| bands[i].gain);
        let enabled = std::array::from_fn(|i| bands[i].on);
        let movable = std::array::from_fn(|i| bands[i].kind.has_gain());
        let coeffs = bands.each_ref().map(|b| {
            let mut c = [Biquad::default(); 4];
            (design(b, rate, &mut c), c)
        });
        let curve = std::array::from_fn(|i| {
            let freq = mini_plug::mini_ui::huella::frequency(i);
            coeffs
                .iter()
                .enumerate()
                .filter(|(j, _)| enabled[*j])
                .map(|(_, (n, c))| c[..*n].iter().map(|s| s.db(freq, rate)).sum::<f32>())
                .sum()
        });
        let (sections, own) = &coeffs[view.band()];
        let band = std::array::from_fn(|i| {
            let freq = mini_plug::mini_ui::huella::frequency(i);
            own[..*sections].iter().map(|s| s.db(freq, rate)).sum()
        });
        // Cuts and notches ignore Gain. Offer the control that shapes them.
        let kind = bands[view.band()].kind;
        let second = if kind.has_gain() {
            GAIN
        } else if kind.is_cut() {
            SLOPE
        } else {
            TYPE
        };
        view.show::<Eq>(
            kit,
            ui,
            Panel {
                effect: Effect::Equalizer { curve, band, gains, enabled, movable },
                lens: Lens::None,
                axes: [base + FREQ, base + second],
                quick: [base + Q, SCALE, MIX, OUTPUT],
                icon: include_bytes!("../../../crates/mini-ui/assets/eq.png"),
                hint: ["Band", "Banda"],
                title: ["Six-band equalizer", "Ecualizador de seis bandas"],
                story: [
                    "Each pipe follows a band. Choose one and change its gain to bring that range forward or push it back.",
                    "Cada tubo sigue una banda. Elegí una y mové la ganancia para destacar o atenuar ese rango.",
                ],
            },
        );
    }
}

mini_plug::export!(MiniEq);
