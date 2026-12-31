//! Modulated, cubic-interpolated delay lines: 1 to 4 voices with the R channel offset by
//! Stereo Phase, feedback taken from voice 1, and a soft high cut
//! on the wet signal and in the loop (bucket-brigade-like warmth).
//!
//! Each voice sweeps between Delay (LFO at +1) and Delay · (1 - 0.95 · Depth) (LFO at -1).
//! Chorus spreads the voices evenly in phase. Flanger shortens delays above 3 ms. Vibrato
//! locks the voices to one LFO per side. Mix, feedback and voice count stay independent.

use std::f32::consts::{PI, TAU};

use mini_dsp::{DelayLine, Noise, OnePole, Smoother};
use mini_plug::mini_core::{choice_beats, Ctx, Dsp};

use crate::{param, PARAMS};

pub const MAX_VOICES: usize = 4;
/// Longest delay: 40 ms plus the voice offsets.
const MAX_MS: f32 = 52.0;
/// How much of Delay the sweep can take away at 100 % Depth.
pub const SWEEP: f32 = 0.95;
/// Feedback at ±100 %.
pub const FEEDBACK_MAX: f32 = 0.95;
/// Per-voice offsets of the center delay at 100 % Spread (a fixed, uneven detune).
pub const VOICE_OFFSET: [f32; MAX_VOICES] = [0.0, 0.18, -0.13, 0.31];
/// Pan positions per voice count at 100 % Spread (-1 left, 1 right).
pub(super) const PANS: [[f32; MAX_VOICES]; MAX_VOICES] = [[0.0; 4], [-1.0, 1.0, 0.0, 0.0], [-1.0, 1.0, 0.0, 0.0], [-1.0, 1.0, -0.4, 0.4]];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Chorus,
    Flanger,
    Vibrato,
}

impl Mode {
    pub fn from_plain(v: f32) -> Self {
        [Mode::Chorus, Mode::Flanger, Mode::Vibrato][(v as usize).min(2)]
    }

    /// Keep short comb timings exact. Above 3 ms, compress 10:1 so Delay still automates.
    pub(super) fn delay_ms(self, ms: f32) -> f32 {
        match self {
            Mode::Flanger if ms > 3.0 => 3.0 + (ms - 3.0) * 0.1,
            _ => ms,
        }
    }
}

/// LFO rate in Hz, from the knob or the synced note.
pub fn rate_hz(p: &[f32], tempo: f32) -> f32 {
    if p[param::SYNC] >= 0.5 {
        tempo / 60.0 / choice_beats(&PARAMS[param::NOTE], p[param::NOTE])
    } else {
        p[param::RATE]
    }
}

pub fn voices(p: &[f32]) -> usize {
    (p[param::VOICES] as usize + 1).min(MAX_VOICES)
}

/// A voice's delay in ms for an LFO value in -1..1.
#[inline]
pub fn voice_delay(delay_ms: f32, depth: f32, spread: f32, voice: usize, lfo: f32) -> f32 {
    let center = delay_ms * (1.0 + spread * VOICE_OFFSET[voice]);
    center * (1.0 - SWEEP * depth * (1.0 - lfo) * 0.5)
}

/// Magnitude in dB of dry + wet at `freq` for the given voice delays (ms), feedback and mix:
/// the comb filter of this moment (the high cut is left out).
pub fn comb_db(delays_ms: &[f32], feedback: f32, mix: f32, freq: f32) -> f32 {
    let w = TAU * freq * 0.001;
    let norm = 1.0 / (delays_ms.len() as f32).sqrt();
    let (mut re, mut im) = (0.0f32, 0.0f32);
    for &d in delays_ms {
        re += (w * d).cos() * norm;
        im -= (w * d).sin() * norm;
    }
    // Feedback from voice 1: the line carries x / (1 - fb · e^{-jwd1}).
    let fb = feedback * FEEDBACK_MAX;
    let (dr, di) = (1.0 - fb * (w * delays_ms[0]).cos(), fb * (w * delays_ms[0]).sin());
    let den = dr * dr + di * di;
    let (wr, wi) = ((re * dr + im * di) / den, (im * dr - re * di) / den);
    let (tr, ti) = (1.0 - mix + mix * wr, mix * wi);
    10.0 * (tr * tr + ti * ti).max(1e-12).log10()
}

