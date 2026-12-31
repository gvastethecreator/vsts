//! Two interpolated delay lines with a tape-style feedback path: each repeat passes a low cut, a
//! high cut and a soft saturator, so repeats get darker and dirtier. The read head glides when
//! the time changes (no clicks) and wobbles slowly with Modulation (wow and a little flutter).

use mini_dsp::{DelayLine, Lfo, Noise, OnePole, Smoother};
use mini_plug::mini_core::{choice_beats, Ctx, Dsp};

use crate::{param, PARAMS};

/// Cover the slow end of the player's beat grid, including a full four-beat bar.
pub(super) const MIN_SYNC_BPM: f32 = 20.0;
const MAX_MS: f32 = 4.0 * 60_000.0 / MIN_SYNC_BPM;
/// Peak wow at 100 % Modulation, in milliseconds (about 0.35 % pitch at 0.55 Hz).
const WOW_MS: f32 = 1.0;
const WOW_HZ: f32 = 0.55;
/// Flutter rides on top of the wow, smaller and faster (about 0.2 % pitch).
const FLUTTER_MS: f32 = 0.05;
const FLUTTER_HZ: f32 = 6.5;
pub(super) const MAX_WOBBLE_MS: f32 = WOW_MS + FLUTTER_MS;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Normal,
    PingPong,
    Cross,
}

impl Mode {
    pub fn from_plain(v: f32) -> Self {
        match v as usize {
            0 => Mode::Normal,
            1 => Mode::PingPong,
            _ => Mode::Cross,
        }
    }
}

/// Delay times (L, R) in milliseconds from the knobs or the synced notes; Link copies L to R.
pub fn times_ms(p: &[f32], tempo: f32) -> (f32, f32) {
    let synced = p[param::SYNC] >= 0.5;
    let time = |t: usize, n: usize| if synced { choice_beats(&PARAMS[n], p[n]) * 60000.0 / tempo.max(MIN_SYNC_BPM) } else { p[t] };
    let l = time(param::TIME_L, param::NOTE_L);
    let r = if p[param::LINK] >= 0.5 { l } else { time(param::TIME_R, param::NOTE_R) };
    (l.clamp(1.0, MAX_MS), r.clamp(1.0, MAX_MS))
}

/// The saturator in the feedback path: unity for small signals, softly limited for loud ones.
#[inline]
pub fn saturate(x: f32, drive: f32) -> f32 {
    if drive <= 0.0 {
        x
    } else {
        let g = 1.0 + 5.0 * drive;
        (g * x).tanh() / g
    }
}

pub struct Delay {
    rate: f32,
    fresh: bool,
    lines: [DelayLine; 2],
    low_cut: [[OnePole; 2]; 2],
    high_cut: [[OnePole; 2]; 2],
    wow: Lfo,
    flutter: Lfo,
    noise: Noise,
    jitter: f32,
    duck_env: f32,
    duck_release: f32,
    time: [Smoother; 2],
    feedback: Smoother,
    mix: Smoother,
    width: Smoother,
    drive: Smoother,
    modulation: Smoother,
    duck: Smoother,
}

impl Dsp for Delay {
    fn new(rate: f32) -> Self {
        let max = ((MAX_MS + MAX_WOBBLE_MS) * 0.001 * rate) as usize + 8;
        Self {
            rate,
            fresh: true,
            lines: [DelayLine::new(max), DelayLine::new(max)],
            low_cut: [[OnePole::default(); 2]; 2],
            high_cut: [[OnePole::default(); 2]; 2],
            wow: Lfo::default(),
            flutter: Lfo { phase: 0.3 },
            noise: Noise::new(0x5eed),
            jitter: 0.0,
            duck_env: 0.0,
            duck_release: (-1.0 / (0.25 * rate)).exp(),
            // The read head glides to a new time like a tape speed change.
            time: [Smoother::new(250.0, rate, 1.0), Smoother::new(250.0, rate, 1.0)],
            feedback: Smoother::new(20.0, rate, 0.0),
            mix: Smoother::new(20.0, rate, 0.0),
            width: Smoother::new(20.0, rate, 1.0),
            drive: Smoother::new(30.0, rate, 0.0),
            modulation: Smoother::new(50.0, rate, 0.0),
            duck: Smoother::new(20.0, rate, 0.0),
        }
    }

