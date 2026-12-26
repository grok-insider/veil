//! How much of each pixel an outline covers.
//!
//! It is the exact share of the pixel, and it is counted in whole numbers from places that do not
//! depend on which pixels are asked for, so part of a shape is the same as in the whole of it.

use veil_core::{Pt, RectF};

use crate::area::Area;

/// Pixels are divided into this many parts, across and down.
const PARTS: i32 = 256;
/// The sum that stands for a covered pixel.
const COVERED: i64 = 2 * (PARTS * PARTS) as i64;
/// Rows that are worked on at once.
const BAND: i32 = 32;

/// A line around something, back to where it begins.
pub(crate) struct Outline {
    pub points: Vec<Pt>,
    /// All the pixels it may be in.
    pub area: Area,
}

impl Outline {
    pub fn new(points: Vec<Pt>) -> Self {
        let first = points.first().copied().unwrap_or_default();
        let (from, to) = points.iter().fold((first, first), |(from, to), point| {
            (
                Pt::new(from.x.min(point.x), from.y.min(point.y)),
                Pt::new(to.x.max(point.x), to.y.max(point.y)),
            )
        });
        let area = Area::around(RectF::from_points(from, to));
        Self { points, area }
    }
}

/// Calls `row` for each row of `area` that the shape made of `outlines` is in, with how high the
/// row is, where in it the shape starts, and how much of every pixel is covered from there on.
///
/// The outlines all belong to one shape: what several of them go around in the same direction
/// counts once, and what they go around in opposite directions is a hole.
pub(crate) fn fill<'a>(
    outlines: impl Iterator<Item = &'a Outline>,
    area: Area,
    mut row: impl FnMut(i32, i32, &[u8]),
) {
    let mut hull = Area::default();
    let mut edges = Vec::new();
    // Those beside the area cover nothing in it.
    for outline in outlines.filter(|outline| outline.area.touches(area)) {
        hull = hull.joined(outline.area);
        edges.extend(sides(&outline.points));
    }
    let area = hull.and(area);
    if area.is_empty() {
        return;
    }
    edges.retain(|edge| edge.y1 > area.y0 * PARTS && edge.y0 < area.y1 * PARTS);
    let width = area.width();
    let mut rows: Vec<_> = (0..BAND).map(|_| Row::new(width)).collect();
    let mut covered = vec![0; width];
    for top in (area.y0..area.y1).step_by(BAND as usize) {
        for edge in &edges {
            edge.count(top, area, &mut rows);
        }
        for (y, sums) in (top..area.y1).zip(&mut rows) {
            if let Some(columns) = sums.finish(&mut covered) {
                row(y, area.x0 + columns.start as i32, &covered[columns]);
            }
        }
    }
}

/// One row while it is counted: how much the covered share changes at each pixel. A long scribble
/// covers the same one thousands of times.
struct Row {
    changes: Vec<i64>,
    /// From the first pixel with a change to behind the last.
    changed: std::ops::Range<usize>,
}

impl Row {
    fn new(width: usize) -> Self {
        Self {
            // What comes in at the last pixel goes on in the one after it.
            changes: vec![0; width + 1],
            changed: width + 1..0,
        }
    }

    /// `height` parts of a side go through `column`. The mean of the way from the left of the pixel
    /// to the side, twice, is `way`.
    fn count(&mut self, column: usize, height: i32, way: i32) {
        self.changes[column] += i64::from(height * (2 * PARTS - way));
        self.changes[column + 1] += i64::from(height * way);
        self.changed.start = self.changed.start.min(column);
        self.changed.end = self.changed.end.max(column + 2);
    }

    /// Work out the covered shares, and make the row ready for the next band.
    fn finish(&mut self, covered: &mut [u8]) -> Option<std::ops::Range<usize>> {
        let changed = std::mem::replace(&mut self.changed, self.changes.len()..0);
        if changed.is_empty() {
            return None;
        }
        let share = |sum: i64| ((sum.abs().min(COVERED) * 255 + COVERED / 2) / COVERED) as u8;
        let mut sum = 0;
        let last = changed.end.min(covered.len());
        let changes = &mut self.changes[changed.start..changed.end];
        for (change, covered) in changes.iter().zip(&mut covered[changed.start..last]) {
            sum += change;
            *covered = share(sum);
        }
        changes.fill(0);
        // With a side beyond the area, the rest of the row is all the same.
        let end = if sum == 0 { last } else { covered.len() };
        covered[last..end].fill(share(sum));
        Some(changed.start..end)
    }
}

/// A side of an outline, in parts of pixels, from its upper end to its lower one.
struct Edge {
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    /// 1 when the outline goes down along it, -1 when it goes up.
    turn: i32,
}