/// Smooth random LFO: a new target every cycle, reached with a cosine glide.
#[derive(Clone, Copy)]
struct Random {
    from: f32,
    to: f32,
}

pub struct Chorus {
    rate: f32,
    fresh: bool,
    lines: [DelayLine; 2],
    feedback_state: [f32; 2],
    loop_cut: [OnePole; 2],
    wet_cut: [[OnePole; 2]; 2],
    phase: f32,
    random: [Random; MAX_VOICES * 2],
    noise: Noise,
    delay: Smoother,
    depth: Smoother,
    spread: Smoother,
    feedback: Smoother,
    mix: Smoother,
    stereo: Smoother,
    vibrato: Smoother,
}

/// Periodic shapes at a phase in cycles. Random starts at zero until its first wrap.
pub(super) fn initial_lfo(shape: usize, phase: f32) -> f32 {
    let ph = phase - phase.floor();
    match shape {
        0 => (TAU * ph).sin(),
        1 => 1.0 - 4.0 * (ph - 0.5).abs(),
        _ => 0.0,
    }
}

impl Chorus {
    fn lfo(&self, shape: usize, phase: f32, slot: usize) -> f32 {
        if shape < 2 {
            return initial_lfo(shape, phase);
        }
        let ph = phase - phase.floor();
        let r = self.random[slot];
        r.from + (r.to - r.from) * (0.5 - 0.5 * (PI * ph).cos())
    }
}

impl Dsp for Chorus {
    fn new(rate: f32) -> Self {
        let max = (MAX_MS * 0.001 * rate) as usize + 8;
        Self {
            rate,
            fresh: true,
            lines: [DelayLine::new(max), DelayLine::new(max)],
            feedback_state: [0.0; 2],
            loop_cut: [OnePole::default(); 2],
            wet_cut: [[OnePole::default(); 2]; 2],
            phase: 0.0,
            random: [Random { from: 0.0, to: 0.0 }; MAX_VOICES * 2],
            noise: Noise::new(0xc401),
            delay: Smoother::new(60.0, rate, 7.0),
            depth: Smoother::new(30.0, rate, 0.5),
            spread: Smoother::new(30.0, rate, 0.7),
            feedback: Smoother::new(30.0, rate, 0.0),
            mix: Smoother::new(20.0, rate, 0.5),
            stereo: Smoother::new(30.0, rate, 0.25),
            vibrato: Smoother::new(30.0, rate, 0.0),
        }
    }

    fn reset(&mut self) {
        for line in &mut self.lines {
            line.clear();
        }
        self.feedback_state = [0.0; 2];
        for f in self.loop_cut.iter_mut().chain(self.wet_cut.iter_mut().flatten()) {
            f.reset();
        }
        self.phase = 0.0;
        self.fresh = true;
    }

