//! Coordinate geometry, monitor scaling/transform math, resize handles,
//! window snap candidates, smart HUD placement, and shared vector geometry
//! (1:1 between Rune GPU preview and `veil-export` CPU rasterization).

use serde::{Deserialize, Serialize};

use crate::document::ImageTransform;

mod layer;
mod place;
mod region;
mod shapes;

pub use layer::*;
pub use place::*;
pub use region::*;
pub use shapes::*;

/// 2D point in logical display points (or physical pixels depending on space).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Pt {
    pub x: f32,
    pub y: f32,
}

impl Pt {
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    pub fn dist(self, other: Self) -> f32 {
        let dx = self.x - other.x;
        let dy = self.y - other.y;
        (dx * dx + dy * dy).sqrt()
    }
}

/// Floating-point rectangle in logical display points.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RectF {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl RectF {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn from_points(a: Pt, b: Pt) -> Self {
        let min_x = a.x.min(b.x);
        let min_y = a.y.min(b.y);
        let max_x = a.x.max(b.x);
        let max_y = a.y.max(b.y);
        Self {
            x: min_x,
            y: min_y,
            w: max_x - min_x,
            h: max_y - min_y,
        }
    }

    pub fn right(self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(self) -> f32 {
        self.y + self.h
    }

    pub fn is_empty(self) -> bool {
        self.w <= 0.0 || self.h <= 0.0
    }

    pub fn center(self) -> Pt {
        Pt::new(self.x + self.w * 0.5, self.y + self.h * 0.5)
    }

    pub fn contains(self, p: Pt) -> bool {
        p.x >= self.x && p.x <= self.right() && p.y >= self.y && p.y <= self.bottom()
    }

    pub fn contains_rect(self, other: Self) -> bool {
        other.x >= self.x
            && other.y >= self.y
            && other.right() <= self.right()
            && other.bottom() <= self.bottom()
    }

    /// As much larger on every side.
    pub fn grown(self, by: f32) -> Self {
        Self::new(
            self.x - by,
            self.y - by,
            self.w + by * 2.0,
            self.h + by * 2.0,
        )
    }

    /// What two rectangles have in common, which can be nothing.
    pub fn intersection(self, other: Self) -> Self {
        let (x, y) = (self.x.max(other.x), self.y.max(other.y));
        Self {
            x,
            y,
            w: (self.right().min(other.right()) - x).max(0.0),
            h: (self.bottom().min(other.bottom()) - y).max(0.0),
        }
    }

    /// Whether two rectangles have a point in common, also when one of them is only a line.
    pub fn meets(self, other: Self) -> bool {
        self.x <= other.right()
            && self.right() >= other.x
            && self.y <= other.bottom()
            && self.bottom() >= other.y
    }

    /// The point of the rectangle that is nearest to `p`.
    pub fn nearest(self, p: Pt) -> Pt {
        Pt::new(
            p.x.max(self.x).min(self.right()),
            p.y.max(self.y).min(self.bottom()),
        )
    }

    /// Moved as little as it takes to be inside `bounds`. What is too large for them starts where
    /// they start.
    pub fn moved_inside(self, bounds: Self) -> Self {
        Self {
            x: self.x.min(bounds.right() - self.w).max(bounds.x),
            y: self.y.min(bounds.bottom() - self.h).max(bounds.y),
            ..self
        }
    }

    /// Clamp rectangle into `[0, max_w] x [0, max_h]`.
    pub fn clamped(self, max_w: f32, max_h: f32) -> Self {
        let x0 = self.x.clamp(0.0, max_w);
        let y0 = self.y.clamp(0.0, max_h);
        let x1 = self.right().clamp(x0, max_w);
        let y1 = self.bottom().clamp(y0, max_h);
        Self {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        }
    }
}

/// Integer rectangle in global desktop logical points.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogicalRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl From<PhysicalRect> for RectF {
    fn from(rect: PhysicalRect) -> Self {
        Self {
            x: rect.x as f32,
            y: rect.y as f32,
            w: rect.width as f32,
            h: rect.height as f32,
        }
    }
}

/// Integer rectangle in physical capture pixels (always `>= 0`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhysicalRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl PhysicalRect {
    pub const fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn clamped_to(self, max_w: u32, max_h: u32) -> Self {
        let x = self.x.min(max_w);
        let y = self.y.min(max_h);
        let width = self.width.min(max_w.saturating_sub(x));
        let height = self.height.min(max_h.saturating_sub(y));
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn is_empty(self) -> bool {
        self.width == 0 || self.height == 0
    }
}

