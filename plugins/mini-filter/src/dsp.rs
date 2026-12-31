//! Zero-delay-feedback (topology-preserving) analog filter models: a state-variable filter for
//! 12 dB/oct and a transistor ladder for 24 dB/oct, with a tanh stage in the ladder loop so the
//! resonance sings but stays bounded. 48 dB/oct adds a second, non-resonant 4-pole cascade.
//! Drive is a tanh stage before the filter. An LFO and an envelope follower move the cutoff in
//! octaves; the cutoff glides in the log domain, so sweeps have no zipper noise.

use std::f32::consts::PI;

use mini_dsp::{db_to_gain, Noise, Smoother};
use mini_plug::mini_core::{choice_beats, Ctx, Dsp};

use crate::{param, PARAMS};

/// Octaves of cutoff movement at ±100 % LFO Amount and Env Amount.
pub const LFO_OCTAVES: f32 = 3.0;
pub const ENV_OCTAVES: f32 = 5.0;
/// Modulation can take the cutoff below the knob's 20 Hz minimum.
pub(super) const MIN_CUTOFF: f32 = 10.0;
/// Envelope level that gives the full Env Amount (about -8 dBFS).
const ENV_FULL: f32 = 0.4;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Type {
    LowPass,
    BandPass,
    HighPass,
    Notch,
}