    fn process(&mut self, p: &[f32], left: &mut [f32], right: &mut [f32], ctx: &Ctx) {
        let rate = self.rate;
        let mode = Mode::from_plain(p[param::MODE]);
        let fresh = self.fresh;
        for (s, t) in [
            (&mut self.delay, mode.delay_ms(p[param::DELAY])),
            (&mut self.depth, p[param::DEPTH] / 100.0),
            (&mut self.spread, p[param::SPREAD] / 100.0),
            (&mut self.feedback, p[param::FEEDBACK] / 100.0 * FEEDBACK_MAX),
            (&mut self.mix, p[param::MIX] / 100.0),
            (&mut self.stereo, p[param::STEREO_PHASE] / 360.0),
            (&mut self.vibrato, if mode == Mode::Vibrato { 1.0 } else { 0.0 }),
        ] {
            if fresh { s.reset(t) } else { s.set(t) }
        }
        self.fresh = false;
        for f in self.loop_cut.iter_mut().chain(self.wet_cut.iter_mut().flatten()) {
            f.set(p[param::HIGH_CUT], rate);
        }
        let n = voices(p);
        let shape = p[param::LFO_SHAPE] as usize;
        let step = rate_hz(p, ctx.tempo) / rate;
        let norm = 1.0 / (n as f32).sqrt();
        let samples_per_ms = 0.001 * rate;
        let mut last = [[0.0f32; MAX_VOICES]; 2];

        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let (delay, depth, spread, feedback, mix, stereo) = (self.delay.next(), self.depth.next(), self.spread.next(), self.feedback.next(), self.mix.next(), self.stereo.next());
            let vibrato = self.vibrato.next();
            let before = self.phase;
            self.phase += step;
            if self.phase >= 1.0 {
                self.phase -= 1.0;
            }
            // Random LFO: each voice and side picks a new target when its own phase wraps.
            if shape == 2 {
                for v in 0..n {
                    for c in 0..2 {
                        let offset = v as f32 / n as f32 + c as f32 * stereo;
                        if (before + offset).floor() != (before + step + offset).floor() {
                            let slot = v * 2 + c;
                            self.random[slot] = Random { from: self.random[slot].to, to: self.noise.next() };
                        }
                    }
                }
            }
            let dry = [*l, *r];
            // Feedback from voice 1, read before the write so the loop is exactly its delay.
            let mut lead = [0.0; 2];
            for c in 0..2 {
                lead[c] = self.lfo(shape, self.phase + c as f32 * stereo, c);
                let ms = voice_delay(delay, depth, spread, 0, lead[c]);
                self.feedback_state[c] = self.loop_cut[c].lowpass(self.lines[c].read(ms * samples_per_ms - 1.0));
                self.lines[c].push(dry[c] + feedback * self.feedback_state[c]);
            }
            let mut wet = [0.0f32; 2];
            for v in 0..n {
                // Spread pans each voice: the near side keeps its tap, the far side fades.
                let pan = PANS[n - 1][v] * spread;
                let gains = [(1.0 - pan).min(1.0), (1.0 + pan).min(1.0)];
                for c in 0..2 {
                    // Glide into a shared sweep without resetting the LFOs, including Random.
                    let lfo = if v == 0 || vibrato == 1.0 {
                        lead[c]
                    } else {
                        let own = self.lfo(shape, self.phase + v as f32 / n as f32 + c as f32 * stereo, v * 2 + c);
                        own + vibrato * (lead[c] - own)
                    };
                    let ms = voice_delay(delay, depth, spread, v, lfo);
                    let tap = self.lines[c].read(ms * samples_per_ms);
                    last[c][v] = ms;
                    wet[c] += tap * gains[c] * norm;
                }
            }
            for c in 0..2 {
                let mut y = wet[c];
                for f in &mut self.wet_cut[c] {
                    y = f.lowpass(y);
                }
                wet[c] = y;
            }
            *l = dry[0] + mix * (wet[0] - dry[0]);
            *r = dry[1] + mix * (wet[1] - dry[1]);
        }
        // Voice delays for the editor: L in meters 0..4, R in 4..8 (0 = no voice).
        let m = &ctx.telemetry.meters;
        for v in 0..MAX_VOICES {
            m[v].set(if v < n { last[0][v] } else { 0.0 });
            m[4 + v].set(if v < n { last[1][v] } else { 0.0 });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MiniChorus;
    use mini_plug::mini_core::Telemetry;
    use mini_plug::Plugin;

    const RATE: f32 = 48000.0;

    fn params(set: &[(usize, f32)]) -> Vec<f32> {
        let mut p: Vec<f32> = MiniChorus::PARAMS.iter().map(|d| d.default).collect();
        for &(i, v) in set {
            p[i] = v;
        }
        p
    }

    fn run(p: &[f32], l: &mut [f32], r: &mut [f32], telemetry: &Telemetry, mut each: impl FnMut(usize, &Telemetry)) {
        let mut dsp = Chorus::new(RATE);
        let ctx = Ctx { tempo: 120.0, telemetry, audition: 0, latency: 0 };
        for start in (0..l.len()).step_by(64) {
            let end = (start + 64).min(l.len());
            dsp.process(p, &mut l[start..end], &mut r[start..end], &ctx);
            each(start, telemetry);
        }
    }

    fn sine(freq: f32, n: usize) -> Vec<f32> {
        (0..n).map(|i| ((i as f64 * freq as f64 / RATE as f64).fract() * std::f64::consts::TAU).sin() as f32 * 0.25).collect()
    }

    #[test]
    fn vibrato_depth_matches_the_delay_sweep() {
        // Pitch moves with the slope of the delay: peak deviation = sweep · 2π · rate.
        let (delay, depth, lfo) = (4.0, 40.0, 5.0);
        let p = params(&[(param::MODE, 2.0), (param::VOICES, 0.0), (param::DELAY, delay), (param::DEPTH, depth), (param::RATE, lfo), (param::MIX, 100.0), (param::HIGH_CUT, 20000.0)]);
        let (mut l, mut r) = (sine(1000.0, 96000), sine(1000.0, 96000));
        run(&p, &mut l, &mut r, &Telemetry::default(), |_, _| {});
        let mut crossings = vec![];
        for i in 9600..l.len() {
            if l[i - 1] < 0.0 && l[i] >= 0.0 {
                crossings.push(i as f32 - 1.0 + l[i - 1] / (l[i - 1] - l[i]));
            }
        }
        let periods: Vec<f32> = crossings.windows(2).map(|w| w[1] - w[0]).collect();
        let nominal = RATE / 1000.0;
        let deviation = periods.iter().fold(0.0f32, |m, &t| m.max((nominal / t - 1.0).abs()));
        let want = delay * 0.001 * SWEEP * depth / 100.0 * 0.5 * TAU * lfo;
        assert!((deviation / want - 1.0).abs() < 0.1, "deviation {deviation:.4}, theory {want:.4}");
    }

    #[test]
    fn the_flanger_comb_is_the_drawn_comb() {
        // Change only Mode. With the default stereo phase, the second right tap starts at
        // minimum delay in Chorus and follows the first tap's longer sweep in Vibrato.
        let first_echo = |mode| {
            let p = params(&[(param::MODE, mode)]);
            let mut l = [0.0; 512];
            l[0] = 1.0;
            let mut r = l;
            run(&p, &mut l, &mut r, &Telemetry::default(), |_, _| {});
            let first = |x: &[f32]| 1 + x[1..].iter().position(|v| v.abs() > 0.01).unwrap();
            (first(&l), first(&r))
        };
        let (left, right) = first_echo(0.0);
        assert!(first_echo(1.0).0 < left, "Flanger should shorten long delays");
        assert!(first_echo(2.0).1 > right, "Vibrato should lock the sweeps");

        // A still flanger (no depth): peaks at k / delay, notches halfway, as comb_db draws them.
        for feedback in [70.0, -70.0, 0.0] {
            let p = params(&[(param::MODE, 1.0), (param::VOICES, 0.0), (param::DELAY, 1.0), (param::DEPTH, 0.0), (param::FEEDBACK, feedback), (param::MIX, 50.0), (param::HIGH_CUT, 20000.0)]);
            for f in [500.0, 1000.0, 1500.0, 2000.0, 3000.0] {
                let (mut l, mut r) = (sine(f, 48000), sine(f, 48000));
                run(&p, &mut l, &mut r, &Telemetry::default(), |_, _| {});
                let rms = (l[24000..].iter().map(|v| v * v).sum::<f32>() / 24000.0).sqrt();
                let got = 20.0 * (rms / (0.25 / 2f32.sqrt())).log10();
                let want = comb_db(&[1.0], feedback / 100.0, 0.5, f);
                // Exact notches are only as deep as the wet high cut lets them be.
                let ok = if want < -30.0 { got < -30.0 } else { (got - want).abs() < 1.0 };
                assert!(ok, "fb {feedback} at {f}: measured {got:.2}, drawn {want:.2}");
            }
        }
    }

    #[test]
    fn a_wide_chorus_stays_mono_compatible() {
        let p = params(&[(param::VOICES, 3.0), (param::SPREAD, 100.0), (param::DEPTH, 60.0), (param::MIX, 50.0)]);
        let mut noise = Noise::new(7);
        let input: Vec<f32> = (0..96000).map(|_| noise.next() * 0.25).collect();
        let (mut l, mut r) = (input.clone(), input.clone());
        run(&p, &mut l, &mut r, &Telemetry::default(), |_, _| {});
        let (a, b) = (&l[24000..], &r[24000..]);
        let dot = |x: &[f32], y: &[f32]| x.iter().zip(y).map(|(p, q)| p * q).sum::<f32>();
        let correlation = dot(a, b) / (dot(a, a) * dot(b, b)).sqrt();
        let mono: Vec<f32> = a.iter().zip(b).map(|(p, q)| 0.5 * (p + q)).collect();
        let loss = 10.0 * (dot(&mono, &mono) / (0.5 * (dot(a, a) + dot(b, b)))).log10();
        assert!(correlation < 0.9, "not wide: correlation {correlation:.2}");
        assert!(loss > -3.0, "mono sum loses {loss:.1} dB");
    }

    #[test]
    fn delay_moves_glide_without_clicks() {
        let mut dsp = Chorus::new(RATE);
        let telemetry = Telemetry::default();
        let ctx = Ctx { tempo: 120.0, telemetry: &telemetry, audition: 0, latency: 0 };
        let mut p = params(&[(param::MIX, 100.0), (param::VOICES, 0.0), (param::DEPTH, 0.0)]);
        let (mut largest, mut prev, mut prev2) = (0.0f32, 0.0f32, 0.0f32);
        for block in 0..600 {
            p[param::DELAY] = if (block / 40) % 2 == 0 { 2.0 } else { 20.0 };
            let mut l: Vec<f32> = (0..64).map(|i| ((block * 64 + i) as f32 * 220.0 / RATE * TAU).sin() * 0.25).collect();
            let mut r = l.clone();
            dsp.process(&p, &mut l, &mut r, &ctx);
            for &v in &l {
                if block > 4 {
                    largest = largest.max((v - 2.0 * prev + prev2).abs());
                }
                prev2 = prev;
                prev = v;
            }
        }
        // The sine bends by (2π·220/48000)² · 0.25 ≈ 0.0002 per sample; a jump would bend by far more.
        assert!(largest < 0.002, "largest bend {largest}");
    }

    #[test]
    fn synced_lfo_follows_the_tempo_and_feedback_stays_bounded() {
        // 1/4 at 120 BPM: one sweep every 0.5 s (24000 samples).
        let p = params(&[(param::SYNC, 1.0), (param::NOTE, 6.0), (param::VOICES, 0.0)]);
        assert_eq!(rate_hz(&p, 120.0), 2.0);
        let (mut l, mut r) = (vec![0.0; 96000], vec![0.0; 96000]);
        let mut trace = vec![];
        run(&p, &mut l, &mut r, &Telemetry::default(), |start, t| trace.push((start, t.meters[0].get())));
        let peaks: Vec<usize> = trace.windows(3).filter(|w| w[1].1 > w[0].1 && w[1].1 >= w[2].1 && w[1].1 > 6.9).map(|w| w[1].0).collect();
        assert!(peaks.len() >= 3, "{peaks:?}");
        assert!((peaks[2] as i64 - peaks[1] as i64 - 24000).abs() <= 128, "period {}", peaks[2] - peaks[1]);

        // Full feedback either way: a burst rings and dies away, never grows.
        for fb in [100.0, -100.0] {
            let p = params(&[(param::MODE, 1.0), (param::FEEDBACK, fb), (param::DELAY, 2.0), (param::MIX, 100.0)]);
            let mut noise = Noise::new(3);
            let mut l: Vec<f32> = (0..96000).map(|i| if i < 4800 { noise.next() * 0.5 } else { 0.0 }).collect();
            let mut r = l.clone();
            run(&p, &mut l, &mut r, &Telemetry::default(), |_, _| {});
            let peak = l.iter().fold(0.0f32, |m, v| m.max(v.abs()));
            let end = l[90000..].iter().fold(0.0f32, |m, v| m.max(v.abs()));
            assert!(peak.is_finite() && peak < 4.0 && end < 1e-3, "fb {fb}: peak {peak}, end {end}");
        }
    }
}