    fn reset(&mut self) {
        for line in &mut self.lines {
            line.clear();
        }
        for f in self.low_cut.iter_mut().chain(self.high_cut.iter_mut()).flatten() {
            f.reset();
        }
        self.duck_env = 0.0;
        self.fresh = true;
    }

    fn process(&mut self, p: &[f32], left: &mut [f32], right: &mut [f32], ctx: &Ctx) {
        let rate = self.rate;
        let (tl, tr) = times_ms(p, ctx.tempo);
        let targets = [tl / 1000.0 * rate, tr / 1000.0 * rate, p[param::FEEDBACK] / 100.0, p[param::MIX] / 100.0, p[param::WIDTH] / 100.0, p[param::DRIVE] / 100.0, p[param::MODULATION] / 100.0, p[param::DUCKING] / 100.0];
        let [t0, t1] = &mut self.time;
        let smoothers = [t0, t1, &mut self.feedback, &mut self.mix, &mut self.width, &mut self.drive, &mut self.modulation, &mut self.duck];
        for (s, t) in smoothers.into_iter().zip(targets) {
            if self.fresh { s.reset(t) } else { s.set(t) }
        }
        self.fresh = false;
        for c in 0..2 {
            for f in &mut self.low_cut[c] {
                f.set(p[param::LOW_CUT], rate);
            }
            for f in &mut self.high_cut[c] {
                f.set(p[param::HIGH_CUT], rate);
            }
        }
        let mode = Mode::from_plain(p[param::MODE]);
        let ms = 0.001 * rate;
        let (mut in_peak, mut wet_peak) = (0.0f32, [0.0f32; 2]);

        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let (dl, dr) = (self.time[0].next(), self.time[1].next());
            let (fb, mix, width, drive, modulation, duck) = (self.feedback.next(), self.mix.next(), self.width.next(), self.drive.next(), self.modulation.next(), self.duck.next());
            // Wow plus flutter, with a slowly wandering random part so it never sounds periodic.
            self.jitter += (self.noise.next() - self.jitter) * (2.0 / rate);
            let wobble = modulation * ms * (WOW_MS * (self.wow.next(WOW_HZ, rate) * 0.8 + self.jitter * 8.0).clamp(-1.0, 1.0) + FLUTTER_MS * self.flutter.next(FLUTTER_HZ, rate));
            let read = [self.lines[0].read(dl - 1.0 + wobble), self.lines[1].read(dr - 1.0 + wobble)];
            let mut echo = [0.0f32; 2];
            for c in 0..2 {
                let mut y = read[c];
                for f in &mut self.low_cut[c] {
                    y = f.highpass(y);
                }
                for f in &mut self.high_cut[c] {
                    y = f.lowpass(y);
                }
                echo[c] = saturate(y, drive);
            }
            let (x_l, x_r) = (*l, *r);
            let level = x_l.abs().max(x_r.abs());
            in_peak = in_peak.max(level);
            let (into_l, into_r) = match mode {
                Mode::Normal => (x_l + fb * echo[0], x_r + fb * echo[1]),
                Mode::PingPong => ((x_l + x_r) * 0.5 + fb * echo[1], fb * echo[0]),
                Mode::Cross => (x_l + fb * echo[1], x_r + fb * echo[0]),
            };
            self.lines[0].push(into_l);
            self.lines[1].push(into_r);

            self.duck_env = if level > self.duck_env { level } else { level + (self.duck_env - level) * self.duck_release };
            let duck_gain = 1.0 - duck * (self.duck_env * 4.0).min(1.0);
            let (mid, side) = ((echo[0] + echo[1]) * 0.5, (echo[0] - echo[1]) * 0.5 * width);
            let (wl, wr) = ((mid + side) * duck_gain, (mid - side) * duck_gain);
            wet_peak[0] = wet_peak[0].max(wl.abs());
            wet_peak[1] = wet_peak[1].max(wr.abs());
            // Linear mix, like the rest of the family and the measured reference.
            *l = x_l * (1.0 - mix) + wl * mix;
            *r = x_r * (1.0 - mix) + wr * mix;
        }
        let t = ctx.telemetry;
        t.meters[0].set(in_peak);
        t.meters[1].set(wet_peak[0].max(wet_peak[1]));
        t.meters[2].set(ctx.tempo);
        t.meters[3].set(wet_peak[0]);
        t.meters[4].set(wet_peak[1]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MiniDelay;
    use mini_plug::mini_core::Telemetry;
    use mini_plug::Plugin;

    fn params(set: &[(usize, f32)]) -> Vec<f32> {
        let mut p: Vec<f32> = MiniDelay::PARAMS.iter().map(|d| d.default).collect();
        for &(i, v) in set {
            p[i] = v;
        }
        p
    }

    /// Clean, unsynced, 100 % wet, filters wide open.
    fn clean(time: f32, feedback: f32, mode: Mode) -> Vec<(usize, f32)> {
        vec![(param::SYNC, 0.0), (param::TIME_L, time), (param::TIME_R, time), (param::FEEDBACK, feedback), (param::MODE, mode as u8 as f32), (param::MIX, 100.0), (param::LOW_CUT, 20.0), (param::HIGH_CUT, 20000.0)]
    }

    fn run(p: &[f32], l: &mut [f32], r: &mut [f32], tempo: f32) {
        let mut dsp = Delay::new(48000.0);
        let telemetry = Telemetry::default();
        let ctx = Ctx { tempo, telemetry: &telemetry, audition: 0, latency: 0 };
        for start in (0..l.len()).step_by(512) {
            let end = (start + 512).min(l.len());
            dsp.process(p, &mut l[start..end], &mut r[start..end], &ctx);
        }
    }

    fn peak_near(x: &[f32], at: usize) -> f32 {
        x[at.saturating_sub(40)..(at + 40).min(x.len())].iter().fold(0.0f32, |m, s| m.max(s.abs()))
    }

    #[test]
    fn normal_echoes_land_on_time_and_fall_by_the_feedback() {
        let p = params(&clean(250.0, 50.0, Mode::Normal));
        let (mut l, mut r) = (vec![0.0; 48000], vec![0.0; 48000]);
        l[0] = 0.1;
        r[0] = 0.1;
        run(&p, &mut l, &mut r, 120.0);
        let first = l.iter().position(|s| s.abs() > 1e-3).unwrap();
        assert!((first as i64 - 12000).abs() <= 1, "first echo at {first}");
        // A 1 kHz burst (where the filters are flat): each echo's RMS falls by the feedback.
        let burst = |i: usize| if i < 240 { (std::f32::consts::TAU * 1000.0 * i as f32 / 48000.0).sin() * 0.1 * (std::f32::consts::PI * i as f32 / 240.0).sin() } else { 0.0 };
        let (mut l, mut r): (Vec<f32>, Vec<f32>) = ((0..48000).map(burst).collect(), vec![0.0; 48000]);
        r.copy_from_slice(&l);
        run(&p, &mut l, &mut r, 120.0);
        let rms = |k: usize| (l[12000 * k..12000 * k + 300].iter().map(|v| v * v).sum::<f32>()).sqrt();
        for k in 2..=3 {
            let ratio = rms(k) / rms(k - 1);
            assert!((ratio - 0.5).abs() < 0.02, "repeat {k}: ratio {ratio}");
        }
    }

    #[test]
    fn ping_pong_alternates_sides_and_cross_swaps_each_repeat() {
        let p = params(&clean(100.0, 60.0, Mode::PingPong));
        let (mut l, mut r) = (vec![0.0; 24000], vec![0.0; 24000]);
        l[0] = 0.1;
        r[0] = 0.1;
        run(&p, &mut l, &mut r, 120.0);
        for k in 1..=4 {
            let (a, b) = (peak_near(&l, 4800 * k), peak_near(&r, 4800 * k));
            let (on, off) = if k % 2 == 1 { (a, b) } else { (b, a) };
            assert!(on > 0.01 && off < on * 1e-3, "ping-pong repeat {k}: L {a} R {b}");
        }
        let p = params(&clean(100.0, 60.0, Mode::Cross));
        let (mut l, mut r) = (vec![0.0; 24000], vec![0.0; 24000]);
        l[0] = 0.1;
        run(&p, &mut l, &mut r, 120.0);
        for k in 1..=4 {
            let (a, b) = (peak_near(&l, 4800 * k), peak_near(&r, 4800 * k));
            let (on, off) = if k % 2 == 1 { (a, b) } else { (b, a) };
            assert!(on > 0.01 && off < on * 1e-3, "cross repeat {k}: L {a} R {b}");
        }
    }

    #[test]
    fn synced_notes_follow_the_tempo_and_link_copies_left() {
        let note = |name: &str| PARAMS[param::NOTE_L].to_plain(PARAMS[param::NOTE_L].parse(name).unwrap());
        let p = params(&[(param::SYNC, 1.0), (param::NOTE_L, note("1/8D")), (param::NOTE_R, note("1/4")), (param::LINK, 0.0)]);
        assert_eq!(times_ms(&p, 120.0), (375.0, 500.0));
        assert_eq!(times_ms(&p, 100.0), (450.0, 600.0));
        let linked = params(&[(param::SYNC, 1.0), (param::NOTE_L, note("1/8D")), (param::NOTE_R, note("1/4")), (param::LINK, 1.0)]);
        assert_eq!(times_ms(&linked, 120.0), (375.0, 375.0));

        // Check the actual read heads, including the longer, unlinked right channel.
        let mut p = params(&clean(250.0, 0.0, Mode::Normal));
        p[param::SYNC] = 1.0;
        p[param::LINK] = 0.0;
        p[param::NOTE_L] = note("1/4");
        p[param::NOTE_R] = note("1 bar");
        let tail = MiniDelay::tail(&p, 48000.0) as usize;
        for (tempo, bar) in [(48.0, 240_000), (20.0, 576_000)] {
            let mut l = vec![0.0; bar + 64];
            l[0] = 0.1;
            let mut r = l.clone();
            run(&p, &mut l, &mut r, tempo);
            for (channel, at) in [(&l, bar / 4), (&r, bar)] {
                let first = channel.iter().position(|s| s.abs() > 1e-3).unwrap();
                assert!(first.abs_diff(at) <= 1, "{tempo} BPM: first echo at {first}, expected {at}");
                assert!(first < tail);
            }
        }
        p[param::FEEDBACK] = 80.0;
        // The 47th echo is still above -90 dB. A two-minute cap cuts it off.
        assert!(MiniDelay::tail(&p, 48000.0) >= 47 * 576_000);
        p[param::LINK] = 1.0;
        assert!(MiniDelay::tail(&p, 48000.0) < 48 * 144_000);
        // The default delay and reverb fit the player's 30 s rack budget.
        let default_seconds = MiniDelay::tail(&params(&[]), 48000.0) as f32 / 48000.0;
        assert!(default_seconds + 3.412 <= 30.0);
    }

    /// Energy above 6 kHz relative to the whole echo, from a direct DFT of a short window.
    fn high_share(x: &[f32], at: usize) -> f32 {
        let w = &x[at - 64..at + 192];
        let (mut hi, mut all) = (0.0f32, 0.0f32);
        for k in 1..128 {
            let f = k as f32 * 48000.0 / 256.0;
            let (mut re, mut im) = (0.0f32, 0.0f32);
            for (n, &v) in w.iter().enumerate() {
                let a = std::f32::consts::TAU * k as f32 * n as f32 / 256.0;
                re += v * a.cos();
                im -= v * a.sin();
            }
            let e = re * re + im * im;
            all += e;
            if f > 6000.0 {
                hi += e;
            }
        }
        hi / all
    }

    #[test]
    fn tape_repeats_get_darker_each_time() {
        let mut set = clean(100.0, 70.0, Mode::Normal);
        set.push((param::HIGH_CUT, 5000.0));
        let p = params(&set);
        let (mut l, mut r) = (vec![0.0; 24000], vec![0.0; 24000]);
        l[0] = 0.1;
        r[0] = 0.1;
        run(&p, &mut l, &mut r, 120.0);
        let shares: Vec<f32> = (1..=3).map(|k| high_share(&l, 4800 * k)).collect();
        assert!(shares[0] > shares[1] && shares[1] > shares[2], "high share per repeat {shares:?}");
    }

    #[test]
    fn moving_the_time_glides_without_clicks() {
        let rate = 48000.0;
        let mut dsp = Delay::new(rate);
        let telemetry = Telemetry::default();
        let ctx = Ctx { tempo: 120.0, telemetry: &telemetry, audition: 0, latency: 0 };
        let mut p = params(&clean(300.0, 30.0, Mode::Normal));
        let mut prev = 0.0f32;
        let mut worst = 0.0f32;
        for block in 0..300 {
            if block == 150 {
                p[param::TIME_L] = 520.0;
                p[param::TIME_R] = 520.0;
            }
            let (mut l, mut r): (Vec<f32>, Vec<f32>) = ((0..256).map(|i| (std::f32::consts::TAU * 220.0 * (block * 256 + i) as f32 / rate).sin() * 0.5).collect(), vec![0.0; 256]);
            r.copy_from_slice(&l);
            dsp.process(&p, &mut l, &mut r, &ctx);
            for &s in &l {
                if block > 70 {
                    worst = worst.max((s - prev).abs());
                }
                prev = s;
            }
        }
        // A 220 Hz sine at 0.5 moves at most 0.0144 per sample; even a doubled pitch during the
        // glide stays far below a click.
        assert!(worst < 0.08, "largest step {worst}");
    }

    #[test]
    fn modulation_wobbles_pitch_like_tape() {
        // Tape echoes specify wow and flutter of a few tenths of a percent.
        let rate = 48000.0;
        let set = { let mut s = clean(300.0, 0.0, Mode::Normal); s.push((param::MODULATION, 100.0)); s };
        let p = params(&set);
        let n = 8 * 48000;
        let mut l: Vec<f32> = (0..n).map(|i| (std::f32::consts::TAU * 1000.0 * i as f32 / rate).sin() * 0.3).collect();
        let mut r = l.clone();
        run(&p, &mut l, &mut r, 120.0);
        // Instantaneous frequency from rising zero crossings, over 10-cycle spans.
        let crossings: Vec<f64> = (48000..n - 1).filter(|&i| l[i] <= 0.0 && l[i + 1] > 0.0).map(|i| i as f64 + f64::from(l[i] / (l[i] - l[i + 1]))).collect();
        let freqs: Vec<f64> = crossings.windows(11).map(|w| 10.0 * 48000.0 / (w[10] - w[0])).collect();
        let dev = freqs.iter().map(|f| (f / 1000.0 - 1.0).abs()).fold(0.0, f64::max);
        assert!((0.002..0.008).contains(&dev), "peak pitch deviation {:.3} %", dev * 100.0);
    }

    #[test]
    fn full_feedback_with_drive_stays_bounded() {
        let mut set = clean(50.0, 100.0, Mode::Normal);
        set.push((param::DRIVE, 100.0));
        let p = params(&set);
        let (mut l, mut r): (Vec<f32>, Vec<f32>) = ((0..96000).map(|i| if i < 2400 { (i as f32 * 0.1).sin() } else { 0.0 }).collect(), vec![0.0; 96000]);
        r.copy_from_slice(&l);
        run(&p, &mut l, &mut r, 120.0);
        assert!(l.iter().all(|s| s.is_finite() && s.abs() < 1.0));
        assert_eq!(MiniDelay::tail(&p, 48000.0), u32::MAX);
    }

    #[test]
    fn zero_mix_is_the_dry_signal() {
        let p = params(&[(param::MIX, 0.0)]);
        let input: Vec<f32> = (0..4096).map(|i| (i as f32 * 0.05).sin() * 0.5).collect();
        let (mut l, mut r) = (input.clone(), input.clone());
        run(&p, &mut l, &mut r, 120.0);
        assert_eq!(l, input);
    }
}
