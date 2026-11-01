//! An 8-line feedback delay network: pre-delay, input all-pass diffusion, Hadamard feedback,
//! per-line damping and slow delay modulation, then low cut, stereo width and an equal-power mix.

use mini_dsp::{Allpass, DelayLine, Lfo, OnePole, Smoother};
use mini_plug::mini_core::{Dsp, Telemetry};

use crate::param;

const LINES: usize = 8;
/// Line lengths at full size, in milliseconds (no common factors, spread for density).
const LINE_MS: [f32; LINES] = [43.7, 51.1, 59.3, 67.9, 76.3, 85.1, 93.7, 103.9];
/// Mean line length at full size, for the editor's decay model.
pub const MEAN_LINE_MS: f32 = (43.7 + 51.1 + 59.3 + 67.9 + 76.3 + 85.1 + 93.7 + 103.9) / 8.0;
const LFO_HZ: [f32; LINES] = [0.11, 0.19, 0.23, 0.31, 0.37, 0.43, 0.53, 0.61];
const DIFFUSER_MS: [[f32; 4]; 2] = [[4.77, 3.59, 12.73, 9.31], [4.91, 3.37, 12.21, 9.83]];
const MAX_PREDELAY_MS: f32 = 250.0;
/// Peak delay modulation at 100 %, in milliseconds.
const MOD_MS: f32 = 0.35;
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

