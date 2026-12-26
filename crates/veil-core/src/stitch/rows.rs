//! The finished rows of the picture.

use std::ops::Range;

use crate::frame::{CaptureFrame, RgbaBuf};

/// Rows of pixels in blocks, so that none has to be moved to make room for more.
pub(super) struct Rows {
    /// How many bytes a row has.
    row: usize,
    /// How many bytes a block has.
    block: usize,
    blocks: Vec<Vec<u8>>,
    pub(super) count: usize,
}

impl Rows {
    pub(super) fn new(row: usize) -> Self {
        const BLOCK: usize = 4 << 20;
        Self {
            row,
            block: (BLOCK / row.max(1)).max(1) * row,
            blocks: Vec::new(),
            count: 0,
        }
    }

    pub(super) fn push(&mut self, view: &CaptureFrame, rows: Range<usize>) {
        self.count += rows.len();
        let mut left = &view.rgba[rows.start * self.row..rows.end * self.row];
        while !left.is_empty() {
            if self
                .blocks
                .last()
                .is_none_or(|last| last.len() == self.block)
            {
                self.blocks.push(Vec::with_capacity(self.block));
            }
            if let Some(last) = self.blocks.last_mut() {
                let (now, later) = left.split_at(left.len().min(self.block - last.len()));
                last.extend_from_slice(now);
                left = later;
            }
        }
    }

    pub(super) fn get(&self, row: usize) -> &[[u8; 4]] {
        let at = row * self.row;
        let start = at % self.block;
        let pixels = &self.blocks[at / self.block][start..start + self.row];
        pixels.as_chunks::<4>().0
    }

    /// All of them, followed by those of `view` that come after them when its first is at `top`.
    pub(super) fn joined(self, view: &CaptureFrame, top: usize) -> RgbaBuf {
        let rest = &view.rgba[(self.count - top) * self.row..];
        RgbaBuf::build(self.count * self.row + rest.len(), |mut out| {
            // Each block is given back before the next one is copied.
            for block in self.blocks {
                let (now, later) = out.split_at_mut(block.len());
                now.copy_from_slice(&block);
                out = later;
            }
            out.copy_from_slice(rest);
        })
    }
}
