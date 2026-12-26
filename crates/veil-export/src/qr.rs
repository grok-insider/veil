//! Finding QR codes.
//!
//! What the modules of a code say is worked out by `rqrr`. Where they are is found here: the search
//! of that crate panics over some pictures, which would be the end of the whole program.

use veil_core::{CaptureFrame, PhysicalRect, Pt};

/// What the QR codes in `area` of a picture say, from top to bottom and each once. Looks at every
/// pixel, which takes a moment for a whole screen: not for the UI thread.
pub fn find_qr_codes(frame: &CaptureFrame, area: PhysicalRect) -> Vec<String> {
    let area = area.clamped_to(frame.width, frame.height);
    let (left, width) = (area.x as usize, area.width as usize);
    // The smallest code has 21 modules on a side.
    if width < 21 || area.height < 21 {
        return Vec::new();
    }
    let rows = frame.rgba.as_chunks::<4>().0.chunks(frame.width as usize);
    let rows = rows.skip(area.y as usize).take(area.height as usize);
    let mut light: Vec<u8> = rows
        .flat_map(|row| &row[left..left + width])
        .map(lightness)
        .collect();
    let mut codes = Bits::new(&light, width).codes();
    // Some are light on something dark.
    light.iter_mut().for_each(|light| *light = 255 - *light);
    codes.extend(Bits::new(&light, width).codes());
    codes.sort_by(|(one, _), (other, _)| {
        let down = one.y.total_cmp(&other.y);
        down.then(one.x.total_cmp(&other.x))
    });
    let mut texts = Vec::new();
    for (_, text) in codes {
        if !text.is_empty() && !texts.contains(&text) {
            texts.push(text);
        }
    }
    texts
}

/// How light a pixel is on white, which is what a code without a ground of its own is made for.
fn lightness(pixel: &[u8; 4]) -> u8 {
    let [r, g, b, a] = pixel.map(u32::from);
    let light = (r * 77 + g * 150 + b * 29) >> 8;
    ((light * a + 255 * (255 - a) + 127) / 255) as u8
}

/// Which pixels are dark, compared to what is around them.
struct Bits {
    width: usize,
    height: usize,
    dark: Vec<bool>,
}

/// One of the three large marks of a code: a dark square, in a light one, in a dark one.
#[derive(Clone, Copy)]
struct Mark {
    middle: Pt,
    /// How many pixels a module takes along the rows and the columns of the picture.
    module: f32,
    /// In how many rows it was found.
    rows: f32,
}

impl Bits {
    fn new(light: &[u8], width: usize) -> Self {
        const SIDE: usize = 8;
        let across = width.div_ceil(SIDE);
        // What is between dark and light in each square of that size.
        let mut middles: Vec<u32> = Vec::new();
        for (row, lines) in light.chunks(SIDE * width).enumerate() {
            let mut squares = vec![(u8::MAX, 0, 0, 0); across];
            for line in lines.chunks(width) {
                let parts = squares.iter_mut().zip(line.chunks(SIDE));
                for ((low, high, sum, count), part) in parts {
                    for light in part {
                        *low = (*low).min(*light);
                        *high = (*high).max(*light);
                        *sum += u32::from(*light);
                    }
                    *count += part.len() as u32;
                }
            }
            for (column, (low, high, sum, count)) in squares.into_iter().enumerate() {
                let (at, low) = (middles.len(), u32::from(low));
                middles.push(if u32::from(high) - low > 24 {
                    sum / count
                } else if row > 0 && column > 0 {
                    // All of one colour, so it is light or dark as seen from the squares before it.
                    let before =
                        2 * middles[at - 1] + middles[at - across] + middles[at - across - 1];
                    if low < before / 4 {
                        before / 4
                    } else {
                        low / 2
                    }
                } else {
                    low / 2
                });
            }
        }
        let down = middles.len() / across;
        let near = |at: usize, count: usize| at.saturating_sub(2)..(at + 3).min(count);
        let mut dark = Vec::with_capacity(light.len());
        for (row, lines) in light.chunks(SIDE * width).enumerate() {
            let limits = (0..across).map(|column| {
                let (rows, columns) = (near(row, down), near(column, across));
                let count = (rows.len() * columns.len()) as u32;
                let squares = rows.flat_map(|row| &middles[row * across..][columns.clone()]);
                (squares.sum::<u32>() / count) as u8
            });
            let limits: Vec<_> = limits.collect();
            for line in lines.chunks(width) {
                for (part, limit) in line.chunks(SIDE).zip(&limits) {
                    dark.extend(part.iter().map(|light| light <= limit));
                }
            }
        }
        Self {
            width,
            height: light.len() / width,
            dark,
        }
    }