/// A way from one flat space to another that keeps right angles: quarter turns, mirroring, scaling
/// and moving.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Affine {
    xx: f64,
    xy: f64,
    x: f64,
    yx: f64,
    yy: f64,
    y: f64,
    /// What sizes without a direction are multiplied by, such as the width of a line.
    size: f64,
}

impl Affine {
    /// `sx` times as wide and `sy` times as high, with the origin at `(x, y)`.
    pub fn scaling(sx: f64, sy: f64, x: f64, y: f64) -> Self {
        Self {
            xx: sx,
            xy: 0.0,
            x,
            yx: 0.0,
            yy: sy,
            y,
            size: (sx + sy) * 0.5,
        }
    }

    pub fn moving(x: f64, y: f64) -> Self {
        Self::scaling(1.0, 1.0, x, y)
    }

    /// From a picture of `width` by `height` to the same picture turned.
    pub fn turning(turn: ImageTransform, width: u32, height: u32) -> Self {
        let (w, h) = (f64::from(width), f64::from(height));
        let (xx, xy, x, yx, yy, y) = match turn.quarter_turns % 4 {
            0 => (1.0, 0.0, 0.0, 0.0, 1.0, 0.0),
            1 => (0.0, -1.0, h, 1.0, 0.0, 0.0),
            2 => (-1.0, 0.0, w, 0.0, -1.0, h),
            _ => (0.0, 1.0, 0.0, -1.0, 0.0, w),
        };
        // It is mirrored before it is turned.
        if turn.flip_h {
            Self {
                xx: -xx,
                xy,
                x: x + xx * w,
                yx: -yx,
                yy,
                y: y + yx * w,
                size: 1.0,
            }
        } else {
            Self {
                xx,
                xy,
                x,
                yx,
                yy,
                y,
                size: 1.0,
            }
        }
    }

    /// This way, and then the next one.
    pub fn then(self, next: Self) -> Self {
        Self {
            xx: next.xx * self.xx + next.xy * self.yx,
            xy: next.xx * self.xy + next.xy * self.yy,
            x: next.xx * self.x + next.xy * self.y + next.x,
            yx: next.yx * self.xx + next.yy * self.yx,
            yy: next.yx * self.xy + next.yy * self.yy,
            y: next.yx * self.x + next.yy * self.y + next.y,
            size: self.size * next.size,
        }
    }

    /// The way back. Nothing here is ever flat, so there is one.
    pub fn back(self) -> Self {
        let det = self.xx * self.yy - self.xy * self.yx;
        let (xx, xy) = (self.yy / det, -self.xy / det);
        let (yx, yy) = (-self.yx / det, self.xx / det);
        Self {
            xx,
            xy,
            x: -(xx * self.x + xy * self.y),
            yx,
            yy,
            y: -(yx * self.x + yy * self.y),
            size: 1.0 / self.size,
        }
    }

    /// Whether what was upright no longer is.
    fn turns(&self) -> bool {
        self.xy != 0.0 || self.xx < 0.0 || self.yy < 0.0
    }

    pub fn point(&self, p: Pt) -> Pt {
        let (x, y) = (f64::from(p.x), f64::from(p.y));
        Pt::new(
            (self.xx * x + self.xy * y + self.x) as f32,
            (self.yx * x + self.yy * y + self.y) as f32,
        )
    }

    pub fn rect(&self, r: RectF) -> RectF {
        RectF::from_points(
            self.point(Pt::new(r.x, r.y)),
            self.point(Pt::new(r.right(), r.bottom())),
        )
    }

    pub fn size(&self, size: f32) -> f32 {
        (f64::from(size) * self.size) as f32
    }
}

/// Output transform matching `wl_output::Transform`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum MonitorTransform {
    #[default]
    Normal,
    Rotate90,
    Rotate180,
    Rotate270,
    Flipped,
    Flipped90,
    Flipped180,
    Flipped270,
}

impl MonitorTransform {
    pub fn from_wl_value(raw: u32) -> Self {
        match raw {
            1 => Self::Rotate90,
            2 => Self::Rotate180,
            3 => Self::Rotate270,
            4 => Self::Flipped,
            5 => Self::Flipped90,
            6 => Self::Flipped180,
            7 => Self::Flipped270,
            _ => Self::Normal,
        }
    }

