//! Offline measurements of the real processor. A private engine renders a known test signal on a
//! worker thread, only while its view is open. It never reads or writes the host's audio.
use mini_core::{Dsp, Engine, Shared};
use std::f32::consts::TAU;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, TryRecvError};
use std::sync::Arc;
use std::thread::{self, JoinHandle};

pub(super) const COLUMNS: usize = 145;
pub(super) const CYCLE: usize = 97;
/// Test tone level. Auto Gain is calibrated at the same -12 dBFS.
const TONE: f32 = 0.25;
const TONE_HZ: f32 = 200.;
const FLOOR: f32 = -120.;
const BLOCK: usize = 512;

#[derive(Clone, Copy)]
pub(super) enum Test {
    /// One sample at full scale. `freeze` is a parameter to switch on once the tail has formed.
    Impulse {
        span: f32,
        predelay: f32,
        freeze: Option<usize>,
    },
    Tone,
}

pub(super) enum Measure {
    /// Levels in dB against the loudest 30 ms of the response. Column `j` starts at
    /// `span * (j / COLUMNS)^2` seconds, so early reflections get finer columns than the tail.
    Impulse { span: f32, peak: [f32; COLUMNS], tail: [f32; COLUMNS], high: [f32; COLUMNS] },
    /// One cycle in and out, and harmonics 1 to 10 in dB against the fundamental.
    Tone { hz: f32, cycle: [[f32; 2]; CYCLE], harmonics: [f32; 10], thd: f32 },
}

#[derive(Default)]
pub(super) struct Probe {
    pub measure: Option<Measure>,
    key: Vec<u32>,
    due: Option<f64>,
    result: Option<Receiver<Measure>>,
    job: Option<JoinHandle<()>>,
    cancelled: Arc<AtomicBool>,
}

impl Probe {
    /// Measures again when a parameter that matters has changed. `fixed` sets plain values for
    /// the measurement alone. One job runs at a time.
    pub fn update<D: Dsp>(&mut self, s: &Shared, now: f64, test: Test, fixed: &[(usize, f32)]) {
        match self.result.as_ref().map(|rx| rx.try_recv()) {
            Some(Ok(measure)) => {
                self.measure = Some(measure);
                self.result = None;
            }
            Some(Err(TryRecvError::Disconnected)) => self.result = None,
            _ => {}
        }
        let mut values: Vec<f32> = (0..s.defs.len()).map(|i| s.params.get(i)).collect();
        for &(i, plain) in fixed {
            values[i] = s.defs[i].to_normalized(plain);
        }
        values[s.bypass_index()] = 0.;
        let rate = s.sample_rate();
        let lag = s.telemetry.latency.load(Ordering::Relaxed);
        let tempo = s.telemetry.tempo.get();
        let mut key: Vec<u32> = values.iter().map(|v| v.to_bits()).collect();
        key.extend([rate.to_bits(), lag]);
        if let Test::Impulse { span, predelay, .. } = test {
            // The tempo only matters through the synced pre-delay.
            key.extend([span.to_bits(), predelay.to_bits()]);
        }
        if key != self.key {
            self.key = key;
            if self.due.is_none() {
                self.due = Some(now + 0.08);
            }
        }
        if self.result.is_some() || !self.due.is_some_and(|due| now >= due) {
            return;
        }
        self.due = None;
        if let Some(job) = self.job.take() {
            let _ = job.join();
        }
        let (send, rx) = sync_channel(1);
        let cancelled = self.cancelled.clone();
        let defs = s.defs;
        self.job = thread::Builder::new()
            .name("mini-probe".into())
            .spawn(move || {
                let patch = Shared::new(defs);
                patch.set_sample_rate(rate);
                for (i, value) in values.into_iter().enumerate() {
                    patch.params.set(i, value);
                }
                if let Some(measure) = run::<D>(&patch, rate, lag, tempo, test, &cancelled) {
                    let _ = send.send(measure);
                }
            })
            .ok();
        self.result = self.job.is_some().then_some(rx);
    }
}

impl Drop for Probe {
    /// The thread runs code of this module. It must end before the host can unload it.
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        if let Some(job) = self.job.take() {
            let _ = job.join();
        }
    }
}

