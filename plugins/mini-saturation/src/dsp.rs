//! A static waveshaper (five shapes) with Bias before it and DC removal after it, run at 1, 2, 4
//! or 8 times the sample rate through linear-phase polyphase halfband filters, with first-order
//! antiderivative antialiasing (ADAA) on the shaper. Tape adds a pre-emphasis before the shaper
//! and the exact inverse after it, so the highs saturate first. Tone is a post tilt; Auto Gain
//! matches the RMS of a test sine, so Drive changes the color more than the loudness.
//!
//! Every oversampling mode runs with the same total delay (the 8x chain's, rounded up), so the
//! reported latency never changes and the dry signal stays aligned for Mix.

use std::f64::consts::PI;

use mini_dsp::{db_to_gain, DelayLine, OnePole, Smoother};
use mini_plug::mini_core::{Ctx, Dsp};

use crate::param;

/// Halfband lengths for the 2x, 4x and 8x stages (4m + 3 taps each).
const STAGE_TAPS: [usize; 3] = [95, 23, 15];
const KAISER_BETA: f64 = 9.0;
/// Amplitude of the sine Auto Gain measures (-12 dBFS).
pub const TEST_LEVEL: f32 = 0.25;
const BIAS_SCALE: f32 = 0.6;
const LOW_CUT_OFF_HZ: f32 = 20.5;
/// Tape pre-emphasis: +6 dB above about 4 kHz before the shaper, the inverse after it.
const EMPHASIS_HZ: f32 = 4000.0;
const EMPHASIS_K: f64 = 1.0;
const TILT_HZ: f32 = 1000.0;
const TILT_DB: f32 = 6.0;
const FADE_MS: f32 = 3.0;
/// First-order ADAA averages two samples (a cos(w/2) high cut at the oversampled rate); the
/// 3-tap filter [-a, 1 + 2a, -a] gives it back to within 0.1 dB up to about 15 kHz at 2x.
const ADAA_FIX: f64 = 0.15;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Shape {
    Tape,
    Tube,
    SoftClip,
    HardClip,
    Fold,
}

impl Shape {
    pub fn from_plain(v: f32) -> Self {
        use Shape::*;
        [Tape, Tube, SoftClip, HardClip, Fold][(v as usize).min(4)]
    }

    /// The transfer curve.
    pub fn apply(self, v: f64) -> f64 {
        match self {
            Shape::Tape => v.tanh(),
            Shape::Tube => if v >= 0.0 { v.tanh() } else { v.exp_m1() },
            Shape::SoftClip => if v.abs() >= 1.0 { v.signum() } else { 1.5 * (v - v * v * v / 3.0) },
            Shape::HardClip => v.clamp(-1.0, 1.0),
            Shape::Fold => (v * PI / 2.0).sin(),
        }
    }

    /// Its antiderivative (zero at 0), for ADAA.
    fn integral(self, v: f64) -> f64 {
        let log_cosh = |v: f64| v.abs() + (-2.0 * v.abs()).exp().ln_1p() - std::f64::consts::LN_2;
        match self {
            Shape::Tape => log_cosh(v),
            Shape::Tube => if v >= 0.0 { log_cosh(v) } else { v.exp() - v - 1.0 },
            Shape::SoftClip => if v.abs() < 1.0 { 1.5 * (v * v / 2.0 - v.powi(4) / 12.0) } else { v.abs() - 1.0 + 0.625 },
            Shape::HardClip => if v.abs() <= 1.0 { v * v / 2.0 } else { v.abs() - 0.5 },
            Shape::Fold => (2.0 / PI) * (1.0 - (v * PI / 2.0).cos()),
        }
    }
}

/// The whole static stage: drive, bias, shaper, minus the bias offset.
pub fn transfer(shape: Shape, drive_db: f32, bias: f32, x: f32) -> f32 {
    let b = (bias / 100.0 * BIAS_SCALE) as f64;
    (shape.apply(db_to_gain(drive_db) as f64 * x as f64 + b) - shape.apply(b)) as f32
}

