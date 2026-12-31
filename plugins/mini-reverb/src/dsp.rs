//! An 8-line feedback delay network: pre-delay, input all-pass diffusion, Hadamard feedback,
//! per-line absorption filters set from the decay time (Jot), slow delay modulation, freeze and
//! ducking, then low cut, high cut, stereo width and an equal-power mix.

use mini_dsp::{Allpass, DelayLine, Lfo, OnePole, Smoother};
use mini_plug::mini_core::{choice_beats, Ctx, Dsp};

use crate::{param, PARAMS};

const LINES: usize = 8;
/// Line lengths at full size, in milliseconds (no common factors, spread for density).
const LINE_MS: [f32; LINES] = [43.7, 51.1, 59.3, 67.9, 76.3, 85.1, 93.7, 103.9];
/// Mean line length at full size, for the editor's decay model.
pub const MEAN_LINE_MS: f32 = (43.7 + 51.1 + 59.3 + 67.9 + 76.3 + 85.1 + 93.7 + 103.9) / 8.0;
/// Relative LFO rates per line (scaled so their mean is Mod Rate).
/// Wet level against the input (+7.7 dB over the energy-normalized network).
const WET_LEVEL: f32 = 2.427;
const LFO_SPREAD: [f32; LINES] = [0.32, 0.55, 0.66, 0.89, 1.06, 1.24, 1.53, 1.75];
const DIFFUSER_MS: [[f32; 4]; 2] = [[4.77, 3.59, 12.73, 9.31], [4.91, 3.37, 12.21, 9.83]];
/// A quarter note at the slow end of the player's beat grid.
pub(super) const MIN_SYNC_BPM: f32 = 20.0;
const MAX_PREDELAY_MS: f32 = 60_000.0 / MIN_SYNC_BPM;
/// Peak delay modulation at 100 % depth, in milliseconds.
const MOD_MS: f32 = 0.5;
/// Control-rate period for the per-line gains and filter coefficients.
const CONTROL: usize = 16;

/// Size 0..100 % scales the lines from 20 % to 100 % of `LINE_MS`.
pub fn size_scale(size_percent: f32) -> f32 {
    0.2 + 0.8 * (size_percent / 100.0)
}

/// Feedback gain that makes a loop of `delay` samples fall 60 dB in `rt60` seconds.
pub fn loop_gain(delay: f32, rt60: f32, rate: f32) -> f32 {
    10f32.powf(-3.0 * delay / (rt60 * rate))
}

/// Damping 0..100 % as the ratio of the decay time at Nyquist to the decay time at low
/// frequencies. 45 % gives a concert-hall shape: about 0.84 at 4 kHz and 0.6 at 8 kHz.
pub fn nyquist_ratio(damping_percent: f32) -> f32 {
    let x = damping_percent / 100.0;
    1.0 / (1.0 + 11.5 * x * x)
}

/// Pre-delay in milliseconds, from the knob or from the synced note.
pub fn predelay_ms(p: &[f32], tempo: f32) -> f32 {
    let ms = if p[param::PREDELAY_SYNC] >= 0.5 { choice_beats(&PARAMS[param::PREDELAY_NOTE], p[param::PREDELAY_NOTE]) * 60000.0 / tempo.max(MIN_SYNC_BPM) } else { p[param::PREDELAY] };
    ms.clamp(0.0, MAX_PREDELAY_MS)
}

/// A one-pole absorption filter with DC gain `g` and a set gain at Nyquist.
#[derive(Clone, Copy, Default)]
struct Absorb {
    g: f32,
    a: f32,
    z: f32,
}

impl Absorb {
    fn set(&mut self, delay: f32, rt60: f32, ratio: f32, rate: f32) {
        let g0 = loop_gain(delay, rt60, rate);
        let gpi = loop_gain(delay, rt60 * ratio, rate);
        let r = gpi / g0;
        self.g = g0;
        self.a = (1.0 - r) / (1.0 + r);
    }

    #[inline]
    fn process(&mut self, x: f32) -> f32 {
        self.z = self.g * (1.0 - self.a) * x + self.a * self.z;
        self.z
    }
}