fn run<D: Dsp>(patch: &Shared, rate: f32, lag: u32, tempo: f32, test: Test, cancelled: &AtomicBool) -> Option<Measure> {
    let mut engine = Engine::<D>::new(patch, rate, BLOCK, lag);
    let mut render = |total: usize, input: &dyn Fn(usize) -> f32, hold: Option<(usize, usize)>| {
        let mut out = Vec::with_capacity(total);
        let (mut left, mut right) = ([0f32; BLOCK], [0f32; BLOCK]);
        while out.len() < total {
            if cancelled.load(Ordering::Acquire) {
                return None;
            }
            if let Some((param, _)) = hold.filter(|&(_, from)| out.len() >= from) {
                patch.params.set(param, 1.);
            }
            let n = BLOCK.min(total - out.len());
            for i in 0..n {
                left[i] = input(out.len() + i);
                right[i] = left[i];
            }
            engine.process(patch, &mut left[..n], Some(&mut right[..n]), tempo);
            out.extend((0..n).map(|i| [left[i], right[i]]));
        }
        Some(out)
    };
    match test {
        Test::Impulse { span, predelay, freeze } => {
            if let Some(i) = freeze {
                patch.params.set(i, 0.);
            }
            let hold = freeze.map(|i| (i, ((predelay + 0.25) * rate) as usize));
            let total = lag as usize + (span * rate) as usize;
            let audio = render(total, &|i| if i == 0 { 1. } else { 0. }, hold)?;
            Some(impulse(&audio[lag as usize..], rate, span))
        }
        Test::Tone => {
            let period = (rate / TONE_HZ).round() as usize;
            let sine = |i: usize| TONE * (TAU * (i % period) as f32 / period as f32).sin();
            // 0.6 s for the smoothers and the DC filter to settle, then 16 whole cycles.
            let start = lag as usize + period * 120;
            let audio = render(start + period * 16, &sine, None)?;
            Some(tone(&audio[start..], period, rate))
        }
    }
}

fn db(power: f64) -> f32 {
    (10. * power.max(1e-12).log10()) as f32
}

fn impulse(audio: &[[f32; 2]], rate: f32, span: f32) -> Measure {
    // Four one-pole high-passes: -3 dB at 4 kHz, more than 60 dB down below 300 Hz.
    let a = 1. - (-TAU * 1740. / rate).exp();
    let mut low = [[0f32; 4]; 2];
    let mut all = Vec::with_capacity(audio.len() + 1);
    let mut top = Vec::with_capacity(audio.len() + 1);
    let (mut sum, mut sum_top) = (0f64, 0f64);
    all.push(0.);
    top.push(0.);
    for frame in audio {
        for (&x, stages) in frame.iter().zip(&mut low) {
            let mut y = x;
            for z in stages {
                *z += a * (y - *z);
                y -= *z;
            }
            sum += f64::from(x * x) * 0.5;
            sum_top += f64::from(y * y) * 0.5;
        }
        all.push(sum);
        top.push(sum_top);
    }
    // Mean power over the 30 ms before each column's centre, so nothing shows up early.
    let window = (0.03 * rate) as usize;
    let at = |j: f32| ((j / COLUMNS as f32).powi(2) * span * rate) as usize;
    let mean = |total: &[f64], j: usize| {
        let end = at(j as f32 + 0.5).min(audio.len());
        (total[end] - total[end.saturating_sub(window)]) / window as f64
    };
    let loudest = (0..COLUMNS).map(|j| mean(&all, j)).fold(1e-20, f64::max);
    let peak = std::array::from_fn(|j| {
        let start = at(j as f32).min(audio.len());
        let end = at(j as f32 + 1.).max(start + 1).min(audio.len());
        let most = audio[start..end].iter().map(|[l, r]| (l * l).max(r * r)).fold(0., f32::max);
        db(f64::from(most) / loudest).max(FLOOR)
    });
    let tail = std::array::from_fn(|j| db(mean(&all, j) / loudest).max(FLOOR));
    let high = std::array::from_fn(|j| db(mean(&top, j) / loudest).max(FLOOR));
    Measure::Impulse { span, peak, tail, high }
}

fn tone(audio: &[[f32; 2]], period: usize, rate: f32) -> Measure {
    let powers: [f64; 10] = std::array::from_fn(|h| {
        let (mut re, mut im) = (0f64, 0f64);
        for (i, [x, _]) in audio.iter().enumerate() {
            let (sin, cos) = (TAU * ((h + 1) * i % period) as f32 / period as f32).sin_cos();
            re += f64::from(x * cos);
            im += f64::from(x * sin);
        }
        re * re + im * im
    });
    let first = powers[0].max(1e-20);
    let thd = (powers[1..].iter().sum::<f64>() / first).sqrt() as f32 * 100.;
    let cycle = std::array::from_fn(|j| {
        let i = (j * period / (CYCLE - 1)).min(audio.len() - 1);
        [TONE * (TAU * i as f32 / period as f32).sin(), audio[i][0]]
    });
    Measure::Tone { hz: rate / period as f32, cycle, harmonics: powers.map(|p| db(p / first).max(FLOOR)), thd }
}
