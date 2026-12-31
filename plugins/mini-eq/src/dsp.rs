//! Six minimum-phase bands with analog-matched responses (M. Vicanek, "Matched Second Order
//! Digital Filters", 2016): the poles come from the analog poles by impulse invariance, and the
//! zeros are chosen so the magnitude equals the analog one at DC, at Nyquist and at the band
//! frequency. Unlike the bilinear transform, a bell near Nyquist keeps its analog shape.
//!
//! Parameters glide (frequency and Q in octaves, gain in dB) and coefficients follow every 16
//! samples. Turning a band on or off, or changing its type or slope, fades the band out and in,
//! so nothing clicks.

use std::f64::consts::{PI, TAU};

use mini_dsp::Smoother;
use mini_plug::mini_core::{Ctx, Dsp};

use crate::param;

pub const BANDS: usize = 6;
const UPDATE: usize = 16;
/// Band fades for on/off and type changes.
const FADE_MS: f32 = 6.0;
/// Butterworth section Qs for 4 and 8 poles (the last one takes the band's Q).
const BUTTER4: [f64; 2] = [0.5412, 1.3066];
const BUTTER8: [f64; 4] = [0.5098, 0.6013, 0.9000, 2.5629];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BandType {
    LowCut,
    LowShelf,
    Bell,
    Notch,
    HighShelf,
    HighCut,
}

impl BandType {
    pub fn from_plain(v: f32) -> Self {
        use BandType::*;
        [LowCut, LowShelf, Bell, Notch, HighShelf, HighCut][(v as usize).min(5)]
    }

    pub fn is_cut(self) -> bool {
        matches!(self, BandType::LowCut | BandType::HighCut)
    }

    /// Cuts and notches have no gain.
    pub fn has_gain(self) -> bool {
        !matches!(self, BandType::LowCut | BandType::HighCut | BandType::Notch)
    }
}

/// One band's settings in plain units.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Band {
    pub on: bool,
    pub kind: BandType,
    pub freq: f32,
    pub gain: f32,
    pub q: f32,
    /// 0, 1, 2 for 12, 24 and 48 dB/oct.
    pub slope: usize,
}

impl Band {
    pub fn from_params(p: &[f32], band: usize) -> Self {
        let b = band * 6;
        Self {
            on: p[b + param::ON] >= 0.5,
            kind: BandType::from_plain(p[b + param::TYPE]),
            freq: p[b + param::FREQ],
            gain: p[b + param::GAIN] * p[param::SCALE] / 100.0,
            q: p[b + param::Q],
            slope: p[b + param::SLOPE] as usize,
        }
    }

    pub fn sections(&self) -> usize {
        if self.kind.is_cut() { [1, 2, 4][self.slope.min(2)] } else { 1 }
    }
}

/// One second-order section. Coefficients and state are f64: at 20-100 Hz, 1 + a1 + a2 is
/// tiny and f32 loses it to rounding.
#[derive(Clone, Copy, Default, Debug)]
pub struct Biquad {
    pub b0: f64,
    pub b1: f64,
    pub b2: f64,
    pub a1: f64,
    pub a2: f64,
}

impl Biquad {
    /// 1 / H: a cut is the exact reciprocal of the boost with the same settings.
    fn inverted(&self) -> Self {
        let k = 1.0 / self.b0;
        Self { b0: k, b1: self.a1 * k, b2: self.a2 * k, a1: self.b1 * k, a2: self.b2 * k }
    }

    /// Magnitude at `freq` (|H(e^jw)|), in dB.
    pub fn db(&self, freq: f32, rate: f32) -> f32 {
        let w = TAU * freq as f64 / rate as f64;
        let (c1, s1, c2, s2) = (w.cos(), w.sin(), (2.0 * w).cos(), (2.0 * w).sin());
        let (nr, ni) = (self.b0 + self.b1 * c1 + self.b2 * c2, -(self.b1 * s1 + self.b2 * s2));
        let (dr, di) = (1.0 + self.a1 * c1 + self.a2 * c2, -(self.a1 * s1 + self.a2 * s2));
        (10.0 * ((nr * nr + ni * ni) / (dr * dr + di * di)).max(1e-30).log10()) as f32
    }
}

