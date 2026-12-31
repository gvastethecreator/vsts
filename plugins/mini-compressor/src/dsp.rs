//! A feed-forward compressor with a log-domain gain computer and a soft knee (the static curve
//! of Giannoulis, Massberg and Reiss, "Digital Dynamic Range Compressor Design", JAES 2012),
//! peak or RMS detection, a sidechain high-pass, stereo link, attack and release smoothing of the
//! gain reduction in dB, program-dependent auto release, and lookahead.
//!
//! The detector holds each peak for 50 ms before it falls, so the gain does not ripple inside a
//! bass cycle (no added distortion), and the attack runs through two smoothing stages (a soft
//! S-shaped onset). Both follow measurements of a clean digital reference compressor in
//! miniplay's host: release lands near Release + 50 ms, attack near twice Attack.
//!
//! Lookahead delays the audio and is the reported latency. A new Lookahead asks the host for a
//! restart; until then the engine keeps the latency it was activated with (`Ctx::latency`) and
//! the detector looks ahead by at most that much.

use mini_dsp::{db_to_gain, DelayLine, OnePole, Smoother};
use mini_plug::mini_core::{Ctx, Dsp};

use crate::param;

pub const LATENCY_MS: f32 = 10.0;
/// RMS window of the detector.
const RMS_MS: f32 = 10.0;
/// The SC High-pass at its lowest setting is off.
const SC_OFF_HZ: f32 = 20.5;
/// Auto Makeup gives back the reduction of a signal at this detector level.
pub const MAKEUP_REF_DB: f32 = -12.0;
/// Auto Release stretches the release up to this factor as the reduction reaches 12 dB.
const AUTO_RELEASE_SPAN: f32 = 5.0;
/// The detector holds a peak this long, then falls with DETECTOR_FALL_MS.
const HOLD_MS: f32 = 50.0;
const DETECTOR_FALL_MS: f32 = 10.0;

/// The longest lookahead in samples (the delay line's size).
pub fn latency_samples(rate: f32) -> u32 {
    (LATENCY_MS * 0.001 * rate).round() as u32
}

/// Lookahead in samples: the plugin's latency.
pub fn lookahead_samples(p: &[f32], rate: f32) -> usize {
    (p[param::LOOKAHEAD] * 0.001 * rate).round() as usize
}

/// The static curve: output level in dB for an input level in dB.
#[inline]
pub fn curve(x: f32, threshold: f32, ratio: f32, knee: f32) -> f32 {
    let over = x - threshold;
    if 2.0 * over < -knee {
        x
    } else if knee > 0.0 && 2.0 * over.abs() <= knee {
        let t = over + knee / 2.0;
        x + (1.0 / ratio - 1.0) * t * t / (2.0 * knee)
    } else {
        threshold + over / ratio
    }
}

/// Makeup in dB: the knob, plus the automatic part when Auto Makeup is on.
pub fn makeup_db(p: &[f32]) -> f32 {
    let auto = if p[param::AUTO_MAKEUP] >= 0.5 { MAKEUP_REF_DB - curve(MAKEUP_REF_DB, p[param::THRESHOLD], p[param::RATIO], p[param::KNEE]) } else { 0.0 };
    p[param::MAKEUP] + auto
}

fn coef(ms: f32, rate: f32) -> f32 {
    (-1.0 / (ms.max(0.01) * 0.001 * rate)).exp()
}

pub struct Compressor {
    rate: f32,
    fresh: bool,
    latency: usize,
    lines: [DelayLine; 2],
    sc: [[OnePole; 2]; 2],
    mean_square: [f32; 2],
    /// Held detector level and the samples of hold left, per channel.
    peak: [f32; 2],
    hold: [u32; 2],
    /// Gain reduction per channel in dB (0 or below): the first smoothing stage, and the output.
    stage: [f32; 2],
    reduction: [f32; 2],
    history: Vec<f32>,
    makeup: Smoother,
    mix: Smoother,
}

