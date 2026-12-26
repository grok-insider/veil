//! Pages that stand between two rows of pixels.

use super::row_of;
use crate::frame::CaptureFrame;

/// The brightness of a view in coarse cells, each of which is one row high.
struct Shades {
    columns: usize,
    cells: Vec<u8>,
}

impl Shades {
    fn of(view: &CaptureFrame) -> Self {
        let columns = (view.width as usize / 8).clamp(1, 64);
        let wide = view.width as usize / columns;
        let rows = view.rgba.chunks_exact(view.width as usize * 4);
        let cells = rows.flat_map(|row| {
            row.chunks_exact(wide * 4).take(columns).map(|cell| {
                let sum = |sum, pixel: &[u8; 4]| {
                    sum + u32::from(pixel[0]) + 2 * u32::from(pixel[1]) + u32::from(pixel[2])
                };
                let sum = cell.as_chunks::<4>().0.iter().fold(0, sum);
                (sum / (4 * wide as u32)) as u8
            })
        });
        Self {
            columns,
            cells: cells.collect(),
        }
    }

    /// The shade that most rows of each column have.
    fn ground(&self) -> Vec<u8> {
        let of = |column: usize| {
            let mut often = [0_u32; 256];
            let cells = self.cells.iter().skip(column).step_by(self.columns);
            cells.for_each(|cell| often[usize::from(*cell)] += 1);
            (0..=255).max_by_key(|shade| often[usize::from(*shade)])
        };
        (0..self.columns)
            .map(|column| of(column).unwrap_or(0))
            .collect()
    }
}

/// How many rows `view` is below `last` on a page that stands between two rows of pixels, as in a
/// window that is scaled. Every row is a mix of two then, and none is quite as it was.
pub(super) fn alike(last: &CaptureFrame, view: &CaptureFrame) -> Option<isize> {
    let [was, is] = [last, view].map(Shades::of);
    let (columns, height) = (is.columns, view.height as usize);
    let ground = is.ground();
    // How far each cell is from what is behind it. What has not changed on the screen says nothing.
    let ink = |cells: &[u8]| -> Vec<u8> {
        let cells = cells.iter().zip(ground.iter().cycle());
        cells.map(|(cell, ground)| cell.abs_diff(*ground)).collect()
    };
    let (was_ink, is_ink) = (ink(&was.cells), ink(&is.cells));
    let both = was.cells.iter().zip(&is.cells);
    let changed: Vec<u8> = both
        .map(|(was, is)| if was.abs_diff(*is) > 2 { 255 } else { 0 })
        .collect();
    let all = is_ink.iter().zip(&changed);
    let all: u32 = all.map(|(ink, changed)| u32::from(ink & changed)).sum();
    // An odd number, for letters whose rows come in twos.
    let every = (height / 256) | 1;
    // How much of what is in both views is not the same, in thousandths.
    let score = |by: isize| {
        let rows = (0..height).step_by(every);
        let rows = rows.filter_map(|row| Some((row, row.checked_add_signed(by)?)));
        let (mut apart, mut both) = (0, 0);
        for (row, due) in rows.filter(|(_, due)| *due < height) {
            let row = row * columns..(row + 1) * columns;
            let due = due * columns..(due + 1) * columns;
            let cells = is.cells[row.clone()].iter().zip(&was.cells[due.clone()]);
            let inks = is_ink[row.clone()].iter().zip(&was_ink[due]);
            for (((is, was), (is_ink, was_ink)), changed) in cells.zip(inks).zip(&changed[row]) {
                apart += u32::from(is.abs_diff(*was) & changed);
                both += u32::from(is_ink & changed) + u32::from(was_ink & changed);
            }
        }
        (both * every as u32 * 4 >= all).then(|| u64::from(apart) * 1000 / u64::from(both.max(1)))
    };
    let most = (height - height / 5) as isize;
    let scores = (-most..=most).filter_map(|by| Some((score(by)?, by)));
    let mut scores: Vec<_> = scores.collect();
    scores.sort_unstable();
    // Rows that look alike from afar are told apart by their pixels.
    let mut places: Vec<isize> = Vec::new();
    for (_, by) in scores {
        if places.len() < 4 && places.iter().all(|other| other.abs_diff(by) > 8) {
            places.push(by);
        }
    }
    let judged = places.into_iter().filter_map(|by| {
        let near = (by - 1..=by + 1).map(|by| Mix::of(last, view, &ground, by));
        near.min_by_key(Mix::off)
    });
    let mut judged: Vec<_> = judged.collect();
    judged.sort_by_key(Mix::share);
    let best = judged.first()?;
    let next = judged.get(1).map_or(1000, Mix::share);
    let is_clear = best.share() <= 30 && next >= best.share() * 3 + 3;
    (is_clear && best.right >= best.common && best.blended >= 5).then_some(best.by)
}

