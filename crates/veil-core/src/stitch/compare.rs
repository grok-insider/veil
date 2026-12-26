//! Whether a view goes with a place of the picture.

use std::cmp::Reverse;

use super::prints::Prints;
use super::step::is_over;
use super::{ScrollingStitcher, row_of};
use crate::frame::CaptureFrame;

impl ScrollingStitcher {
    /// What speaks for the first row of `view` being at row `at` of the picture, and against it.
    pub(super) fn compare(&self, at: isize, view: &CaptureFrame, prints: &Prints) -> Match {
        let (height, by) = (prints.height() as isize, at - self.top as isize);
        let common = 1.max(1 - at)..height.min(self.known.height() as isize - at);
        let mut found = Match {
            common: common.len(),
            cells: common.len() * prints.strips,
            ..Match::default()
        };
        // For each row whether it has cells that are right, wrong, new, or gone.
        let [mut same, mut against, mut new, mut gone] =
            [(); 4].map(|()| vec![false; height as usize]);
        // The rows of what is wrong in a strip that tell something, from where it began.
        let mut open = Vec::new();
        // The pixels of a cell as they are, as they should be and as they were on the screen.
        let cell = |row: isize, strip: usize| {
            let pixels = Prints::pixels(strip, prints.strips, view.width as usize);
            let rows = [
                row_of(view, row),
                self.pixels(at + row),
                row_of(&self.last, row),
            ];
            rows.map(|row| &row[pixels.clone()])
        };
        // In how many steps a cell of the screen has stood still, if it is as it was.
        let stood = |row: isize, strip: usize| {
            let on_screen = (0..height).contains(&row);
            let at = on_screen.then(|| row as usize * prints.strips + strip)?;
            (self.prints.cells[at] == prints.cells[at]).then(|| self.stood[at])
        };
        // Whether a strip has something that stands still beside the page, such as a menu or a
        // scroll bar: most of its columns either go with the page or stay as they were.
        let is_shared = |strip: usize| {
            let (mut stay, mut go) = (0_u128, 0_u128);
            common.clone().all(|row| {
                let is_due = prints.row(row)[strip] == self.known.row(at + row)[strip];
                if is_due || stood(row, strip).is_some() || stood(row + by, strip).is_some() {
                    return true;
                }
                let [is, due, was] = cell(row, strip);
                for at in 0..is.len() {
                    stay |= u128::from(is[at] != due[at]) << at;
                    go |= u128::from(is[at] != was[at]) << at;
                }
                (stay & go).count_ones() <= 2
            })
        };
        for strip in 0..prints.strips {
            // What is higher than a line of text is a film or a picture that has loaded, unless
            // there are many of them.
            let is_ground = |print: u64| {
                [&self.prints, prints]
                    .iter()
                    .any(|view| view.ground[strip] == print)
            };
            let mut films = 0;
            let mut shared = None;
            let mut close = |run: usize, open: &mut Vec<usize>| {
                if run >= 24 && films < 2 {
                    films += 1;
                } else {
                    open.iter().for_each(|row| against[*row] = true);
                }
                open.clear();
            };
            let (mut right, mut still, mut wrong, mut run) = (0, 0, 0, 0);
            for row in common.clone() {
                let (is, due) = (prints.row(row)[strip], self.known.row(at + row)[strip]);
                let is_new = is != prints.row(row - 1)[strip];
                let is_gone = due != self.known.row(at + row - 1)[strip];
                // The second one is about the place of the row that it is compared with.
                let (here, there) = (stood(row, strip), stood(row + by, strip));
                let over = |stood: Option<u8>| stood.is_some_and(is_over);
                let tells = is_new || is_gone;
                let at = row as usize;
                if is == due {
                    close(run, &mut open);
                    run = 0;
                    // What has not changed on the screen does not speak for a page that has moved,
                    // nor what is over it for one that has not.
                    let counts = if by == 0 {
                        here == Some(0)
                    } else {
                        here.is_none()
                    };
                    right += usize::from(tells && counts);
                    same[at] |= tells && counts;
                } else if over(here) || over(there) {
                    run += usize::from(run > 0);
                } else if here.is_some() && !is_ground(is)
                    || there.is_some() && !is_ground(due)
                    || *shared.get_or_insert_with(|| is_shared(strip)) && {
                        let [is, due, was] = cell(row, strip);
                        (0..is.len()).all(|at| is[at] == due[at] || is[at] == was[at])
                    }
                {
                    still += usize::from(tells);
                    run += usize::from(run > 0);
                } else {
                    wrong += 1;
                    run += 1;
                    open.extend(tells.then_some(at));
                    new[at] |= is_new && !is_gone;
                    gone[at] |= is_gone && !is_new;
                }
            }
            close(run, &mut open);
            found.same += right;
            found.apart += wrong;
            found.still += still;
        }
        let mut clear = 0;
        for (same, against) in same.iter().zip(&against) {
            clear = if *against {
                0
            } else {
                clear + usize::from(*same)
            };
            found.clear = found.clear.max(clear);
        }
        let count = |rows: &[bool]| rows.iter().filter(|row| **row).count();
        found.span = same.iter().rposition(|row| *row).unwrap_or(0) + 1
            - same.iter().position(|row| *row).unwrap_or(0);
        let is_wrong = |row: &usize| against[*row] || new[*row] || gone[*row];
        let rows = 0..height as usize;
        let ends = (rows.clone().find(is_wrong), rows.clone().rfind(is_wrong));
        found.reach = ends.1.zip(ends.0).map_or(0, |(end, start)| end - start + 1);
        found.rows = count(&same);
        found.against = count(&against);
        found.new = count(&new);
        found.gone = count(&gone);
        found
    }
}