impl Dsp for Compressor {
    fn new(rate: f32) -> Self {
        let latency = latency_samples(rate) as usize;
        Self {
            rate,
            fresh: true,
            latency,
            lines: [DelayLine::new(latency + 1), DelayLine::new(latency + 1)],
            sc: [[OnePole::default(); 2]; 2],
            mean_square: [0.0; 2],
            peak: [0.0; 2],
            hold: [0; 2],
            stage: [0.0; 2],
            reduction: [0.0; 2],
            history: Vec::new(),
            makeup: Smoother::new(20.0, rate, 0.0),
            mix: Smoother::new(20.0, rate, 1.0),
        }
    }

    fn reduction_buffer(&mut self) -> Option<&mut Vec<f32>> {
        Some(&mut self.history)
    }

    fn reset(&mut self) {
        for line in &mut self.lines {
            line.clear();
        }
        for f in self.sc.iter_mut().flatten() {
            f.reset();
        }
        self.mean_square = [0.0; 2];
        self.peak = [0.0; 2];
        self.hold = [0; 2];
        self.stage = [0.0; 2];
        self.reduction = [0.0; 2];
        self.fresh = true;
    }

    fn process(&mut self, p: &[f32], left: &mut [f32], right: &mut [f32], ctx: &Ctx) {
        let rate = self.rate;
        let (makeup, mix) = (makeup_db(p), p[param::MIX] / 100.0);
        if self.fresh {
            self.makeup.reset(makeup);
            self.mix.reset(mix);
        } else {
            self.makeup.set(makeup);
            self.mix.set(mix);
        }
        self.fresh = false;
        let (threshold, ratio, knee) = (p[param::THRESHOLD], p[param::RATIO], p[param::KNEE]);
        let attack = coef(p[param::ATTACK], rate);
        let release = coef(p[param::RELEASE], rate);
        let slow_release = if p[param::AUTO_RELEASE] >= 0.5 { coef(p[param::RELEASE] * AUTO_RELEASE_SPAN, rate) } else { release };
        let rms = p[param::DETECTION] >= 0.5;
        let rms_coef = 1.0 - coef(RMS_MS, rate);
        let sc_on = p[param::SC_HIGH_PASS] > SC_OFF_HZ;
        for f in self.sc.iter_mut().flatten() {
            f.set(p[param::SC_HIGH_PASS], rate);
        }
        let link = p[param::STEREO_LINK] / 100.0;
        let latency = (ctx.latency as usize).min(self.latency);
        let ahead = lookahead_samples(p, rate).min(latency);
        let hold = (HOLD_MS * 0.001 * rate) as u32;
        let fall = coef(DETECTOR_FALL_MS, rate);
        let (mut most_reduction, mut most_level, mut most_out) = (0.0f32, 0.0f32, 0.0f32);
        let mut history = self.history.iter_mut();

        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let (makeup, mix) = (self.makeup.next(), self.mix.next());
            self.lines[0].push(*l);
            self.lines[1].push(*r);
            let mut level = [0.0f32; 2];
            for c in 0..2 {
                let mut d = self.lines[c].tap(latency - ahead);
                if sc_on {
                    for f in &mut self.sc[c] {
                        d = f.highpass(d);
                    }
                }
                let raw = if rms {
                    self.mean_square[c] += (d * d - self.mean_square[c]) * rms_coef;
                    self.mean_square[c].sqrt()
                } else {
                    d.abs()
                };
                // Peak hold: a new peak restarts the hold; after it, the level falls quickly.
                if raw >= self.peak[c] {
                    self.peak[c] = raw;
                    self.hold[c] = hold;
                } else if self.hold[c] > 0 {
                    self.hold[c] -= 1;
                } else {
                    self.peak[c] = raw + fall * (self.peak[c] - raw);
                }
                level[c] = self.peak[c];
            }
            let db = [20.0 * level[0].max(1e-6).log10(), 20.0 * level[1].max(1e-6).log10()];
            let linked = db[0].max(db[1]);
            let mut out = [0.0f32; 2];
            for c in 0..2 {
                let x = linked * link + db[c] * (1.0 - link);
                let target = curve(x, threshold, ratio, knee) - x;
                let s = self.stage[c];
                let a = if target < s {
                    attack
                } else {
                    // Auto Release: the deeper the reduction, the slower it lets go.
                    let depth = (-s / 12.0).min(1.0);
                    release + depth * (slow_release - release)
                };
                self.stage[c] = target + a * (s - target);
                // Second stage: attack only (the soft onset); releases follow the first stage.
                let s1 = self.stage[c];
                self.reduction[c] = if s1 < self.reduction[c] { s1 + attack * (self.reduction[c] - s1) } else { s1 };
                let audio = self.lines[c].tap(latency);
                let wet = audio * db_to_gain(self.reduction[c] + makeup);
                out[c] = audio + mix * (wet - audio);
            }
            let reduction = self.reduction[0].min(self.reduction[1]);
            if let Some(db) = history.next() {
                *db = (-reduction).max(0.0);
            }
            most_reduction = most_reduction.min(reduction);
            most_level = most_level.max(level[0].max(level[1]));
            most_out = most_out.max(out[0].abs().max(out[1].abs()));
            *l = out[0];
            *r = out[1];
        }
        // The editor resets peak reduction each frame. Detector and output peaks accumulate until reset.
        let m = &ctx.telemetry.meters;
        m[0].set(m[0].get().max(-most_reduction));
        m[1].set(m[1].get().max(most_level));
        m[2].set(m[2].get().max(most_out));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MiniCompressor;
    use mini_plug::mini_core::Telemetry;
    use mini_plug::Plugin;