/// What speaks for a view being `by` rows below another one, with each of its rows mixed from two
/// that follow each other there, and against it. What is not ink says nothing, nor does what has
/// not changed on the screen.
struct Mix {
    by: isize,
    /// How many pixels are between those that they would be mixed from, and how many are not.
    right: usize,
    wrong: usize,
    /// How far they are from the row that is due.
    apart: usize,
    blended: usize,
    /// How many rows were compared.
    common: usize,
}

impl Mix {
    fn of(last: &CaptureFrame, view: &CaptureFrame, ground: &[u8], by: isize) -> Self {
        /// About so many pixels are enough to tell.
        const ENOUGH: usize = 1 << 17;
        let bright = |pixel: [u8; 4]| {
            let [red, green, blue, _] = pixel.map(i32::from);
            (red + 2 * green + blue) / 4
        };
        let (width, end) = (view.width as usize, view.height as isize - 1);
        let rows = 1.max(1 - by)..end.min(end - by);
        let mut mix = Self {
            by,
            right: 0,
            wrong: 0,
            apart: 0,
            blended: 0,
            common: rows.len(),
        };
        let every = (mix.common * width / ENOUGH) | 1;
        let wide = width / ground.len();
        for row in rows {
            let (is, was) = (row_of(view, row), row_of(last, row));
            let due = [-1, 0, 1].map(|off| row_of(last, row + by + off));
            let mut blends = false;
            for at in (row as usize % every..width).step_by(every) {
                let pixel = bright(is[at]);
                let [above, due, below] = due.map(|due| bright(due[at]));
                let (low, high) = (above.min(due).min(below), above.max(due).max(below));
                let ground = i32::from(ground[(at / wide).min(ground.len() - 1)]);
                let is_ink = [pixel, low, high]
                    .iter()
                    .any(|shade| shade.abs_diff(ground) > 8);
                if !is_ink || pixel.abs_diff(bright(was[at])) <= 8 {
                    continue;
                }
                let slack = high - low + 8;
                let is_right = (low - slack..=high + slack).contains(&pixel);
                mix.right += usize::from(is_right);
                mix.wrong += usize::from(!is_right);
                mix.apart += pixel.abs_diff(due) as usize;
                if !blends && pixel != due {
                    let a = bright(row_of(view, row - 1)[at]);
                    let b = bright(row_of(view, row + 1)[at]);
                    blends = low < pixel && pixel < high
                        || a.min(b).min(pixel) < due && due < a.max(b).max(pixel);
                }
            }
            mix.blended += usize::from(blends);
        }
        mix.right *= every;
        mix.wrong *= every;
        mix.apart *= every;
        mix
    }

    /// How far a thousand of them are from the row that is due.
    fn off(&self) -> usize {
        self.apart * 1000 / (self.right + self.wrong).max(1)
    }

    /// How many of a thousand are wrong.
    fn share(&self) -> usize {
        self.wrong * 1000 / (self.right + self.wrong).max(1)
    }
}