fn sides(points: &[Pt]) -> impl Iterator<Item = Edge> {
    // Further away than any picture is large, and near enough to count with.
    const FURTHEST: f32 = 4_000_000.0;
    let part = |at: f32| (at.clamp(-FURTHEST, FURTHEST) * PARTS as f32).round() as i32;
    let after = points.iter().skip(1).chain(points.first());
    points.iter().zip(after).filter_map(move |(from, to)| {
        let (x0, y0) = (part(from.x), part(from.y));
        let (x1, y1) = (part(to.x), part(to.y));
        match y0.cmp(&y1) {
            std::cmp::Ordering::Less => Some(Edge {
                x0,
                y0,
                x1,
                y1,
                turn: 1,
            }),
            std::cmp::Ordering::Equal => None,
            std::cmp::Ordering::Greater => Some(Edge {
                x0: x1,
                y0: y1,
                x1: x0,
                y1: y0,
                turn: -1,
            }),
        }
    })
}

impl Edge {
    fn x_at(&self, y: i32) -> i32 {
        let (down, height) = (i64::from(y - self.y0), i64::from(self.y1 - self.y0));
        let along = down * (i64::from(self.x1) - i64::from(self.x0));
        self.x0 + (along + height / 2).div_euclid(height) as i32
    }

    /// Count this side in the rows from `top` on.
    fn count(&self, top: i32, area: Area, rows: &mut [Row]) {
        let bottom = (top + rows.len() as i32).min(area.y1);
        let first = self.y0.div_euclid(PARTS).max(top);
        let last = (self.y1 - 1).div_euclid(PARTS).min(bottom - 1);
        for y in first..=last {
            let (above, below) = (self.y0.max(y * PARTS), self.y1.min((y + 1) * PARTS));
            let (from, to) = (self.x_at(above), self.x_at(below));
            self.count_row(&mut rows[(y - top) as usize], area, below - above, from, to);
        }
    }

