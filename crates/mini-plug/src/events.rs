//! Host parameter changes inside one audio block, split into sub-blocks at their sample offsets.

use mini_core::{Dsp, Engine, Shared};

#[derive(Clone, Copy, Default)]
pub struct Change {
    pub offset: u32,
    pub index: u32,
    pub normalized: f32,
}

/// A fixed-capacity list on the stack: no allocation in the audio thread.
pub struct Changes {
    items: [Change; 256],
    len: usize,
}

impl Changes {
    pub fn new() -> Self {
        Self { items: [Change::default(); 256], len: 0 }
    }

    /// Adds a change. When full, later changes are applied at once, at the block start.
    pub fn push(&mut self, shared: &Shared, change: Change) {
        if self.len < self.items.len() {
            self.items[self.len] = change;
            self.len += 1;
        } else {
            shared.params.set(change.index as usize, change.normalized);
        }
    }

    /// Applies every change at once (parameter flushes without audio).
    pub fn apply(&mut self, shared: &Shared) {
        for change in &self.items[..self.len] {
            shared.params.set(change.index as usize, change.normalized);
        }
        self.len = 0;
    }

    /// Applies each change at its offset and renders the audio between them.
    pub fn render<D: Dsp>(&mut self, shared: &Shared, engine: &mut Engine<D>, left: &mut [f32], mut right: Option<&mut [f32]>, tempo: f32) {
        let items = &mut self.items[..self.len];
        // Stable insertion sort: hosts usually send changes already ordered.
        for i in 1..items.len() {
            let mut j = i;
            while j > 0 && items[j - 1].offset > items[j].offset {
                items.swap(j - 1, j);
                j -= 1;
            }
        }
        let frames = left.len();
        let mut pos = 0;
        for change in items.iter() {
            let at = (change.offset as usize).min(frames);
            if at > pos {
                engine.process(shared, &mut left[pos..at], right.as_deref_mut().map(|r| &mut r[pos..at]), tempo);
                pos = at;
            }
            shared.params.set(change.index as usize, change.normalized);
        }
        if pos < frames {
            engine.process(shared, &mut left[pos..], right.map(|r| &mut r[pos..]), tempo);
        }
        self.len = 0;
    }
}
