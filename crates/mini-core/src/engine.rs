//! The block engine: runs a plugin's DSP in chunks no longer than the host's maximum block,
//! applies the shared Output gain, crossfades bypass, and feeds the editor's telemetry.
//! Allocates only in `new`.

use std::sync::atomic::Ordering;

use mini_dsp::{db_to_gain, DelayLine, DenormalGuard, Smoother};

use crate::{Shared, Telemetry};

/// What the host tells the DSP besides audio and parameters.
pub struct Ctx<'a> {
    /// Host tempo in beats per minute (120 when the host gives none).
    pub tempo: f32,
    pub telemetry: &'a Telemetry,
    /// The editor's listening state ([`crate::Shared::audition`]).
    pub audition: u32,
    /// The latency (samples) the engine was activated with; the DSP must delay by exactly this.
    pub latency: u32,
}

/// A plugin's audio processor. `process` gets every parameter's plain value in definition order
/// and stereo buffers of any length. The engine handles `bypass` and `output`.
pub trait Dsp: Send + 'static {
    /// Allocate everything here; nothing may allocate in `process`.
    fn new(sample_rate: f32) -> Self;
    fn reset(&mut self);
    fn process(&mut self, params: &[f32], left: &mut [f32], right: &mut [f32], ctx: &Ctx);

    /// Optional positive dB per output frame. The engine sizes this buffer once.
    /// Fill its first `left.len()` entries in `process` without resizing it.
    fn reduction_buffer(&mut self) -> Option<&mut Vec<f32>> {
        None
    }
}

pub struct Engine<D: Dsp> {
    pub dsp: D,
    values: Vec<f32>,
    dry: [Vec<f32>; 2],
    /// Dry signal delayed by the plugin's latency, so bypass stays in time.
    dry_lines: [DelayLine; 2],
    latency: usize,
    mono: Vec<f32>,
    bypass: Smoother,
    output: Smoother,
    output_index: Option<usize>,
    fresh: bool,
}

impl<D: Dsp> Engine<D> {
    pub fn new(shared: &Shared, sample_rate: f32, max_block: usize, latency: u32) -> Self {
        let max_block = max_block.max(1);
        let latency = latency as usize;
        let mut dsp = D::new(sample_rate);
        if let Some(buffer) = dsp.reduction_buffer() {
            buffer.resize(max_block, 0.0);
            shared.telemetry.reduction.get_or_init(Default::default);
        }
        Self {
            dsp,
            values: vec![0.0; shared.defs.len()],
            dry: [vec![0.0; max_block], vec![0.0; max_block]],
            dry_lines: [DelayLine::new(latency + 1), DelayLine::new(latency + 1)],
            latency,
            mono: vec![0.0; max_block],
            bypass: Smoother::new(8.0, sample_rate, 0.0),
            output: Smoother::new(20.0, sample_rate, 1.0),
            output_index: shared.index_of("output"),
            fresh: true,
        }
    }

    pub fn reset(&mut self) {
        self.dsp.reset();
        for line in &mut self.dry_lines {
            line.clear();
        }
        self.fresh = true;
    }

    /// Processes in place. `right` is `None` for a mono bus.
    pub fn process(&mut self, shared: &Shared, left: &mut [f32], mut right: Option<&mut [f32]>, tempo: f32) {
        let _guard = DenormalGuard::new();
        shared.plain_values(&mut self.values);
        let bypass = self.values[shared.bypass_index()];
        let output = self.output_index.map_or(1.0, |i| db_to_gain(self.values[i]));
        if self.fresh {
            self.bypass.reset(bypass);
            self.output.reset(output);
            self.fresh = false;
        }
        self.bypass.set(bypass);
        self.output.set(output);
        let telemetry = &shared.telemetry;
        let audition = shared.audition.load(Ordering::Relaxed);
        let ctx = Ctx { tempo: if tempo.is_finite() && tempo > 0.0 { tempo } else { 120.0 }, telemetry, audition, latency: self.latency as u32 };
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
            for (c, x) in [&*l, &*r].into_iter().enumerate() {
                for (d, &v) in self.dry[c][..n].iter_mut().zip(x) {
                    self.dry_lines[c].push(v);
                    *d = self.dry_lines[c].tap(self.latency);
                }
            }
            if feed {
                telemetry.sequence.fetch_add(1, Ordering::AcqRel);
                // Pair with the reader's acquire fence even on a partial ring overwrite.
                std::sync::atomic::fence(Ordering::Release);
                telemetry.tempo.set(ctx.tempo);
                if telemetry.latency.load(Ordering::Relaxed) != ctx.latency {
                    telemetry.latency_start.store(telemetry.input[0].written(), Ordering::Relaxed);
                    telemetry.latency.store(ctx.latency, Ordering::Relaxed);
                }
                telemetry.input[0].push(l);
                telemetry.input[1].push(r);
                telemetry.raise_peak(0, peak(l).max(peak(r)));
            }
            self.dsp.process(&self.values, l, r, &ctx);
            for i in 0..n {
                let g = self.output.next();
                let b = self.bypass.next();
                l[i] *= g;
                r[i] *= g;
                if b > 0.0 {
                    l[i] += (self.dry[0][i] - l[i]) * b;
                    r[i] += (self.dry[1][i] - r[i]) * b;
                }
            }
            if feed {
                telemetry.output[0].push(l);
                telemetry.output[1].push(r);
                if let Some(buffer) = self.dsp.reduction_buffer() {
                    if let Some(ring) = telemetry.reduction.get() {
                        ring.push(&buffer[..n]);
                    }
                }
                telemetry.raise_peak(1, peak(l).max(peak(r)));
                telemetry.sequence.fetch_add(1, Ordering::Release);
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

fn peak(x: &[f32]) -> f32 {
    x.iter().fold(0.0, |m, s| m.max(s.abs()))
}
