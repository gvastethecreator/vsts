//! What every mini plugin shares outside the plugin formats and the editor: parameter
//! definitions and lock-free storage, the saved state, the audio-to-editor telemetry, and the
//! block engine that runs a plugin's DSP with bypass.

mod engine;
mod params;
mod telemetry;

pub use engine::{Ctx, Dsp, Engine};
pub use params::{choice_beats, note_beats, Kind, ParamDef, Params, Unit, NOTES};
pub use telemetry::{AtomicF32, Ring, Telemetry, RING};

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use std::sync::Mutex;

/// Editor colour scheme. `System` follows Windows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Theme {
    System,
    Dark,
    Light,
}

/// miniplay's surface styles (`lado-app/src/surface.rs`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Surface {
    Flat,
    Relief,
    Console,
    Layers,
}

impl Surface {
    pub const ALL: [Surface; 4] = [Surface::Flat, Surface::Relief, Surface::Console, Surface::Layers];
    const KEYS: [&'static str; 4] = ["flat", "relief", "console", "layers"];
}

/// Editor memory that outlives one open window: A/B slots, undo histories, the preset.
/// Only the UI thread locks it.
#[derive(Default)]
pub struct EditorMemory {
    /// Per-instance UI preference. Never part of host state.
    pub spanish: bool,
    pub reduce_motion: bool,
    /// 0 = A, 1 = B.
    pub slot: usize,
    /// Values of the slot that is not active.
    pub other: Option<Vec<f32>>,
    pub undo: [Vec<Vec<f32>>; 2],
    pub redo: [Vec<Vec<f32>>; 2],
    /// The preset last loaded, if any.
    pub preset: Option<usize>,
    /// Values before the gesture in progress.
    pub pending: Option<Vec<f32>>,
    /// The last wheel or arrow step (parameter, time); steps within 600 ms join one entry.
    pub last_step: Option<(usize, f64)>,
}

/// A factory preset: plain values over the defaults.
pub struct Preset {
    pub name: &'static str,
    pub values: &'static [(&'static str, f32)],
}

/// State shared by the host thread, the editor and the audio thread.
pub struct Shared {
    pub defs: &'static [ParamDef],
    pub params: Params,
    // Original plain f32 bits for unchanged controls. Only state I/O uses these.
    loaded_plain: Box<[AtomicU32]>,
    pub telemetry: Telemetry,
    /// Set while an editor is open; the audio thread only feeds telemetry then.
    pub editor_open: AtomicBool,
    /// Editor-only listening state (the EQ's Solo band, 0 = none). Never saved or automated;
    /// cleared when the editor closes.
    pub audition: AtomicU32,
    theme: AtomicU8,
    surface: AtomicU8,
    /// Logical editor size, width << 16 | height (0 = never set).
    editor_size: AtomicU32,
    pub memory: Mutex<EditorMemory>,
    sample_rate: AtomicU32,
}

impl Shared {
    pub fn new(defs: &'static [ParamDef]) -> Self {
        assert_eq!(defs.last().map(|d| d.key), Some("bypass"), "the last parameter must be bypass");
        Self {
            defs,
            params: Params::new(defs),
            loaded_plain: defs.iter().map(|_| AtomicU32::new(f32::NAN.to_bits())).collect(),
            telemetry: Telemetry::default(),
            editor_open: AtomicBool::new(false),
            audition: AtomicU32::new(0),
            theme: AtomicU8::new(0),
            surface: AtomicU8::new(2),
            editor_size: AtomicU32::new(0),
            memory: Mutex::new(EditorMemory::default()),
            sample_rate: AtomicU32::new(48000f32.to_bits()),
        }
    }

    pub fn sample_rate(&self) -> f32 {
        f32::from_bits(self.sample_rate.load(Ordering::Relaxed))
    }

    pub fn set_sample_rate(&self, rate: f32) {
        self.sample_rate.store(rate.to_bits(), Ordering::Relaxed);
    }

    pub fn theme(&self) -> Theme {
        [Theme::System, Theme::Dark, Theme::Light][self.theme.load(Ordering::Relaxed).min(2) as usize]
    }

    pub fn set_theme(&self, theme: Theme) {
        self.theme.store(theme as u8, Ordering::Relaxed);
    }

    pub fn surface(&self) -> Surface {
        Surface::ALL[self.surface.load(Ordering::Relaxed).min(3) as usize]
    }

    pub fn set_surface(&self, surface: Surface) {
        self.surface.store(surface as u8, Ordering::Relaxed);
    }