pub struct Reverb {
    rate: f32,
    fresh: bool,
    predelay: [DelayLine; 2],
    diffusers: [[Allpass; 4]; 2],
    lines: [DelayLine; LINES],
    damping: [OnePole; LINES],
    lfos: [Lfo; LINES],
    low_cut: [OnePole; 2],
    gains: [f32; LINES],
    wet_gain: f32,
    countdown: usize,
    mix: Smoother,
    decay: Smoother,
    size: Smoother,
    pre: Smoother,
    width: Smoother,
    modulation: Smoother,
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
            damping: [OnePole::default(); LINES],
            lfos,
            low_cut: [OnePole::default(); 2],
            gains: [0.0; LINES],
            wet_gain: 0.0,
            countdown: 0,
            mix: Smoother::new(20.0, rate, 0.0),
            decay: Smoother::new(50.0, rate, 1.0),
            size: Smoother::new(120.0, rate, 1.0),
            pre: Smoother::new(80.0, rate, 0.0),
            width: Smoother::new(20.0, rate, 1.0),
            modulation: Smoother::new(50.0, rate, 0.0),
        }
    }

    fn reset(&mut self) {
        for line in self.predelay.iter_mut().chain(self.lines.iter_mut()) {
            line.clear();
        }
        for d in self.diffusers.iter_mut().flatten() {
            d.clear();
        }
        for f in self.damping.iter_mut().chain(self.low_cut.iter_mut()) {
            f.reset();
        }
        self.fresh = true;
    }

    fn process(&mut self, p: &[f32], left: &mut [f32], right: &mut [f32], telemetry: &Telemetry) {
        let rate = self.rate;
        let targets = [p[param::MIX] / 100.0, p[param::DECAY], size_scale(p[param::SIZE]), p[param::PREDELAY] * 0.001 * rate, p[param::WIDTH] / 100.0, p[param::MODULATION] / 100.0];
        let smoothers = [&mut self.mix, &mut self.decay, &mut self.size, &mut self.pre, &mut self.width, &mut self.modulation];
        for (s, t) in smoothers.into_iter().zip(targets) {
            if self.fresh { s.reset(t) } else { s.set(t) }
        }
        if self.fresh {
            self.countdown = 0;
            self.fresh = false;
        }
        let diffusion = 0.7 * p[param::DIFFUSION] / 100.0;
        let base: [f32; LINES] = LINE_MS.map(|ms| ms * 0.001 * rate);
        let (mut wet_peak, mut in_peak) = (0.0f32, 0.0f32);

        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let (mix, decay, size, pre, width, modulation) = (self.mix.next(), self.decay.next(), self.size.next(), self.pre.next(), self.width.next(), self.modulation.next());
            if self.countdown == 0 {
                self.countdown = CONTROL;
                let mean = base.iter().sum::<f32>() / LINES as f32 * size;
                for i in 0..LINES {
                    self.gains[i] = loop_gain(base[i] * size, decay, rate);
                    self.damping[i].set(p[param::HIGH_CUT], rate);
                }
                for f in &mut self.low_cut {
                    f.set(p[param::LOW_CUT], rate);
                }
                // Keep the wet energy about level across decay times.
                let g = loop_gain(mean, decay, rate);
                self.wet_gain = (1.0 - g * g).sqrt() * 0.9;
            }
            self.countdown -= 1;

            let (dry_l, dry_r) = (*l, *r);
            in_peak = in_peak.max(dry_l.abs()).max(dry_r.abs());
            self.predelay[0].push(dry_l);
            self.predelay[1].push(dry_r);
            let mut x = [self.predelay[0].read(pre.max(1.0)), self.predelay[1].read(pre.max(1.0))];
            if pre < 1.0 {
                x = [dry_l, dry_r];
            }
            let diff_scale = 0.5 + 0.5 * size;
            for c in 0..2 {
                for (i, d) in self.diffusers[c].iter_mut().enumerate() {
                    x[c] = d.process(x[c], DIFFUSER_MS[c][i] * 0.001 * rate * diff_scale, diffusion);
                }
            }

            // Read every line, damp, apply its gain, mix through a fast Hadamard transform.
            let depth = modulation * MOD_MS * 0.001 * rate;
            let mut v = [0.0f32; LINES];
            for i in 0..LINES {
                let wobble = self.lfos[i].next(LFO_HZ[i], rate) * depth;
                let read = self.lines[i].read(base[i] * size + wobble);
                v[i] = self.damping[i].lowpass(read) * self.gains[i];
            }
            let out_l = v[0] - v[1] + v[2] - v[3] + v[4] - v[5] + v[6] - v[7];
            let out_r = v[0] + v[1] - v[2] - v[3] + v[4] + v[5] - v[6] - v[7];
            hadamard(&mut v);
            for i in 0..LINES {
                let input = if i % 2 == 0 { x[0] } else { x[1] };
                self.lines[i].push(v[i] + input * 0.5);
            }

            let scale = self.wet_gain * 0.35;
            let (wl, wr) = (self.low_cut[0].highpass(out_l * scale), self.low_cut[1].highpass(out_r * scale));
            let (mid, side) = ((wl + wr) * 0.5, (wl - wr) * 0.5 * width);
            let (wl, wr) = (mid + side, mid - side);
            wet_peak = wet_peak.max(wl.abs()).max(wr.abs());
            let angle = mix * std::f32::consts::FRAC_PI_2;
            let (dry, wet) = (angle.cos(), angle.sin());
            *l = dry_l * dry + wl * wet;
            *r = dry_r * dry + wr * wet;
        }
        telemetry.meters[0].set(in_peak);
        telemetry.meters[1].set(wet_peak);
    }
}

