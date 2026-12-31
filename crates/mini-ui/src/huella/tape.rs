use super::monitor::Monitor;
use mini_core::{Dsp, Shared};
use std::collections::VecDeque;
use std::sync::atomic::Ordering;

pub(super) const BINS: usize = 200;

/// History belongs to the window. Reduction and output have the same sample positions.
pub(super) struct Tape {
    frames: VecDeque<[f32; 4]>,
    batch: Vec<[f32; 4]>,
    reduction: VecDeque<f32>,
    reduction_batch: Vec<f32>,
    cursor: Option<usize>,
    pub rate: f32,
    pub tempo: f32,
    pub levels: [f32; 4],
    pub peak: f32,
    pub bins: [f32; BINS],
    pub hits: Vec<usize>,
    pub selected: Option<usize>,
    pub whole: bool,
    pub difference: bool,
    pub monitor: Monitor,
    last: f64,
    pub fresh: bool,
    pub activity: f32,
    values: Vec<u32>,
    solo: u32,
    restart: Option<f64>,
    latency: usize,
}

impl Default for Tape {
    fn default() -> Self {
        Self {
            frames: VecDeque::new(),
            batch: Vec::with_capacity(mini_core::RING),
            reduction: VecDeque::new(),
            reduction_batch: Vec::new(),
            cursor: None,
            rate: 0.,
            tempo: 120.,
            levels: [0.; 4],
            peak: 0.,
            bins: [0.; BINS],
            hits: vec![],
            selected: None,
            whole: false,
            difference: false,
            monitor: Monitor::default(),
            last: -1.,
            fresh: false,
            activity: 0.,
            values: vec![],
            solo: 0,
            restart: None,
            latency: 0,
        }
    }
}
impl Tape {
    pub fn len(&self) -> usize {
        self.frames.len()
    }
    /// Samples in a full history. Until it fills, time axes keep their scale and stay part empty.
    pub fn window(&self) -> usize {
        (self.rate * 4.) as usize
    }
    pub fn duration(&self) -> f32 {
        self.len() as f32 / self.rate
    }
    pub fn sample(&self, i: usize) -> [f32; 4] {
        self.frames.get(i).copied().unwrap_or_default()
    }
    pub fn reduction_peak(&self, span: std::ops::Range<usize>) -> f32 {
        if self.selected.is_some() {
            // The cue renderer already removed its leading delay.
            let end = span.end.min(self.monitor.reduction.len());
            self.monitor.reduction[span.start.min(end)..end].iter().copied().fold(0., f32::max)
        } else {
            let end = (span.end + self.latency).min(self.reduction.len());
            self.reduction.range((span.start + self.latency).min(end)..end).copied().fold(0., f32::max)
        }
    }
    pub fn output(&self, i: usize) -> [f32; 2] {
        let [l, r] = if self.selected.is_some() {
            self.monitor.preview.get(i).copied().unwrap_or_default()
        } else {
            let [_, _, l, r] = self.sample(i + self.latency);
            [l, r]
        };
        let [a, b, ..] = self.source(i);
        if self.difference {
            [l - a, r - b]
        } else {
            [l, r]
        }
    }
    pub fn source(&self, i: usize) -> [f32; 4] {
        let span = self.range();
        if i >= span.len() {
            return [0.; 4];
        }
        self.sample(span.start + i)
    }
    /// Loudest input and output of the newest stretch, both over the same moment of sound.
    pub fn recent(&self, seconds: f32) -> [f32; 2] {
        let end = self.len().saturating_sub(self.latency);
        let start = end.saturating_sub((self.rate * seconds) as usize);
        (start..end).fold([0.; 2], |[input, output], i| {
            let ([a, b, ..], [_, _, l, r]) = (self.sample(i), self.sample(i + self.latency));
            [input.max(a.abs()).max(b.abs()), output.max(l.abs()).max(r.abs())]
        })
    }
    pub fn display_len(&self) -> usize {
        if self.selected.is_some() {
            self.monitor.preview.len()
        } else {
            self.len()
        }
    }
    pub fn read<D: Dsp>(&mut self, s: &Shared, now: f64) {
        let rate = s.sample_rate();
        if rate != self.rate {
            *self = Self::default();
            self.rate = rate;
            self.frames.reserve((rate * 4.) as usize);
        }
        self.monitor.poll();
        let t = &s.telemetry;
        // Do not replay a previous window's ring on reopen.
        let mut cursor = self.cursor.unwrap_or_else(|| t.input[0].written());
        let (overrun, latency) = t.read_history(&mut cursor, &mut self.batch, Some(&mut self.reduction_batch));
        self.cursor = Some(cursor);
        self.fresh = !self.batch.is_empty();
        let held = self.selected.is_some() || self.monitor.playing() || self.restart.is_some();
        let mut peak = [0f32; 4];
        for f in &self.batch {
            for j in 0..4 {
                peak[j] = peak[j].max(f[j].abs());
            }
        }
        if self.monitor.playing() {
            peak.fill(0.);
            let at = self.position().min(self.monitor.preview.len());
            for i in (at.saturating_sub((self.rate * 0.035) as usize)..at).step_by(3) {
                let [a, b, ..] = self.source(i);
                let [l, r] = self.monitor.preview[i];
                for (v, f) in peak.iter_mut().zip([a, b, l, r]) {
                    *v = v.max(f.abs());
                }
            }
        }
        self.peak = peak[2].max(peak[3]);
        self.activity = (self.activity * 0.72).max(self.peak);
        for (l, p) in self.levels.iter_mut().zip(peak) {
            *l = (*l * 0.94).max(p);
        }
        if self.fresh && !held {
            let discontinuity = overrun || self.latency != latency as usize;
            if discontinuity {
                self.frames.clear();
                self.reduction.clear();
            }
            self.tempo = t.tempo.get().max(1.);
            self.latency = latency as usize;
            let max = self.window();
            let drop = (self.frames.len() + self.batch.len()).saturating_sub(max).min(self.frames.len());
            self.frames.drain(..drop);
            self.frames.extend(self.batch.iter().copied());
            if !self.reduction_batch.is_empty() {
                self.reduction.drain(..drop);
                self.reduction.extend(self.reduction_batch.iter().copied());
            }
            if discontinuity || now - self.last >= 0.05 || now < self.last {
                self.analyze();
                self.last = now;
            }
        }
        if self.selected.is_some() || self.monitor.playing() || self.restart.is_some() {
            if self.solo != s.audition.load(Ordering::Relaxed)
                || self.values.iter().enumerate().any(|(i, &n)| s.params.get(i).to_bits() != n)
            {
                self.save_values(s);
                self.restart = Some(now + 0.12);
            }
            if self.restart.is_some_and(|t| now >= t) {
                self.render::<D>(s, self.monitor.playing());
            }
        }
    }
    fn analyze(&mut self) {
        self.bins.fill(0.);
        let n = self.len().max(1);
        for (i, [a, b, ..]) in self.frames.iter().enumerate() {
            let bin = &mut self.bins[i * BINS / n];
            *bin = bin.max(a.abs()).max(b.abs());
        }
        self.hits.clear();
        let threshold = self.bins.iter().copied().fold(0.001, f32::max) * 0.14;
        let mut smooth = 0.;
        for (j, &amp) in self.bins.iter().enumerate() {
            let pos = j * n / BINS;
            if amp > threshold && amp > smooth * 1.55 && self.hits.last().is_none_or(|p| pos - p > (self.rate * 0.095) as usize) {
                self.hits.push(pos);
            }
            smooth = smooth * 0.68 + amp * 0.32;
        }
    }
    pub fn range(&self) -> std::ops::Range<usize> {
        let Some(i) = self.selected else { return 0..self.len() };
        self.hits[i]..self.hits.get(i + 1).copied().unwrap_or(self.len())
    }
    pub fn stop(&mut self) {
        self.monitor.stop();
        self.restart = None;
    }
    fn save_values(&mut self, s: &Shared) {
        self.solo = s.audition.load(Ordering::Relaxed);
        self.values.clear();
        self.values.extend((0..s.defs.len()).map(|i| s.params.get(i).to_bits()));
    }
    pub fn play<D: Dsp>(&mut self, s: &Shared) {
        self.render::<D>(s, true)
    }
    pub fn render<D: Dsp>(&mut self, s: &Shared, listen: bool) {
        self.restart = None;
        if self.len() == 0 {
            return;
        }
        self.save_values(s);
        let range = self.range();
        let mut sound = vec![[0.; 2]; self.window()];
        for (i, j) in range.enumerate().take(sound.len()) {
            let [l, r, ..] = self.sample(j);
            sound[i] = [l, r];
        }
        self.monitor.render::<D>(s, sound, self.tempo, self.difference, listen);
    }
    pub fn position(&self) -> usize {
        self.monitor.position.load(Ordering::Relaxed)
    }
}