/// What speaks for a view being at some place of the picture, and against it.
#[derive(Default)]
pub(super) struct Match {
    /// How many rows were compared, and how many cells.
    common: usize,
    cells: usize,
    /// The cells that are as they should be. Those that are as the ones above them say nothing, and
    /// are not counted.
    same: usize,
    /// How many rows have such cells, how many there are from the first to the last of them, and
    /// how many of them come on end without anything against them.
    rows: usize,
    span: usize,
    clear: usize,
    /// The cells that are not as they should be, though nothing stands still there.
    apart: usize,
    /// How many rows have such cells that are not those of a film.
    against: usize,
    /// How many have something where there was nothing, and the other way round.
    new: usize,
    gone: usize,
    /// How many there are from the first to the last row with anything wrong.
    reach: usize,
    /// The cells that stand still though the page should have moved.
    still: usize,
}

impl Match {
    /// Whether there is enough to go by, and it is right but for a few things. What is wrong has
    /// something against it nearly everywhere. `votes` are those for the place.
    pub(super) fn fits(&self, votes: usize) -> bool {
        // A single line of text may be there again and again, below other pictures each time.
        let is_line = self.rows < 16 && (self.apart * 8 > self.same || self.still > self.same);
        let tells = self.rows >= 5 && !is_line && (votes >= 24 || self.rows * 4 >= self.common);
        let has_few = self.against * 2 <= self.rows || self.apart * 4 <= self.same;
        tells && (self.against * 3 <= self.clear || votes >= self.common && has_few)
    }

    /// Whether so much is not where it was that the page has moved.
    pub(super) fn has_moved(&self) -> bool {
        let is_page = self.reach * 4 >= self.common;
        self.new.min(self.gone) >= 8 && is_page || self.apart * 2 > self.cells
    }

    /// Whether what has moved is a good part of what is seen.
    pub(super) fn is_page(&self) -> bool {
        self.still <= self.same || self.span * 4 >= self.common
    }

    /// Whether there is no need to look for a better place.
    pub(super) fn is_sure(&self, votes: usize) -> bool {
        votes * 2 >= self.common && self.apart * 4 <= self.cells
    }

    /// The lowest is the best.
    pub(super) fn weight(&self) -> (usize, Reverse<usize>) {
        let share = (self.apart + self.still) * 1024 / self.same.max(1);
        (share, Reverse(self.same))
    }
}
