//! Shared DSP building blocks for the mini plugins. Everything here allocates only in `new`,
//! works per sample, and takes the sample rate as an input, so plugins stay sample-rate
//! independent and real-time safe.

use std::f32::consts::{PI, TAU};

pub fn db_to_gain(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

pub fn gain_to_db(gain: f32) -> f32 {
    20.0 * gain.max(1e-12).log10()
}

/// Sets flush-to-zero and denormals-are-zero for the current thread until dropped, then
/// restores the previous mode. Create one at the top of every audio callback.
pub struct DenormalGuard {
    #[cfg(target_arch = "x86_64")]
    saved: u32,
}

impl DenormalGuard {
    #[allow(deprecated)]
    pub fn new() -> Self {
        #[cfg(target_arch = "x86_64")]
        unsafe {
            use std::arch::x86_64::{_mm_getcsr, _mm_setcsr};
            let saved = _mm_getcsr();
            // FTZ (bit 15) and DAZ (bit 6).
            _mm_setcsr(saved | 0x8040);
            Self { saved }
        }
        #[cfg(not(target_arch = "x86_64"))]
        Self {}
    }
}

impl Default for DenormalGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for DenormalGuard {
    #[allow(deprecated)]
    fn drop(&mut self) {
        #[cfg(target_arch = "x86_64")]
        unsafe {
            std::arch::x86_64::_mm_setcsr(self.saved);
        }
    }
}

/// One-pole parameter smoother: reaches ~63 % of a step in `time_ms`.
#[derive(Clone, Copy)]
pub struct Smoother {
    value: f32,
    target: f32,
    coef: f32,
}

impl Smoother {
    pub fn new(time_ms: f32, sample_rate: f32, value: f32) -> Self {
        Self { value, target: value, coef: 1.0 - (-1.0 / (time_ms.max(0.01) * 0.001 * sample_rate)).exp() }
    }

    pub fn set(&mut self, target: f32) {
        self.target = target;
    }

    /// Jumps straight to `value` (after a reset or the first block).
    pub fn reset(&mut self, value: f32) {
        self.value = value;
        self.target = value;
    }

    #[inline]
    pub fn next(&mut self) -> f32 {
        let next = self.value + (self.target - self.value) * self.coef;
        // Snap once f32 can no longer move closer, so a settled smoother is exact and never denormal.
        self.value = if next == self.value || (self.target - next).abs() < 1e-6 { self.target } else { next };
        self.value
    }

    pub fn value(&self) -> f32 {
        self.value
    }
}

/// A circular delay line with a power-of-two length.
pub struct DelayLine {
    buf: Vec<f32>,
    mask: usize,
    pos: usize,
}

impl DelayLine {
    /// Room for at least `max_delay` samples of delay.
    pub fn new(max_delay: usize) -> Self {
        let len = (max_delay + 4).next_power_of_two();
        Self { buf: vec![0.0; len], mask: len - 1, pos: 0 }
    }

    pub fn clear(&mut self) {
        self.buf.fill(0.0);
    }

    pub fn max_delay(&self) -> usize {
        self.buf.len() - 4
    }

    #[inline]
    pub fn push(&mut self, x: f32) {
        self.pos = (self.pos + 1) & self.mask;
        self.buf[self.pos] = x;
    }

    /// The sample written `delay` pushes ago (0 = the latest).
    #[inline]
    pub fn tap(&self, delay: usize) -> f32 {
        self.buf[(self.pos.wrapping_sub(delay)) & self.mask]
    }

    /// Fractional read with cubic Hermite interpolation (smooth under modulation).
    #[inline]
    pub fn read(&self, delay: f32) -> f32 {
        let delay = delay.clamp(1.0, (self.max_delay() - 2) as f32);
        let whole = delay as usize;
        let t = delay - whole as f32;
        let (xm1, x0, x1, x2) = (self.tap(whole - 1), self.tap(whole), self.tap(whole + 1), self.tap(whole + 2));
        let c1 = 0.5 * (x1 - xm1);
        let c2 = xm1 - 2.5 * x0 + 2.0 * x1 - 0.5 * x2;
        let c3 = 0.5 * (x2 - xm1) + 1.5 * (x0 - x1);
        ((c3 * t + c2) * t + c1) * t + x0
    }
}

/// Topology-preserving one-pole filter giving low-pass and high-pass outputs.
#[derive(Clone, Copy, Default)]
pub struct OnePole {
    g: f32,
    s: f32,
}

impl OnePole {
    pub fn set(&mut self, cutoff: f32, sample_rate: f32) {
        let wc = (PI * (cutoff / sample_rate).min(0.49)).tan();
        self.g = wc / (1.0 + wc);
    }

    pub fn reset(&mut self) {
        self.s = 0.0;
    }

    #[inline]
    pub fn lowpass(&mut self, x: f32) -> f32 {
        let v = (x - self.s) * self.g;
        let y = v + self.s;
        self.s = y + v;
        y
    }

    #[inline]
    pub fn highpass(&mut self, x: f32) -> f32 {
        x - self.lowpass(x)
    }
}

/// Schroeder all-pass diffuser over a delay line.
pub struct Allpass {
    line: DelayLine,
}

impl Allpass {
    pub fn new(max_delay: usize) -> Self {
        Self { line: DelayLine::new(max_delay) }
    }

    pub fn clear(&mut self) {
        self.line.clear();
    }

    #[inline]
    pub fn process(&mut self, x: f32, delay: f32, gain: f32) -> f32 {
        let delayed = self.line.read(delay);
        let v = x + gain * delayed;
        self.line.push(v);
        delayed - gain * v
    }
}

/// Sine/cosine LFO with a free-running phase in 0..1.
#[derive(Clone, Copy, Default)]
pub struct Lfo {
    pub phase: f32,
}

impl Lfo {
    #[inline]
    pub fn next(&mut self, rate_hz: f32, sample_rate: f32) -> f32 {
        let out = (self.phase * TAU).sin();
        self.phase += rate_hz / sample_rate;
        if self.phase >= 1.0 {
            self.phase -= 1.0;
        }
        out
    }
}

/// Small xorshift noise source for modulation (deterministic, allocation-free).
#[derive(Clone, Copy)]
pub struct Noise(u32);

impl Noise {
    pub fn new(seed: u32) -> Self {
        Self(seed.max(1))
    }

    /// Uniform in -1..1.
    #[inline]
    pub fn next(&mut self) -> f32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        (x as f32 / u32::MAX as f32) * 2.0 - 1.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delay_line_reads_integer_and_fractional_delays() {
        let mut line = DelayLine::new(64);
        for i in 0..64 {
            line.push(i as f32);
        }
        assert_eq!(line.tap(0), 63.0);
        assert_eq!(line.tap(10), 53.0);
        // A ramp is reproduced exactly by cubic interpolation.
        assert!((line.read(10.25) - 52.75).abs() < 1e-4);
    }

    #[test]
    fn smoother_settles_exactly() {
        let mut s = Smoother::new(5.0, 48000.0, 0.0);
        s.set(1.0);
        for _ in 0..48000 {
            s.next();
        }
        assert_eq!(s.value(), 1.0);
    }

    #[test]
    fn one_pole_lowpass_passes_dc_and_cuts_nyquist() {
        let mut f = OnePole::default();
        f.set(1000.0, 48000.0);
        let mut y = 0.0;
        for _ in 0..10000 {
            y = f.lowpass(1.0);
        }
        assert!((y - 1.0).abs() < 1e-4);
        let mut peak: f32 = 0.0;
        for i in 0..10000 {
            let x = if i % 2 == 0 { 1.0 } else { -1.0 };
            let y = f.lowpass(x);
            if i > 1000 {
                peak = peak.max(y.abs());
            }
        }
        assert!(peak < 0.05, "{peak}");
    }
}