impl Type {
    pub fn from_plain(v: f32) -> Self {
        [Type::LowPass, Type::BandPass, Type::HighPass, Type::Notch][(v as usize).min(3)]
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Slope {
    Db12,
    Db24,
    Db48,
}

impl Slope {
    pub fn from_plain(v: f32) -> Self {
        [Slope::Db12, Slope::Db24, Slope::Db48][(v as usize).min(2)]
    }
}

/// State-variable resonance: Q from 0.707 to about 12.
pub fn svf_q(resonance: f32) -> f32 {
    0.707 * (1.0 + 16.0 * (resonance / 100.0).powf(1.6))
}

/// Ladder feedback: 0 to 3.9, linear in Resonance (it self-oscillates at 4). Measured on the
/// reference ladder in miniplay's host: its curves fit k = 3.9 x Resonance.
pub fn ladder_k(resonance: f32) -> f32 {
    3.9 * resonance / 100.0
}

/// The ladder loses bass as k rises (passband 1 / (1 + k)); most of it is given back, as the
/// reference does (about 2 dB lost at 90 %).
fn ladder_makeup(k: f32) -> f32 {
    (1.0 + k).powf(0.85)
}

/// The loop's tanh works on u / 3: clean at normal levels, it still bounds the resonance.
const LOOP_HEADROOM: f32 = 3.0;

/// LFO rate in Hz, from the knob or the synced note at the host tempo.
pub fn lfo_hz(p: &[f32], tempo: f32) -> f32 {
    if p[param::LFO_SYNC] >= 0.5 {
        tempo / 60.0 / choice_beats(&PARAMS[param::LFO_NOTE], p[param::LFO_NOTE])
    } else {
        p[param::LFO_RATE]
    }
}

/// The largest cutoff the models accept at `rate` (the tan prewarp grows without bound at Nyquist).
pub fn max_cutoff(rate: f32) -> f32 {
    (0.45 * rate).min(22000.0)
}

/// Pre-filter Drive: unity at 0 dB, then tanh with half of the drive given back, faded in over
/// the first 3 dB so automation has no step.
#[inline]
pub fn drive(x: f32, gain: f32, amount: f32) -> f32 {
    if amount <= 0.0 {
        return x;
    }
    x + amount * ((gain * x).tanh() / gain.sqrt() - x)
}

// ---------------------------------------------------------------------------------------------
// Response curves for the editor and the tests: the TPT models are the bilinear transform of
// their analog prototypes, so the digital response is the analog one at the prewarped frequency.

#[derive(Clone, Copy)]
struct C(f32, f32);

impl C {
    fn add(self, o: C) -> C {
        C(self.0 + o.0, self.1 + o.1)
    }
    fn mul(self, o: C) -> C {
        C(self.0 * o.0 - self.1 * o.1, self.0 * o.1 + self.1 * o.0)
    }
    fn scale(self, k: f32) -> C {
        C(self.0 * k, self.1 * k)
    }
    fn abs(self) -> f32 {
        self.0.hypot(self.1)
    }
}

/// Magnitude in dB of the filter at `freq` with the cutoff at `cutoff` (no Drive).
pub fn response_db(kind: Type, slope: Slope, resonance: f32, cutoff: f32, freq: f32, rate: f32) -> f32 {
    let cutoff = cutoff.clamp(MIN_CUTOFF, max_cutoff(rate));
    let w = (PI * (freq / rate).min(0.4999)).tan() / (PI * cutoff / rate).tan();
    let s = C(0.0, w);
    let one = C(1.0, 0.0);
    let s2 = s.mul(s);
    let gain = match slope {
        Slope::Db12 => {
            let r2 = 1.0 / svf_q(resonance);
            let d = s2.add(s.scale(r2)).add(one).abs();
            let n = match kind {
                Type::LowPass => 1.0,
                Type::HighPass => s2.abs(),
                Type::BandPass => s.scale(r2).abs(),
                Type::Notch => s2.add(one).abs(),
            };
            n / d
        }
        Slope::Db24 | Slope::Db48 => {
            let k = ladder_k(resonance);
            let p = one.add(s);
            let p4 = p.mul(p).mul(p).mul(p);
            let cascade = |kind: Type, k: f32| -> f32 {
                let d = p4.add(C(k, 0.0)).abs();
                match kind {
                    Type::LowPass => ladder_makeup(k) / d,
                    Type::HighPass => s2.mul(s2).abs() / d,
                    Type::BandPass => s2.scale(4.0 - k).abs() / d,
                    // x - normalized band-pass: (p⁴ + k - (4 - k)·s²) / (p⁴ + k)
                    Type::Notch => p4.add(C(k, 0.0)).add(s2.scale(-(4.0 - k))).abs() / d,
                }
            };
            let mut g = cascade(kind, k);
            if slope == Slope::Db48 {
                g *= cascade(kind, 0.0);
            }
            g
        }
    };
    20.0 * gain.max(1e-9).log10()
}

// ---------------------------------------------------------------------------------------------

/// TPT state-variable filter (one channel).
#[derive(Clone, Copy, Default)]
struct Svf {
    s1: f32,
    s2: f32,
}

impl Svf {
    #[inline]
    fn process(&mut self, x: f32, g: f32, r2: f32, kind: Type) -> f32 {
        let hp = (x - (r2 + g) * self.s1 - self.s2) / (1.0 + r2 * g + g * g);
        let v1 = g * hp;
        let bp = v1 + self.s1;
        self.s1 = bp + v1;
        let v2 = g * bp;
        let lp = v2 + self.s2;
        self.s2 = lp + v2;
        match kind {
            Type::LowPass => lp,
            Type::HighPass => hp,
            Type::BandPass => r2 * bp,
            Type::Notch => x - r2 * bp,
        }
    }
}

/// Four TPT one-pole stages with global feedback k (a transistor ladder). With `saturate`, the
/// stage input passes a tanh after the linear zero-delay solve, which bounds the resonance.
#[derive(Clone, Copy, Default)]
struct Ladder {
    s: [f32; 4],
}

impl Ladder {
    #[inline]
    fn process(&mut self, x: f32, big_g: f32, k: f32, kind: Type, saturate: bool) -> f32 {
        let b = 1.0 - big_g;
        // y4 = G⁴·u + S, from the stage states.
        let sum = ((b * self.s[0] * big_g + b * self.s[1]) * big_g + b * self.s[2]) * big_g + b * self.s[3];
        let g4 = big_g * big_g * big_g * big_g;
        let mut u = (x - k * sum) / (1.0 + k * g4);
        if saturate {
            u = LOOP_HEADROOM * (u / LOOP_HEADROOM).tanh();
        }
        let mut y = [0.0f32; 4];
        let mut input = u;
        for (i, st) in self.s.iter_mut().enumerate() {
            let v = (input - *st) * big_g;
            y[i] = v + *st;
            *st = y[i] + v;
            input = y[i];
        }
        let bp = 4.0 * (y[1] - 2.0 * y[2] + y[3]);
        match kind {
            Type::LowPass => y[3] * ladder_makeup(k),
            Type::HighPass => u - 4.0 * y[0] + 6.0 * y[1] - 4.0 * y[2] + y[3],
            Type::BandPass => bp * (4.0 - k) * 0.25,
            Type::Notch => x - bp * (4.0 - k) * 0.25,
        }
    }
}

pub struct Filter {
    rate: f32,
    fresh: bool,
    svf: [Svf; 2],
    ladder: [Ladder; 2],
    extra: [Ladder; 2],
    // Accumulate in f64 so multi-bar sweeps stay in time at slow tempos.
    phase: f64,
    held: f32,
    noise: Noise,
    env: f32,
    /// De-zippers stepped LFO shapes (square, random): about 1.5 ms in log2 Hz.
    glide: f32,
    glide_coef: f32,
    log_cutoff: Smoother,
    resonance: Smoother,
    drive: Smoother,
    mix: Smoother,
    lfo_amount: Smoother,
    env_amount: Smoother,
}

impl Filter {
    fn lfo(&mut self, shape: usize) -> f32 {
        let ph = self.phase as f32;
        match shape {
            0 => (ph * 2.0 * PI).sin(),
            1 => 1.0 - 4.0 * (ph - 0.5).abs(),
            2 => 2.0 * ph - 1.0,
            3 => if ph < 0.5 { 1.0 } else { -1.0 },
            _ => self.held,
        }
    }
}

impl Dsp for Filter {
    fn new(rate: f32) -> Self {
        Self {
            rate,
            fresh: true,
            svf: [Svf::default(); 2],
            ladder: [Ladder::default(); 2],
            extra: [Ladder::default(); 2],
            phase: 0.0,
            held: 0.0,
            noise: Noise::new(0xf117),
            env: 0.0,
            glide: 10.0,
            glide_coef: 1.0 - (-1.0 / (0.0015 * rate)).exp(),
            log_cutoff: Smoother::new(20.0, rate, 10.0),
            resonance: Smoother::new(20.0, rate, 0.0),
            drive: Smoother::new(30.0, rate, 0.0),
            mix: Smoother::new(20.0, rate, 1.0),
            lfo_amount: Smoother::new(20.0, rate, 0.0),
            env_amount: Smoother::new(20.0, rate, 0.0),
        }
    }

    fn reset(&mut self) {
        self.svf = [Svf::default(); 2];
        self.ladder = [Ladder::default(); 2];
        self.extra = [Ladder::default(); 2];
        self.env = 0.0;
        self.phase = 0.0;
        self.fresh = true;
    }

    fn process(&mut self, p: &[f32], left: &mut [f32], right: &mut [f32], ctx: &Ctx) {
        let rate = self.rate;
        let targets = [
            p[param::CUTOFF].clamp(MIN_CUTOFF, max_cutoff(rate)).log2(),
            p[param::RESONANCE],
            p[param::DRIVE],
            p[param::MIX] / 100.0,
            p[param::LFO_AMOUNT] / 100.0,
            p[param::ENV_AMOUNT] / 100.0,
        ];
        let smoothers = [&mut self.log_cutoff, &mut self.resonance, &mut self.drive, &mut self.mix, &mut self.lfo_amount, &mut self.env_amount];
        for (s, t) in smoothers.into_iter().zip(targets) {
            if self.fresh { s.reset(t) } else { s.set(t) }
        }
        if self.fresh {
            self.glide = targets[0];
        }
        self.fresh = false;
        let kind = Type::from_plain(p[param::TYPE]);
        let slope = Slope::from_plain(p[param::SLOPE]);
        // An idle stage must not replay old audio when its slope returns. The first ladder
        // stays live across 24 <-> 48 dB/oct changes.
        if slope == Slope::Db12 {
            self.ladder = [Ladder::default(); 2];
        } else {
            self.svf = [Svf::default(); 2];
        }
        if slope != Slope::Db48 {
            self.extra = [Ladder::default(); 2];
        }
        let shape = p[param::LFO_SHAPE] as usize;
        let lfo_step = f64::from(lfo_hz(p, ctx.tempo)) / f64::from(rate);
        let attack = 1.0 - (-1.0 / (p[param::ENV_ATTACK] * 0.001 * rate)).exp();
        let release = 1.0 - (-1.0 / (p[param::ENV_RELEASE] * 0.001 * rate)).exp();
        let (lo, hi) = (MIN_CUTOFF.log2(), max_cutoff(rate).log2());
        let mut cutoff_hz = 0.0;

        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let (base, resonance, drive_db, mix, lfo_amount, env_amount) = (self.log_cutoff.next(), self.resonance.next(), self.drive.next(), self.mix.next(), self.lfo_amount.next(), self.env_amount.next());
            let level = (*l + *r).abs() * 0.5;
            self.env += (level - self.env) * if level > self.env { attack } else { release };
            let lfo = self.lfo(shape);
            self.phase += lfo_step;
            if self.phase >= 1.0 {
                self.phase -= 1.0;
                self.held = self.noise.next();
            }
            let target = (base + lfo * lfo_amount * LFO_OCTAVES + env_amount * ENV_OCTAVES * (self.env / ENV_FULL).min(1.0)).clamp(lo, hi);
            self.glide += (target - self.glide) * self.glide_coef;
            cutoff_hz = self.glide.exp2();
            let g = (PI * cutoff_hz / rate).tan();

            let gain = db_to_gain(drive_db);
            let amount = (drive_db / 3.0).min(1.0);
            let dry = [*l, *r];
            let mut out = [0.0f32; 2];
            for c in 0..2 {
                let x = drive(dry[c], gain, amount);
                out[c] = match slope {
                    Slope::Db12 => self.svf[c].process(x, g, 1.0 / svf_q(resonance), kind),
                    Slope::Db24 | Slope::Db48 => {
                        let big_g = g / (1.0 + g);
                        let y = self.ladder[c].process(x, big_g, ladder_k(resonance), kind, true);
                        if slope == Slope::Db48 { self.extra[c].process(y, big_g, 0.0, kind, false) } else { y }
                    }
                };
            }
            *l = dry[0] + mix * (out[0] - dry[0]);
            *r = dry[1] + mix * (out[1] - dry[1]);
        }
        ctx.telemetry.meters[0].set(cutoff_hz);
        ctx.telemetry.meters[1].set(self.env);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MiniFilter;
    use mini_plug::mini_core::Telemetry;
    use mini_plug::Plugin;
    use std::f32::consts::TAU;

    fn params(set: &[(usize, f32)]) -> Vec<f32> {
        let mut p: Vec<f32> = MiniFilter::PARAMS.iter().map(|d| d.default).collect();
        for &(i, v) in set {
            p[i] = v;
        }
        p
    }

    fn run_at(p: &[f32], l: &mut [f32], r: &mut [f32], rate: f32, tempo: f32, mut each: impl FnMut(usize, &Telemetry)) {
        let mut dsp = Filter::new(rate);
        let telemetry = Telemetry::default();
        let ctx = Ctx { tempo, telemetry: &telemetry, audition: 0, latency: 0 };
        for start in (0..l.len()).step_by(64) {
            let end = (start + 64).min(l.len());
            dsp.process(p, &mut l[start..end], &mut r[start..end], &ctx);
            each(start, &telemetry);
        }
    }

    /// Gain in dB of a quiet sine at `freq` after it settles.
    fn measured_db(p: &[f32], freq: f32, rate: f32) -> f32 {
        let n = (rate * 0.6) as usize;
        // The phase is built in f64: an f32 phase adds noise near -60 dB that a low-pass passes.
        let mut l: Vec<f32> = (0..n).map(|i| ((i as f64 * freq as f64 / rate as f64).fract() * std::f64::consts::TAU).sin() as f32 * 0.01).collect();
        let mut r = l.clone();
        run_at(p, &mut l, &mut r, rate, 120.0, |_, _| {});
        let tail = &l[n / 2..];
        let rms = (tail.iter().map(|v| v * v).sum::<f32>() / tail.len() as f32).sqrt();
        20.0 * (rms / (0.01 / 2f32.sqrt())).log10()
    }

    #[test]
    fn every_type_and_slope_follows_its_analog_prototype() {
        // TPT filters are the bilinear transform of the analog circuit: measured sines match the
        // analog response at the prewarped frequency, at 44.1 and 96 kHz.
        for rate in [44100.0, 96000.0] {
            for t in 0..4 {
                for s in 0..3 {
                    let p = params(&[(param::TYPE, t as f32), (param::SLOPE, s as f32), (param::CUTOFF, 1000.0), (param::RESONANCE, 40.0)]);
                    for f in [125.0, 500.0, 900.0, 1000.0, 1200.0, 2000.0, 8000.0] {
                        let want = response_db(Type::from_plain(t as f32), Slope::from_plain(s as f32), 40.0, 1000.0, f, rate);
                        let got = measured_db(&p, f, rate);
                        // Deep stopband values only need to be deep.
                        let ok = if want < -50.0 { got < -45.0 } else { (got - want).abs() < 0.5 };
                        assert!(ok, "type {t} slope {s} at {f} Hz ({rate}): measured {got:.2}, model {want:.2}");
                    }
                }
            }
        }
    }

    #[test]
    fn slopes_are_12_24_and_48_db_per_octave() {
        let drop = |s: usize, f: f32| {
            let p = params(&[(param::SLOPE, s as f32), (param::CUTOFF, 200.0), (param::RESONANCE, 0.0)]);
            measured_db(&p, f, 48000.0) - measured_db(&p, 2.0 * f, 48000.0)
        };
        for (s, want) in [(0, 12.0), (1, 24.0)] {
            let d = drop(s, 1600.0);
            assert!((d - want).abs() < 1.5, "slope {s}: {d:.1} dB/oct");
        }
        // 48 dB/oct is two 4-pole cascades: twice the 24 dB drop (one octave nearer the cutoff,
        // because -145 dB at 8x is below what f32 resolves).
        let (d24, d48) = (drop(1, 400.0), drop(2, 400.0));
        assert!((d48 - 2.0 * d24).abs() < 1.0, "48: {d48:.1} vs 2 x {d24:.1}");

        // Excite a stage, leave it idle through silence, then bring it back.
        let telemetry = Telemetry::default();
        let ctx = Ctx { tempo: 120.0, telemetry: &telemetry, audition: 0, latency: 0 };
        for (from, via) in [(0.0, 1.0), (0.0, 2.0), (1.0, 0.0), (2.0, 0.0), (2.0, 1.0)] {
            let mut dsp = Filter::new(48000.0);
            let mut p = params(&[(param::SLOPE, from)]);
            let (mut l, mut r) = ([0.5; 64], [-0.25; 64]);
            dsp.process(&p, &mut l, &mut r, &ctx);
            assert!(l[63].abs() > 0.1 && r[63].abs() > 0.1);
            p[param::SLOPE] = via;
            let mut gap = [0.0; 4096];
            dsp.process(&p, &mut gap, &mut [0.0; 4096], &ctx);
            if from == 2.0 && via == 1.0 {
                assert!(gap[0].abs() > 0.1, "48 to 24 dB/oct must keep the first ladder ringing");
            }
            p[param::SLOPE] = from;
            l.fill(0.0);
            r.fill(0.0);
            dsp.process(&p, &mut l, &mut r, &ctx);
            assert!(l.iter().chain(&r).all(|s| s.abs() < 1e-6), "stale audio: {from} -> {via} -> {from}");
        }
    }

    #[test]
    fn ladder_resonance_peaks_at_cutoff_and_thins_the_bass() {
        // Moog-style ladder: the peak sits on the cutoff and the passband falls as k rises.
        let at = |reso: f32, f: f32| measured_db(&params(&[(param::CUTOFF, 1000.0), (param::RESONANCE, reso)]), f, 48000.0);
        // The reference loses about 2 dB of bass at 90 % resonance.
        let (bass_low, bass_high) = (at(0.0, 60.0), at(100.0, 60.0));
        assert!((1.0..4.0).contains(&(bass_low - bass_high)), "bass {bass_low:.1} -> {bass_high:.1}");
        let peak = at(100.0, 1000.0);
        assert!(peak > bass_high + 15.0, "resonance peak {peak:.1} over bass {bass_high:.1}");
        assert!(peak > at(100.0, 800.0) && peak > at(100.0, 1250.0), "peak not at the cutoff");
    }

    #[test]
    fn full_resonance_and_drive_stay_bounded() {
        for s in 0..3 {
            let p = params(&[(param::SLOPE, s as f32), (param::RESONANCE, 100.0), (param::DRIVE, 24.0), (param::CUTOFF, 300.0)]);
            let mut l: Vec<f32> = (0..48000).map(|i| if (i / 4000) % 2 == 0 { 1.0 } else { -1.0 }).collect();
            let end = l.len() + MiniFilter::tail(&p, 48000.0) as usize;
            l.resize(end + 1024, 0.0);
            let mut r = l.clone();
            run_at(&p, &mut l, &mut r, 48000.0, 120.0, |_, _| {});
            let peak = l.iter().fold(0.0f32, |m, v| m.max(v.abs()));
            assert!(peak.is_finite() && peak < 6.0, "slope {s}: peak {peak}");
            assert!(l[end..].iter().all(|v| v.abs() < peak * 0.002), "slope {s} outlasted its tail");
        }
    }

    #[test]
    fn cutoff_sweeps_have_no_zipper_noise() {
        // A 110 Hz sine under a low-pass whose cutoff jumps every block between 300 Hz and 6 kHz.
        let mut dsp = Filter::new(48000.0);
        let telemetry = Telemetry::default();
        let ctx = Ctx { tempo: 120.0, telemetry: &telemetry, audition: 0, latency: 0 };
        let mut p = params(&[(param::SLOPE, 1.0), (param::RESONANCE, 50.0)]);
        let (mut largest, mut prev) = (0.0f32, 0.0f32);
        for block in 0..400 {
            p[param::CUTOFF] = if (block / 20) % 2 == 0 { 300.0 } else { 6000.0 };
            let mut l: Vec<f32> = (0..64).map(|i| (TAU * 110.0 * (block * 64 + i) as f32 / 48000.0).sin() * 0.5).collect();
            let mut r = l.clone();
            dsp.process(&p, &mut l, &mut r, &ctx);
            if block > 10 {
                for &v in &l {
                    largest = largest.max((v - prev).abs());
                    prev = v;
                }
            }
            prev = *l.last().unwrap();
        }
        // The sine itself steps by at most 0.5·2π·110/48000 ≈ 0.0072 per sample.
        assert!(largest < 0.02, "largest step {largest}");
    }

    #[test]
    fn envelope_opens_the_filter_and_the_synced_lfo_follows_the_tempo() {
        // Auto-wah: a burst pushes the cutoff up by Env Amount octaves, the release brings it back.
        let p = params(&[(param::CUTOFF, 300.0), (param::ENV_AMOUNT, 100.0), (param::ENV_ATTACK, 2.0), (param::ENV_RELEASE, 100.0)]);
        let mut l: Vec<f32> = (0..48000).map(|i| if i < 9600 { (TAU * 220.0 * i as f32 / 48000.0).sin() * 0.7 } else { 0.0 }).collect();
        let mut r = l.clone();
        let mut fc = vec![];
        run_at(&p, &mut l, &mut r, 48000.0, 120.0, |_, t| fc.push(t.meters[0].get()));
        let during = fc[100];
        let after = *fc.last().unwrap();
        assert!(during > 300.0 * 2f32.powf(3.5), "burst cutoff {during}");
        assert!((after / 300.0 - 1.0).abs() < 0.05, "released cutoff {after}");

        // A bar is two seconds at 120 BPM and five at 48 BPM.
        let p = params(&[(param::LFO_SYNC, 1.0), (param::LFO_NOTE, 10.0), (param::LFO_AMOUNT, 100.0)]);
        assert_eq!(lfo_hz(&p, 120.0), 0.5);
        for (tempo, bar) in [(120.0, 96_000), (48.0, 240_000)] {
            let (mut l, mut r) = (vec![0.0; 2 * bar], vec![0.0; 2 * bar]);
            let mut fc = vec![];
            run_at(&p, &mut l, &mut r, 48000.0, tempo, |start, t| fc.push((start, t.meters[0].get())));
            let peaks: Vec<usize> = fc.windows(3).filter(|w| w[1].1 > w[0].1 && w[1].1 >= w[2].1 && w[1].1 > 1200.0 * 7.0).map(|w| w[1].0).collect();
            assert!(peaks.len() >= 2, "{peaks:?}");
            let period = peaks[1] - peaks[0];
            assert!(period.abs_diff(bar) <= 128, "{tempo} BPM: period {period}");
        }
    }
}