/// In-place normalized 8-point Walsh-Hadamard transform (orthogonal, so the loop loses energy
/// only through the line gains and damping).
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
    use mini_plug::Plugin;

    fn params(set: &[(usize, f32)]) -> Vec<f32> {
        let mut p: Vec<f32> = MiniReverb::PARAMS.iter().map(|d| d.default).collect();
        for &(i, v) in set {
            p[i] = v;
        }
        p
    }

    /// Mono impulse response, left channel, `seconds` long.
    fn impulse_response(p: &[f32], rate: f32, seconds: f32) -> Vec<f32> {
        let mut dsp = Reverb::new(rate);
        let telemetry = Telemetry::default();
        let n = (seconds * rate) as usize;
        let (mut l, mut r) = (vec![0.0; n], vec![0.0; n]);
        l[0] = 1.0;
        r[0] = 1.0;
        for start in (0..n).step_by(512) {
            let end = (start + 512).min(n);
            dsp.process(p, &mut l[start..end], &mut r[start..end], &telemetry);
        }
        l
    }

    /// RT60 from Schroeder backward integration, fitted between -5 and -35 dB.
    fn rt60(ir: &[f32], rate: f32) -> f32 {
        let mut energy: Vec<f64> = vec![0.0; ir.len()];
        let mut acc = 0.0;
        for i in (0..ir.len()).rev() {
            acc += f64::from(ir[i]) * f64::from(ir[i]);
            energy[i] = acc;
        }
        let db = |i: usize| 10.0 * (energy[i] / energy[0]).log10();
        let t5 = (0..ir.len()).find(|&i| db(i) <= -5.0).unwrap();
        let t35 = (0..ir.len()).find(|&i| db(i) <= -35.0).unwrap();
        ((t35 - t5) as f32 / rate) * 2.0
    }

    fn measured(decay: f32, rate: f32) -> f32 {
        let p = params(&[(param::MIX, 100.0), (param::DECAY, decay), (param::HIGH_CUT, 20000.0), (param::LOW_CUT, 20.0), (param::MODULATION, 0.0)]);
        rt60(&impulse_response(&p, rate, decay * 2.5), rate)
    }

    #[test]
    fn decay_time_matches_the_parameter_at_any_sample_rate() {
        for rate in [44100.0, 48000.0, 96000.0] {
            for decay in [0.8, 2.5, 6.0] {
                let rt = measured(decay, rate);
                assert!((rt / decay - 1.0).abs() < 0.15, "rate {rate} decay {decay}: measured {rt}");
            }
        }
    }

    #[test]
    fn pre_delay_shifts_the_whole_response() {
        let rate = 48000.0;
        let first = |pre: f32| {
            let ir = impulse_response(&params(&[(param::MIX, 100.0), (param::PREDELAY, pre)]), rate, 0.3);
            ir.iter().position(|s| s.abs() > 1e-6).unwrap() as i64
        };
        let shift = first(50.0) - first(0.0);
        assert!((shift - 2400).abs() <= 2, "shift {shift}");
    }

    #[test]
    fn zero_mix_is_the_dry_signal() {
        let rate = 48000.0;
        let mut dsp = Reverb::new(rate);
        let p = params(&[(param::MIX, 0.0)]);
        let input: Vec<f32> = (0..4096).map(|i| (i as f32 * 0.05).sin() * 0.5).collect();
        let (mut l, mut r) = (input.clone(), input.clone());
        dsp.process(&p, &mut l, &mut r, &Telemetry::default());
        assert_eq!(l, input);
        assert_eq!(r, input);
    }

    #[test]
    fn tail_dies_within_the_reported_length() {
        let rate = 48000.0;
        let p = params(&[(param::MIX, 100.0), (param::DECAY, 3.0), (param::MODULATION, 100.0)]);
        let tail = MiniReverb::tail(&p, rate) as usize;
        let ir = impulse_response(&p, rate, tail as f32 / rate + 0.5);
        assert!(ir.iter().all(|s| s.is_finite()));
        let peak = ir.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        let late = ir[tail..].iter().fold(0.0f32, |m, s| m.max(s.abs()));
        assert!(late < peak * 1e-4, "late {late} peak {peak}");
    }

    #[test]
    fn width_zero_is_mono() {
        let rate = 48000.0;
        let mut dsp = Reverb::new(rate);
        let p = params(&[(param::MIX, 100.0), (param::WIDTH, 0.0)]);
        let (mut l, mut r) = (vec![0.0; 9600], vec![0.0; 9600]);
        l[0] = 1.0;
        dsp.process(&p, &mut l, &mut r, &Telemetry::default());
        assert!(l.iter().zip(&r).all(|(a, b)| (a - b).abs() < 1e-6));
    }
}