    fn is_dark(&self, at: Pt) -> bool {
        let (x, y) = (at.x as usize, at.y as usize);
        let inside = at.x >= 0.0 && at.y >= 0.0 && x < self.width && y < self.height;
        inside && self.dark[y * self.width + x]
    }

    /// What the codes say, each with the place of its first corner.
    fn codes(&self) -> Vec<(Pt, String)> {
        const MOST_MARKS: usize = 100;
        const MOST_TRIES: usize = 300;
        let mut marks = self.marks();
        // Those that were found in the fewest rows for their size are often something else.
        marks.sort_by(|one, other| (other.rows / other.module).total_cmp(&(one.rows / one.module)));
        marks.truncate(MOST_MARKS);
        let mut corners = Vec::new();
        for first in 0..marks.len() {
            for right in 0..marks.len() {
                for below in 0..marks.len() {
                    let three = [first, right, below];
                    corners.extend(spread(three.map(|at| marks[at])).map(|far| (far, three)));
                }
            }
        }
        // The marks of a code are nearer to each other than to those of the next one.
        corners.sort_by(|(one, _), (other, _)| one.total_cmp(other));
        let mut used = vec![false; marks.len()];
        let (mut codes, mut tries) = (Vec::new(), 0);
        for (_, corners) in corners {
            if tries == MOST_TRIES || corners.iter().any(|at| used[*at]) {
                continue;
            }
            tries += 1;
            if let Some(text) = self.read(corners.map(|at| marks[at])) {
                corners.iter().for_each(|at| used[*at] = true);
                codes.push((marks[corners[0]].middle, text));
            }
        }
        codes
    }

    fn marks(&self) -> Vec<Mark> {
        let mut marks: Vec<Mark> = Vec::new();
        // The middle of a mark is at least three rows high.
        for (y, row) in self.dark.chunks(self.width).enumerate().step_by(2) {
            let (mut runs, mut end) = ([0; 5], 0);
            for run in row.chunk_by(|one, next| one == next) {
                end += run.len();
                runs.rotate_left(1);
                runs[4] = run.len();
                if !run[0] || module(runs, 0.5).is_none() {
                    continue;
                }
                let x = end - runs[4] - runs[3] - runs[2] / 2 - 1;
                let Some(mark) = self.mark(x, y, runs.iter().sum()) else {
                    continue;
                };
                let known = marks.iter_mut().find(|known| {
                    let sizes = (known.module.min(mark.module), known.module.max(mark.module));
                    known.middle.dist(mark.middle) < sizes.0 * 2.0 && sizes.1 < sizes.0 * 1.5
                });
                let Some(known) = known else {
                    // A pattern of squares can have any number of them.
                    if marks.len() < 500 {
                        marks.push(mark);
                    }
                    continue;
                };
                known.rows += 1.0;
                known.middle = between(known.middle, mark.middle, 1.0 / known.rows);
                known.module += (mark.module - known.module) / known.rows;
            }
        }
        marks
    }

    /// The mark around a pixel in its middle square, which is not larger than `most`.
    fn mark(&self, x: usize, y: usize, most: usize) -> Option<Mark> {
        let (down, high) = self.middle((x, y), (0, 1), most)?;
        let y = (y as f32 + down).round() as usize;
        let (across, wide) = self.middle((x, y), (1, 0), most)?;
        let middle = x as f32 + across + 0.5;
        let (down, _) = self.middle((middle as usize, y), (0, 1), most)?;
        for slope in [1, -1] {
            self.middle((middle as usize, y), (1, slope), most)?;
        }
        Some(Mark {
            middle: Pt::new(middle, y as f32 + down + 0.5),
            module: (high + wide) / 2.0,
            rows: 1.0,
        })
    }

