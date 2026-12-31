//! Audio-to-editor data without locks: sample rings for scopes and spectra, and meter values.
//! Scopes may read the latest channel independently. Cue capture discards torn batches.

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::OnceLock;

/// About 680 ms at 48 kHz. The editor can drain a burst after a stalled repaint.
pub const RING: usize = 32768;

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
    // A single writer brackets the audio, reduction and alignment metadata.
    pub(crate) sequence: AtomicUsize,
    pub tempo: AtomicF32,
    pub latency: AtomicU32,
    pub(crate) latency_start: AtomicUsize,
    /// Input before the effect, left and right.
    pub input: [Ring; 2],
    /// Output after the effect (and bypass), left and right.
    pub output: [Ring; 2],
    /// Only processors that report gain reduction allocate this ring.
    pub(crate) reduction: OnceLock<Ring>,
    /// Peak input and output since the editor last read them.
    pub peaks: [AtomicF32; 2],
    /// Plugin-defined live values (gain reduction, LFO phase, ...).
    pub meters: [AtomicF32; 8],
}

impl Telemetry {
    /// Copy new complete stereo frames on the editor thread. Never retry or
    /// stall the writer. On overrun, start a new take at the oldest valid frame.
    pub fn read(&self, cursor: &mut usize, dst: &mut Vec<[f32; 4]>) -> bool {
        self.read_history(cursor, dst, None).0
    }

    /// Returns (discontinuity, latency in samples). When collecting reduction,
    /// keep only the latest run of frames with the same delay as the output.
    pub fn read_history(&self, cursor: &mut usize, dst: &mut Vec<[f32; 4]>, mut reduction: Option<&mut Vec<f32>>) -> (bool, u32) {
        dst.clear();
        if let Some(db) = reduction.as_mut() { db.clear(); }
        let version = self.sequence.load(Ordering::Acquire);
        if version & 1 != 0 { return (false, 0); }
        let end = self.input[0].written();
        let count = end.wrapping_sub(*cursor);
        let latency = self.latency.load(Ordering::Relaxed);
        let mut n = count.min(RING);
        if reduction.is_some() {
            n = n.min(end.wrapping_sub(self.latency_start.load(Ordering::Relaxed)));
        }
        let mut trace = reduction.as_deref_mut().zip(self.reduction.get());
        let rings = [&self.input[0], &self.input[1], &self.output[0], &self.output[1]];
        for i in (1..=n).rev() {
            let pos = end.wrapping_sub(i) % RING;
            dst.push(rings.map(|r| f32::from_bits(r.data[pos].load(Ordering::Relaxed))));
            if let Some((db, ring)) = &mut trace {
                db.push(f32::from_bits(ring.data[pos].load(Ordering::Relaxed)));
            }
        }
        std::sync::atomic::fence(Ordering::Acquire);
        if self.sequence.load(Ordering::Relaxed) != version {
            dst.clear();
            if let Some(db) = reduction { db.clear(); }
            return (false, 0);
        }
        *cursor = end;
        (count > n, latency)
    }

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
