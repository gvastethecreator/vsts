//! Audio-to-editor data without locks: sample rings for scopes and spectra, and meter values.
//! Readers may see a block half-written; for drawing that is harmless.

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

/// Samples kept per ring (about 170 ms at 48 kHz).
pub const RING: usize = 8192;

pub struct Ring {
    data: Box<[AtomicU32]>,
    pos: AtomicUsize,
}

impl Default for Ring {
    fn default() -> Self {
        Self { data: (0..RING).map(|_| AtomicU32::new(0)).collect(), pos: AtomicUsize::new(0) }
    }
}

impl Ring {
    pub fn push(&self, samples: &[f32]) {
        let mut pos = self.pos.load(Ordering::Relaxed);
        for &s in samples {
            self.data[pos % RING].store(s.to_bits(), Ordering::Relaxed);
            pos = pos.wrapping_add(1);
        }
        self.pos.store(pos, Ordering::Release);
    }

    /// Fills `out` with the latest samples, oldest first.
    pub fn latest(&self, out: &mut [f32]) {
        let end = self.pos.load(Ordering::Acquire);
        let n = out.len().min(RING);
        for (i, o) in out[..n].iter_mut().enumerate() {
            let at = end.wrapping_sub(n).wrapping_add(i);
            *o = f32::from_bits(self.data[at % RING].load(Ordering::Relaxed));
        }
    }

    /// Total samples pushed so far (wraps); lets a reader take only what is new.
    pub fn written(&self) -> usize {
        self.pos.load(Ordering::Acquire)
    }
}

#[derive(Default)]
pub struct AtomicF32(AtomicU32);

impl AtomicF32 {
    pub fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Relaxed))
    }

    pub fn set(&self, v: f32) {
        self.0.store(v.to_bits(), Ordering::Relaxed);
    }
}

#[derive(Default)]
pub struct Telemetry {
    /// Input before the effect, left and right.
    pub input: [Ring; 2],
    /// Output after the effect (and bypass), left and right.
    pub output: [Ring; 2],
    /// Peak input and output since the editor last read them.
    pub peaks: [AtomicF32; 2],
    /// Plugin-defined live values (gain reduction, LFO phase, ...).
    pub meters: [AtomicF32; 8],
}

impl Telemetry {
    /// Raises a peak meter; the editor reads and clears it with [`Telemetry::take_peak`].
    pub fn raise_peak(&self, index: usize, value: f32) {
        if value > self.peaks[index].get() {
            self.peaks[index].set(value);
        }
    }

    pub fn take_peak(&self, index: usize) -> f32 {
        let v = self.peaks[index].get();
        self.peaks[index].set(0.0);
        v
    }
}