    pub fn swaps_axes(self) -> bool {
        matches!(
            self,
            Self::Rotate90 | Self::Rotate270 | Self::Flipped90 | Self::Flipped270
        )
    }
}

/// A mapped window on this monitor (in monitor-local logical points) for hover snap.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowCandidate {
    pub address: String,
    pub class: String,
    pub title: String,
    pub rect: RectF,
}

/// Geometry of one captured monitor, linking its logical layout to its physical
/// RGBA buffer dimensions.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MonitorGeometry {
    /// Native display identifier (`wl_output` global name on Wayland, `HMONITOR` on Windows).
    pub display_id: i64,
    /// Output connector/device name (e.g. `DP-1` on Wayland, `DISPLAY1` on Windows).
    pub name: String,
    /// Global logical position and size in desktop points.
    pub logical: LogicalRect,
    /// Physical upright pixel dimensions of the captured `CaptureFrame`.
    pub physical_width: u32,
    pub physical_height: u32,
    /// Fractional or integer scale factor (`physical / logical`).
    pub scale: f64,
    /// Output transform already applied when unpacking into upright RGBA.
    pub transform: MonitorTransform,
    /// Whether this monitor currently has keyboard/pointer focus.
    pub focused: bool,
    /// The part of the monitor the picture covers, in points from its top left corner, when that
    /// is not all of it: an image opened to be annotated is in the middle.
    #[serde(default)]
    pub picture: Option<RectF>,
}

/// How many pixels a point is on a monitor of that many `pixels` and `points`, across and down.
/// `None` when it has no size.
///
/// Its size in points is a whole number: when the scale does not divide the pixels, the compositor
/// leaves out what is over, and one divided by the other is not the scale. That is then a multiple
/// of 1/120, as in Wayland, or `said`, what the system calls it.
pub fn pixels_per_point(pixels: (u32, u32), points: (u32, u32), said: f64) -> Option<(f64, f64)> {
    let [w, h, across, down] = [pixels.0, pixels.1, points.0, points.1].map(f64::from);
    if w * h * across * down == 0.0 {
        return None;
    }
    let raw = (w / across, h / down);
    let longer = if across >= down { raw.0 } else { raw.1 };
    let fits = |scale: &f64| (w / scale - across).abs() < 1.0 && (h / scale - down).abs() < 1.0;
    let scale = [(longer * 120.0).round() / 120.0, said]
        .into_iter()
        .find(fits);
    Some(scale.map_or(raw, |scale| (scale, scale)))
}

/// Less of a pixel than anybody can point at. The corner of a pixel can be as far beside it after
/// it was told in points.
const A_BIT: f64 = 0.01;

impl MonitorGeometry {
    pub fn logical_size(&self) -> (f32, f32) {
        (self.logical.width as f32, self.logical.height as f32)
    }

    /// The same with the scale that its sizes in pixels and in points tell, for one that was said
    /// with a few digits only.
    pub fn with_exact_scale(mut self) -> Self {
        if let Some((sx, sy)) = self.density()
            && sx == sy
        {
            self.scale = sx;
        }
        self
    }

    /// Where the picture is on the monitor, in points from its top left corner. A frozen monitor
    /// can go on for a part of a point beyond its size in points, which is a whole number.
    pub fn picture_rect(&self) -> RectF {
        self.picture.unwrap_or_else(|| {
            let (w, h) = self.logical_size();
            let size = self.density().map_or((w, h), |(sx, sy)| {
                (
                    (f64::from(self.physical_width) / sx) as f32,
                    (f64::from(self.physical_height) / sy) as f32,
                )
            });
            RectF::new(0.0, 0.0, size.0, size.1)
        })
    }

    /// The pixels of the picture to a point, across and down. `None` when it has no size.
    fn density(&self) -> Option<(f64, f64)> {
        let pixels = (self.physical_width, self.physical_height);
        let Some(picture) = self.picture else {
            let points = (self.logical.width, self.logical.height);
            return pixels_per_point(pixels, points, self.scale);
        };
        (picture.w > 0.0 && picture.h > 0.0).then(|| {
            (
                f64::from(pixels.0) / f64::from(picture.w),
                f64::from(pixels.1) / f64::from(picture.h),
            )
        })
    }

