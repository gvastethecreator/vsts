//! Echo times and sides for each Delay mode, the way the processor routes them.
use super::*;

/// One repeat, from the delay's own routing.
pub(super) struct Tap {
    pub ms: f32,
    /// Passes through the L and R lines. They add up to this echo's time.
    pub passes: [f32; 2],
    /// Line it entered by.
    pub first: usize,
    /// 0 for L, 1 for R, 2 for both.
    pub side: usize,
    pub gain: f32,
}

/// Where each repeat lands in time and between the speakers.
pub(super) struct Route {
    pub taps: Vec<Tap>,
    pub mode: usize,
    pub linked: bool,
    /// Two rows, L over R. A linked Normal or Ping-pong keeps one.
    pub lanes: bool,
    pub shortest: f32,
    pub span: f32,
    pub spread: f32,
    pub start: f32,
    pub width: f32,
    pub height: f32,
    rect: Rect,
    limit: f32,
}

impl Route {
    #[allow(clippy::too_many_arguments)]
    pub fn new(c: &Canvas, rect: Rect, span: f32, ms: [f32; 2], mode: usize, linked: bool, feedback: f32, spread: f32) -> Self {
        let mut taps = Vec::new();
        // Ping-pong sums to mono and enters by L. Linked Normal repeats both sides at once.
        let streams = if mode == 1 || mode == 0 && linked { 1 } else { 2 };
        for first in 0..streams {
            for n in 1..=10usize {
                let near = if mode == 0 { n } else { n.div_ceil(2) };
                let mut passes = [0.; 2];
                passes[first] = near as f32;
                passes[1 - first] = (n - near) as f32;
                let time = passes[0] * ms[0] + passes[1] * ms[1];
                if n > 1 && (feedback == 0. || time > span) {
                    break;
                }
                let side = match mode {
                    0 if linked => 2,
                    0 => first,
                    _ => (first + n - 1) % 2,
                };
                taps.push(Tap { ms: time, passes, first, side, gain: feedback.powi(n as i32 - 1) });
            }
        }
        taps.sort_by(|a, b| a.ms.total_cmp(&b.ms));
        let lanes = !linked || mode == 2;
        Self {
            taps,
            mode,
            linked,
            lanes,
            shortest: ms[0].min(ms[1]),
            span,
            spread,
            start: rect.left() + rect.width() * 0.114,
            width: rect.width() * 0.847,
            height: rect.height() * if lanes { 0.205 } else { 0.418 },
            rect,
            limit: rect.right() - 24. * c.scale,
        }
    }

    pub fn row(&self, lane: usize) -> f32 {
        self.rect.center().y + (lane as f32 - 0.5) * self.rect.height() * 0.49
    }

    pub fn at(&self, tap: &Tap) -> Pos2 {
        let y = match tap.side {
            side if self.lanes => self.row(side.min(1)),
            0 => self.rect.center().y - self.height * 0.105 * self.spread,
            1 => self.rect.center().y + self.height * 0.105 * self.spread,
            _ => self.rect.center().y,
        };
        pos2(self.start + self.width * tap.ms / self.span, y)
    }

    pub fn visible(&self, tap: &Tap) -> bool {
        tap.passes[0] + tap.passes[1] == 1. || self.at(tap).x < self.limit
    }

    /// The echo that each time control moves, L then R.
    pub fn handles(&self) -> [Option<&Tap>; 2] {
        let find =
            |side: usize, passes: [f32; 2]| self.taps.iter().find(|t| t.passes == passes && (t.side == side || t.side == 2));
        let right = match (self.linked, self.mode) {
            (true, 2) | (false, 0 | 2) => find(1, [0., 1.]),
            (false, _) => find(1, [1., 1.]),
            _ => None,
        };
        [find(0, [1., 0.]), right]
    }
}