/// Analog magnitude squared of one second-order section at `u` = f / f0.
fn analog2(kind: BandType, u: f64, gain_db: f64, q: f64) -> f64 {
    let a = 10f64.powf(gain_db / 40.0);
    let x = 1.0 - u * u;
    let base = x * x + (u / q) * (u / q);
    match kind {
        BandType::HighCut => 1.0 / base,
        BandType::LowCut => u.powi(4) / base,
        BandType::Notch => x * x / base,
        BandType::Bell => (x * x + (u * a / q).powi(2)) / (x * x + (u / (a * q)).powi(2)),
        BandType::LowShelf => {
            let m = (a.sqrt() * u / q).powi(2);
            a * a * ((a - u * u).powi(2) + m) / ((1.0 - a * u * u).powi(2) + m)
        }
        BandType::HighShelf => {
            let m = (a.sqrt() * u / q).powi(2);
            a * a * ((1.0 - a * u * u).powi(2) + m) / ((a - u * u).powi(2) + m)
        }
    }
}

/// Band-pass used by Solo for bells, shelves and notches.
fn analog_bandpass2(u: f64, q: f64) -> f64 {
    let x = 1.0 - u * u;
    (u / q).powi(2) / (x * x + (u / q).powi(2))
}

/// The section Qs of a band (Butterworth for steep cuts, with the band's Q on the last).
fn section_qs(band: &Band) -> ([f64; 4], usize) {
    let n = band.sections();
    let q = band.q as f64;
    let mut qs = [q; 4];
    let scale = q / std::f64::consts::FRAC_1_SQRT_2;
    match n {
        2 => {
            qs[..2].copy_from_slice(&BUTTER4);
            qs[1] *= scale;
        }
        4 => {
            qs.copy_from_slice(&BUTTER8);
            qs[3] *= scale;
        }
        _ => {}
    }
    (qs, n)
}

/// Analog magnitude of a whole band at `freq`, in dB (the target of the matched design).
pub fn analog_db(band: &Band, freq: f32) -> f32 {
    let (qs, n) = section_qs(band);
    let u = freq as f64 / band.freq as f64;
    let gain = if band.kind.has_gain() { band.gain as f64 } else { 0.0 };
    (0..n).map(|i| 10.0 * analog2(band.kind, u, gain, qs[i]).max(1e-20).log10()).sum::<f64>() as f32
}

/// Poles by impulse invariance from the analog pole frequency and Q.
fn poles(pole_hz: f64, pole_q: f64, rate: f64) -> (f64, f64) {
    let w = TAU * pole_hz / rate;
    let zeta = 0.5 / pole_q;
    let r = (-zeta * w).exp();
    let a1 = if zeta <= 1.0 { -2.0 * r * ((1.0 - zeta * zeta).sqrt() * w).cos() } else { -2.0 * r * ((zeta * zeta - 1.0).sqrt() * w).cosh() };
    (a1, r * r)
}

/// The denominator's magnitude squared at `f`, in Vicanek's phi form, with the phi terms.
fn den2(a1: f64, a2: f64, f: f64, rate: f64) -> (f64, f64, f64, f64) {
    let p1 = (PI * f / rate).sin().powi(2);
    let p0 = 1.0 - p1;
    let p2 = 4.0 * p0 * p1;
    ((1.0 + a1 + a2).powi(2) * p0 + (1.0 - a1 + a2).powi(2) * p1 - 4.0 * a2 * p2, p0, p1, p2)
}

/// Matched high-pass: a true double zero at DC, k·(1 - 1/z)², scaled to match at the cutoff.
fn matched_highpass(f0: f64, q: f64, mag2: impl Fn(f64) -> f64, rate: f64) -> Biquad {
    let (a1, a2) = poles(f0, q, rate);
    let f = f0.min(0.45 * rate);
    let (den, _, p1, _) = den2(a1, a2, f, rate);
    let k = (mag2(f) * den / (16.0 * p1 * p1)).sqrt();
    Biquad { b0: k, b1: -2.0 * k, b2: k, a1, a2 }
}

/// Matched notch: zeros exactly on the unit circle at the notch frequency, unity at DC.
fn matched_notch(f0: f64, q: f64, rate: f64) -> Biquad {
    let (a1, a2) = poles(f0, q, rate);
    let c = (TAU * f0.min(0.499 * rate) / rate).cos();
    let k = (1.0 + a1 + a2) / (2.0 - 2.0 * c);
    Biquad { b0: k, b1: -2.0 * c * k, b2: k, a1, a2 }
}