/// Auto Gain: the factor that brings a test sine back to its own RMS.
pub fn auto_gain(shape: Shape, drive_db: f32, bias: f32) -> f32 {
    const N: usize = 256;
    let (mut si, mut so, mut mean) = (0.0f64, 0.0f64, 0.0f64);
    let mut ys = [0.0f64; N];
    for (i, y) in ys.iter_mut().enumerate() {
        let x = TEST_LEVEL * (2.0 * std::f32::consts::PI * i as f32 / N as f32).sin();
        *y = transfer(shape, drive_db, bias, x) as f64;
        mean += *y / N as f64;
        si += (x * x) as f64;
    }
    for y in ys {
        so += (y - mean) * (y - mean);
    }
    if so > 1e-12 { (si / so).sqrt() as f32 } else { 1.0 }
}

/// Kaiser-windowed halfband taps (sum 1); every second tap from the center is zero.
fn halfband(n: usize) -> Vec<f64> {
    let c = (n - 1) as f64 / 2.0;
    let i0 = |x: f64| {
        let (mut sum, mut term) = (1.0, 1.0);
        for k in 1..40 {
            term *= (x / 2.0) / k as f64;
            sum += term * term;
        }
        sum
    };
    let mut h: Vec<f64> = (0..n).map(|k| {
        let d = k as f64 - c;
        if d == 0.0 {
            return 0.5;
        }
        let w = i0(KAISER_BETA * (1.0 - (d / c).powi(2)).max(0.0).sqrt()) / i0(KAISER_BETA);
        (PI * d / 2.0).sin() / (PI * d) * w
    }).collect();
    // The odd-offset taps sum to exactly 0.5, so DC passes at unity.
    let odd: f64 = h.iter().enumerate().filter(|(k, _)| (*k as f64 - c) as i64 % 2 != 0).map(|(_, v)| v).sum();
    for (k, v) in h.iter_mut().enumerate() {
        if (k as f64 - c) as i64 % 2 != 0 {
            *v *= 0.5 / odd;
        }
    }
    h
}

/// Ring of the last `len` values, stored twice so the window is one contiguous slice (no modulo
/// per tap, and the dot products vectorize).
#[derive(Clone)]
struct Ring {
    buf: Vec<f32>,
    len: usize,
    w: usize,
}

impl Ring {
    fn new(len: usize) -> Self {
        Self { buf: vec![0.0; 2 * len.max(1)], len: len.max(1), w: 0 }
    }
    #[inline]
    fn push(&mut self, x: f32) {
        self.buf[self.w] = x;
        self.buf[self.w + self.len] = x;
        self.w += 1;
        if self.w == self.len {
            self.w = 0;
        }
    }
    /// The last `len` values, oldest first.
    #[inline]
    fn window(&self) -> &[f32] {
        &self.buf[self.w..self.w + self.len]
    }
    /// The value pushed `ago` pushes back (0 = the latest).
    #[inline]
    fn ago(&self, ago: usize) -> f32 {
        self.buf[self.w + self.len - 1 - ago]
    }
    fn clear(&mut self) {
        self.buf.fill(0.0);
    }
}

/// Dot product with eight running sums (lengths are multiples of 8), so it vectorizes.
#[inline]
fn dot(c: &[f32], w: &[f32]) -> f32 {
    let mut acc = [0.0f32; 8];
    for (cc, ww) in c.chunks_exact(8).zip(w.chunks_exact(8)) {
        for k in 0..8 {
            acc[k] += cc[k] * ww[k];
        }
    }
    acc.iter().sum()
}

/// One 2x stage for one channel: a polyphase interpolator and a polyphase decimator.
#[derive(Clone)]
struct Stage {
    /// h[2i], the nonzero branch (symmetric, so window order needs no reversal), zero-padded at
    /// the old end to a multiple of 8.
    even: Vec<f32>,
    /// The same taps doubled, for the interpolator's gain of 2.
    even2: Vec<f32>,
    /// (c - 1) / 2: the pure-delay branch.
    half: usize,
    up: Ring,
    down_odd: Ring,
    down_even: Ring,
}

impl Stage {
    fn new(taps: usize) -> Self {
        let h = halfband(taps);
        let branch: Vec<f32> = h.iter().step_by(2).map(|&v| v as f32).collect();
        let padded = branch.len().div_ceil(8) * 8;
        let mut even = vec![0.0f32; padded - branch.len()];
        even.extend(&branch);
        let even2 = even.iter().map(|v| 2.0 * v).collect();
        let half = ((taps - 1) / 2 - 1) / 2;
        Self { up: Ring::new(padded), down_odd: Ring::new(padded), down_even: Ring::new(half + 1), even, even2, half }
    }

