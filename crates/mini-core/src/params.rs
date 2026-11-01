//! Parameter definitions, text, and lock-free normalized storage.

use std::sync::atomic::{AtomicU32, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    None,
    Percent,
    Db,
    Hz,
    Ms,
    Seconds,
    /// Compression ratio ("4.0:1").
    Ratio,
    Degrees,
}

#[derive(Clone, Copy, Debug)]
pub enum Kind {
    Linear { min: f32, max: f32 },
    /// Exponential mapping (for frequencies and times); `min` must be above zero.
    Log { min: f32, max: f32 },
    /// Plain value is the option index.
    Choice(&'static [&'static str]),
    Toggle,
}

#[derive(Clone, Copy, Debug)]
pub struct ParamDef {
    /// Key in the saved state. Never change it once released.
    pub key: &'static str,
    /// The automation name hosts show.
    pub name: &'static str,
    /// The label under a knob ("Depth" for "Mod Depth").
    pub short: &'static str,
    pub unit: Unit,
    pub kind: Kind,
    /// Plain default value.
    pub default: f32,
    /// Drawn from the centre (pan-like values).
    pub bipolar: bool,
    /// Short option labels for segmented buttons ("LP" for "Low-pass").
    pub labels: Option<&'static [&'static str]>,
}

impl ParamDef {
    /// Every plugin's last parameter. Hosts that own bypass (miniplay's rack) hide it.
    pub const BYPASS: ParamDef = ParamDef::toggle("bypass", "Bypass", false);

    pub const fn linear(key: &'static str, name: &'static str, min: f32, max: f32, default: f32, unit: Unit) -> Self {
        Self { key, name, short: name, unit, kind: Kind::Linear { min, max }, default, bipolar: false, labels: None }
    }

    pub const fn log(key: &'static str, name: &'static str, min: f32, max: f32, default: f32, unit: Unit) -> Self {
        Self { key, name, short: name, unit, kind: Kind::Log { min, max }, default, bipolar: false, labels: None }
    }

    pub const fn choice(key: &'static str, name: &'static str, options: &'static [&'static str], default: usize) -> Self {
        Self { key, name, short: name, unit: Unit::None, kind: Kind::Choice(options), default: default as f32, bipolar: false, labels: None }
    }

    pub const fn toggle(key: &'static str, name: &'static str, default: bool) -> Self {
        Self { key, name, short: name, unit: Unit::None, kind: Kind::Toggle, default: default as u8 as f32, bipolar: false, labels: None }
    }

    pub const fn short(mut self, short: &'static str) -> Self {
        self.short = short;
        self
    }

    pub const fn bipolar(mut self) -> Self {
        self.bipolar = true;
        self
    }

    pub const fn labels(mut self, labels: &'static [&'static str]) -> Self {
        self.labels = Some(labels);
        self
    }

    /// Labels for segmented buttons: the short labels, or the option names.
    pub fn step_labels(&self) -> &'static [&'static str] {
        match (self.labels, &self.kind) {
            (Some(labels), _) => labels,
            (None, Kind::Choice(options)) => options,
            _ => &[],
        }
    }

    /// Number of discrete steps minus one (0 for continuous parameters).
    pub fn steps(&self) -> u32 {
        match self.kind {
            Kind::Choice(options) => options.len() as u32 - 1,
            Kind::Toggle => 1,
            _ => 0,
        }
    }

    pub fn range(&self) -> (f32, f32) {
        match self.kind {
            Kind::Linear { min, max } | Kind::Log { min, max } => (min, max),
            Kind::Choice(options) => (0.0, (options.len() - 1) as f32),
            Kind::Toggle => (0.0, 1.0),
        }
    }

    pub fn to_plain(&self, normalized: f32) -> f32 {
        let n = normalized.clamp(0.0, 1.0);
        match self.kind {
            Kind::Linear { min, max } => min + (max - min) * n,
            Kind::Log { min, max } => min * (max / min).powf(n),
            Kind::Choice(_) | Kind::Toggle => (n * self.steps() as f32).round(),
        }
    }

    pub fn to_normalized(&self, plain: f32) -> f32 {
        let n = match self.kind {
            Kind::Linear { min, max } => (plain - min) / (max - min),
            Kind::Log { min, max } => (plain.max(min) / min).ln() / (max / min).ln(),
            Kind::Choice(_) | Kind::Toggle => plain.round() / self.steps() as f32,
        };
        if n.is_nan() { self.default_normalized() } else { n.clamp(0.0, 1.0) }
    }

    pub fn default_normalized(&self) -> f32 {
        self.to_normalized(self.default)
    }

    /// The value as people read it, with its unit ("2.40 s", "6.3 kHz", "Hall", "On").
    pub fn text(&self, normalized: f32) -> String {
        let v = self.to_plain(normalized);
        match self.kind {
            Kind::Choice(options) => return options[v as usize].to_owned(),
            Kind::Toggle => return (if v >= 0.5 { "On" } else { "Off" }).to_owned(),
            _ => {}
        }
        match self.unit {
            Unit::None => format!("{v:.2}"),
            Unit::Percent => format!("{v:.0} %"),
            Unit::Db => format!("{v:.1} dB"),
            Unit::Hz if v >= 10000.0 => format!("{:.1} kHz", v / 1000.0),
            Unit::Hz if v >= 1000.0 => format!("{:.2} kHz", v / 1000.0),
            Unit::Hz if v >= 100.0 => format!("{v:.0} Hz"),
            Unit::Hz => format!("{v:.1} Hz"),
            Unit::Ms if v >= 1000.0 => format!("{:.2} s", v / 1000.0),
            Unit::Ms if v >= 100.0 => format!("{v:.0} ms"),
            Unit::Ms if v >= 10.0 => format!("{v:.1} ms"),
            Unit::Ms => format!("{v:.2} ms"),
            Unit::Seconds if v >= 10.0 => format!("{v:.1} s"),
            Unit::Seconds => format!("{v:.2} s"),
            Unit::Ratio => format!("{v:.1}:1"),
            Unit::Degrees => format!("{v:.0}°"),
        }
    }

    /// Parses typed text into a normalized value. Accepts units and "k" ("6.3k", "250 ms", "1.2 s").
    pub fn parse(&self, text: &str) -> Option<f32> {
        let t = text.trim().to_ascii_lowercase().replace('\u{2212}', "-");
        match self.kind {
            Kind::Choice(options) => {
                let index = options.iter().position(|o| o.eq_ignore_ascii_case(&t)).or_else(|| t.parse::<usize>().ok().filter(|&i| i < options.len()))?;
                return Some(self.to_normalized(index as f32));
            }
            Kind::Toggle => {
                return match t.as_str() {
                    "on" | "1" | "true" => Some(1.0),
                    "off" | "0" | "false" => Some(0.0),
                    _ => None,
                }
            }
            _ => {}
        }
        let end = t.find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-' || c == '+')).unwrap_or(t.len());
        let number: f32 = t[..end].parse().ok()?;
        let suffix = t[end..].trim();
        let scale = match (self.unit, suffix) {
            (_, "") => 1.0,
            (Unit::Hz, "k" | "khz") => 1000.0,
            (Unit::Ms, "s") => 1000.0,
            (Unit::Seconds, "ms") => 0.001,
            (Unit::Hz, "hz") | (Unit::Ms, "ms") | (Unit::Seconds, "s") | (Unit::Db, "db") | (Unit::Percent, "%") | (Unit::Ratio, ":1") | (Unit::Degrees, "°") => 1.0,
            _ => return None,
        };
        Some(self.to_normalized(number * scale))
    }
}

