//! Whole pixels: rectangles of them, and the pixels of a part of a picture.

use veil_core::{PhysicalRect, RectF};

use crate::blend::over;

/// A rectangle of whole pixels, which may reach outside of the picture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct Area {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl Area {
    pub const fn new(x0: i32, y0: i32, x1: i32, y1: i32) -> Self {
        Self { x0, y0, x1, y1 }
    }

    pub const fn sized(width: u32, height: u32) -> Self {
        Self::new(0, 0, width as i32, height as i32)
    }

    /// Every pixel that `rect` touches.
    pub fn around(rect: RectF) -> Self {
        Self::new(
            whole(rect.x.floor()),
            whole(rect.y.floor()),
            whole(rect.right().ceil()),
            whole(rect.bottom().ceil()),
        )
    }

    /// Every pixel that is inside of `rect` with all of itself.
    pub fn within(rect: RectF) -> Self {
        Self::new(
            whole(rect.x.ceil()),
            whole(rect.y.ceil()),
            whole(rect.right().floor()),
            whole(rect.bottom().floor()),
        )
    }

    pub const fn is_empty(self) -> bool {
        self.x1 <= self.x0 || self.y1 <= self.y0
    }

    pub const fn width(self) -> usize {
        if self.is_empty() {
            0
        } else {
            (self.x1 - self.x0) as usize
        }
    }

    pub const fn height(self) -> usize {
        if self.is_empty() {
            0
        } else {
            (self.y1 - self.y0) as usize
        }
    }

    /// What both have in common, which has no rows either when it has no pixels.
    pub fn and(self, other: Self) -> Self {
        let both = Self::new(
            self.x0.max(other.x0),
            self.y0.max(other.y0),
            self.x1.min(other.x1),
            self.y1.min(other.y1),
        );
        if both.is_empty() {
            Self::default()
        } else {
            both
        }
    }

    /// The smallest rectangle around both. An empty one takes no room.
    pub fn joined(self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        Self::new(
            self.x0.min(other.x0),
            self.y0.min(other.y0),
            self.x1.max(other.x1),
            self.y1.max(other.y1),
        )
    }

    pub fn grown(self, by: i32) -> Self {
        Self::new(self.x0 - by, self.y0 - by, self.x1 + by, self.y1 + by)
    }

    pub fn moved(self, x: i32, y: i32) -> Self {
        Self::new(self.x0 + x, self.y0 + y, self.x1 + x, self.y1 + y)
    }

    pub fn touches(self, other: Self) -> bool {
        !self.and(other).is_empty()
    }

    pub fn holds(self, other: Self) -> bool {
        other.is_empty() || self.and(other) == other
    }

    /// `self` cut along the lines of a grid of squares with sides of `side` pixels.
    pub fn cut(self, side: i32) -> impl Iterator<Item = Self> {
        let along = move |from: i32, to: i32| {
            let first = from.div_euclid(side) * side;
            (first..to.max(from)).step_by(side as usize)
        };
        along(self.y0, self.y1)
            .flat_map(move |y| along(self.x0, self.x1).map(move |x| (x, y)))
            .map(move |(x, y)| Self::new(x, y, x + side, y + side).and(self))
            .filter(|piece| !piece.is_empty())
    }

    /// What is left of `self` without `hole`, as up to four rectangles.
    pub fn without(self, hole: Self) -> impl Iterator<Item = Self> {
        let hole = self.and(hole);
        let parts = if hole.is_empty() {
            [self, Self::default(), Self::default(), Self::default()]
        } else {
            [
                Self::new(self.x0, self.y0, self.x1, hole.y0),
                Self::new(self.x0, hole.y0, hole.x0, hole.y1),
                Self::new(hole.x1, hole.y0, self.x1, hole.y1),
                Self::new(self.x0, hole.y1, self.x1, self.y1),
            ]
        };
        parts.into_iter().filter(|part| !part.is_empty())
    }

    /// `self` without any of `holes`, as rectangles that have no pixel in common.
    pub fn without_all(self, holes: &[Self]) -> Vec<Self> {
        let mut left: Vec<_> = Some(self)
            .filter(|area| !area.is_empty())
            .into_iter()
            .collect();
        for hole in holes {
            left = left.iter().flat_map(|part| part.without(*hole)).collect();
        }
        left
    }
}

