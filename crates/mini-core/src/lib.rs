//! What every mini plugin shares outside the plugin formats and the editor: parameter
//! definitions and lock-free storage, the saved state, the audio-to-editor telemetry, and the
//! block engine that runs a plugin's DSP with bypass.

mod engine;
mod params;
mod telemetry;

pub use engine::{Dsp, Engine};
pub use params::{Kind, ParamDef, Params, Unit};
pub use telemetry::{AtomicF32, Ring, Telemetry, RING};

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// State shared by the host thread, the editor and the audio thread.
pub struct Shared {
    pub defs: &'static [ParamDef],
    pub params: Params,
    pub telemetry: Telemetry,
    /// Set while an editor is open; the audio thread only feeds telemetry then.
    pub editor_open: AtomicBool,
    pub light: AtomicBool,
    sample_rate: AtomicU32,
}

impl Shared {
    pub fn new(defs: &'static [ParamDef]) -> Self {
        assert_eq!(defs.last().map(|d| d.key), Some("bypass"), "the last parameter must be bypass");
        Self {
            defs,
            params: Params::new(defs),
            telemetry: Telemetry::default(),
            editor_open: AtomicBool::new(false),
            light: AtomicBool::new(false),
            sample_rate: AtomicU32::new(48000f32.to_bits()),
        }
    }

    pub fn sample_rate(&self) -> f32 {
        f32::from_bits(self.sample_rate.load(Ordering::Relaxed))
    }

    pub fn set_sample_rate(&self, rate: f32) {
        self.sample_rate.store(rate.to_bits(), Ordering::Relaxed);
    }

    pub fn bypass_index(&self) -> usize {
        self.defs.len() - 1
    }

    /// Every parameter's plain value, in definition order.
    pub fn plain_values(&self, out: &mut [f32]) {
        for (i, (out, def)) in out.iter_mut().zip(self.defs).enumerate() {
            *out = def.to_plain(self.params.get(i));
        }
    }

    /// The saved state: a header, one `key=plain value` line per parameter, then the theme.
    pub fn save_state(&self) -> String {
        let mut out = String::from("mini 1\n");
        for (i, def) in self.defs.iter().enumerate() {
            out.push_str(&format!("{}={}\n", def.key, def.to_plain(self.params.get(i))));
        }
        out.push_str(if self.light.load(Ordering::Relaxed) { "theme=light\n" } else { "theme=dark\n" });
        out
    }

    /// Applies a saved state. Unknown or bad lines are skipped; missing keys keep their value.
    pub fn load_state(&self, text: &str) {
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else { continue };
            if key == "theme" {
                self.light.store(value.trim() == "light", Ordering::Relaxed);
                continue;
            }
            let Some(i) = self.defs.iter().position(|d| d.key == key) else { continue };
            let Ok(plain) = value.trim().parse::<f32>() else { continue };
            if plain.is_finite() {
                self.params.set(i, self.defs[i].to_normalized(plain));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static DEFS: [ParamDef; 4] = [
        ParamDef { key: "mix", name: "Mix", unit: Unit::Percent, kind: Kind::Linear { min: 0.0, max: 100.0 }, default: 30.0 },
        ParamDef { key: "freq", name: "Freq", unit: Unit::Hz, kind: Kind::Log { min: 20.0, max: 20000.0 }, default: 1000.0 },
        ParamDef { key: "mode", name: "Mode", unit: Unit::None, kind: Kind::Choice(&["A", "B", "C"]), default: 1.0 },
        ParamDef::BYPASS,
    ];

    #[test]
    fn state_round_trips_and_skips_bad_lines() {
        let a = Shared::new(&DEFS);
        a.params.set(0, 0.8);
        a.params.set(1, DEFS[1].to_normalized(250.0));
        a.params.set(2, DEFS[2].to_normalized(2.0));
        a.light.store(true, Ordering::Relaxed);
        let b = Shared::new(&DEFS);
        b.load_state(&a.save_state());
        for i in 0..DEFS.len() {
            assert!((DEFS[i].to_plain(a.params.get(i)) - DEFS[i].to_plain(b.params.get(i))).abs() < 1e-3, "{i}");
        }
        assert!(b.light.load(Ordering::Relaxed));
        b.load_state("mini 1\nmix=NaN\nmix=oops\nnope=3\nmix=50\n");
        assert_eq!(DEFS[0].to_plain(b.params.get(0)), 50.0);
    }
}