/// Normalized values (0..1) in atomics: host, editor and audio thread read and write without locks.
pub struct Params {
    values: Box<[AtomicU32]>,
    /// Steps per parameter (0 = continuous); stepped values are stored on their steps.
    steps: Box<[u32]>,
}

impl Params {
    pub fn new(defs: &[ParamDef]) -> Self {
        Self { values: defs.iter().map(|d| AtomicU32::new(d.default_normalized().to_bits())).collect(), steps: defs.iter().map(ParamDef::steps).collect() }
    }

    pub fn len(&self) -> usize {
        self.values.len()
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    pub fn get(&self, index: usize) -> f32 {
        self.values.get(index).map_or(0.0, |v| f32::from_bits(v.load(Ordering::Relaxed)))
    }

    pub fn set(&self, index: usize, normalized: f32) {
        if let (Some(slot), false) = (self.values.get(index), normalized.is_nan()) {
            let mut n = normalized.clamp(0.0, 1.0);
            let steps = self.steps[index];
            if steps > 0 {
                n = (n * steps as f32).round() / steps as f32;
            }
            slot.store(n.to_bits(), Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mappings_round_trip_and_text_parses_back() {
        let hz = ParamDef::log("f", "F", 20.0, 20000.0, 1000.0, Unit::Hz);
        assert!((hz.to_plain(0.5) - 632.46).abs() < 0.1);
        assert!((hz.to_plain(hz.to_normalized(6300.0)) - 6300.0).abs() < 0.5);
        assert_eq!(hz.text(hz.to_normalized(6300.0)), "6.30 kHz");
        assert!((hz.to_plain(hz.parse("6.3k").unwrap()) - 6300.0).abs() < 0.5);
        let ms = ParamDef::linear("t", "T", 0.0, 2000.0, 0.0, Unit::Ms);
        assert_eq!(ms.to_plain(ms.parse("1.2 s").unwrap()), 1200.0);
        assert_eq!(ms.text(ms.to_normalized(1200.0)), "1.20 s");
        assert!(ms.parse("12 kHz").is_none());
        let mode = ParamDef::choice("m", "M", &["Room", "Hall", "Plate"], 0);
        assert_eq!(mode.to_plain(mode.parse("hall").unwrap()), 1.0);
        assert_eq!(mode.text(1.0), "Plate");
        let params = Params::new(std::slice::from_ref(&mode));
        params.set(0, 0.3);
        assert_eq!(params.get(0), 0.5, "stepped values sit on their steps");
    }
}

/// Note values for tempo-synced times, in beats (quarter notes).
pub const NOTES: [(&str, f32); 16] = [
    ("1/64", 1.0 / 16.0), ("1/32", 1.0 / 8.0), ("1/16T", 1.0 / 6.0), ("1/16", 0.25), ("1/16D", 0.375), ("1/8T", 1.0 / 3.0),
    ("1/8", 0.5), ("1/8D", 0.75), ("1/4T", 2.0 / 3.0), ("1/4", 1.0), ("1/4D", 1.5), ("1/2", 2.0), ("1/2D", 3.0),
    ("1 bar", 4.0), ("2 bars", 8.0), ("4 bars", 16.0),
];

/// Beats of a note name from [`NOTES`] (a quarter note when unknown).
pub fn note_beats(name: &str) -> f32 {
    NOTES.iter().find(|(n, _)| *n == name).map_or(1.0, |(_, b)| *b)
}

/// The note a choice parameter currently selects, in beats.
pub fn choice_beats(def: &ParamDef, plain: f32) -> f32 {
    match def.kind {
        Kind::Choice(options) => note_beats(options[(plain as usize).min(options.len() - 1)]),
        _ => 1.0,
    }
}
