//! The block engine: runs a plugin's DSP in chunks no longer than the host's maximum block,
//! crossfades bypass, and feeds the editor's telemetry. Allocates only in `new`.

use std::sync::atomic::Ordering;

use mini_dsp::{DenormalGuard, Smoother};

use crate::{Shared, Telemetry};

/// A plugin's audio processor. `process` gets every parameter's plain value in definition order
/// (bypass included, which the engine handles) and stereo buffers of any length.
pub trait Dsp: Send + 'static {
    /// Allocate everything here; nothing may allocate in `process`.
    fn new(sample_rate: f32) -> Self;
    fn reset(&mut self);
    fn process(&mut self, params: &[f32], left: &mut [f32], right: &mut [f32], telemetry: &Telemetry);
}

pub struct Engine<D: Dsp> {
    pub dsp: D,
    values: Vec<f32>,
    dry: [Vec<f32>; 2],
    mono: Vec<f32>,
    bypass: Smoother,
    fresh: bool,
}

impl<D: Dsp> Engine<D> {
    pub fn new(shared: &Shared, sample_rate: f32, max_block: usize) -> Self {
        let max_block = max_block.max(1);
        Self {
            dsp: D::new(sample_rate),
            values: vec![0.0; shared.defs.len()],
            dry: [vec![0.0; max_block], vec![0.0; max_block]],
            mono: vec![0.0; max_block],
            bypass: Smoother::new(8.0, sample_rate, 0.0),
            fresh: true,
        }
    }

    pub fn reset(&mut self) {
        self.dsp.reset();
        self.fresh = true;
    }

    /// Processes in place. `right` is `None` for a mono bus.
    pub fn process(&mut self, shared: &Shared, left: &mut [f32], mut right: Option<&mut [f32]>) {
        let _guard = DenormalGuard::new();
        shared.plain_values(&mut self.values);
        let bypass = self.values[shared.bypass_index()];
        if self.fresh {
            self.bypass.reset(bypass);
            self.fresh = false;
        }
        self.bypass.set(bypass);
        let feed = shared.editor_open.load(Ordering::Relaxed);
        let chunk = self.mono.len();
        let mut start = 0;
        while start < left.len() {
            let end = (start + chunk).min(left.len());
            let n = end - start;
            let l = &mut left[start..end];
            let r: &mut [f32] = match right.as_deref_mut() {
                Some(r) => &mut r[start..end],
                None => {
                    self.mono[..n].copy_from_slice(l);
                    &mut self.mono[..n]
                }
            };
            self.dry[0][..n].copy_from_slice(l);
            self.dry[1][..n].copy_from_slice(r);
            if feed {
                shared.telemetry.input[0].push(l);
                shared.telemetry.input[1].push(r);
            }
            self.dsp.process(&self.values, l, r, &shared.telemetry);
            for i in 0..n {
                let b = self.bypass.next();
                if b > 0.0 {
                    l[i] += (self.dry[0][i] - l[i]) * b;
                    r[i] += (self.dry[1][i] - r[i]) * b;
                }
            }
            if feed {
                shared.telemetry.output[0].push(l);
                shared.telemetry.output[1].push(r);
            }
            if right.is_none() {
                for (l, r) in l.iter_mut().zip(&self.mono[..n]) {
                    *l = 0.5 * (*l + r);
                }
            }
            start = end;
        }
    }
}