impl From<Area> for PhysicalRect {
    fn from(area: Area) -> Self {
        let (width, height) = (area.width() as u32, area.height() as u32);
        Self::new(area.x0.max(0) as u32, area.y0.max(0) as u32, width, height)
    }
}

impl From<PhysicalRect> for Area {
    fn from(rect: PhysicalRect) -> Self {
        let at = |place: u32| place.min(FURTHEST as u32) as i32;
        Self::new(
            at(rect.x),
            at(rect.y),
            at(rect.x.saturating_add(rect.width)),
            at(rect.y.saturating_add(rect.height)),
        )
    }
}

/// Far outside of any picture, and near enough for sums of a few of them.
const FURTHEST: f32 = 16_777_216.0;

fn whole(place: f32) -> i32 {
    place.clamp(-FURTHEST, FURTHEST) as i32
}

/// The pixels of `area`, row after row, straight RGBA.
pub(crate) struct Canvas<'a> {
    pub area: Area,
    pixels: &'a mut [[u8; 4]],
}

impl<'a> Canvas<'a> {
    pub fn new(area: Area, pixels: &'a mut [[u8; 4]]) -> Self {
        debug_assert_eq!(pixels.len(), area.width() * area.height());
        Self { area, pixels }
    }

    /// Row `y` from `x0` to `x1`, which have to be inside.
    pub fn row(&self, y: i32, x0: i32, x1: i32) -> &[[u8; 4]] {
        &self.pixels[places(self.area, y, x0, x1)]
    }

    pub fn row_mut(&mut self, y: i32, x0: i32, x1: i32) -> &mut [[u8; 4]] {
        &mut self.pixels[places(self.area, y, x0, x1)]
    }

    pub fn fill(&mut self, area: Area, pixel: [u8; 4]) {
        let area = area.and(self.area);
        for y in area.y0..area.y1 {
            self.row_mut(y, area.x0, area.x1).fill(pixel);
        }
    }

    /// The picture that `area` shows.
    pub fn cut(&self, area: Area) -> Stamp {
        let area = area.and(self.area);
        let rows = (area.y0..area.y1).flat_map(|y| self.row(y, area.x0, area.x1));
        Stamp {
            area,
            pixels: rows.copied().collect(),
        }
    }

    /// Put `pixels`, which are those of `at`, over what is there: the part of them in `clip`, with
    /// a strength of `alpha` 255ths.
    pub fn put(&mut self, clip: Area, at: Area, pixels: &[[u8; 4]], alpha: u32) {
        let part = at.and(clip).and(self.area);
        for y in part.y0..part.y1 {
            let row = &pixels[places(at, y, part.x0, part.x1)];
            for (pixel, [r, g, b, a]) in self.row_mut(y, part.x0, part.x1).iter_mut().zip(row) {
                over(pixel, [*r, *g, *b], alpha * u32::from(*a));
            }
        }
    }
}

/// Where the pixels of row `y` from `x0` to `x1` are among those of `area`.
fn places(area: Area, y: i32, x0: i32, x1: i32) -> std::ops::Range<usize> {
    let row = (y - area.y0) as usize * area.width();
    row + (x0 - area.x0) as usize..row + (x1 - area.x0) as usize
}

/// A small picture with a place of its own.
pub(crate) struct Stamp {
    pub area: Area,
    pub pixels: Vec<[u8; 4]>,
}

impl Stamp {
    /// What `draw` leaves on a transparent canvas.
    pub fn draw(area: Area, draw: impl FnOnce(&mut Canvas<'_>)) -> Self {
        let mut pixels = vec![[0; 4]; area.width() * area.height()];
        draw(&mut Canvas::new(area, &mut pixels));
        Self { area, pixels }
    }

    /// The pixels of the part in `area` take the place of those on the canvas.
    pub fn replace(&self, canvas: &mut Canvas<'_>, area: Area) {
        let area = area.and(self.area).and(canvas.area);
        for y in area.y0..area.y1 {
            canvas
                .row_mut(y, area.x0, area.x1)
                .copy_from_slice(&self.pixels[places(self.area, y, area.x0, area.x1)]);
        }
    }
}
