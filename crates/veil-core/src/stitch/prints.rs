//! Numbers for what is on a view, which are quicker to compare than its pixels.

use std::ops::Range;

use crate::frame::CaptureFrame;

/// A number for what is in each cell of a view, which is a strip of a row. Cells with the same
/// pixels have the same number.
#[derive(Clone)]
pub(super) struct Prints {
    pub(super) strips: usize,
    /// Row by row.
    pub(super) cells: Vec<u64>,
    /// What each strip has where nothing is in it.
    pub(super) ground: Vec<u64>,
}

impl Prints {
    /// How many pixels wide a cell is. The last one of a row takes what is left over as well.
    pub(super) const STRIP: usize = 64;

    pub(super) fn of(view: &CaptureFrame) -> Self {
        let width = view.width as usize;
        let strips = (width / Self::STRIP).max(1);
        let mut cells = Vec::with_capacity(strips * view.height as usize);
        for row in view.rgba.chunks_exact((width * 4).max(1)) {
            let (most, last) = row.split_at((strips - 1) * Self::STRIP * 4);
            let most = most.as_chunks::<{ Self::STRIP * 4 }>().0.iter();
            cells.extend(most.map(|cell| print(cell)));
            cells.push(print(last));
        }
        let ground = (0..strips).map(|strip| ground(&cells, strips, strip));
        let ground = ground.collect();
        Self {
            strips,
            cells,
            ground,
        }
    }

    /// The pixels of a row that belong to a strip.
    pub(super) fn pixels(strip: usize, strips: usize, width: usize) -> Range<usize> {
        let end = if strip + 1 == strips {
            width
        } else {
            (strip + 1) * Self::STRIP
        };
        strip * Self::STRIP..end
    }

    pub(super) fn height(&self) -> usize {
        self.cells.len() / self.strips
    }

    pub(super) fn row(&self, row: isize) -> &[u64] {
        let start = row as usize * self.strips;
        &self.cells[start..start + self.strips]
    }

    pub(super) fn from(&self, row: usize) -> &[u64] {
        &self.cells[row * self.strips..]
    }

    /// From row `row` on it is as in `view`, the first row of which is at `top`.
    pub(super) fn go_on(&mut self, row: usize, view: &Self, top: usize) {
        self.cells.truncate(row * self.strips);
        self.cells.extend_from_slice(view.from(row - top));
    }
}

/// What most of the rows of a strip have that are as the one above them.
fn ground(cells: &[u64], strips: usize, strip: usize) -> u64 {
    let (mut most, mut lead) = (0, 0_usize);
    let mut above = None;
    for cell in cells.iter().skip(strip).step_by(strips) {
        if above.replace(cell) == Some(cell) {
            if lead == 0 {
                most = *cell;
            }
            lead = if most == *cell { lead + 1 } else { lead - 1 };
        }
    }
    most
}

fn print(pixels: &[u8]) -> u64 {
    const MIX: [u64; 2] = [0x9e37_79b9_7f4a_7c15, 0xff51_afd7_ed55_8ccd];
    let (blocks, rest) = pixels.as_chunks::<16>();
    let mut last = [0; 16];
    last[..rest.len()].copy_from_slice(rest);
    let mut sums = MIX;
    for block in blocks.iter().chain([&last]) {
        for ((sum, mix), half) in sums.iter_mut().zip(MIX).zip(block.as_chunks::<8>().0) {
            *sum = (sum.rotate_left(23) ^ u64::from_le_bytes(*half)).wrapping_mul(mix);
        }
    }
    let both = (sums[0] ^ sums[1].rotate_left(32)).wrapping_mul(MIX[0]);
    both ^ (both >> 29)
}