    /// Round-trip delay in samples of the lower rate: c / 2 up, (c - 1) / 2 down (the decimator
    /// keeps the odd high-rate sample), with c = (taps - 1) / 2.
    fn delay(taps: usize) -> f64 {
        (taps - 1) as f64 / 2.0 - 0.5
    }

    #[inline]
    fn up(&mut self, x: f32) -> (f32, f32) {
        self.up.push(x);
        (dot(&self.even2, self.up.window()), self.up.ago(self.half))
    }

    #[inline]
    fn down(&mut self, z0: f32, z1: f32) -> f32 {
        self.down_odd.push(z1);
        self.down_even.push(z0);
        dot(&self.even, self.down_odd.window()) + 0.5 * self.down_even.ago(self.half)
    }

    fn clear(&mut self) {
        self.up.clear();
        self.down_odd.clear();
        self.down_even.clear();
    }
}

/// First-order IIR (for the tape emphasis and its exact inverse).
#[derive(Clone, Copy, Default)]
struct FirstOrder {
    b0: f64,
    b1: f64,
    a1: f64,
    x1: f64,
    y1: f64,
}

impl FirstOrder {
    #[inline]
    fn run(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.b1 * self.x1 - self.a1 * self.y1;
        self.x1 = x;
        self.y1 = y;
        y
    }
    fn inverse(&self) -> Self {
        Self { b0: 1.0 / self.b0, b1: self.a1 / self.b0, a1: self.b1 / self.b0, ..Default::default() }
    }
}

/// The oversampling chain's total delay in base samples, and the pre-shaper pads per mode.
fn delays() -> (usize, [usize; 4]) {
    let mut totals = [0.0f64; 4];
    for s in 1..4 {
        totals[s] = totals[s - 1] + Stage::delay(STAGE_TAPS[s - 1]) / (1 << (s - 1)) as f64;
    }
    let latency = totals[3].ceil() as usize;
    // Oversampled modes also have the correction filter's one sample (at their rate); ADAA's
    // half sample (a quarter of a base sample at most) is left as it is.
    let pads = std::array::from_fn(|s| {
        let pad = (latency as f64 - totals[s]) * (1 << s) as f64;
        debug_assert!((pad - pad.round()).abs() < 1e-9);
        pad.round() as usize - usize::from(s > 0)
    });
    (latency, pads)
}

pub fn latency_samples() -> u32 {
    delays().0 as u32
}

struct Channel {
    low_cut: [OnePole; 2],
    emphasis: FirstOrder,
    deemphasis: FirstOrder,
    stages: [Stage; 3],
    pad: Ring,
    last: f64,
    /// The shaper's antiderivative at `last` (ADAA needs it every sample).
    last_integral: f64,
    fix: [f64; 2],
    dc: OnePole,
    tilt: OnePole,
    dry: DelayLine,
}

pub struct Saturation {
    rate: f32,
    fresh: bool,
    channels: [Channel; 2],
    latency: usize,
    pads: [usize; 4],
    /// The oversampling mode that runs; a new one waits for the wet path to fade out.
    mode: usize,
    fade: f32,
    drive: Smoother,
    bias: Smoother,
    tone: Smoother,
    gain: Smoother,
    mix: Smoother,
    gain_key: (usize, f32, f32, bool),
    gain_target: f32,
}

impl Dsp for Saturation {
    fn new(rate: f32) -> Self {
        let (latency, pads) = delays();
        // Tape emphasis: 1 + k·(1 - lowpass), from the TPT one-pole as a first-order section.
        let g = (std::f32::consts::PI * EMPHASIS_HZ / rate).tan() as f64;
        let emphasis = FirstOrder { b0: (1.0 + g + EMPHASIS_K) / (1.0 + g), b1: -(1.0 - g + EMPHASIS_K) / (1.0 + g), a1: -(1.0 - g) / (1.0 + g), ..Default::default() };
        let channel = || {
            let mut dc = OnePole::default();
            dc.set(5.0, rate);
            let mut tilt = OnePole::default();
            tilt.set(TILT_HZ, rate);
            Channel {
                low_cut: [OnePole::default(); 2],
                emphasis,
                deemphasis: emphasis.inverse(),
                stages: std::array::from_fn(|s| Stage::new(STAGE_TAPS[s])),
                pad: Ring::new(64),
                last: 0.0,
                last_integral: 0.0,
                fix: [0.0; 2],
                dc,
                tilt,
                dry: DelayLine::new(latency + 1),
            }
        };
        Self {
            rate,
            fresh: true,
            channels: [channel(), channel()],
            latency,
            pads,
            mode: 1,
            fade: 1.0,
            drive: Smoother::new(30.0, rate, 0.0),
            bias: Smoother::new(30.0, rate, 0.0),
            tone: Smoother::new(30.0, rate, 0.0),
            gain: Smoother::new(30.0, rate, 1.0),
            mix: Smoother::new(20.0, rate, 1.0),
            gain_key: (usize::MAX, 0.0, 0.0, false),
            gain_target: 1.0,
        }
    }