    /// Goes through a mark from a pixel in its middle square, in a direction and back. Tells how
    /// many steps ahead its middle is, and how many a module takes.
    fn middle(
        &self,
        (x, y): (usize, usize),
        (across, down): (isize, isize),
        most: usize,
    ) -> Option<(f32, f32)> {
        let is = |far: isize, dark: bool| {
            let x = x.checked_add_signed(far * across);
            let y = y.checked_add_signed(far * down);
            let inside = x
                .zip(y)
                .filter(|(x, y)| *x < self.width && *y < self.height);
            inside.is_some_and(|(x, y)| self.dark[y * self.width + x] == dark)
        };
        // Each part with the pixel it starts from.
        let side = |sign: isize| {
            let mut far = 0;
            [true, false, true].map(|dark| {
                let from = far;
                while far - from <= most as isize && is(far * sign, dark) {
                    far += 1;
                }
                (far - from) as usize
            })
        };
        let (back, ahead) = (side(-1), side(1));
        let square = (back[0] + ahead[0]).checked_sub(1)?;
        // Going across corners the parts are less even.
        let slack = if across == 0 || down == 0 { 0.5 } else { 0.75 };
        let module = module([back[2], back[1], square, ahead[1], ahead[2]], slack)?;
        // The mean of the middles of the three squares, each of which ends at a whole pixel.
        let ends = |[one, two, three]: [usize; 3]| (3 * one + 2 * two + three) as f32;
        Some(((ends(ahead) - ends(back)) / 6.0, module))
    }

    /// What the code says that has these marks in its corners.
    fn read(&self, marks: [Mark; 3]) -> Option<String> {
        let corners = marks.map(|mark| mark.middle);
        // What is farther away is smaller, the more so because it is seen from the side.
        let farther = |mark: Mark| (marks[0].module / mark.module).powi(2).cbrt() - 1.0;
        let leans = [[0.0; 2], [farther(marks[1]), farther(marks[2])]];
        let mut tried = Vec::new();
        for modules in self.sizes(corners)? {
            if tried.contains(&modules) {
                continue;
            }
            tried.push(modules);
            let about = leans.map(|lean| Place {
                corners,
                lean,
                modules,
            });
            let exact = about.iter().filter_map(|about| self.exact(about));
            for place in exact.chain(about) {
                let is_dark = |column, row| self.is_dark(place.at(column as f32, row as f32));
                let grid = rqrr::SimpleGrid::from_func(modules, is_dark);
                let mut text = Vec::new();
                if rqrr::Grid::new(grid).decode_to(&mut text).is_ok() {
                    return Some(String::from_utf8(text).unwrap_or_else(|text| {
                        // The oldest codes have a byte for each letter.
                        text.as_bytes().iter().copied().map(char::from).collect()
                    }));
                }
            }
        }
        None
    }

    /// How many modules a side of the code may have, the most likely number first.
    fn sizes(&self, [first, right, below]: [Pt; 3]) -> Option<[usize; 3]> {
        let along = |to: Pt, side: Pt| {
            // Three modules beside the middles of the marks there is a line on which every second
            // module is dark.
            let beside = |mark: Pt| {
                let toward = Pt::new(mark.x + side.x - first.x, mark.y + side.y - first.y);
                let reach = self.reach(mark, toward)?;
                Some(between(mark, toward, reach * 6.0 / 7.0 / mark.dist(toward)))
            };
            let module = (self.reach(first, to)? + self.reach(to, first)?) / 7.0;
            let counted = self.times_light(beside(first)?, beside(to)?) * 2 + 13;
            Some((counted as f32, first.dist(to) / module + 7.0))
        };
        let ((across, wide), (down, high)) = (along(right, below)?, along(below, right)?);
        let possible = |modules: f32| {
            let version = ((modules - 17.0) / 4.0).round().clamp(1.0, 40.0);
            version as usize * 4 + 17
        };
        Some([across, down, (wide + high) / 2.0].map(possible))
    }

    /// How far the mark around `from` goes towards `to`.
    fn reach(&self, from: Pt, to: Pt) -> Option<f32> {
        let length = from.dist(to);
        let (mut dark, mut ends) = (true, 0);
        (0..(length * 2.0) as usize)
            .map(|step| step as f32 / 2.0)
            .find(|far| {
                if self.is_dark(between(from, to, far / length)) != dark {
                    (dark, ends) = (!dark, ends + 1);
                }
                ends == 3
            })
    }

