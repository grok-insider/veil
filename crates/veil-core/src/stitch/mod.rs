//! Puts views of something that scrolls together into one tall picture.
//!
//! Every view is compared with the lowest one before it. What is on both of them only once tells how
//! far it has moved, so rows that look alike do no harm. The two are joined at a row around which
//! they show the same. Whatever stands still over the page, or changes while the page moves, is
//! left out like that as far as it can be, and is whole where it cannot.

mod compare;
mod mixed;
mod prints;
mod rows;
mod sides;
mod step;
mod votes;

use crate::frame::CaptureFrame;
use mixed::alike;
use prints::Prints;
use rows::Rows;
use sides::Sides;
use step::{Step, is_over};
use votes::Votes;

/// What a view had to give to the picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scrolled {
    /// This many rows that were not there yet.
    Added(u32),
    /// Nothing but what is there already.
    Known,
    /// A part of the page that has nothing in common with the picture, so nobody knows what lies
    /// between them.
    Lost,
    /// More than the picture has room for. It stays as it was.
    Full,
}

/// Puts a picture together from views of one size.
pub struct ScrollingStitcher {
    /// The rows that are finished.
    rows: Rows,
    /// The lowest view so far, which has all that is below them.
    last: CaptureFrame,
    prints: Prints,
    /// The one before that, and the row of the picture that its first one is at.
    before: Option<(Prints, usize)>,
    /// In how many of the last steps each cell of the screen stayed as it was when the page should
    /// have changed it.
    stood: Vec<u8>,
    /// The row of the picture that the first one of `last` is at.
    top: usize,
    /// The prints of the whole picture as it would be now.
    known: Prints,
    /// From which row of the picture on each view has given its rows, and the row that its first one
    /// is at.
    views: Vec<(usize, usize)>,
    sides: Option<Sides>,
    /// How many times the page has moved by whole rows of pixels, as long as it always has.
    whole: Option<u32>,
}

impl ScrollingStitcher {
    /// With fewer rows than this there is too little to tell how far they have moved.
    pub const LOWEST_VIEW: u32 = 64;
    /// The most pixels a picture can have. They are a gigabyte.
    const MOST_PIXELS: usize = 1 << 28;

    pub fn new(first: CaptureFrame) -> Self {
        let prints = Prints::of(&first);
        Self {
            rows: Rows::new(first.width as usize * 4),
            known: prints.clone(),
            before: None,
            stood: vec![0; prints.cells.len()],
            prints,
            last: first,
            top: 0,
            views: vec![(0, 0)],
            sides: None,
            whole: Some(0),
        }
    }

    pub const fn width(&self) -> u32 {
        self.last.width
    }

    pub const fn height(&self) -> u32 {
        self.top as u32 + self.last.height
    }

    /// How many views it is made of.
    pub const fn frame_count(&self) -> usize {
        self.views.len()
    }

    pub fn push_frame(&mut self, view: CaptureFrame) -> Scrolled {
        if (view.width, view.height) != (self.last.width, self.last.height) {
            return Scrolled::Lost;
        }
        if view.rgba == self.last.rgba {
            return Scrolled::Known;
        }
        let prints = Prints::of(&view);
        let whole = self.place(&view, &prints);
        let mixed = || {
            // A page that has always gone by whole rows goes on like that.
            let may_be = self.whole.is_none_or(|times| times < 6);
            may_be.then(|| alike(&self.last, &view)).flatten()
        };
        let Some(by) = whole.or_else(mixed) else {
            return Scrolled::Lost;
        };
        if whole.is_none() {
            self.whole = None;
        } else if by != 0 {
            self.whole = self.whole.map(|times| times + 1);
        }
        let Ok(by) = usize::try_from(by) else {
            return Scrolled::Known;
        };
        if by == 0 && whole.is_none() {
            // Less than a row. The next one may be more from here on.
            return Scrolled::Known;
        }
        if by == 0 {
            // What has loaded or changed in the meantime is taken as it is now.
            let cells = self.prints.cells.iter().zip(&prints.cells);
            for (stood, (was, is)) in self.stood.iter_mut().zip(cells) {
                *stood *= u8::from(was == is);
            }
            self.known.go_on(self.rows.count, &prints, self.top);
            (self.last, self.prints) = (view, prints);
            return Scrolled::Known;
        }
        let height = self.top + by + view.height as usize;
        if height * view.width as usize > Self::MOST_PIXELS {
            return Scrolled::Full;
        }
        self.join(view, prints, by);
        Scrolled::Added(by as u32)
    }

