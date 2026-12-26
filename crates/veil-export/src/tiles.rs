//! Where in a picture something is, in squares of a fixed size.

use crate::area::Area;

/// Small enough to leave out most of what is empty, and large enough for few of them.
pub(crate) const SIDE: i32 = 64;

/// The squares of an area, some of which are marked. They stay in the same places when the area
/// grows or shrinks.
pub(crate) struct Tiles {
    pub area: Area,
    /// The area in squares.
    grid: Area,
    marked: Vec<bool>,
}

/// The squares that `area` touches.
fn squares(area: Area) -> Area {
    let last = |end: i32| (end - 1).div_euclid(SIDE) + 1;
    Area::new(
        area.x0.div_euclid(SIDE),
        area.y0.div_euclid(SIDE),
        last(area.x1),
        last(area.y1),
    )
}

impl Tiles {
    pub fn new(area: Area) -> Self {
        let grid = squares(area);
        Self {
            area,
            grid,
            marked: vec![false; grid.width() * grid.height()],
        }
    }

    fn row(&mut self, row: i32, squares: Area) -> &mut [bool] {
        let start = (row - self.grid.y0) as usize * self.grid.width();
        let columns = (squares.x0 - self.grid.x0) as usize..(squares.x1 - self.grid.x0) as usize;
        &mut self.marked[start + columns.start..start + columns.end]
    }

    /// Mark everything that `area` touches.
    pub fn mark(&mut self, area: Area) {
        let area = area.and(self.area);
        if area.is_empty() {
            return;
        }
        let squares = squares(area);
        for row in squares.y0..squares.y1 {
            self.row(row, squares).fill(true);
        }
    }

    /// Mark where `covered`, which starts at `x` in row `y`, is not 0.
    pub fn mark_row(&mut self, y: i32, x: i32, covered: &[u8]) {
        let squares = squares(Area::new(x, y, x + covered.len() as i32, y + 1));
        let first = squares.x0 * SIDE - x;
        let marked = self.row(squares.y0, squares);
        for (start, marked) in (first..).step_by(SIDE as usize).zip(marked) {
            let end = ((start + SIDE) as usize).min(covered.len());
            *marked |= covered[start.max(0) as usize..end]
                .iter()
                .any(|share| *share > 0);
        }
    }

    /// Rectangles with all that is marked in them, no two of which overlap.
    pub fn rectangles(&self) -> Vec<Area> {
        let mut found: Vec<Area> = Vec::new();
        for (row, y) in (self.grid.y0..self.grid.y1).enumerate() {
            let marked = &self.marked[row * self.grid.width()..][..self.grid.width()];
            let mut column = 0;
            for run in marked.chunk_by(|one, next| one == next) {
                let x = self.grid.x0 + column as i32;
                column += run.len();
                if !run[0] {
                    continue;
                }
                let run = Area::new(x, y, x + run.len() as i32, y + 1);
                let above = found
                    .iter_mut()
                    .find(|area| (area.x0, area.x1, area.y1) == (run.x0, run.x1, y));
                match above {
                    Some(above) => above.y1 += 1,
                    None => found.push(run),
                }
            }
        }
        let pixels = |area: &Area| {
            let whole = Area::new(
                area.x0 * SIDE,
                area.y0 * SIDE,
                area.x1 * SIDE,
                area.y1 * SIDE,
            );
            whole.and(self.area)
        };
        found.iter().map(pixels).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_become_rectangles_that_do_not_overlap() {
        let area = Area::new(10, 70, 400, 330);
        let mut tiles = Tiles::new(area);
        assert!(tiles.rectangles().is_empty());
        tiles.mark(Area::new(-50, 0, 11, 71));
        tiles.mark(Area::new(130, 130, 200, 260));
        tiles.mark(Area::new(500, 100, 600, 200));
        let mut covered = [0; 200];
        covered[199] = 1;
        tiles.mark_row(329, 200, &covered);
        assert_eq!(
            tiles.rectangles(),
            [
                Area::new(10, 70, 64, 128),
                Area::new(128, 128, 256, 320),
                Area::new(384, 320, 400, 330),
            ]
        );
        tiles.mark(area);
        assert_eq!(tiles.rectangles(), [area]);
    }

    #[test]
    fn a_row_marks_only_the_squares_it_is_in() {
        let mut tiles = Tiles::new(Area::new(-70, -70, 200, 0));
        let mut covered = [0; 130];
        (covered[0], covered[129]) = (9, 9);
        tiles.mark_row(-1, -65, &covered);
        assert_eq!(
            tiles.rectangles(),
            [Area::new(-70, -64, -64, 0), Area::new(64, -64, 128, 0)]
        );
    }
}