    /// How often it gets light between two dark places.
    fn times_light(&self, from: Pt, to: Pt) -> usize {
        let steps = (from.dist(to) * 2.0).ceil();
        let mut dark = true;
        (0..=steps as usize)
            .filter(|step| {
                let before = dark;
                dark = self.is_dark(between(from, to, *step as f32 / steps));
                before && !dark
            })
            .count()
    }

    /// Where the code is exactly, when it is `about` there: the smaller mark near the fourth corner
    /// tells how far it leans.
    fn exact(&self, about: &Place) -> Option<Place> {
        const STEPS: i32 = 12;
        // The smallest code has no such mark.
        let usual = (about.modules > 21).then_some(about.modules as f32 - 7.0)?;
        let place = |step: i32| usual + step as f32 / 3.0;
        let fits = |column: f32, row: f32| {
            let around = (-2..=2).flat_map(|y| (-2..=2).map(move |x: i32| (x, y)));
            let right = around.filter(|&(x, y): &(i32, i32)| {
                let at = about.at(column + x as f32, row + y as f32);
                self.is_dark(at) == (x.abs().max(y.abs()) != 1)
            });
            right.count()
        };
        let (mut most, mut sum, mut count) = (22, [0.0; 2], 0.0);
        for (row, column) in
            (-STEPS..=STEPS).flat_map(|row| (-STEPS..=STEPS).map(move |column| (row, column)))
        {
            let (column, row) = (place(column), place(row));
            let fits = fits(column, row);
            if fits > most {
                (most, sum, count) = (fits, [0.0; 2], 0.0);
            }
            if fits == most {
                sum = [sum[0] + column, sum[1] + row];
                count += 1.0;
            }
        }
        let [_, right, below] = about.corners;
        let flat = Place {
            lean: [0.0; 2],
            ..*about
        };
        let (expected, found) = (
            flat.at(usual, usual),
            about.at(sum[0] / count, sum[1] / count),
        );
        let (across, down, off) = (
            minus(right, found),
            minus(below, found),
            minus(found, expected),
        );
        let part = (usual - 3.0) / (about.modules as f32 - 7.0) * cross(across, down);
        let lean = [cross(off, down) / part, cross(across, off) / part];
        let possible = lean.iter().all(|lean| lean.abs() < 0.6);
        (count > 0.0 && possible).then_some(Place { lean, ..flat })
    }
}

/// Where the modules of a code are in the picture.
#[derive(Clone, Copy)]
struct Place {
    /// The middles of the marks: the first, the one to the right of it and the one below it.
    corners: [Pt; 3],
    /// How much further away than the first corner the code is at the other two, for one that is
    /// seen from the side.
    lean: [f32; 2],
    /// On a side.
    modules: usize,
}

impl Place {
    /// The middle of a module.
    fn at(&self, column: f32, row: f32) -> Pt {
        let far = self.modules as f32 - 7.0;
        let (right, down) = ((column - 3.0) / far, (row - 3.0) / far);
        let [first, other, below] = self.corners;
        let (more_right, more_down) = (right * self.lean[0], down * self.lean[1]);
        let mixed = |first: f32, other: f32, below: f32| {
            let sum = first * (1.0 - right - down)
                + other * (right + more_right)
                + below * (down + more_down);
            sum / (1.0 + more_right + more_down)
        };
        Pt::new(
            mixed(first.x, other.x, below.x),
            mixed(first.y, other.y, below.y),
        )
    }
}

/// How many pixels a module takes, when these are the parts of a line through the middle of a mark.
/// `slack` is how far off each may be.
fn module(parts: [usize; 5], slack: f32) -> Option<f32> {
    let module = parts.iter().sum::<usize>() as f32 / 7.0;
    let fits = |(part, modules): (&usize, f32)| {
        (*part as f32 - modules * module).abs() < modules * module * slack
    };
    let mark = parts.iter().zip([1.0, 1.0, 3.0, 1.0, 1.0]);
    (module >= 1.0 && mark.into_iter().all(fits)).then_some(module)
}

/// How far three marks are from each other, if they can be in the corners of a code: the first, the
/// one to the right of it and the one below it.
fn spread([first, right, below]: [Mark; 3]) -> Option<f32> {
    let modules = [first, right, below].map(|mark| mark.module);
    let (least, most) = (
        modules.into_iter().fold(f32::MAX, f32::min),
        modules.into_iter().fold(0.0, f32::max),
    );
    let (across, down) = (
        minus(right.middle, first.middle),
        minus(below.middle, first.middle),
    );
    let (wide, high) = (across.x.hypot(across.y), down.x.hypot(down.y));
    let slant = (across.x * down.x + across.y * down.y) / (wide * high);
    let fits = most < least * 1.6
        && wide.max(high) < wide.min(high) * 1.6
        && wide.min(high) > least * 9.0
        && slant.abs() < 0.6
        && cross(across, down) > 0.0;
    fits.then_some(wide + high)
}

