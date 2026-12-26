//! Pixelate and Blur.

use veil_core::RedactKind;

use crate::area::{Area, Canvas};

/// What a redaction is painted from, which is all that anybody can learn from it.
#[derive(Clone, Copy)]
pub(crate) struct Cover {
    bounds: Area,
    pattern: Pattern,
    tone: [f32; 4],
    ink: [f32; 4],
}

#[derive(Clone, Copy)]
enum Pattern {
    Blocks(i32),
    Clouds(f32),
}

impl Cover {
    pub fn new(
        canvas: &Canvas<'_>,
        bounds: Area,
        around: &[Area],
        kind: RedactKind,
    ) -> Option<Self> {
        let pattern = match kind {
            RedactKind::Pixelate { block_px } => Pattern::Blocks(block_px.clamp(2, 4096) as i32),
            RedactKind::Blur { radius } => Pattern::Clouds(radius.clamp(1, 1024) as f32 * 1.6),
            RedactKind::Solid { .. } => return None,
        };
        let mut visible = samples(canvas, around);
        let flat = if visible.is_empty() {
            None
        } else {
            let colour = median(&mut visible);
            let same = visible.iter().filter(|pixel| **pixel == colour).count();
            (same * 2 > visible.len()).then_some(colour)
        };
        let tone = flat.unwrap_or([128, 132, 140, 255]);
        let ink = flat.unwrap_or([226, 230, 238, 255]);
        Some(Self {
            bounds,
            pattern,
            tone: tone.map(f32::from),
            ink: ink.map(f32::from),
        })
    }

    pub fn paint(&self, canvas: &mut Canvas<'_>, piece: Area) {
        let piece = piece.and(self.bounds).and(canvas.area);
        if piece.is_empty() {
            return;
        }
        if self.tone == self.ink {
            canvas.fill(piece, straight(self.tone));
            return;
        }
        match self.pattern {
            Pattern::Blocks(size) => self.paint_blocks(canvas, piece, size),
            Pattern::Clouds(size) => self.paint_clouds(canvas, piece, size),
        }
    }

    fn paint_blocks(&self, canvas: &mut Canvas<'_>, piece: Area, size: i32) {
        // A last block of less than half the size goes with the one before it.
        let block = |place: i32, length: usize| {
            let count = (length as i32 + size / 2) / size;
            (place / size).min(count - 1).max(0)
        };
        let column = |x: i32| block(x - self.bounds.x0, self.bounds.width());
        let row = |y: i32| block(y - self.bounds.y0, self.bounds.height());
        let first = column(piece.x0);
        let mut colours = Vec::new();
        let mut painted = None;
        for y in piece.y0..piece.y1 {
            let row = row(y);
            if painted != Some(row) {
                painted = Some(row);
                colours.clear();
                colours.extend((first..=column(piece.x1 - 1)).map(|column| {
                    let chance = self.chance(column, row);
                    self.mixed(0.06 + 0.5 * chance * chance)
                }));
            }
            let line = canvas.row_mut(y, piece.x0, piece.x1);
            for (x, pixel) in (piece.x0..).zip(line) {
                *pixel = colours[(column(x) - first) as usize];
            }
        }
    }

    fn paint_clouds(&self, canvas: &mut Canvas<'_>, piece: Area, size: f32) {
        let place = |at: i32| {
            let at = (at as f32 + 0.5) / size;
            (at as i32, shares(at))
        };
        let columns: Vec<_> = (piece.x0..piece.x1)
            .map(|x| place(x - self.bounds.x0))
            .collect();
        // Around the row that is painted, four rows of chances as they are along it.
        let mut chances: [Vec<f32>; 4] = Default::default();
        let mut painted = None;
        for y in piece.y0..piece.y1 {
            let (row, down) = place(y - self.bounds.y0);
            if painted != Some(row) {
                painted = Some(row);
                for (row, chances) in (row..).zip(&mut chances) {
                    chances.clear();
                    chances.extend(columns.iter().map(|(column, across)| {
                        let shares = (*column..).zip(across);
                        let parts = shares.map(|(column, share)| self.chance(column, row) * share);
                        parts.sum::<f32>()
                    }));
                }
            }
            let line = canvas.row_mut(y, piece.x0, piece.x1);
            for (at, pixel) in line.iter_mut().enumerate() {
                let parts = chances.iter().zip(down);
                let chance: f32 = parts.map(|(row, share)| row[at] * share).sum();
                *pixel = self.mixed(0.24 + 0.6 * (chance - 0.5));
            }
        }
    }