    /// The saved editor size, or `default` when none was saved.
    pub fn editor_size(&self, default: (u32, u32)) -> (u32, u32) {
        match self.editor_size.load(Ordering::Relaxed) {
            0 => default,
            v => (v >> 16, v & 0xffff),
        }
    }

    pub fn set_editor_size(&self, (w, h): (u32, u32)) {
        self.editor_size.store((w.min(0xffff) << 16) | h.min(0xffff), Ordering::Relaxed);
    }

    pub fn index_of(&self, key: &str) -> Option<usize> {
        self.defs.iter().position(|d| d.key == key)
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
            // Converting a saved value to 0..1 and back can round it differently on each save.
            let normalized = self.params.get(i);
            let loaded = f32::from_bits(self.loaded_plain[i].load(Ordering::Relaxed));
            let (min, max) = def.range();
            let plain = if def.steps() == 0 && (min..=max).contains(&loaded) && def.to_normalized(loaded) == normalized {
                loaded
            } else {
                def.to_plain(normalized)
            };
            out.push_str(&format!("{}={plain}\n", def.key));
        }
        out.push_str(&format!("theme={}\n", ["system", "dark", "light"][self.theme() as usize]));
        out.push_str(&format!("surface={}\n", Surface::KEYS[self.surface() as usize]));
        let size = self.editor_size.load(Ordering::Relaxed);
        if size != 0 {
            out.push_str(&format!("editor={}x{}\n", size >> 16, size & 0xffff));
        }
        if let Some(preset) = self.memory.lock().ok().and_then(|m| m.preset) {
            out.push_str(&format!("preset={preset}\n"));
        }
        out
    }

    /// Applies a saved state. Unknown or bad lines are skipped; missing keys keep their value.
    pub fn load_state(&self, text: &str) {
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else { continue };
            let value = value.trim();
            match key {
                "theme" => {
                    self.set_theme(match value {
                        "dark" => Theme::Dark,
                        "light" => Theme::Light,
                        _ => Theme::System,
                    });
                    continue;
                }
                "surface" => {
                    if let Some(i) = Surface::KEYS.iter().position(|k| *k == value) {
                        self.set_surface(Surface::ALL[i]);
                    }
                    continue;
                }
                "editor" => {
                    if let Some(size) = value.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?))) {
                        self.set_editor_size(size);
                    }
                    continue;
                }
                "preset" => {
                    if let Ok(mut m) = self.memory.lock() {
                        m.preset = value.parse().ok();
                    }
                    continue;
                }
                _ => {}
            }
            let Some(i) = self.defs.iter().position(|d| d.key == key) else { continue };
            let Ok(plain) = value.parse::<f32>() else { continue };
            if plain.is_finite() {
                self.loaded_plain[i].store(plain.to_bits(), Ordering::Relaxed);
                self.params.set(i, self.defs[i].to_normalized(plain));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static DEFS: [ParamDef; 4] = [
        ParamDef::linear("mix", "Mix", 0.0, 100.0, 30.0, Unit::Percent),
        ParamDef::log("freq", "Freq", 20.0, 20000.0, 1000.0, Unit::Hz),
        ParamDef::choice("mode", "Mode", &["A", "B", "C"], 1),
        ParamDef::BYPASS,
    ];

    #[test]
    fn state_round_trips_and_skips_bad_lines() {
        let a = Shared::new(&DEFS);
        a.params.set(0, 0.8);
        a.params.set(1, DEFS[1].to_normalized(250.0));
        a.params.set(2, DEFS[2].to_normalized(2.0));
        a.set_theme(Theme::Light);
        a.set_surface(Surface::Layers);
        a.set_editor_size((800, 500));
        a.memory.lock().unwrap().preset = Some(3);
        let b = Shared::new(&DEFS);
        let state = a.save_state();
        b.load_state(&state);
        assert_eq!(b.save_state(), state);
        for i in 0..DEFS.len() {
            assert!((DEFS[i].to_plain(a.params.get(i)) - DEFS[i].to_plain(b.params.get(i))).abs() < 1e-3, "{i}");
        }
        assert_eq!((b.theme(), b.surface(), b.editor_size((1, 1))), (Theme::Light, Surface::Layers, (800, 500)));
        assert_eq!(b.memory.lock().unwrap().preset, Some(3));
        b.load_state("mini 1\nfreq=1234.567\n");
        assert!(b.save_state().contains("freq=1234.567\n"));
        b.params.set(1, 0.0);
        assert!(b.save_state().contains("freq=20\n"));
        b.load_state("mini 1\nmix=NaN\nmix=oops\nnope=3\nmix=50\n");
        assert_eq!(DEFS[0].to_plain(b.params.get(0)), 50.0);
    }
}
