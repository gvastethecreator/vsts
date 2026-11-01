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

#[derive(Debug)]
pub struct ParamDef {
    /// Key in the saved state. Never change it once released.
    pub key: &'static str,
    pub name: &'static str,
    pub unit: Unit,
    pub kind: Kind,
    /// Plain default value.
    pub default: f32,
}

impl ParamDef {
    /// Every plugin's last parameter. Hosts that own bypass (miniplay's rack) hide it.
    pub const BYPASS: ParamDef = ParamDef { key: "bypass", name: "Bypass", unit: Unit::None, kind: Kind::Toggle, default: 0.0 };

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
            (Unit::Hz, "hz") | (Unit::Ms, "ms") | (Unit::Seconds, "s") | (Unit::Db, "db") | (Unit::Percent, "%") => 1.0,
            _ => return None,
        };
        Some(self.to_normalized(number * scale))
    }
}

/// Normalized values (0..1) in atomics: host, editor and audio thread read and write without locks.
pub struct Params {
    values: Box<[AtomicU32]>,
}

impl Params {
    pub fn new(defs: &[ParamDef]) -> Self {
        Self { values: defs.iter().map(|d| AtomicU32::new(d.default_normalized().to_bits())).collect() }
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
            slot.store(normalized.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mappings_round_trip_and_text_parses_back() {
        let hz = ParamDef { key: "f", name: "F", unit: Unit::Hz, kind: Kind::Log { min: 20.0, max: 20000.0 }, default: 1000.0 };
        assert!((hz.to_plain(0.5) - 632.46).abs() < 0.1);
        assert!((hz.to_plain(hz.to_normalized(6300.0)) - 6300.0).abs() < 0.5);
        assert_eq!(hz.text(hz.to_normalized(6300.0)), "6.30 kHz");
        assert!((hz.to_plain(hz.parse("6.3k").unwrap()) - 6300.0).abs() < 0.5);
        let ms = ParamDef { key: "t", name: "T", unit: Unit::Ms, kind: Kind::Linear { min: 0.0, max: 2000.0 }, default: 0.0 };
        assert_eq!(ms.to_plain(ms.parse("1.2 s").unwrap()), 1200.0);
        assert_eq!(ms.text(ms.to_normalized(1200.0)), "1.20 s");
        assert!(ms.parse("12 kHz").is_none());
        let mode = ParamDef { key: "m", name: "M", unit: Unit::None, kind: Kind::Choice(&["Room", "Hall", "Plate"]), default: 0.0 };
        assert_eq!(mode.to_plain(mode.parse("hall").unwrap()), 1.0);
        assert_eq!(mode.text(1.0), "Plate");
    }
}
