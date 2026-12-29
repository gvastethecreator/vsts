//! Host parameter changes inside one audio block, split into sub-blocks at their sample offsets.

use mini_core::{Dsp, Engine, Shared};

pub struct Change {
    pub offset: u32,
    pub index: usize,
    pub normalized: f32,
}

impl Change {
    pub fn apply(self, shared: &Shared) {
        shared.params.set(self.index, self.normalized);
    }
}

/// Merge VST3's ordered parameter queues. Only the next point of each curve lives on
/// the stack. Ties keep host order, including multiple points at the same sample.
pub fn merge<I: Iterator<Item = Change>>(queues: impl Iterator<Item = std::iter::Peekable<I>>) -> impl Iterator<Item = Change> {
    let mut cursors = [const { None }; crate::MAX_PARAMS];
    let mut len = 0;
    for (slot, queue) in cursors.iter_mut().zip(queues) {
        *slot = Some(queue);
        len += 1;
    }
    std::iter::from_fn(move || {
        let (_, cursor) = cursors[..len].iter_mut().flatten().filter_map(|cursor| {
            let offset = cursor.peek()?.offset;
            Some((offset, cursor))
        }).min_by_key(|(offset, _)| *offset)?;
        cursor.next()
    })
}

/// Consume the host's points in sample order, rendering each intervening span once.
pub fn render<D: Dsp>(changes: impl Iterator<Item = Change>, shared: &Shared, engine: &mut Engine<D>, left: &mut [f32], mut right: Option<&mut [f32]>, tempo: f32) {
    let frames = left.len();
    let mut pos = 0;
    for change in changes {
        let at = (change.offset as usize).min(frames);
        if at > pos {
            engine.process(shared, &mut left[pos..at], right.as_deref_mut().map(|r| &mut r[pos..at]), tempo);
            pos = at;
        }
        change.apply(shared);
    }
    if pos < frames {
        engine.process(shared, &mut left[pos..], right.map(|r| &mut r[pos..]), tempo);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dense_curves_keep_sample_and_host_order() {
        let queues = [0, 1].into_iter().map(|index| {
            (0..257).map(move |point| Change {
                offset: (point * 2 + index as u32).min(512),
                index,
                normalized: point as f32 / 256.0,
            }).peekable()
        });
        let mut changes = merge(queues);
        for point in 0..257 {
            for index in 0..2 {
                let change = changes.next().unwrap();
                assert_eq!(change.index, index);
                assert_eq!(change.normalized, point as f32 / 256.0);
            }
        }
        assert!(changes.next().is_none());
    }
}