/// Matched biquad from the analog pole (w_p, q_p) and the analog magnitude squared `mag2(f)`.
fn matched(pole_hz: f64, pole_q: f64, mag2: impl Fn(f64) -> f64, match_hz: f64, rate: f64) -> Biquad {
    let (a1, a2) = poles(pole_hz, pole_q, rate);
    let big_a0 = (1.0 + a1 + a2).powi(2);
    let big_a1 = (1.0 - a1 + a2).powi(2);
    let f = match_hz.min(0.45 * rate);
    let (den, p0, p1, p2) = den2(a1, a2, f, rate);
    let big_b0 = big_a0 * mag2(0.0);
    let big_b1 = big_a1 * mag2(rate / 2.0);
    let big_b2 = (mag2(f) * den - big_b0 * p0 - big_b1 * p1) / p2;
    let (r0, r1) = (big_b0.max(0.0).sqrt(), big_b1.max(0.0).sqrt());
    let wsum = 0.5 * (r0 + r1);
    let b0 = 0.5 * (wsum + (wsum * wsum + big_b2).max(0.0).sqrt());
    let b1 = 0.5 * (r0 - r1);
    let b2 = if b0.abs() > 1e-15 { -big_b2 / (4.0 * b0) } else { 0.0 };
    Biquad { b0, b1, b2, a1, a2 }
}

/// The band's sections; returns how many are used.
pub fn design(band: &Band, rate: f32, out: &mut [Biquad; 4]) -> usize {
    let (qs, n) = section_qs(band);
    let (f0, rate) = (band.freq as f64, rate as f64);
    // Cuts are designed as the boost and inverted: impulse invariance maps the narrow poles of a
    // boost well, the wide poles of a cut badly.
    let invert = band.kind.has_gain() && band.gain < 0.0;
    let gain = band.gain.abs() as f64;
    let a = 10f64.powf(gain / 40.0);
    for (i, section) in out.iter_mut().take(n).enumerate() {
        let q = qs[i];
        let mag2 = |f: f64| analog2(band.kind, f / f0, gain, q);
        *section = match band.kind {
            BandType::Bell => matched(f0, q * a, mag2, f0, rate),
            BandType::LowShelf => matched(f0 / a.sqrt(), q, mag2, f0, rate),
            BandType::HighShelf => matched(f0 * a.sqrt(), q, mag2, f0, rate),
            BandType::LowCut => matched_highpass(f0, q, mag2, rate),
            BandType::Notch => matched_notch(f0, q, rate),
            BandType::HighCut => matched(f0, q, mag2, f0, rate),
        };
        if invert {
            *section = section.inverted();
        }
    }
    n
}

/// Solo's filter: a high-pass for a low cut, a low-pass for a high cut, else a band-pass.
pub fn solo_design(band: &Band, rate: f32) -> Biquad {
    let (f0, rate) = (band.freq as f64, rate as f64);
    let q = std::f64::consts::FRAC_1_SQRT_2;
    match band.kind {
        BandType::LowCut => matched_highpass(f0, q, |f| analog2(BandType::LowCut, f / f0, 0.0, q), rate),
        BandType::HighCut => matched(f0, q, |f| analog2(BandType::HighCut, f / f0, 0.0, q), f0, rate),
        _ => {
            let q = (band.q as f64).max(0.4);
            matched(f0, q, |f| analog_bandpass2(f / f0, q), f0, rate)
        }
    }
}

/// Raised-cosine fade curve: no corner at either end, so a fade never clicks.
#[inline]
fn eased(t: f32) -> f64 {
    0.5 - 0.5 * (PI * t as f64).cos()
}

#[derive(Clone, Copy, Default)]
struct State {
    z1: f64,
    z2: f64,
}

impl State {
    #[inline]
    fn run(&mut self, c: &Biquad, x: f64) -> f64 {
        let y = c.b0 * x + self.z1;
        self.z1 = c.b1 * x - c.a1 * y + self.z2;
        self.z2 = c.b2 * x - c.a2 * y;
        y
    }
}

struct Live {
    /// The configuration the filter runs (type and slope); changes wait for a fade-out.
    kind: BandType,
    slope: usize,
    on: bool,
    fade: f32,
    freq: Smoother,
    gain: Smoother,
    q: Smoother,
    coefs: [Biquad; 4],
    sections: usize,
    state: [[State; 4]; 2],
    designed: Option<(f32, f32, f32)>,
}

pub struct Eq {
    rate: f32,
    fresh: bool,
    bands: [Live; BANDS],
    solo: [State; 2],
    solo_coefs: Biquad,
    solo_fade: f32,
    solo_band: usize,
    mix: Smoother,
    counter: usize,
}