pub struct Reverb {
    rate: f32,
    fresh: bool,
    predelay: [DelayLine; 2],
    diffusers: [[Allpass; 4]; 2],
    lines: [DelayLine; LINES],
    absorb: [Absorb; LINES],
    lfos: [Lfo; LINES],
    low_cut: [[OnePole; 2]; 2],
    high_cut: [[OnePole; 2]; 2],
    wet_gain: f32,
    countdown: usize,
    duck_env: f32,
    duck_release: f32,
    mix: Smoother,
    decay: Smoother,
    size: Smoother,
    pre: Smoother,
    width: Smoother,
    depth: Smoother,
    feed: Smoother,
    duck: Smoother,
}

impl Dsp for Reverb {
    fn new(rate: f32) -> Self {
        let ms = |ms: f32| (ms * 0.001 * rate).ceil() as usize;
        let mut lfos = [Lfo::default(); LINES];
        for (i, lfo) in lfos.iter_mut().enumerate() {
            lfo.phase = i as f32 / LINES as f32;
        }
        Self {
            rate,
            fresh: true,
            predelay: std::array::from_fn(|_| DelayLine::new(ms(MAX_PREDELAY_MS) + 4)),
            diffusers: std::array::from_fn(|c| std::array::from_fn(|i| Allpass::new(ms(DIFFUSER_MS[c][i]) + 4))),
            lines: std::array::from_fn(|i| DelayLine::new(ms(LINE_MS[i] + MOD_MS) + 8)),
            absorb: [Absorb::default(); LINES],
            lfos,
            low_cut: [[OnePole::default(); 2]; 2],
            high_cut: [[OnePole::default(); 2]; 2],
            wet_gain: 0.0,
            countdown: 0,
            duck_env: 0.0,
            duck_release: (-1.0 / (0.25 * rate)).exp(),
            mix: Smoother::new(20.0, rate, 0.0),
            decay: Smoother::new(50.0, rate, 1.0),
            size: Smoother::new(120.0, rate, 1.0),
            pre: Smoother::new(80.0, rate, 0.0),
            width: Smoother::new(20.0, rate, 1.0),
            depth: Smoother::new(50.0, rate, 0.0),
            feed: Smoother::new(30.0, rate, 1.0),
            duck: Smoother::new(20.0, rate, 0.0),
        }
    }

    fn reset(&mut self) {
        for line in self.predelay.iter_mut().chain(self.lines.iter_mut()) {
            line.clear();
        }
        for d in self.diffusers.iter_mut().flatten() {
            d.clear();
        }
        for a in &mut self.absorb {
            a.z = 0.0;
        }
        for f in self.low_cut.iter_mut().chain(self.high_cut.iter_mut()).flatten() {
            f.reset();
        }
        self.duck_env = 0.0;
        self.fresh = true;
    }