    const RATE: f32 = 48000.0;

    fn params(set: &[(usize, f32)]) -> Vec<f32> {
        let mut p: Vec<f32> = MiniCompressor::PARAMS.iter().map(|d| d.default).collect();
        for &(i, v) in set {
            p[i] = v;
        }
        p
    }

    fn lat(p: &[f32]) -> usize {
        lookahead_samples(p, RATE)
    }

    fn run(p: &[f32], l: &mut [f32], r: &mut [f32]) {
        let mut dsp = Compressor::new(RATE);
        let telemetry = Telemetry::default();
        let ctx = Ctx { tempo: 120.0, telemetry: &telemetry, audition: 0, latency: lat(p) as u32 };
        for start in (0..l.len()).step_by(256) {
            let end = (start + 256).min(l.len());
            dsp.process(p, &mut l[start..end], &mut r[start..end], &ctx);
        }
    }

    fn db(x: f32) -> f32 {
        20.0 * x.abs().max(1e-9).log10()
    }

    /// Gain in dB applied to a steady signal at `level_db`, from a DC level (no detector ripple).
    fn steady_gain(p: &[f32], level_db: f32) -> f32 {
        let a = db_to_gain(level_db);
        let (mut l, mut r) = (vec![a; 24000], vec![a; 24000]);
        run(p, &mut l, &mut r);
        db(l[23999]) - level_db
    }