impl Eq {
    fn update(&mut self) {
        let rate = self.rate;
        for live in self.bands.iter_mut() {
            let (freq, gain, q) = (live.freq.value().exp2(), live.gain.value(), live.q.value().exp2());
            if live.designed != Some((freq, gain, q)) {
                let band = Band { on: true, kind: live.kind, freq, gain, q, slope: live.slope };
                live.sections = design(&band, rate, &mut live.coefs);
                live.designed = Some((freq, gain, q));
            }
        }
        if self.solo_band > 0 {
            let live = &self.bands[self.solo_band - 1];
            let band = Band { on: true, kind: live.kind, freq: live.freq.value().exp2(), gain: 0.0, q: live.q.value().exp2(), slope: live.slope };
            self.solo_coefs = solo_design(&band, rate);
        }
    }
}

impl Dsp for Eq {
    fn new(rate: f32) -> Self {
        let live = || Live {
            kind: BandType::Bell,
            slope: 1,
            on: false,
            fade: 0.0,
            freq: Smoother::new(25.0, rate, 10.0),
            gain: Smoother::new(25.0, rate, 0.0),
            q: Smoother::new(25.0, rate, 0.0),
            coefs: [Biquad::default(); 4],
            sections: 1,
            state: [[State::default(); 4]; 2],
            designed: None,
        };
        Self {
            rate,
            fresh: true,
            bands: std::array::from_fn(|_| live()),
            solo: [State::default(); 2],
            solo_coefs: Biquad::default(),
            solo_fade: 0.0,
            solo_band: 0,
            mix: Smoother::new(20.0, rate, 1.0),
            counter: 0,
        }
    }

    fn reset(&mut self) {
        for live in &mut self.bands {
            live.state = [[State::default(); 4]; 2];
        }
        self.solo = [State::default(); 2];
        self.fresh = true;
    }