    fn process(&mut self, p: &[f32], left: &mut [f32], right: &mut [f32], ctx: &Ctx) {
        let rate = self.rate;
        let freeze = p[param::FREEZE] >= 0.5;
        let targets = [
            p[param::MIX] / 100.0,
            p[param::DECAY],
            size_scale(p[param::SIZE]),
            predelay_ms(p, ctx.tempo) / 1000.0 * rate,
            p[param::WIDTH] / 100.0,
            p[param::MOD_DEPTH] / 100.0,
            if freeze { 0.0 } else { 1.0 },
            p[param::DUCKING] / 100.0,
        ];
        let smoothers = [&mut self.mix, &mut self.decay, &mut self.size, &mut self.pre, &mut self.width, &mut self.depth, &mut self.feed, &mut self.duck];
        for (s, t) in smoothers.into_iter().zip(targets) {
            if self.fresh { s.reset(t) } else { s.set(t) }
        }
        if self.fresh {
            self.countdown = 0;
            self.fresh = false;
        }
        let diffusion = 0.75 * p[param::DIFFUSION] / 100.0;
        let ratio = nyquist_ratio(p[param::DAMPING]);
        let rates: [f32; LINES] = LFO_SPREAD.map(|s| s * p[param::MOD_RATE]);
        let base: [f32; LINES] = LINE_MS.map(|ms| ms * 0.001 * rate);
        let (mut wet_peak, mut in_peak) = (0.0f32, 0.0f32);

        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let (mix, decay, size, pre, width, depth, feed, duck) = (self.mix.next(), self.decay.next(), self.size.next(), self.pre.next(), self.width.next(), self.depth.next(), self.feed.next(), self.duck.next());
            if self.countdown == 0 {
                self.countdown = CONTROL;
                for i in 0..LINES {
                    if freeze {
                        self.absorb[i] = Absorb { g: 1.0, a: 0.0, z: self.absorb[i].z };
                    } else {
                        self.absorb[i].set(base[i] * size, decay, ratio, rate);
                    }
                }
                for c in 0..2 {
                    for f in &mut self.low_cut[c] {
                        f.set(p[param::LOW_CUT], rate);
                    }
                    for f in &mut self.high_cut[c] {
                        f.set(p[param::HIGH_CUT], rate);
                    }
                }
                // Wet level measured on kHs Reverb in miniplay's host: about -5 dB of the input's
                // energy at 2 s, rising 1.6 dB per doubling of Decay, like a real room.
                let g = loop_gain(MEAN_LINE_MS * 0.001 * rate * size, decay, rate);
                self.wet_gain = (1.0 - g * g).sqrt() * 0.32 * WET_LEVEL * (decay / 2.0).max(0.05).powf(0.2);
            }
            self.countdown -= 1;

            let (dry_l, dry_r) = (*l, *r);
            let level = dry_l.abs().max(dry_r.abs());
            in_peak = in_peak.max(level);
            self.duck_env = if level > self.duck_env { level } else { level + (self.duck_env - level) * self.duck_release };
            self.predelay[0].push(dry_l);
            self.predelay[1].push(dry_r);
            let mut x = if pre >= 1.0 { [self.predelay[0].read(pre), self.predelay[1].read(pre)] } else { [dry_l, dry_r] };
            let diff_scale = 0.5 + 0.5 * size;
            for c in 0..2 {
                for (i, d) in self.diffusers[c].iter_mut().enumerate() {
                    x[c] = d.process(x[c], DIFFUSER_MS[c][i] * 0.001 * rate * diff_scale, diffusion);
                }
            }

            // Read every line through its absorption filter, mix with a Hadamard transform.
            let depth = depth * MOD_MS * 0.001 * rate;
            let mut v = [0.0f32; LINES];
            for i in 0..LINES {
                let wobble = self.lfos[i].next(rates[i], rate) * depth;
                v[i] = self.absorb[i].process(self.lines[i].read(base[i] * size + wobble));
            }
            let out_l = v[0] - v[1] + v[2] - v[3] + v[4] - v[5] + v[6] - v[7];
            let out_r = v[0] + v[1] - v[2] - v[3] + v[4] + v[5] - v[6] - v[7];
            hadamard(&mut v);
            for i in 0..LINES {
                let input = if i % 2 == 0 { x[0] } else { x[1] };
                self.lines[i].push(v[i] + input * 0.5 * feed);
            }

            let mut wet = [out_l * self.wet_gain, out_r * self.wet_gain];
            for c in 0..2 {
                for f in &mut self.low_cut[c] {
                    wet[c] = f.highpass(wet[c]);
                }
                for f in &mut self.high_cut[c] {
                    wet[c] = f.lowpass(wet[c]);
                }
            }
            let (mid, side) = ((wet[0] + wet[1]) * 0.5, (wet[0] - wet[1]) * 0.5 * width);
            // Ducking: the wet drops while the input plays (full input level ducks fully).
            let duck_gain = 1.0 - duck * (self.duck_env * 4.0).min(1.0);
            let (wl, wr) = ((mid + side) * duck_gain, (mid - side) * duck_gain);
            wet_peak = wet_peak.max(wl.abs()).max(wr.abs());
            let angle = mix * std::f32::consts::FRAC_PI_2;
            let (dry, wet) = (angle.cos(), angle.sin());
            *l = dry_l * dry + wl * wet;
            *r = dry_r * dry + wr * wet;
        }
        ctx.telemetry.meters[0].set(in_peak);
        ctx.telemetry.meters[1].set(wet_peak);
    }
}