    fn reset(&mut self) {
        for ch in &mut self.channels {
            for s in &mut ch.stages {
                s.clear();
            }
            ch.pad.clear();
            ch.dry.clear();
            ch.last = 0.0;
            ch.last_integral = 0.0;
            ch.fix = [0.0; 2];
            ch.low_cut.iter_mut().for_each(OnePole::reset);
            ch.dc.reset();
            ch.tilt.reset();
            ch.emphasis.x1 = 0.0;
            ch.emphasis.y1 = 0.0;
            ch.deemphasis.x1 = 0.0;
            ch.deemphasis.y1 = 0.0;
        }
        self.fresh = true;
    }

    fn process(&mut self, p: &[f32], left: &mut [f32], right: &mut [f32], _ctx: &Ctx) {
        let shape = Shape::from_plain(p[param::SHAPE]);
        let auto = p[param::AUTO_GAIN] >= 0.5;
        let key = (shape as usize, p[param::DRIVE], p[param::BIAS], auto);
        if key != self.gain_key {
            // Both ends of the ADAA difference must use the same curve.
            if !self.fresh && key.0 != self.gain_key.0 {
                for ch in &mut self.channels {
                    ch.last_integral = shape.integral(ch.last);
                }
            }
            self.gain_key = key;
            self.gain_target = if auto { auto_gain(shape, p[param::DRIVE], p[param::BIAS]) } else { 1.0 };
        }
        let targets = [p[param::DRIVE], p[param::BIAS] / 100.0 * BIAS_SCALE, p[param::TONE] / 100.0 * TILT_DB, self.gain_target, p[param::MIX] / 100.0];
        let fresh = self.fresh;
        for (s, t) in [&mut self.drive, &mut self.bias, &mut self.tone, &mut self.gain, &mut self.mix].into_iter().zip(targets) {
            if fresh { s.reset(t) } else { s.set(t) }
        }
        let wanted = (p[param::OVERSAMPLING] as usize).min(3);
        if fresh {
            self.mode = wanted;
            self.fade = 1.0;
        }
        self.fresh = false;
        let low_cut = p[param::LOW_CUT] > LOW_CUT_OFF_HZ;
        for ch in &mut self.channels {
            for f in &mut ch.low_cut {
                f.set(p[param::LOW_CUT], self.rate);
            }
        }
        let fade_step = 1.0 / (FADE_MS * 0.001 * self.rate);
        let tape = shape == Shape::Tape;

        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let (drive, bias, tone, gain, mix) = (self.drive.next(), self.bias.next() as f64, self.tone.next(), self.gain.next(), self.mix.next());
            // A new oversampling mode fades the wet path out, switches, and fades it back in.
            if wanted != self.mode {
                self.fade = (self.fade - fade_step).max(0.0);
                if self.fade == 0.0 {
                    self.mode = wanted;
                    for ch in &mut self.channels {
                        ch.stages.iter_mut().for_each(Stage::clear);
                        ch.pad.clear();
                        // The empty chain feeds silence plus bias at the new rate.
                        ch.last = bias;
                        ch.last_integral = shape.integral(bias);
                        ch.fix = [0.0; 2];
                    }
                }
            } else {
                self.fade = (self.fade + fade_step).min(1.0);
            }
            let (stages, pad) = (self.mode, self.pads[self.mode]);
            let factor = 1usize << stages;
            let g = db_to_gain(drive) as f64;
            let offset = shape.apply(bias);
            let (low, high) = (db_to_gain(-tone), db_to_gain(tone));
            let fade = 0.5 - 0.5 * (std::f32::consts::PI * self.fade).cos();
            for (ch, sample) in self.channels.iter_mut().zip([l, r]) {
                let x = *sample;
                ch.dry.push(x);
                let mut v = x;
                if low_cut {
                    for f in &mut ch.low_cut {
                        v = f.highpass(v);
                    }
                }
                let mut v = v as f64;
                if tape {
                    v = ch.emphasis.run(v);
                }
                let mut buf = [0.0f32; 8];
                buf[0] = v as f32;
                for s in 0..stages {
                    // Each stage needs its input in time order.
                    let mut next = [0.0f32; 8];
                    for j in 0..1 << s {
                        let (a, b) = ch.stages[s].up(buf[j]);
                        next[2 * j] = a;
                        next[2 * j + 1] = b;
                    }
                    buf = next;
                }
                for y in buf.iter_mut().take(factor) {
                    ch.pad.push(*y);
                    let u = g * ch.pad.ago(pad) as f64 + bias;
                    *y = if stages == 0 {
                        (shape.apply(u) - offset) as f32
                    } else {
                        // ADAA (in f64: the difference of antiderivatives cancels), then the 3-tap
                        // correction of its cos(w/2) high-frequency loss.
                        let integral = shape.integral(u);
                        let d = u - ch.last;
                        let shaped = if d.abs() > 1e-6 { (integral - ch.last_integral) / d } else { shape.apply(0.5 * (u + ch.last)) };
                        ch.last = u;
                        ch.last_integral = integral;
                        let s0 = shaped - offset;
                        let out = -ADAA_FIX * s0 + (1.0 + 2.0 * ADAA_FIX) * ch.fix[0] - ADAA_FIX * ch.fix[1];
                        ch.fix = [s0, ch.fix[0]];
                        out as f32
                    };
                }
                for s in (0..stages).rev() {
                    for j in 0..1 << s {
                        buf[j] = ch.stages[s].down(buf[2 * j], buf[2 * j + 1]);
                    }
                }
                let mut y = buf[0] as f64;
                if tape {
                    y = ch.deemphasis.run(y);
                }
                let y = ch.dc.highpass(y as f32);
                let lo = ch.tilt.lowpass(y);
                let wet = (lo * low + (y - lo) * high) * gain;
                let dry = ch.dry.tap(self.latency);
                *sample = dry + mix * (fade * wet - dry);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MiniSaturation;
    use mini_plug::mini_core::Telemetry;
    use mini_plug::mini_ui::spectrum::fft;
    use mini_plug::Plugin;

    /// 8192 samples at 40960 Hz: 5 Hz bins, so 5 kHz harmonics sit exactly on bins.
    const RATE: f32 = 40960.0;
    const N: usize = 8192;

    fn params(set: &[(usize, f32)]) -> Vec<f32> {
        let mut p: Vec<f32> = MiniSaturation::PARAMS.iter().map(|d| d.default).collect();
        for &(i, v) in set {
            p[i] = v;
        }
        p
    }

    fn run(p: &[f32], input: &[f32]) -> Vec<f32> {
        let mut dsp = Saturation::new(RATE);
        let telemetry = Telemetry::default();
        let ctx = Ctx { tempo: 120.0, telemetry: &telemetry, audition: 0, latency: 0 };
        let (mut l, mut r) = (input.to_vec(), input.to_vec());
        for start in (0..l.len()).step_by(256) {
            let end = (start + 256).min(l.len());
            dsp.process(p, &mut l[start..end], &mut r[start..end], &ctx);
        }
        l
    }

    fn sine(freq: f32, amp: f32, n: usize) -> Vec<f32> {
        (0..n).map(|i| ((i as f64 * freq as f64 / RATE as f64).fract() * std::f64::consts::TAU).sin() as f32 * amp).collect()
    }

    /// Hann-windowed magnitude spectrum (dB) of the last N samples.
    fn spectrum(x: &[f32]) -> Vec<f32> {
        let tail = &x[x.len() - N..];
        let mut re: Vec<f32> = tail.iter().enumerate().map(|(i, v)| v * (0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / N as f32).cos())).collect();
        let mut im = vec![0.0; N];
        fft(&mut re, &mut im);
        (0..N / 2).map(|i| 20.0 * re[i].hypot(im[i]).max(1e-12).log10()).collect()
    }

    /// Harmonic levels (dB re the fundamental) of a sine at `bin`.
    fn harmonics(spec: &[f32], bin: usize, count: usize) -> Vec<f32> {
        (1..=count).filter(|h| h * bin < N / 2).map(|h| spec[h * bin] - spec[bin]).collect()
    }

    #[test]
    fn symmetric_shapes_make_odd_harmonics_and_tube_or_bias_add_even_ones() {
        let input = sine(500.0, TEST_LEVEL, N * 2);
        for shape in [0.0, 2.0, 3.0] {
            let h = harmonics(&spectrum(&run(&params(&[(param::SHAPE, shape), (param::DRIVE, 24.0)]), &input)), 100, 6);
            assert!(h[2] > -50.0, "shape {shape}: no 3rd harmonic ({:.1})", h[2]);
            assert!(h[1] < -70.0 && h[3] < -70.0, "shape {shape}: even harmonics {:.1} {:.1}", h[1], h[3]);
        }
        let tube = harmonics(&spectrum(&run(&params(&[(param::SHAPE, 1.0), (param::DRIVE, 12.0)]), &input)), 100, 3);
        let biased = harmonics(&spectrum(&run(&params(&[(param::SHAPE, 0.0), (param::DRIVE, 12.0), (param::BIAS, 40.0)]), &input)), 100, 3);
        assert!(tube[1] > -30.0 && biased[1] > -30.0, "2nd harmonic: tube {:.1}, biased tape {:.1}", tube[1], biased[1]);
        // DC removal: the asymmetric shape leaves no offset.
        let out = run(&params(&[(param::SHAPE, 1.0), (param::DRIVE, 24.0), (param::BIAS, 60.0)]), &input);
        let mean = out[N..].iter().sum::<f32>() / N as f32;
        assert!(mean.abs() < 1e-3, "DC {mean}");
    }

    #[test]
    fn oversampling_pushes_the_aliases_of_a_driven_5_khz_sine_down() {
        // Everything that is not a multiple of 5 kHz is an alias folded back from above Nyquist.
        let input = sine(5000.0, 0.5, N * 2);
        let worst_alias = |os: f32| {
            let spec = spectrum(&run(&params(&[(param::SHAPE, 3.0), (param::DRIVE, 36.0), (param::OVERSAMPLING, os), (param::AUTO_GAIN, 0.0)]), &input));
            let fundamental = spec[1000];
            (20..N / 2).filter(|i| (i % 1000).min(1000 - i % 1000) > 4).map(|i| spec[i] - fundamental).fold(-200.0f32, f32::max)
        };
        // A hard-clipped 5 kHz sine is close to a square: at 4x its 29th harmonic (145 kHz) folds
        // onto 18.8 kHz, which first-order ADAA brings down to about -48 dB; 8x clears -65 dB.
        let (off, x4, x8) = (worst_alias(0.0), worst_alias(2.0), worst_alias(3.0));
        assert!(x4 < -45.0, "4x: worst alias {x4:.1} dB");
        assert!(x8 < -65.0, "8x: worst alias {x8:.1} dB");
        assert!(off > x4 + 25.0, "off {off:.1} vs 4x {x4:.1}");
    }

    #[test]
    fn auto_gain_keeps_the_level_while_drive_rises() {
        let input = sine(500.0, TEST_LEVEL, N * 2);
        let rms = |x: &[f32]| (x[N..].iter().map(|v| v * v).sum::<f32>() / N as f32).sqrt();
        let reference = rms(&input);
        for shape in 0..5 {
            for drive in [0.0, 12.0, 24.0, 36.0] {
                let out = run(&params(&[(param::SHAPE, shape as f32), (param::DRIVE, drive)]), &input);
                let db = 20.0 * (rms(&out) / reference).log10();
                assert!(db.abs() < 0.5, "shape {shape} drive {drive}: {db:.2} dB");
            }
        }
    }

    #[test]
    fn quiet_signals_pass_clean_and_the_latency_is_the_same_in_every_mode() {
        // -40 dBFS through 0 dB of tape drive: the curve is linear there.
        let input = sine(500.0, 0.01, N * 2);
        let h = harmonics(&spectrum(&run(&params(&[(param::DRIVE, 0.0), (param::AUTO_GAIN, 0.0)]), &input)), 100, 5);
        assert!(h[1..].iter().all(|&v| v < -70.0), "harmonics {h:?}");
        for os in 0..4 {
            let mut impulse = vec![0.0; 400];
            impulse[0] = 0.01;
            let out = run(&params(&[(param::DRIVE, 0.0), (param::OVERSAMPLING, os as f32), (param::AUTO_GAIN, 0.0)]), &impulse);
            // Energy centroid: ADAA adds half a sample at the shaper's rate (0.5 at most).
            let energy: f32 = out.iter().map(|v| v * v).sum();
            let centroid = out.iter().enumerate().map(|(i, v)| i as f32 * v * v).sum::<f32>() / energy;
            assert!((centroid - latency_samples() as f32).abs() <= 0.55, "mode {os}: centroid {centroid}");
        }
        assert_eq!(MiniSaturation::latency(&[], 48000.0), latency_samples());

        // Enabling oversampling on biased silence must not inject an impulse.
        let mut dsp = Saturation::new(RATE);
        let telemetry = Telemetry::default();
        let ctx = Ctx { tempo: 120.0, telemetry: &telemetry, audition: 0, latency: latency_samples() };
        let mut p = params(&[(param::SHAPE, 3.0), (param::BIAS, 50.0), (param::OVERSAMPLING, 0.0), (param::AUTO_GAIN, 0.0)]);
        let (mut l, mut r) = ([0.0; 512], [0.0; 512]);
        dsp.process(&p, &mut l, &mut r, &ctx);
        p[param::OVERSAMPLING] = 2.0;
        dsp.process(&p, &mut l, &mut r, &ctx);
        assert!(l.iter().chain(&r).all(|&v| v == 0.0));

        // A small bias step makes successive inputs nearly equal as Hard Clip changes to Fold.
        p[param::BIAS] = 60.0;
        p[param::SHAPE] = 4.0;
        dsp.process(&p, &mut l, &mut r, &ctx);
        assert!(l.iter().chain(&r).all(|v| v.abs() < 1e-3));
    }

    #[test]
    fn tone_tilts_around_1_khz() {
        let level = |tone: f32, f: f32| {
            let input = sine(f, 0.01, N * 2);
            let out = run(&params(&[(param::DRIVE, 0.0), (param::AUTO_GAIN, 0.0), (param::TONE, tone)]), &input);
            let bin = (f / 5.0) as usize;
            spectrum(&out)[bin] - spectrum(&input)[bin]
        };
        assert!(level(0.0, 100.0).abs() < 0.1 && level(0.0, 10000.0).abs() < 0.1);
        assert!(level(100.0, 10000.0) > 5.0 && level(100.0, 100.0) < -5.0);
        assert!(level(-100.0, 10000.0) < -5.0 && level(-100.0, 100.0) > 5.0);
    }
}



/// CPU per mode: `cargo test --release -p mini-saturation -- --ignored cpu --nocapture`.
#[cfg(test)]
mod cpu {
    use super::*;
    use mini_plug::mini_core::Telemetry;
    use mini_plug::Plugin;

    #[test]
    #[ignore]
    fn cpu() {
        let rate = 48000.0;
        let telemetry = Telemetry::default();
        let ctx = Ctx { tempo: 120.0, telemetry: &telemetry, audition: 0, latency: 0 };
        for os in 0..4 {
            let mut p: Vec<f32> = crate::MiniSaturation::PARAMS.iter().map(|d| d.default).collect();
            p[param::OVERSAMPLING] = os as f32;
            p[param::DRIVE] = 24.0;
            let mut dsp = Saturation::new(rate);
            let (mut l, mut r) = (vec![0.0f32; 512], vec![0.0f32; 512]);
            let seconds = 10;
            let start = std::time::Instant::now();
            for block in 0..(seconds * 48000 / 512) {
                for (i, (a, b)) in l.iter_mut().zip(r.iter_mut()).enumerate() {
                    *a = ((block * 512 + i) as f32 * 0.0577).sin() * 0.5;
                    *b = *a;
                }
                dsp.process(&p, &mut l, &mut r, &ctx);
            }
            let used = start.elapsed().as_secs_f64() / seconds as f64 * 100.0;
            println!("oversampling {os}: {used:.2} % of one core (stereo, 48 kHz)");
        }
    }
}