    /// `height` parts of this side are in a row, where it goes from `from` to `to`.
    fn count_row(&self, row: &mut Row, area: Area, height: i32, from: i32, to: i32) {
        let (left, right) = (from.min(to), from.max(to));
        // How many of the parts are to the left of `x`.
        let until = |x: i32| {
            if x >= right {
                height
            } else if x <= left {
                0
            } else {
                (i64::from(height) * i64::from(x - left) / i64::from(right - left)) as i32
            }
        };
        let mut counted = until(area.x0 * PARTS);
        if counted > 0 {
            row.count(0, self.turn * counted, 0);
        }
        let first = left.div_euclid(PARTS).max(area.x0);
        let last = right.div_euclid(PARTS).min(area.x1 - 1);
        for column in first..=last {
            let start = column * PARTS;
            let sum = until(start + PARTS);
            let way = (left.max(start) - start) + (right.min(start + PARTS) - start);
            let height = self.turn * (sum - counted);
            row.count((column - area.x0) as usize, height, way);
            counted = sum;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pt(x: f32, y: f32) -> Pt {
        Pt::new(x, y)
    }

    fn picture(outlines: &[Vec<Pt>], area: Area) -> Vec<u8> {
        let mut picture = vec![0; area.width() * area.height()];
        let outlines: Vec<_> = outlines.iter().cloned().map(Outline::new).collect();
        fill(outlines.iter(), area, |y, x, covered| {
            let row = (y - area.y0) as usize * area.width();
            let at = row + (x - area.x0) as usize;
            picture[at..at + covered.len()].copy_from_slice(covered);
        });
        picture
    }

    #[test]
    fn a_pixel_is_covered_as_far_as_the_shape_reaches_into_it() {
        let shape = vec![pt(1.25, 1.5), pt(3.5, 1.5), pt(3.5, 3.0), pt(1.25, 3.0)];
        let (part, half) = (|share: f32| (share * 255.0).round() as u8, 0.5);
        #[rustfmt::skip]
        let expected = [
            0, 0, 0, 0, 0,
            0, part(0.75 * half), part(half), part(half * half), 0,
            0, part(0.75), 255, part(half), 0,
            0, 0, 0, 0, 0,
        ];
        assert_eq!(
            picture(std::slice::from_ref(&shape), Area::sized(5, 4)),
            expected
        );
        let backwards: Vec<_> = shape.into_iter().rev().collect();
        assert_eq!(picture(&[backwards], Area::sized(5, 4)), expected);
    }

    #[test]
    fn outlines_over_each_other_count_once_and_opposite_ones_leave_a_hole() {
        let square =
            |from: f32, to: f32| vec![pt(from, from), pt(to, from), pt(to, to), pt(from, to)];
        let covered = |outlines: &[Vec<Pt>]| picture(outlines, Area::sized(6, 6));
        let both = covered(&[square(0.0, 4.0), square(2.0, 6.0)]);
        assert_eq!((both[7], both[21], both[28], both[5]), (255, 255, 255, 0));
        let mut inner = square(2.0, 4.0);
        inner.reverse();
        let ring = covered(&[square(0.0, 6.0), inner]);
        assert_eq!((ring[7], ring[14], ring[21], ring[28]), (255, 0, 0, 255));
    }

    #[test]
    fn outlines_may_be_over_each_other_any_number_of_times() {
        let square = vec![pt(1.0, 1.0), pt(3.0, 1.0), pt(3.0, 3.0), pt(1.0, 3.0)];
        let covered = picture(&vec![square; 40_000], Area::sized(4, 4));
        #[rustfmt::skip]
        let expected = [
            0, 0, 0, 0,
            0, 255, 255, 0,
            0, 255, 255, 0,
            0, 0, 0, 0,
        ];
        assert_eq!(covered, expected);
    }

    #[test]
    fn a_slanted_side_covers_what_a_fine_grid_says() {
        let shape = vec![pt(2.3, 1.7), pt(40.9, 11.2), pt(33.1, 29.6), pt(7.7, 24.4)];
        let area = Area::sized(48, 32);
        let covered = picture(std::slice::from_ref(&shape), area);
        let inside = |x: f32, y: f32| {
            let mut inside = false;
            for (a, b) in shape.iter().zip(shape.iter().skip(1).chain(&shape[..1])) {
                if (a.y > y) != (b.y > y) && x < (b.x - a.x) * (y - a.y) / (b.y - a.y) + a.x {
                    inside = !inside;
                }
            }
            inside
        };
        for y in 0..32 {
            for x in 0..48 {
                let mut count = 0;
                for part in 0..32 * 32 {
                    let (across, down) = (part % 32, part / 32);
                    let at = |pixel: i32, part: i32| pixel as f32 + (part as f32 + 0.5) / 32.0;
                    count += i32::from(inside(at(x, across), at(y, down)));
                }
                let expected = count as f32 * 255.0 / 1024.0;
                let found = f32::from(covered[(y * 48 + x) as usize]);
                assert!(
                    (found - expected).abs() < 6.0,
                    "{x},{y}: {found} for {expected}"
                );
            }
        }
    }

    #[test]
    fn part_of_a_shape_is_the_same_as_in_the_whole() {
        let round = |cx: f32, cy: f32, r: f32| -> Vec<Pt> {
            (0..90)
                .map(|step| {
                    let (sin, cos) = (step as f32 * std::f32::consts::TAU / 90.0).sin_cos();
                    pt(cx + r * cos, cy + r * sin)
                })
                .collect()
        };
        let hole: Vec<_> = round(60.3, 41.8, 17.1).into_iter().rev().collect();
        let long = vec![
            pt(-900.0, 30.0),
            pt(700.0, 47.3),
            pt(700.0, 49.0),
            pt(-900.0, 33.0),
        ];
        for shape in [
            vec![round(60.3, 41.8, 39.7), hole],
            vec![round(20.0, 20.0, 60.0), long],
        ] {
            let whole = picture(&shape, Area::sized(120, 90));
            for part in [
                Area::new(0, 0, 1, 90),
                Area::new(37, 5, 38, 6),
                Area::new(50, 33, 81, 71),
                Area::new(13, 40, 120, 41),
                Area::new(99, 0, 120, 90),
            ] {
                let found = picture(&shape, part);
                for (row, y) in found.chunks(part.width()).zip(part.y0..) {
                    let at = y as usize * 120 + part.x0 as usize;
                    assert_eq!(row, &whole[at..at + part.width()], "{part:?} row {y}");
                }
            }
        }
    }

    #[test]
    fn odd_outlines_are_no_trouble() {
        let area = Area::sized(8, 8);
        for points in [
            vec![],
            vec![pt(1.0, 1.0)],
            vec![pt(1.0, 1.0), pt(5.0, 5.0)],
            vec![pt(f32::NAN, 1.0), pt(5.0, f32::NAN), pt(3.0, 3.0)],
            vec![
                pt(f32::INFINITY, 1.0),
                pt(f32::NEG_INFINITY, 1e30),
                pt(3.0, -1e30),
            ],
        ] {
            picture(&[points], area);
        }
        picture(
            &[vec![pt(0.0, 0.0), pt(9.0, 0.0), pt(9.0, 9.0)]],
            Area::default(),
        );
    }
}