    #[test]
    fn static_curve_follows_the_soft_knee_formula() {
        // Giannoulis et al.: below the knee 1:1, inside it a quadratic, above it 1:R.
        let p = params(&[(param::THRESHOLD, -20.0), (param::RATIO, 4.0), (param::KNEE, 6.0), (param::ATTACK, 1.0), (param::RELEASE, 50.0)]);
        for (x, want) in [(-40.0, 0.0), (-23.0, 0.0), (-20.0, -0.5625), (-17.0, -2.25), (-10.0, -7.5), (0.0, -15.0)] {
            let got = steady_gain(&p, x);
            assert!((got - want).abs() < 0.1, "{x} dB in: gain {got:.2}, want {want:.2}");
            assert!((curve(x, -20.0, 4.0, 6.0) - x - want).abs() < 1e-4);
        }
        // Hard knee at 0 dB width, and the RMS detector of a sine reads its RMS.
        let hard = params(&[(param::THRESHOLD, -20.0), (param::RATIO, 2.0), (param::KNEE, 0.0)]);
        assert!((steady_gain(&hard, -10.0) + 5.0).abs() < 0.1);
        let p = params(&[(param::THRESHOLD, -30.0), (param::RATIO, 3.0), (param::KNEE, 0.0), (param::DETECTION, 1.0), (param::RELEASE, 500.0)]);
        let amp = db_to_gain(-6.0);
        let mut l: Vec<f32> = (0..48000).map(|i| (std::f32::consts::TAU * 1000.0 * i as f32 / RATE).sin() * amp).collect();
        let mut r = l.clone();
        let dry = l.clone();
        run(&p, &mut l, &mut r);
        let rms = |x: &[f32]| (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt();
        let n = lat(&p);
        let gain = db(rms(&l[40000..47000])) - db(rms(&dry[40000 - n..47000 - n]));
        // RMS of the sine is -9 dB: 21 dB over, 2/3 of it removed.
        assert!((gain + 14.0).abs() < 0.6, "RMS gain {gain:.2}");
    }

    /// Samples from the step until the reduction covers 63 % (1 - 1/e) of its final change.
    fn time_constant(trace: &[f32], start: usize) -> usize {
        let (from, to) = (trace[start - 1], trace[trace.len() - 1]);
        let mark = from + (to - from) * (1.0 - (-1.0f32).exp());
        trace[start..].iter().position(|&g| if to < from { g <= mark } else { g >= mark }).unwrap()
    }

    fn gain_trace(p: &[f32], levels: &[(usize, f32)], len: usize) -> Vec<f32> {
        let mut input = vec![0.0f32; len];
        for w in 0..levels.len() {
            let end = levels.get(w + 1).map_or(len, |x| x.0);
            input[levels[w].0..end].fill(db_to_gain(levels[w].1));
        }
        let (mut l, mut r) = (input.clone(), input.clone());
        run(p, &mut l, &mut r);
        let n = lat(p);
        (0..len).map(|i| if i >= n { db(l[i]) - db(input[i - n]) } else { 0.0 }).collect()
    }

    #[test]
    fn attack_and_release_land_where_the_reference_does() {
        // Measured on the reference compressor in miniplay's host (10 ms / 100 ms): 63 % of the
        // attack after 25 ms (two stages), of the release after 159 ms (a hold, then Release).
        let p = params(&[(param::THRESHOLD, -30.0), (param::RATIO, 20.0), (param::KNEE, 0.0), (param::ATTACK, 10.0), (param::RELEASE, 100.0)]);
        let n = lat(&p);
        let trace = gain_trace(&p, &[(0, -40.0), (12000, -10.0), (36000, -35.0)], 72000);
        let attack = time_constant(&trace[..36000 + n], 12000 + n) as f32 / 48.0;
        let release = time_constant(&trace, 36000 + n) as f32 / 48.0;
        assert!((18.0..30.0).contains(&attack), "attack {attack:.1} ms");
        assert!((135.0..185.0).contains(&release), "release {release:.1} ms");
    }

    #[test]
    fn a_bass_tone_under_reduction_stays_clean() {
        // The held detector keeps the gain still inside each cycle. The reference measures
        // -84 dB THD here; the old per-sample detector gave -47 dB.
        let p = params(&[(param::THRESHOLD, -20.0), (param::RATIO, 4.0), (param::KNEE, 0.0), (param::ATTACK, 10.0), (param::RELEASE, 100.0)]);
        let x: Vec<f32> = (0..144000).map(|i| (std::f32::consts::TAU * 100.0 * i as f32 / RATE).sin() * 0.5).collect();
        let (mut l, mut r) = (x.clone(), x.clone());
        run(&p, &mut l, &mut r);
        let tail = &l[96000..];
        let bin = |k: usize| {
            let (mut re, mut im) = (0.0f64, 0.0f64);
            for (i, v) in tail.iter().enumerate() {
                let a = std::f64::consts::TAU * (k * 100 * i) as f64 / RATE as f64;
                re += *v as f64 * a.cos();
                im -= *v as f64 * a.sin();
            }
            re.hypot(im)
        };
        let harmonics = (2..10).map(|k| bin(k).powi(2)).sum::<f64>().sqrt();
        let thd = 20.0 * (harmonics / bin(1)).log10();
        assert!(thd < -70.0, "THD {thd:.1} dB");
    }

    #[test]
    fn auto_release_lets_go_of_deep_reduction_more_slowly() {
        let base = [(param::THRESHOLD, -30.0), (param::RATIO, 20.0), (param::KNEE, 0.0), (param::ATTACK, 1.0), (param::RELEASE, 100.0)];
        let fixed = params(&base);
        let auto = params(&[base.as_slice(), &[(param::AUTO_RELEASE, 1.0)]].concat());
        let n = lat(&fixed);
        let release = |p: &[f32], over: f32| time_constant(&gain_trace(p, &[(0, -30.0 + over), (24000, -40.0)], 96000), 24000 + n) as f32;
        let (shallow, deep) = (release(&auto, 3.0), release(&auto, 20.0));
        assert!(deep > shallow * 1.8, "auto: deep {deep}, shallow {shallow}");
        let (shallow, deep) = (release(&fixed, 3.0), release(&fixed, 20.0));
        // Fixed release: nearly the same (the detector's 10 ms fall adds a little to deep drops).
        assert!((deep / shallow - 1.0).abs() < 0.1, "fixed: deep {deep}, shallow {shallow}");
    }

    #[test]
    fn lookahead_is_the_latency_and_catches_the_step() {
        // No reduction: the output is the input, as late as Lookahead (0 and 5 ms).
        for (ms, want) in [(0.0, 0usize), (5.0, 240)] {
            let p = params(&[(param::THRESHOLD, 0.0), (param::LOOKAHEAD, ms)]);
            assert_eq!(MiniCompressor::latency(&p, RATE) as usize, want);
            let (mut l, mut r) = (vec![0.0; 2000], vec![0.0; 2000]);
            l[0] = 0.5;
            r[0] = 0.5;
            run(&p, &mut l, &mut r);
            assert_eq!(l.iter().position(|v| v.abs() > 0.1), Some(want), "{ms} ms");
            // Bypassed, the dry signal keeps the same delay, so switching bypass never jumps.
            let shared = mini_plug::Shared::new(&crate::PARAMS);
            shared.params.set(param::LOOKAHEAD, crate::PARAMS[param::LOOKAHEAD].to_normalized(ms));
            shared.params.set(shared.bypass_index(), 1.0);
            let mut engine = mini_plug::mini_core::Engine::<Compressor>::new(&shared, RATE, 256, want as u32);
            let (mut l, mut r) = (vec![0.0; 1024], vec![0.0; 1024]);
            l[0] = 0.5;
            r[0] = 0.5;
            engine.process(&shared, &mut l, Some(&mut r), 120.0);
            assert_eq!(l.iter().position(|v| v.abs() > 0.1), Some(want), "bypassed at {ms} ms");
        }
        // With 5 ms lookahead and a 1 ms attack the reduction is in place when the step plays.
        let p = params(&[(param::THRESHOLD, -30.0), (param::RATIO, 20.0), (param::KNEE, 0.0), (param::ATTACK, 1.0), (param::LOOKAHEAD, 5.0)]);
        let trace = gain_trace(&p, &[(0, -40.0), (12000, -10.0)], 24000);
        let full = trace[23999];
        assert!(trace[12000 + lat(&p)] < full * 0.95, "at the step: {} of {full}", trace[12000 + lat(&p)]);
        let none = params(&[(param::THRESHOLD, -30.0), (param::RATIO, 20.0), (param::KNEE, 0.0), (param::ATTACK, 1.0)]);
        assert!(gain_trace(&none, &[(0, -40.0), (12000, -10.0)], 24000)[12000] > full * 0.1);
    }

    #[test]
    fn stereo_link_shares_the_reduction() {
        let run_link = |link: f32| {
            let p = params(&[(param::THRESHOLD, -30.0), (param::RATIO, 10.0), (param::KNEE, 0.0), (param::STEREO_LINK, link)]);
            let (mut l, mut r) = (vec![db_to_gain(-6.0); 24000], vec![db_to_gain(-50.0); 24000]);
            run(&p, &mut l, &mut r);
            (db(l[23999]) + 6.0, db(r[23999]) + 50.0)
        };
        let (l, r) = run_link(100.0);
        assert!((l - r).abs() < 0.05 && l < -20.0, "linked: L {l:.2}, R {r:.2}");
        let (l, r) = run_link(0.0);
        assert!(l < -20.0 && r.abs() < 0.05, "unlinked: L {l:.2}, R {r:.2}");
    }

    #[test]
    fn auto_makeup_keeps_the_reference_level() {
        for threshold in [-30.0, -20.0, -10.0] {
            let p = params(&[(param::THRESHOLD, threshold), (param::RATIO, 4.0), (param::AUTO_MAKEUP, 1.0)]);
            let gain = steady_gain(&p, MAKEUP_REF_DB);
            assert!(gain.abs() < 0.05, "threshold {threshold}: {gain:.2} dB");
        }
    }
}