    /// The tone with so much of the ink in it.
    fn mixed(&self, amount: f32) -> [u8; 4] {
        straight(std::array::from_fn(|channel| {
            self.tone[channel] + (self.ink[channel] - self.tone[channel]) * amount
        }))
    }

    /// A number from 0 to 1 for each block, always the same one in the same place.
    fn chance(&self, column: i32, row: i32) -> f32 {
        let mut mixed = (column as u32).wrapping_mul(0x9e37_79b1)
            ^ (row as u32).wrapping_mul(0x85eb_ca77)
            ^ (self.bounds.x0 as u32).wrapping_mul(0xc2b2_ae3d)
            ^ (self.bounds.y0 as u32).wrapping_mul(0x27d4_eb2f);
        for shift in [15, 13, 16] {
            mixed = (mixed ^ (mixed >> shift)).wrapping_mul(0x2c1b_3c6d);
        }
        (mixed >> 8) as f32 / 16_777_216.0
    }
}

/// How much each of the four values around `at` counts for a smooth line through all of them.
fn shares(at: f32) -> [f32; 4] {
    let t = at.fract();
    let (far, near) = (1.0 - t, t);
    let curve = |t: f32| (4.0 - 6.0 * t * t + 3.0 * t * t * t) / 6.0;
    [
        far * far * far / 6.0,
        curve(near),
        curve(far),
        near * near * near / 6.0,
    ]
}

/// Colours from all over `areas`, no more than are needed to tell what these look like.
fn samples(canvas: &Canvas<'_>, areas: &[Area]) -> Vec<[u8; 4]> {
    const ENOUGH: usize = 16_384;
    let size = |area: &Area| area.width() * area.height();
    let step = 1 + (areas.iter().map(size).sum::<usize>() / ENOUGH).isqrt();
    let mut samples = Vec::new();
    for area in areas {
        for y in (area.y0..area.y1).step_by(step) {
            let row = canvas.row(y, area.x0, area.x1).iter().step_by(step);
            samples.extend(row.copied().map(weighted));
        }
    }
    samples
}

/// The colour in the middle of all, for each channel on its own.
pub(crate) fn median(colours: &mut [[u8; 4]]) -> [u8; 4] {
    let half = colours.len() / 2;
    std::array::from_fn(|channel| {
        colours.select_nth_unstable_by_key(half, |colour| colour[channel]);
        colours[half][channel]
    })
}

/// A pixel with its colour as strong as it is opaque.
pub(crate) fn weighted([r, g, b, a]: [u8; 4]) -> [u8; 4] {
    if a == 255 {
        return [r, g, b, a];
    }
    let part = |channel: u8| ((u16::from(channel) * u16::from(a) + 127) / 255) as u8;
    [part(r), part(g), part(b), a]
}

/// The way back from [`weighted`].
pub(crate) fn straight([r, g, b, a]: [f32; 4]) -> [u8; 4] {
    let round = |value: f32| (value + 0.5) as u8;
    if a > 254.5 {
        return [round(r), round(g), round(b), 255];
    }
    if a < 0.5 {
        return [0; 4];
    }
    let part = |channel: f32| round((channel * 255.0 / a).min(255.0));
    [part(r), part(g), part(b), round(a)]
}
