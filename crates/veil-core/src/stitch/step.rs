//! What stands still and what moves from one view to the next, and where to join them.

use std::ops::Range;

use super::prints::Prints;

/// Whether there is something over the page in a cell that `stood` in so many steps. Once may be a
/// coincidence, as next to a caret.
pub(super) const fn is_over(stood: u8) -> bool {
    stood >= 2
}

/// How a view goes together with the one `by` rows above it.
pub(super) struct Step<'a> {
    pub(super) by: usize,
    last: &'a Prints,
    view: &'a Prints,
    /// The view before the last one, and how many rows further down the same is in it.
    before: Option<(&'a Prints, usize)>,
    /// In how many steps the cells of the lower view stood still.
    pub(super) stood: Vec<u8>,
    /// Which strips move, unlike those of a side bar.
    pub(super) moving: Vec<bool>,
    /// The rows of the lower view that were seen to move.
    pub(super) rows: Range<usize>,
}

impl<'a> Step<'a> {
    pub(super) fn between(
        last: &'a Prints,
        view: &'a Prints,
        by: usize,
        before: Option<(&'a Prints, usize)>,
        stood: &[u8],
    ) -> Self {
        let mut step = Self {
            by,
            last,
            view,
            before,
            stood: Vec::new(),
            moving: Vec::new(),
            rows: 0..0,
        };
        let cells = 0..view.cells.len();
        step.stood = cells
            .map(|at| step.stood(at / view.strips, at % view.strips, stood[at]))
            .collect();
        let common = view.height() - by;
        let moves =
            |row: &usize| (0..view.strips).any(|strip| step.goes(*row, strip) == Some(true));
        let rows =
            (1..common).find(moves).unwrap_or(0)..(1..common).rfind(moves).map_or(0, |row| row + 1);
        let moving = |strip: usize| {
            let seen = rows
                .clone()
                .filter(|row| *row > 0)
                .filter_map(|row| step.goes(row, strip));
            seen.map(|goes| if goes { 1 } else { -1 }).sum::<isize>() >= 0
        };
        step.moving = (0..view.strips).map(moving).collect();
        step.rows = rows;
        step
    }

    /// Whether what is in a cell of the lower view has gone with the page, if it can be told.
    fn goes(&self, row: usize, strip: usize) -> Option<bool> {
        let at = row as isize;
        let is = self.view.row(at)[strip];
        let was = self.last.row(at)[strip];
        let due = self.last.row((row + self.by) as isize)[strip];
        (is != self.view.row(at - 1)[strip] && (is == was) != (is == due)).then_some(is == due)
    }

    /// What two views ago was in the place of the page that a cell of the lower one has.
    fn earlier(&self, row: usize, strip: usize) -> Option<u64> {
        let (before, by) = self.before?;
        (row + by < before.height()).then(|| before.row((row + by) as isize)[strip])
    }

    /// In how many steps a cell has stood still over the page, when it was `stood` before this one.
    fn stood(&self, row: usize, strip: usize, stood: u8) -> u8 {
        let cell = |view: &Prints, row: usize| view.cells.get(row * view.strips + strip).copied();
        let is = cell(self.view, row);
        if is != cell(self.last, row) {
            return 0;
        }
        // What the page should have brought here, and what is where this should have gone.
        let due = cell(self.last, row + self.by);
        let gone = row
            .checked_sub(self.by)
            .and_then(|row| cell(self.view, row));
        let mut others = [due, gone].into_iter().flatten().peekable();
        let is_over = others.peek().is_some() && others.all(|other| Some(other) != is);
        stood.saturating_add(u8::from(is_over))
    }

    /// Which of the two views has something in a cell that is not the page: the lower one or not.
    /// `None` if they are the same there.
    fn lower_is_wrong(&self, row: usize, strip: usize) -> Option<bool> {
        let below = (row + self.by) as isize;
        let (upper, lower) = (
            self.last.row(below)[strip],
            self.view.row(row as isize)[strip],
        );
        if upper == lower {
            return None;
        }
        // Two of three are right, but something that has loaded is new.
        let has_loaded = row > 0
            && upper == self.last.row(below - 1)[strip]
            && lower != self.view.row(row as isize - 1)[strip];
        Some(!has_loaded && self.earlier(row, strip) == Some(upper))
    }

    /// The row of the lower view from which on it takes over from the other one, `from` or a later
    /// one. Both show the same around it. Beyond the rows that have moved there may be something
    /// over the page in one of them.
    pub(super) fn seam(&self, from: usize) -> usize {
        /// How many rows to each side of it are looked at.
        const AROUND: usize = 8;
        let common = self.view.height() - self.by;
        let middle = common / 2;
        // Up to each row: how many cells differ, and how bad it is to take that much from the upper
        // view, and from the lower one. The rows that the next view still has can be taken from
        // there, if it goes on like this.
        let mut sums = vec![[0; 3]; common + 1];
        for row in 0..common {
            let mut sum = sums[row];
            for strip in (0..self.view.strips).filter(|strip| self.moving[*strip]) {
                match self.lower_is_wrong(row, strip) {
                    None => continue,
                    Some(false) => sum[1] += 2,
                    Some(true) if row < self.by => sum[2] += 2,
                    Some(true) => sum[2] += u32::from(row < middle + self.by),
                }
                sum[0] += 1;
            }
            sums[row + 1] = sum;
        }
        let cost = |row: &usize| {
            let (row, all) = (*row, sums[common]);
            let around = sums[(row + AROUND).min(common)][0] - sums[row.saturating_sub(AROUND)][0];
            let wrong = sums[row][1] - sums[from][1] + all[2] - sums[row][2];
            (around * 4 + wrong, row.abs_diff(middle))
        };
        if self.rows.is_empty() {
            return middle.max(from);
        }
        let rows = from.max(self.rows.start)..=self.rows.end.max(from);
        rows.min_by_key(cost).unwrap_or(from)
    }
}
