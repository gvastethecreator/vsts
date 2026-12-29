//! The live spectrum analyzer of the kit: a 4096-point FFT with a Hann window over the latest
//! samples of a telemetry ring pair, peak hold with a fall-off, and a 4.5 dB/oct tilt so pink
//! noise looks flat. It runs on the editor thread.

use std::f32::consts::TAU;

use mini_core::Ring;

use crate::egui::{pos2, Color32, Painter, Pos2, Rect};
use crate::plot;

pub const SIZE: usize = 4096;
/// Fall-off of the held peaks, in dB per frame (about 100 dB/s at 60 fps).
const FALL_DB: f32 = 1.6;
const TILT_DB_PER_OCT: f32 = 4.5;

pub struct Analyzer {
    left: Vec<f32>,
    right: Vec<f32>,
    re: Vec<f32>,
    im: Vec<f32>,
    window: Vec<f32>,
    /// Held level per bin, in dB (tilted).
    pub held: Vec<f32>,
    last: usize,
}

impl Default for Analyzer {
    fn default() -> Self {
        Self {
            left: vec![0.0; SIZE],
            right: vec![0.0; SIZE],
            re: vec![0.0; SIZE],
            im: vec![0.0; SIZE],
            window: (0..SIZE).map(|i| 0.5 - 0.5 * (TAU * i as f32 / SIZE as f32).cos()).collect(),
            held: vec![-140.0; SIZE / 2],
            last: usize::MAX,
        }
    }
}

impl Analyzer {
    /// Reads the latest samples of `rings` (mixed to mono) and updates the held spectrum.
    /// When no new samples arrived, the held levels only fall.
    pub fn update(&mut self, rings: &[Ring; 2], sample_rate: f32) {
        let written = rings[0].written();
        if written == self.last {
            for h in &mut self.held {
                *h -= FALL_DB;
            }
            return;
        }
        self.last = written;
        rings[0].latest(&mut self.left);
        rings[1].latest(&mut self.right);
        for i in 0..SIZE {
            self.re[i] = (self.left[i] + self.right[i]) * 0.5 * self.window[i];
            self.im[i] = 0.0;
        }
        self.analyze(sample_rate);
    }

    /// The same transform on an isolated transient, outside the live input ring.
    pub fn samples(&mut self,sample_rate:f32,at:impl Fn(usize)->f32) {
        self.held.fill(-140.);
        for i in 0..SIZE {
            self.re[i]=at(i)*self.window[i];
            self.im[i]=0.;
        }
        self.analyze(sample_rate);
    }

    fn analyze(&mut self,sample_rate:f32) {
        fft(&mut self.re, &mut self.im);
        // A full-scale sine reads 0 dB (Hann coherent gain 0.5).
        let norm = 4.0 / SIZE as f32;
        for i in 1..SIZE / 2 {
            let mag = (self.re[i].hypot(self.im[i]) * norm).max(1e-9);
            let freq = (i as f32 * sample_rate / SIZE as f32).max(20.0);
            let db = 20.0 * mag.log10() + TILT_DB_PER_OCT * (freq / 1000.0).log2();
            let h = &mut self.held[i];
            *h = if db > *h { db } else { (*h - FALL_DB).max(db) };
        }
    }

    /// The held spectrum as points across `rect` (log frequency), `top_db` at the top.
    pub fn points(&self, rect: Rect, sample_rate: f32, top_db: f32, bottom_db: f32) -> Vec<Pos2> {
        let bin = |f: f32| ((f / sample_rate * SIZE as f32) as usize).clamp(1, SIZE / 2 - 1);
        let step = 2.0;
        let mut out = Vec::with_capacity((rect.width() / step) as usize + 2);
        let mut x = rect.left();
        while x <= rect.right() {
            let (i0, i1) = (bin(plot::x_freq(rect, x)), bin(plot::x_freq(rect, x + step)));
            let level = self.held[i0..=i1.max(i0)].iter().fold(-200.0f32, |m, &v| m.max(v));
            out.push(pos2(x, plot::db_y(rect, level, top_db, bottom_db)));
            x += step;
        }
        out
    }

    /// Draws the spectrum as a filled area under its curve.
    pub fn draw(&self, painter: &Painter, rect: Rect, sample_rate: f32, top_db: f32, bottom_db: f32, fill: Color32) {
        let points = self.points(rect, sample_rate, top_db, bottom_db);
        plot::fill_under(painter, &points, rect.bottom(), fill);
    }
}

/// In-place iterative radix-2 FFT; the length must be a power of two.
pub fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let (wr, wi) = ((-TAU / len as f32).cos(), (-TAU / len as f32).sin());
        for start in (0..n).step_by(len) {
            let (mut cr, mut ci) = (1.0f32, 0.0f32);
            for k in 0..len / 2 {
                let (a, b) = (start + k, start + k + len / 2);
                let (tr, ti) = (re[b] * cr - im[b] * ci, re[b] * ci + im[b] * cr);
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
                (cr, ci) = (cr * wr - ci * wi, cr * wi + ci * wr);
            }
        }
        len <<= 1;
    }
}