/// In-place normalized 8-point Walsh-Hadamard transform (orthogonal, so the loop loses energy
/// only through the absorption filters).
fn hadamard(v: &mut [f32; LINES]) {
    let mut h = 1;
    while h < LINES {
        for i in (0..LINES).step_by(h * 2) {
            for j in i..i + h {
                let (a, b) = (v[j], v[j + h]);
                v[j] = a + b;
                v[j + h] = a - b;
            }
        }
        h *= 2;
    }
    let norm = 1.0 / (LINES as f32).sqrt();
    for x in v.iter_mut() {
        *x *= norm;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MiniReverb;
    use mini_plug::mini_core::Telemetry;
    use mini_plug::Plugin;

    fn params(set: &[(usize, f32)]) -> Vec<f32> {
        let mut p: Vec<f32> = MiniReverb::PARAMS.iter().map(|d| d.default).collect();
        for &(i, v) in set {
            p[i] = v;
        }
        p
    }

    /// Stereo impulse response, `seconds` long.
    fn impulse_response(p: &[f32], rate: f32, seconds: f32) -> (Vec<f32>, Vec<f32>) {
        impulse_at(p, rate, seconds, 120.0)
    }

    fn impulse_at(p: &[f32], rate: f32, seconds: f32, tempo: f32) -> (Vec<f32>, Vec<f32>) {
        let mut dsp = Reverb::new(rate);
        let telemetry = Telemetry::default();
        let ctx = Ctx { tempo, telemetry: &telemetry, audition: 0, latency: 0 };
        let n = (seconds * rate) as usize;
        let (mut l, mut r) = (vec![0.0; n], vec![0.0; n]);
        l[0] = 1.0;
        r[0] = 1.0;
        for start in (0..n).step_by(512) {
            let end = (start + 512).min(n);
            dsp.process(p, &mut l[start..end], &mut r[start..end], &ctx);
        }
        (l, r)
    }

    /// RT60 from Schroeder backward integration (T20: -5 to -25 dB).
    fn rt60(ir: &[f32], rate: f32) -> f32 {
        let mut energy: Vec<f64> = vec![0.0; ir.len()];
        let mut acc = 0.0;
        for i in (0..ir.len()).rev() {
            acc += f64::from(ir[i]) * f64::from(ir[i]);
            energy[i] = acc;
        }
        let db = |i: usize| 10.0 * (energy[i] / energy[0]).log10();
        let t5 = (0..ir.len()).find(|&i| db(i) <= -5.0).unwrap();
        let t25 = (0..ir.len()).find(|&i| db(i) <= -25.0).unwrap();
        ((t25 - t5) as f32 / rate) * 3.0
    }

    /// A second-order band-pass (RBJ, constant peak) around `f`, for octave-band decay times.
    fn band(x: &[f32], f: f32, rate: f32) -> Vec<f32> {
        let w = std::f32::consts::TAU * f / rate;
        let alpha = w.sin() / (2.0 * 1.4);
        let (b0, b2, a0, a1, a2) = (alpha, -alpha, 1.0 + alpha, -2.0 * w.cos(), 1.0 - alpha);
        let (mut x1, mut x2, mut y1, mut y2) = (0.0, 0.0, 0.0, 0.0);
        x.iter().map(|&x0| {
            let y = (b0 * x0 + b2 * x2 - a1 * y1 - a2 * y2) / a0;
            (x2, x1, y2, y1) = (x1, x0, y1, y);
            y
        }).collect()
    }

    fn flat() -> Vec<(usize, f32)> {
        vec![(param::MIX, 100.0), (param::HIGH_CUT, 20000.0), (param::LOW_CUT, 20.0), (param::MOD_DEPTH, 0.0), (param::DAMPING, 0.0)]
    }

    #[test]
    fn decay_is_the_rt60_at_any_sample_rate() {
        for rate in [44100.0, 48000.0, 96000.0] {
            for decay in [0.8, 2.2, 6.0] {
                let mut set = flat();
                set.push((param::DECAY, decay));
                let (ir, _) = impulse_response(&params(&set), rate, decay * 2.0);
                let rt = rt60(&ir, rate);
                assert!((rt / decay - 1.0).abs() < 0.12, "rate {rate} decay {decay}: measured {rt}");
            }
        }
    }

    #[test]
    fn default_damping_gives_a_concert_hall_decay_shape() {
        // Published halls (Beranek): RT at 4 kHz about 0.8-0.9 of the mid band; with air
        // absorption 8 kHz falls to about 0.5-0.7.
        let rate = 48000.0;
        let set = [(param::MIX, 100.0), (param::HIGH_CUT, 20000.0), (param::LOW_CUT, 20.0), (param::MOD_DEPTH, 0.0), (param::DECAY, 2.2)];
        let (ir, _) = impulse_response(&params(&set), rate, 5.0);
        let rt = |f: f32| rt60(&band(&ir, f, rate), rate);
        let (mid, k4, k8) = (rt(1000.0), rt(4000.0), rt(8000.0));
        assert!((mid / 2.2 - 1.0).abs() < 0.12, "1 kHz RT {mid}");
        assert!((0.75..0.92).contains(&(k4 / mid)), "4 kHz ratio {}", k4 / mid);
        assert!((0.5..0.72).contains(&(k8 / mid)), "8 kHz ratio {}", k8 / mid);
    }

    #[test]
    fn echo_density_builds_fast_like_a_studio_hall() {
        // Normalized echo density (Abel & Huang) reaches ~1 (Gaussian) within 100 ms.
        let rate = 48000.0;
        let (ir, _) = impulse_response(&params(&flat()), rate, 0.5);
        let start = ir.iter().position(|s| s.abs() > 1e-4).unwrap();
        let win = (0.02 * rate) as usize;
        let dense = (start..start + (0.3 * rate) as usize).step_by(win / 4).find(|&i| {
            let seg = &ir[i..i + win];
            let sd = (seg.iter().map(|x| x * x).sum::<f32>() / win as f32).sqrt();
            let beyond = seg.iter().filter(|x| x.abs() > sd).count() as f32 / win as f32;
            beyond / 0.3173 > 0.9
        });
        let t = dense.map(|i| (i - start) as f32 / rate * 1000.0);
        assert!(t.is_some_and(|ms| ms < 100.0), "dense after {t:?} ms");
    }

    #[test]
    fn full_width_tail_is_decorrelated_and_zero_width_is_mono() {
        // Good halls have a late interaural cross-correlation well under 0.3.
        let rate = 48000.0;
        let corr = |width: f32| {
            let (l, r) = impulse_response(&params(&[(param::MIX, 100.0), (param::WIDTH, width)]), rate, 0.6);
            let (l, r) = (&l[(0.15 * rate) as usize..], &r[(0.15 * rate) as usize..]);
            let lr: f32 = l.iter().zip(r).map(|(a, b)| a * b).sum();
            let ll: f32 = l.iter().map(|a| a * a).sum();
            let rr: f32 = r.iter().map(|a| a * a).sum();
            lr / (ll * rr).sqrt()
        };
        assert!(corr(100.0).abs() < 0.3, "corr {}", corr(100.0));
        assert!(corr(0.0) > 0.999);
    }

    #[test]
    fn pre_delay_shifts_the_whole_response_and_follows_tempo_when_synced() {
        let rate = 48000.0;
        let onset = |ir: &[f32]| ir.iter().position(|s| s.abs() > 1e-6).unwrap();
        let first = |set: &[(usize, f32)]| {
            let mut s = vec![(param::MIX, 100.0)];
            s.extend_from_slice(set);
            let (ir, _) = impulse_response(&params(&s), rate, 0.6);
            onset(&ir) as i64
        };
        let zero = first(&[(param::PREDELAY, 0.0)]);
        assert!((first(&[(param::PREDELAY, 50.0)]) - zero - 2400).abs() <= 2);
        // 1/16 at 120 BPM is 125 ms.
        let sixteenth = PARAMS[param::PREDELAY_NOTE].to_plain(PARAMS[param::PREDELAY_NOTE].parse("1/16").unwrap());
        assert!((first(&[(param::PREDELAY_SYNC, 1.0), (param::PREDELAY_NOTE, sixteenth)]) - zero - 6000).abs() <= 2);

        // Disable modulation so the network's own onset stays fixed across the long gap.
        let quarter = PARAMS[param::PREDELAY_NOTE].to_plain(PARAMS[param::PREDELAY_NOTE].parse("1/4").unwrap());
        let mut p = params(&[(param::MIX, 100.0), (param::MOD_DEPTH, 0.0), (param::PREDELAY, 0.0), (param::DECAY, 0.7)]);
        let start = onset(&impulse_response(&p, rate, 0.2).0);
        let zero_tail = MiniReverb::tail(&p, rate);
        p[param::PREDELAY_SYNC] = 1.0;
        p[param::PREDELAY_NOTE] = quarter;
        let tail = MiniReverb::tail(&p, rate);
        assert!((tail - zero_tail).abs_diff(144_000) <= 1);
        for (tempo, shift) in [(48.0, 60_000), (20.0, 144_000)] {
            let (ir, _) = impulse_at(&p, rate, shift as f32 / rate + 0.2, tempo);
            assert!(onset(&ir).abs_diff(start + shift) <= 1, "{tempo} BPM");
        }
    }

    #[test]
    fn zero_mix_is_the_dry_signal() {
        let rate = 48000.0;
        let mut dsp = Reverb::new(rate);
        let telemetry = Telemetry::default();
        let p = params(&[(param::MIX, 0.0)]);
        let input: Vec<f32> = (0..4096).map(|i| (i as f32 * 0.05).sin() * 0.5).collect();
        let (mut l, mut r) = (input.clone(), input.clone());
        dsp.process(&p, &mut l, &mut r, &Ctx { tempo: 120.0, telemetry: &telemetry, audition: 0, latency: 0 });
        assert_eq!(l, input);
        assert_eq!(r, input);
    }

    #[test]
    fn tail_dies_within_the_reported_length_and_freeze_holds() {
        let rate = 48000.0;
        let p = params(&[(param::MIX, 100.0), (param::DECAY, 3.0), (param::MOD_DEPTH, 100.0)]);
        let tail = MiniReverb::tail(&p, rate) as usize;
        let (ir, _) = impulse_response(&p, rate, tail as f32 / rate + 0.5);
        assert!(ir.iter().all(|s| s.is_finite()));
        let peak = ir.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        let late = ir[tail..].iter().fold(0.0f32, |m, s| m.max(s.abs()));
        assert!(late < peak * 1e-4, "late {late} peak {peak}");

        let frozen = params(&[(param::MIX, 100.0), (param::FREEZE, 1.0)]);
        assert_eq!(MiniReverb::tail(&frozen, rate), u32::MAX);
        let mut dsp = Reverb::new(rate);
        let telemetry = Telemetry::default();
        let ctx = Ctx { tempo: 120.0, telemetry: &telemetry, audition: 0, latency: 0 };
        // Play a tone into the open reverb, then freeze: the tail holds, new input stays out.
        let open = params(&[(param::MIX, 100.0)]);
        let (mut l, mut r): (Vec<f32>, Vec<f32>) = ((0..4800).map(|i| (i as f32 * 0.07).sin() * 0.5).collect(), vec![0.0; 4800]);
        r.copy_from_slice(&l);
        dsp.process(&open, &mut l, &mut r, &ctx);
        let (mut l, mut r) = (vec![0.0f32; 48000], vec![0.0f32; 48000]);
        dsp.process(&frozen, &mut l, &mut r, &ctx);
        let rms = |x: &[f32]| (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt();
        let (a, b) = (rms(&l[12000..24000]), rms(&l[36000..48000]));
        assert!(a > 1e-3 && (b / a) > 0.8, "frozen tail fell from {a} to {b}");
    }

    #[test]
    fn ducking_lowers_the_wet_while_the_input_plays() {
        let rate = 48000.0;
        let run = |ducking: f32| {
            let mut dsp = Reverb::new(rate);
            let telemetry = Telemetry::default();
            let p = params(&[(param::MIX, 100.0), (param::DUCKING, ducking)]);
            let mut l: Vec<f32> = (0..24000).map(|i| (i as f32 * 0.05).sin() * 0.5).collect();
            let mut r = l.clone();
            dsp.process(&p, &mut l, &mut r, &Ctx { tempo: 120.0, telemetry: &telemetry, audition: 0, latency: 0 });
            (l[12000..].iter().map(|v| v * v).sum::<f32>()).sqrt()
        };
        assert!(run(100.0) < run(0.0) * 0.1);
    }
}