    fn process(&mut self, p: &[f32], left: &mut [f32], right: &mut [f32], ctx: &Ctx) {
        let fade_step = 1.0 / (FADE_MS * 0.001 * self.rate);
        let fresh = self.fresh;
        self.fresh = false;
        for (i, live) in self.bands.iter_mut().enumerate() {
            let band = Band::from_params(p, i);
            let targets = [band.freq.clamp(10.0, 0.49 * self.rate).log2(), band.gain, band.q.log2()];
            for (s, t) in [&mut live.freq, &mut live.gain, &mut live.q].into_iter().zip(targets) {
                if fresh { s.reset(t) } else { s.set(t) }
            }
            if fresh {
                live.kind = band.kind;
                live.slope = band.slope;
                live.on = band.on;
                live.fade = if band.on { 1.0 } else { 0.0 };
                live.designed = None;
            }
        }
        if fresh {
            self.mix.reset(p[param::MIX] / 100.0);
        } else {
            self.mix.set(p[param::MIX] / 100.0);
        }
        let solo = (ctx.audition as usize).min(BANDS);
        if solo > 0 {
            self.solo_band = solo;
        }
        if fresh {
            self.update();
        }

        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            if self.counter == 0 {
                self.update();
            }
            self.counter = (self.counter + 1) % UPDATE;
            let mix = self.mix.next() as f64;
            let dry = [*l as f64, *r as f64];
            let mut y = dry;
            for (i, live) in self.bands.iter_mut().enumerate() {
                live.freq.next();
                live.gain.next();
                live.q.next();
                // A new type or slope fades the band out, switches, and fades it back in.
                let target_kind = BandType::from_plain(p[i * 6 + param::TYPE]);
                let target_slope = p[i * 6 + param::SLOPE] as usize;
                let want_on = p[i * 6 + param::ON] >= 0.5;
                let changed = target_kind != live.kind || (target_kind.is_cut() && target_slope != live.slope);
                let goal = if want_on && !changed { 1.0 } else { 0.0 };
                if live.fade < goal {
                    live.fade = (live.fade + fade_step).min(1.0);
                } else if live.fade > goal {
                    live.fade = (live.fade - fade_step).max(0.0);
                }
                if live.fade == 0.0 && changed {
                    live.kind = target_kind;
                    live.slope = target_slope;
                    live.designed = None;
                    live.state = [[State::default(); 4]; 2];
                }
                if live.fade == 0.0 {
                    continue;
                }
                for c in 0..2 {
                    let mut v = y[c];
                    for s in 0..live.sections {
                        v = live.state[c][s].run(&live.coefs[s], v);
                    }
                    y[c] += eased(live.fade) * (v - y[c]);
                }
            }
            // Fade between the normal mix and the isolated band, even at 0% Mix.
            for c in 0..2 {
                y[c] = dry[c] + mix * (y[c] - dry[c]);
            }
            let solo_goal = if solo > 0 { 1.0 } else { 0.0 };
            if self.solo_fade < solo_goal {
                self.solo_fade = (self.solo_fade + fade_step).min(1.0);
            } else if self.solo_fade > solo_goal {
                self.solo_fade = (self.solo_fade - fade_step).max(0.0);
            }
            if self.solo_fade > 0.0 {
                for c in 0..2 {
                    let v = self.solo[c].run(&self.solo_coefs, dry[c]);
                    y[c] += eased(self.solo_fade) * (v - y[c]);
                }
            } else {
                self.solo_band = 0;
            }
            *l = y[0] as f32;
            *r = y[1] as f32;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MiniEq;
    use mini_plug::mini_core::Telemetry;
    use mini_plug::Plugin;

    fn params(set: &[(usize, f32)]) -> Vec<f32> {
        let mut p: Vec<f32> = MiniEq::PARAMS.iter().map(|d| d.default).collect();
        for &(i, v) in set {
            p[i] = v;
        }
        p
    }

    fn band_param(band: usize, field: usize) -> usize {
        band * 6 + field
    }

    fn sine(freq: f32, rate: f32, n: usize) -> Vec<f32> {
        (0..n).map(|i| ((i as f64 * freq as f64 / rate as f64).fract() * std::f64::consts::TAU).sin() as f32 * 0.1).collect()
    }

    fn run(p: &[f32], l: &mut [f32], r: &mut [f32], rate: f32, audition: u32) {
        let mut dsp = Eq::new(rate);
        let telemetry = Telemetry::default();
        let ctx = Ctx { tempo: 120.0, telemetry: &telemetry, audition, latency: 0 };
        for start in (0..l.len()).step_by(128) {
            let end = (start + 128).min(l.len());
            dsp.process(p, &mut l[start..end], &mut r[start..end], &ctx);
        }
    }

    fn measured_db(p: &[f32], freq: f32, rate: f32, audition: u32) -> f32 {
        let n = (rate * 0.5) as usize;
        let mut l = sine(freq, rate, n);
        let mut r = l.clone();
        run(p, &mut l, &mut r, rate, audition);
        let rms = |x: &[f32]| (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt();
        20.0 * (rms(&l[n / 2..]) / (0.1 / 2f32.sqrt())).log10()
    }

    fn digital_db(band: &Band, freq: f32, rate: f32) -> f32 {
        let mut c = [Biquad::default(); 4];
        let n = design(band, rate, &mut c);
        c[..n].iter().map(|s| s.db(freq, rate)).sum()
    }

    #[test]
    fn a_bell_near_nyquist_keeps_its_analog_shape() {
        // Bilinear (cookbook) bells get squeezed toward Nyquist: a +12 dB bell at 15 kHz misses
        // the analog curve by 7.2 dB at 44.1 kHz. Matched bells stay within about 1 dB, boost or
        // cut, so 15 kHz has the same shape at 44.1 and at 96 kHz.
        for gain in [12.0, -12.0] {
            let bell = Band { on: true, kind: BandType::Bell, freq: 15000.0, gain, q: 1.0, slope: 1 };
            for (rate, tolerance) in [(44100.0, 1.2), (96000.0, 0.3)] {
                let mut f = 100.0;
                while f <= 20000.0 {
                    let (want, got) = (analog_db(&bell, f), digital_db(&bell, f, rate));
                    assert!((got - want).abs() < tolerance, "{gain} dB at {rate}: {f:.0} Hz digital {got:.2}, analog {want:.2}");
                    f *= 1.05;
                }
                assert!((digital_db(&bell, 15000.0, rate) - gain).abs() < 0.05);
            }
        }
    }

    #[test]
    fn every_band_type_follows_its_analog_response() {
        for kind in 0..6 {
            for slope in 0..3 {
                let band = Band { on: true, kind: BandType::from_plain(kind as f32), freq: 1000.0, gain: 9.0, q: 0.9, slope };
                for f in [50.0, 250.0, 700.0, 1000.0, 1400.0, 4000.0, 12000.0] {
                    let (want, got) = (analog_db(&band, f), digital_db(&band, f, 48000.0));
                    let ok = if want < -60.0 { got < -55.0 } else { (got - want).abs() < 0.4 };
                    assert!(ok, "type {kind} slope {slope} at {f}: digital {got:.2}, analog {want:.2}");
                }
            }
        }
        // Shelves reach their gain; cuts fall at 12, 24 and 48 dB/oct.
        let shelf = Band { on: true, kind: BandType::LowShelf, freq: 1000.0, gain: 9.0, q: 0.71, slope: 0 };
        assert!((digital_db(&shelf, 20.0, 48000.0) - 9.0).abs() < 0.1);
        for (slope, want) in [(0, 12.0), (1, 24.0), (2, 48.0)] {
            let cut = Band { on: true, kind: BandType::LowCut, freq: 1000.0, gain: 0.0, q: 0.71, slope };
            let drop = digital_db(&cut, 125.0, 48000.0) - digital_db(&cut, 62.5, 48000.0);
            assert!((drop - want).abs() < 1.0, "slope {slope}: {drop:.1}");
        }
    }

    #[test]
    fn the_sound_is_the_drawn_curve_and_scale_multiplies_the_gains() {
        let set = [(band_param(2, param::GAIN), 6.0), (band_param(3, param::GAIN), -4.0), (band_param(1, param::GAIN), 3.0), (band_param(4, param::GAIN), 5.0), (band_param(0, param::ON), 1.0)];
        for scale in [100.0, 200.0, 0.0] {
            let mut p = params(&set);
            p[param::SCALE] = scale;
            for f in [60.0, 400.0, 2500.0, 9000.0] {
                let drawn: f32 = (0..BANDS).map(|i| Band::from_params(&p, i)).filter(|b| b.on).map(|b| digital_db(&b, f, 48000.0)).sum();
                let got = measured_db(&p, f, 48000.0, 0);
                assert!((got - drawn).abs() < 0.15, "scale {scale} at {f}: measured {got:.2}, drawn {drawn:.2}");
                if scale == 0.0 {
                    // Only the low cut (no gain) is left.
                    assert!(f < 100.0 || got.abs() < 0.1, "flat at {f}: {got:.2}");
                }
            }
        }
    }

    #[test]
    fn moving_switching_and_retyping_a_band_does_not_click() {
        let rate = 48000.0;
        let mut dsp = Eq::new(rate);
        let telemetry = Telemetry::default();
        let ctx = Ctx { tempo: 120.0, telemetry: &telemetry, audition: 0, latency: 0 };
        let mut p = params(&[(band_param(2, param::GAIN), 12.0), (band_param(2, param::Q), 3.0)]);
        let (mut largest, mut prev, mut prev2, mut at) = (0.0f32, 0.0f32, 0.0f32, 0usize);
        for block in 0..600 {
            // Freq jumps, the band turns off and on, the type changes, all on block edges.
            p[band_param(2, param::FREQ)] = if (block / 25) % 2 == 0 { 250.0 } else { 900.0 };
            p[band_param(2, param::ON)] = if (block / 90) % 2 == 0 { 1.0 } else { 0.0 };
            p[band_param(2, param::TYPE)] = if (block / 140) % 2 == 0 { 2.0 } else { 1.0 };
            let mut l: Vec<f32> = (0..64).map(|i| ((block * 64 + i) as f32 * 300.0 / rate * std::f32::consts::TAU).sin() * 0.25).collect();
            let mut r = l.clone();
            dsp.process(&p, &mut l, &mut r, &ctx);
            for &v in &l {
                if block > 4 && (v - 2.0 * prev + prev2).abs() > largest {
                    largest = (v - 2.0 * prev + prev2).abs();
                    at = block;
                }
                prev2 = prev;
                prev = v;
            }
        }
        // A click is a jump in slope. A 300 Hz sine, even 12 dB up (amplitude 1), bends by at
        // most (2π·300/48000)² ≈ 0.0015 per sample; a step of 0.05 would bend by 0.05.
        assert!(largest < 0.005, "largest bend {largest} at block {at}");
    }

    #[test]
    fn solo_plays_only_that_band() {
        // Band 3 is a bell at 400 Hz: Solo keeps 400 Hz and drops 4 kHz.
        for mix in [100.0, 50.0, 0.0] {
            let p = params(&[(param::MIX, mix)]);
            assert!(measured_db(&p, 400.0, 48000.0, 3).abs() < 0.3, "mix {mix}");
            assert!(measured_db(&p, 4000.0, 48000.0, 3) < -15.0, "mix {mix}");
            assert!(measured_db(&p, 4000.0, 48000.0, 0).abs() < 0.1, "flat without solo at mix {mix}");
        }
    }
}