fn between(from: Pt, to: Pt, part: f32) -> Pt {
    Pt::new(
        from.x + (to.x - from.x) * part,
        from.y + (to.y - from.y) * part,
    )
}

fn minus(one: Pt, other: Pt) -> Pt {
    Pt::new(one.x - other.x, one.y - other.y)
}

fn cross(one: Pt, other: Pt) -> f32 {
    one.x * other.y - one.y * other.x
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Codes as numbers, one for each row, the last bit of which is the module on the right.
    const LINK: (&str, [u32; 25]) = (
        "https://fabrials.com/veil",
        [
            0x1fd2c7f, 0x104f841, 0x175b85d, 0x174fe5d, 0x174655d, 0x1053d41, 0x1fd557f, 0x8600,
            0x1464225, 0x1c8eb6b, 0x17dabed, 0xe8e5a8, 0x1af7561, 0x635b63, 0x1c6d2cd, 0x4a7478,
            0x1a513f2, 0x18511, 0x1fdf151, 0x1041312, 0x17413f2, 0x1743296, 0x175ea3b, 0x1044530,
            0x1fd9189,
        ],
    );
    const NUMBER: (&str, [u32; 21]) = (
        "VEIL-4821",
        [
            0x1fdf7f, 0x105541, 0x17505d, 0x175e5d, 0x17415d, 0x105a41, 0x1fd57f, 0xf00, 0x19ca2f,
            0xea70d, 0x1527c, 0xc94f0, 0x45dca, 0x1dd9, 0x1fc9b7, 0x105334, 0x175e45, 0x17432b,
            0x17425c, 0x1050c1, 0x1fd5d7,
        ],
    );

    /// A light screen with rows of dark marks on the left, as text has them.
    fn screen(width: u32, height: u32) -> CaptureFrame {
        let mut screen = CaptureFrame::blank(width, height);
        for (at, pixel) in screen.rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (x, y) = (at % width as usize, at / width as usize);
            let is_mark = x < width as usize / 3 && y % 22 < 9 && (x / 3 * 7 + y / 22 * 5) % 11 < 5;
            *pixel = [if is_mark { 40 } else { 244 }; 4];
        }
        screen
    }

    /// Draw a code on a ground that is two modules larger on each side. `module` tells which one is
    /// at a place.
    fn paint(
        screen: &mut CaptureFrame,
        code: &[u32],
        [dark, light]: [u8; 2],
        module: impl Fn(f32, f32) -> (f32, f32),
    ) {
        let (width, size) = (screen.width as usize, code.len() as f32);
        for (at, pixel) in screen.rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (x, y) = (at % width, at / width);
            let (column, row) = module(x as f32 + 0.5, y as f32 + 0.5);
            if column.min(row) < -2.0 || column.max(row) >= size + 2.0 {
                continue;
            }
            let inside = column.min(row) >= 0.0 && column.max(row) < size;
            let is_dark =
                inside && code[row as usize] >> (code.len() - 1 - column as usize) & 1 == 1;
            let level = if is_dark { dark } else { light };
            *pixel = [level, level, level, 255];
        }
    }

    /// Draw a code with modules of `size` pixels.
    fn draw(screen: &mut CaptureFrame, code: &[u32], [x, y]: [usize; 2], size: usize) {
        let module = |at: f32, from: usize| (at - from as f32) / size as f32 - 2.0;
        paint(screen, code, [20, 255], |across, down| {
            (module(across, x), module(down, y))
        });
    }

    const WHOLE: PhysicalRect = PhysicalRect::new(0, 0, 2560, 1440);

    #[test]
    fn codes_of_any_size_are_found_on_a_whole_screen() {
        for size in [2, 3, 5, 7, 12] {
            let mut screen = screen(WHOLE.width, WHOLE.height);
            draw(
                &mut screen,
                &LINK.1,
                [1137 + size * 41, 91 + size * 57],
                size,
            );
            assert_eq!(
                find_qr_codes(&screen, WHOLE),
                [LINK.0],
                "modules of {size} px"
            );
        }
    }

    #[test]
    fn every_code_is_told_once_from_top_to_bottom() {
        let mut screen = screen(1000, 700);
        draw(&mut screen, &NUMBER.1, [420, 400], 4);
        draw(&mut screen, &LINK.1, [700, 40], 4);
        draw(&mut screen, &NUMBER.1, [700, 500], 4);
        let whole = PhysicalRect::new(0, 0, 1000, 700);
        assert_eq!(find_qr_codes(&screen, whole), [LINK.0, NUMBER.0]);
        let lower = PhysicalRect::new(400, 300, 600, 400);
        assert_eq!(find_qr_codes(&screen, lower), [NUMBER.0]);
    }

    #[test]
    fn a_code_may_be_turned_and_seen_from_the_side() {
        for turn in 0..24 {
            let (sin, cos) = (turn as f32 * std::f32::consts::TAU / 24.0).sin_cos();
            for lean in [0.0, 0.0012] {
                let mut screen = screen(500, 400);
                paint(&mut screen, &LINK.1, [70, 190], |x, y| {
                    let (x, y) = (x - 250.0, y - 200.0);
                    let far = (1.0 + x * lean) * 7.0;
                    let (across, down) = (x * cos + y * sin, y * cos - x * sin);
                    (across / far + 12.5, down / far + 12.5)
                });
                let found = find_qr_codes(&screen, PhysicalRect::new(0, 0, 500, 400));
                assert_eq!(found, [LINK.0], "turned {turn} times, lean {lean}");
            }
        }
    }

    #[test]
    fn a_code_may_be_light_on_dark_or_have_no_ground() {
        let module = |x: f32, y: f32| ((x - 40.0) / 5.0, (y - 30.0) / 5.0);
        let area = PhysicalRect::new(0, 0, 200, 200);
        let mut dark = CaptureFrame::blank(200, 200);
        dark.rgba.as_chunks_mut().0.fill([25, 25, 25, 255]);
        paint(&mut dark, &NUMBER.1, [235, 25], module);
        assert_eq!(find_qr_codes(&dark, area), [NUMBER.0]);
        let mut clear = CaptureFrame::blank(200, 200);
        paint(&mut clear, &NUMBER.1, [0, 255], module);
        for pixel in clear.rgba.as_chunks_mut::<4>().0 {
            pixel[3] -= pixel[0];
        }
        assert_eq!(find_qr_codes(&clear, area), [NUMBER.0]);
    }

    /// A round button for each answer to a question, with a dot in those that were chosen, looks
    /// like a corner of a code.
    #[test]
    fn a_form_is_no_code() {
        const CHOSEN: [u8; 8] = [
            0b11101, 0b11110, 0b11001, 0b00100, 0b10000, 0b11110, 0b01111, 0b01010,
        ];
        let mut screen = CaptureFrame::blank(628, 487);
        for (at, pixel) in screen.rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (x, y) = (
                (at % 628) as f32 + 0.5 - 45.76,
                (at / 628) as f32 + 0.5 - 50.7,
            );
            let (column, row) = ((x / 146.0).round(), (y / 20.4865).round());
            let answers = CHOSEN.get(row as usize).unwrap_or(&0);
            let is_chosen = answers >> (4 - column as usize) & 1 == 1;
            let away = (x - column * 146.0).hypot(y - row * 20.4865);
            let inside = |radius: f32| (radius - away + 0.5).clamp(0.0, 1.0);
            let ink = inside(6.5) - inside(4.64) + inside(2.79);
            let level = if is_chosen {
                255.0 - 225.0 * ink
            } else {
                255.0
            };
            *pixel = [level as u8, level as u8, level as u8, 255];
        }
        assert!(find_qr_codes(&screen, PhysicalRect::new(0, 0, 628, 487)).is_empty());
    }

    #[test]
    fn a_picture_without_a_code_has_none() {
        let screen = screen(300, 200);
        for area in [
            (0, 0, 300, 200),
            (0, 0, 20, 200),
            (290, 190, 400, 400),
            (300, 200, 9, 9),
        ] {
            let area = PhysicalRect::new(area.0, area.1, area.2, area.3);
            assert!(find_qr_codes(&screen, area).is_empty());
        }
    }
}