    /// Go on with `view`, which is `by` rows below the last one.
    fn join(&mut self, view: CaptureFrame, prints: Prints, by: usize) {
        let before = self.before.as_ref();
        let before = before.map(|(before, top)| (before, self.top + by - top));
        let mut step = Step::between(&self.prints, &prints, by, before, &self.stood);
        let from = (self.rows.count - self.top).saturating_sub(by);
        let to = by + step.seam(from);
        let stood = std::mem::take(&mut step.stood);
        self.rows.push(&self.last, self.rows.count - self.top..to);
        let last = std::mem::replace(&mut self.last, view);
        if self.sides.is_none() {
            self.sides = Sides::on(&step, &last, self.top);
        }
        if let Some(sides) = &mut self.sides {
            sides.watch(&step, &last, &self.last);
        }
        self.stood = stood;
        self.before = Some((std::mem::replace(&mut self.prints, prints), self.top));
        self.top += by;
        self.known.go_on(self.rows.count, &self.prints, self.top);
        self.views.push((self.rows.count, self.top));
    }

    /// The finished picture.
    pub fn finish(self) -> CaptureFrame {
        if self.rows.count == 0 {
            return self.last;
        }
        let (width, height) = (self.width(), self.height());
        let mut rgba = self.rows.joined(&self.last, self.top);
        if let Some(sides) = self.sides {
            sides.clean(&mut rgba, &self.views);
        }
        CaptureFrame {
            width,
            height,
            rgba,
        }
    }

    /// How many rows further down the page `view` is than the last one.
    fn place(&self, view: &CaptureFrame, prints: &Prints) -> Option<isize> {
        let top = self.top as isize;
        // What stands still over the page would only vote for that.
        let free = self.free(prints);
        let near = Votes::count(self.known.from(self.top), &free);
        let rests = self.compare(top, view, prints);
        let rests =
            (rests.fits(near.at(0)) && !rests.has_moved()).then(|| (rests.weight(), 0, 0, true));
        let fits = |(by, votes): (isize, usize)| {
            let found = self.compare(top + by, view, prints);
            // Something small may have moved on a page that has not.
            let fits = found.fits(votes) && (rests.is_none() || found.is_page());
            let sure = found.is_sure(votes) && by.unsigned_abs() * 2 <= prints.height();
            fits.then(|| (found.weight(), by.abs(), by, sure))
        };
        let near = near.most().into_iter().filter(|(by, _)| *by != 0);
        let mut best = near.filter_map(fits).min();
        if best.is_none_or(|(.., sure)| !sure) && (best.is_some() || rests.is_none()) {
            // It may have gone back to a part that is there already. Rows that are all alike fit in
            // many places, and a few others among them may be there more than once, so the smallest
            // step that fits counts as well.
            let anywhere = Votes::count(&self.known.cells, &free).most().into_iter();
            let anywhere = anywhere.map(|(at, votes)| (at - top, votes));
            let anywhere = anywhere.filter(|(by, _)| *by != 0);
            let step = self.steps(prints).find_map(|by| fits((by, 0)));
            best = best
                .into_iter()
                .chain(anywhere.filter_map(fits))
                .chain(step)
                .min();
        }
        let best = best.into_iter().chain(rests).min();
        best.map(|(_, _, by, _)| by)
    }

    /// A row of the picture as it would be now.
    fn pixels(&self, row: isize) -> &[[u8; 4]] {
        let row = row as usize;
        if row < self.rows.count {
            self.rows.get(row)
        } else {
            row_of(&self.last, (row - self.top) as isize)
        }
    }

    /// The prints of a view with nothing where something is over the page.
    fn free(&self, view: &Prints) -> Prints {
        let mut free = view.clone();
        let cells = free.cells.iter_mut().zip(&self.prints.cells);
        for ((is, was), stood) in cells.zip(&self.stood) {
            if is_over(*stood) && is == was {
                *is = 0;
            }
        }
        free
    }

    /// The steps up to half a view, down or up, that go with much of what has changed, from the
    /// smallest.
    fn steps(&self, view: &Prints) -> impl Iterator<Item = isize> {
        let height = view.height();
        let column = |prints: &Prints, strip: usize| -> Vec<u64> {
            let rows = prints.cells.chunks_exact(prints.strips);
            rows.map(|row| row[strip]).collect()
        };
        let strips =
            (0..view.strips).map(|strip| [column(&self.prints, strip), column(view, strip)]);
        let changed: Vec<_> = strips.filter(|[before, now]| before != now).collect();
        let fits = move |by: &isize| {
            let (up, down) = ((-by).max(0) as usize, (*by).max(0) as usize);
            let fitting = changed.iter().filter(|[before, now]| {
                let pairs = before[down..].iter().zip(&now[up..]);
                let mut apart = pairs.filter(|(before, now)| before != now);
                apart.nth(height / 32).is_none()
            });
            fitting.count() * 3 >= changed.len()
        };
        (1..=height as isize / 2)
            .flat_map(|by| [by, -by])
            .filter(fits)
    }
}

fn row_of(view: &CaptureFrame, row: isize) -> &[[u8; 4]] {
    let width = view.width as usize;
    let start = row as usize * width;
    &view.rgba.as_chunks::<4>().0[start..start + width]
}
