//! Smart Erase: takes something out of the picture and fills the place from what is around it.
//!
//! The colours around the hole run into it as heat would: every pixel ends up as the mean of its
//! neighbours. That is found on a small copy first and then on larger and larger ones, each of
//! which starts from the one before. What was in the hole is never looked at, unless there is
//! nothing around it.

use crate::area::{Area, Canvas};
use crate::redact::{median, straight, weighted};

/// Fill `holes`, seen as one, from the pixels of `bounds` next to them that are in `known`.
pub(crate) fn heal(canvas: &mut Canvas<'_>, bounds: Area, holes: &[Area], known: &[Area]) {
    let holes: Vec<_> = holes
        .iter()
        .map(|hole| hole.and(bounds))
        .filter(|hole| !hole.is_empty())
        .collect();
    let hull = holes.iter().copied().fold(Area::default(), Area::joined);
    if hull.is_empty() {
        return;
    }
    let around = hull.grown(1).and(bounds);
    let place =
        |x: i32, y: i32| (y - around.y0) as usize * around.width() + (x - around.x0) as usize;
    let mut level = Level::new(around.width(), around.height());
    let unknown = [around];
    for (areas, cell) in [
        (&unknown[..], Cell::Hole),
        (known, Cell::Outside),
        (&holes, Cell::Hole),
    ] {
        for area in areas.iter().map(|area| area.and(around)) {
            for y in area.y0..area.y1 {
                level.cells[place(area.x0, y)..place(area.x1, y)].fill(cell);
            }
        }
    }
    let edge = level.mark_edge();
    let filtered = level.edge_colours(canvas, around, &edge);
    let flat = match filtered.split_first() {
        None => Some([0; 4]),
        Some((first, rest)) => rest
            .iter()
            .all(|colour| colour == first)
            .then(|| straight(first.map(f32::from))),
    };
    if let Some(flat) = flat {
        for hole in &holes {
            canvas.fill(*hole, flat);
        }
        return;
    }
    for (at, colour) in edge.iter().zip(&filtered) {
        level.colours[*at] = colour.map(f32::from);
    }
    level.solve();
    for hole in &holes {
        for y in hole.y0..hole.y1 {
            let row = canvas.row_mut(y, hole.x0, hole.x1);
            for (pixel, colour) in row.iter_mut().zip(&level.colours[place(hole.x0, y)..]) {
                *pixel = straight(*colour);
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Cell {
    /// Neither in the hole nor next to it.
    Outside,
    /// Next to the hole, also across a corner. Its colour is known.
    Edge,
    /// To be filled, or not known.
    Hole,
}

/// The hole and its edge at one size. All that is next to a cell of the hole is in the hole or
/// on its edge, or not there at all because the picture ends.
struct Level {
    width: usize,
    height: usize,
    cells: Vec<Cell>,
    colours: Vec<[f32; 4]>,
}

impl Level {
    fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            cells: vec![Cell::Outside; width * height],
            colours: vec![[0.0; 4]; width * height],
        }
    }

    /// The places next to the hole.
    fn mark_edge(&mut self) -> Vec<usize> {
        let mut edge = Vec::new();
        for y in 0..self.height {
            for x in 0..self.width {
                let at = y * self.width + x;
                if self.cells[at] == Cell::Outside
                    && self
                        .near(x, y, 1)
                        .any(|near| self.cells[near] == Cell::Hole)
                {
                    edge.push(at);
                }
            }
        }
        for at in &edge {
            self.cells[*at] = Cell::Edge;
        }
        edge
    }

    /// The places at most `reach` away from a place, with itself.
    fn near(&self, x: usize, y: usize, reach: usize) -> impl Iterator<Item = usize> + use<> {
        let width = self.width;
        let columns = x.saturating_sub(reach)..(x + reach + 1).min(width);
        (y.saturating_sub(reach)..(y + reach + 1).min(self.height))
            .flat_map(move |y| columns.clone().map(move |x| y * width + x))
    }

    /// The colours of the edge, each the one in the middle of those of its stretch of the edge, so
    /// that a letter which only just reaches it does not run into the hole.
    fn edge_colours(&self, canvas: &Canvas<'_>, around: Area, edge: &[usize]) -> Vec<[u8; 4]> {
        let mut nearby = Vec::new();
        edge.iter()
            .map(|at| {
                nearby.clear();
                nearby.extend(
                    self.near(at % self.width, at / self.width, 3)
                        .filter(|near| self.cells[*near] == Cell::Edge)
                        .map(|near| {
                            let x = around.x0 + (near % self.width) as i32;
                            let y = around.y0 + (near / self.width) as i32;
                            weighted(canvas.row(y, x, x + 1)[0])
                        }),
                );
                median(&mut nearby)
            })
            .collect()
    }

    fn solve(&mut self) {
        if self.width <= 8 && self.height <= 8 {
            let edge = || {
                self.cells
                    .iter()
                    .zip(&self.colours)
                    .filter(|(cell, _)| **cell == Cell::Edge)
            };
            let count = edge().count() as f32;
            let mean = std::array::from_fn(|channel| {
                edge().map(|(_, colour)| colour[channel]).sum::<f32>() / count
            });
            for (cell, colour) in self.cells.iter().zip(&mut self.colours) {
                if *cell == Cell::Hole {
                    *colour = mean;
                }
            }
            self.relax(32, 1.5);
            return;
        }
        let mut half = self.halved();
        half.solve();
        self.start_from(&half);
        drop(half);
        self.relax(24, 1.65);
    }

    fn halved(&self) -> Self {
        let mut half = Self::new(self.width.div_ceil(2), self.height.div_ceil(2));
        for y in 0..half.height {
            for x in 0..half.width {
                let (mut sum, mut count, mut hole) = ([0.0; 4], 0.0, false);
                for y in y * 2..(y * 2 + 2).min(self.height) {
                    for x in x * 2..(x * 2 + 2).min(self.width) {
                        let at = y * self.width + x;
                        match self.cells[at] {
                            Cell::Outside => {}
                            Cell::Hole => hole = true,
                            Cell::Edge => {
                                count += 1.0;
                                for (sum, part) in sum.iter_mut().zip(self.colours[at]) {
                                    *sum += part;
                                }
                            }
                        }
                    }
                }
                let at = y * half.width + x;
                if count > 0.0 {
                    half.cells[at] = Cell::Edge;
                    half.colours[at] = sum.map(|sum| sum / count);
                } else if hole {
                    half.cells[at] = Cell::Hole;
                }
            }
        }
        half
    }

    /// Take the colours of the hole from the level of half the size.
    fn start_from(&mut self, half: &Self) {
        let places = |length: usize, half: usize| -> Vec<(usize, usize, f32)> {
            (0..length)
                .map(|at| {
                    let place = (at as f32 / 2.0 - 0.25).clamp(0.0, (half - 1) as f32);
                    let first = place as usize;
                    (first, (first + 1).min(half - 1), place.fract())
                })
                .collect()
        };
        let columns = places(self.width, half.width);
        for (y, (above, below, down)) in places(self.height, half.height).into_iter().enumerate() {
            let row = y * self.width..(y + 1) * self.width;
            let above = &half.colours[above * half.width..][..half.width];
            let below = &half.colours[below * half.width..][..half.width];
            let line = self.cells[row.clone()].iter().zip(&mut self.colours[row]);
            for ((cell, colour), &(left, right, along)) in line.zip(&columns) {
                if *cell == Cell::Hole {
                    *colour = std::array::from_fn(|channel| {
                        let above = above[left][channel]
                            + (above[right][channel] - above[left][channel]) * along;
                        let below = below[left][channel]
                            + (below[right][channel] - below[left][channel]) * along;
                        above + (below - above) * down
                    });
                }
            }
        }
    }

    /// Bring every cell of the hole closer to the mean of its neighbours, `rounds` times. Far from
    /// the edge the start is as good as it gets, so large holes are only gone over near it.
    fn relax(&mut self, rounds: usize, haste: f32) {
        const NEAR: usize = 7;
        const LARGE: usize = 30_000;
        let (width, height) = (self.width, self.height);
        let hole = |at: usize| self.cells[at] == Cell::Hole;
        let all = width * height <= LARGE;
        let mut inner = Vec::new();
        let mut at_end = Vec::new();
        for y in 0..height {
            for x in 0..width {
                let at = y * width + x;
                if !hole(at) {
                    continue;
                }
                let near_edge = || {
                    (x >= NEAR && !hole(at - NEAR))
                        || (x + NEAR < width && !hole(at + NEAR))
                        || (y >= NEAR && !hole(at - NEAR * width))
                        || (y + NEAR < height && !hole(at + NEAR * width))
                        || x < NEAR
                        || y < NEAR
                        || x + NEAR >= width
                        || y + NEAR >= height
                };
                if x == 0 || y == 0 || x + 1 == width || y + 1 == height {
                    at_end.push((at, x, y));
                } else if all || near_edge() {
                    inner.push(at);
                }
            }
        }
        for _ in 0..rounds {
            for &(at, x, y) in &at_end {
                let (mut sum, mut count) = ([0.0; 4], 0.0);
                let neighbours = [
                    (x > 0).then(|| at - 1),
                    (x + 1 < width).then(|| at + 1),
                    (y > 0).then(|| at - width),
                    (y + 1 < height).then(|| at + width),
                ];
                for near in neighbours.into_iter().flatten() {
                    count += 1.0;
                    for (sum, part) in sum.iter_mut().zip(self.colours[near]) {
                        *sum += part;
                    }
                }
                self.pull(at, sum.map(|sum| sum / count), haste);
            }
            for &at in &inner {
                let [left, right] = [self.colours[at - 1], self.colours[at + 1]];
                let [above, below] = [self.colours[at - width], self.colours[at + width]];
                let mean = std::array::from_fn(|channel| {
                    (left[channel] + right[channel] + above[channel] + below[channel]) * 0.25
                });
                self.pull(at, mean, haste);
            }
        }
    }

    fn pull(&mut self, at: usize, mean: [f32; 4], haste: f32) {
        for (colour, mean) in self.colours[at].iter_mut().zip(mean) {
            *colour = (*colour + haste * (mean - *colour)).clamp(0.0, 255.0);
        }
    }
}