    /// Where the picture begins.
    fn origin(&self) -> (f64, f64) {
        self.picture
            .map_or((0.0, 0.0), |at| (f64::from(at.x), f64::from(at.y)))
    }

    /// The place on the picture that is nearest to a pointer at `p`. On the last pixel of the
    /// monitor that is the edge of the picture when it ends there: no pointer gets any further.
    pub fn pointed_at(&self, p: Pt) -> Pt {
        let picture = self.picture_rect();
        let scale = self.scale.max(0.1);
        let axis = |at: f32, points: f32, from: f32, to: f32| {
            let last = points.min(to);
            // Where the last pixel begins that a pointer can get to.
            let pixel = ((f64::from(last) * scale - A_BIT).floor() - A_BIT) / scale;
            if (to - points).abs() < 1.0 && f64::from(at) >= pixel {
                to
            } else {
                at.max(from).min(last)
            }
        };
        let (w, h) = self.logical_size();
        Pt::new(
            axis(p.x, w, picture.x.max(0.0), picture.right()),
            axis(p.y, h, picture.y.max(0.0), picture.bottom()),
        )
    }

    /// How much larger the picture is than what it shows. An image that was opened is as large as
    /// it is meant to be, whatever screen it is on.
    pub fn source_scale(&self) -> f32 {
        if self.picture.is_some() {
            1.0
        } else {
            self.scale.max(1.0) as f32
        }
    }

    pub fn scale_xy(&self) -> (f32, f32) {
        self.density()
            .map_or((1.0, 1.0), |(sx, sy)| (sx as f32, sy as f32))
    }

    /// Convert a local logical rectangle (monitor-relative points) to exact
    /// physical pixels within `0..physical_width` x `0..physical_height`.
    pub fn logical_to_physical(&self, rect: RectF) -> PhysicalRect {
        let Some((sx, sy)) = self.density() else {
            return PhysicalRect::default();
        };
        let (left, top) = self.origin();
        let pixel = |at: f32, from: f64, scale: f64, most: u32| {
            let at = (f64::from(at) - from) * scale;
            (at.round().max(0.0) as u32).min(most)
        };
        let x0 = pixel(rect.x, left, sx, self.physical_width);
        let y0 = pixel(rect.y, top, sy, self.physical_height);
        let x1 = pixel(rect.right(), left, sx, self.physical_width);
        let y1 = pixel(rect.bottom(), top, sy, self.physical_height);
        PhysicalRect {
            x: x0,
            y: y0,
            width: x1.saturating_sub(x0),
            height: y1.saturating_sub(y0),
        }
    }

    /// The pixel of the picture that a local logical point is on, or the nearest one.
    pub fn logical_point_to_physical(&self, p: Pt) -> (u32, u32) {
        let Some((sx, sy)) = self.density() else {
            return (0, 0);
        };
        let (left, top) = self.origin();
        let pixel = |at: f32, from: f64, scale: f64, count: u32| {
            let at = (f64::from(at) - from) * scale + A_BIT;
            (at.floor().max(0.0) as u32).min(count.saturating_sub(1))
        };
        (
            pixel(p.x, left, sx, self.physical_width),
            pixel(p.y, top, sy, self.physical_height),
        )
    }

    /// The way from points on the monitor to pixels of the picture.
    pub fn to_pixels(&self) -> Affine {
        let Some((sx, sy)) = self.density() else {
            return Affine::moving(0.0, 0.0);
        };
        let (left, top) = self.origin();
        Affine::scaling(sx, sy, -left * sx, -top * sy)
    }

    /// Convert a physical pixel rectangle back into monitor-local logical points.
    pub fn physical_to_logical(&self, rect: PhysicalRect) -> RectF {
        self.physical_f32_to_logical(rect.into())
    }

    /// Convert a rectangle in physical pixels, whole or not, into monitor-local logical points.
    pub fn physical_f32_to_logical(&self, rect: RectF) -> RectF {
        let Some((sx, sy)) = self.density().filter(|(sx, sy)| sx * sy > 0.0) else {
            return RectF::default();
        };
        let (left, top) = self.origin();
        RectF {
            x: (f64::from(rect.x) / sx + left) as f32,
            y: (f64::from(rect.y) / sy + top) as f32,
            w: (f64::from(rect.w) / sx) as f32,
            h: (f64::from(rect.h) / sy) as f32,
        }
    }
}

#[cfg(test)]
mod tests;
