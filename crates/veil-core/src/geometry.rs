//! Coordinate geometry, monitor scaling/transform math, resize handles,
//! window snap candidates, smart HUD placement, and shared vector geometry
//! (1:1 between Rune GPU preview and `veil-export` CPU rasterization).

use serde::{Deserialize, Serialize};

use crate::document::{Annotation, AspectPreset};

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

    pub fn contains(self, p: Pt) -> bool {
        p.x >= self.x && p.x <= self.right() && p.y >= self.y && p.y <= self.bottom()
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

    /// Translate by `(dx, dy)` while preserving width and height inside bounds.
    pub fn translated_clamped(self, dx: f32, dy: f32, max_w: f32, max_h: f32) -> Self {
        let w = self.w.min(max_w).max(0.0);
        let h = self.h.min(max_h).max(0.0);
        let x = (self.x + dx).clamp(0.0, (max_w - w).max(0.0));
        let y = (self.y + dy).clamp(0.0, (max_h - h).max(0.0));
        Self { x, y, w, h }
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
    /// Wayland global `wl_output` registry name (matches Rune `NativeDisplayId::Wayland`).
    pub wayland_name: u32,
    /// Output connector name (e.g. `DP-1`).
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
}

impl MonitorGeometry {
    pub fn logical_size(&self) -> (f32, f32) {
        (self.logical.width as f32, self.logical.height as f32)
    }

    pub fn scale_xy(&self) -> (f32, f32) {
        if self.logical.width == 0 || self.logical.height == 0 {
            return (1.0, 1.0);
        }
        (
            self.physical_width as f32 / self.logical.width as f32,
            self.physical_height as f32 / self.logical.height as f32,
        )
    }

    /// Convert a local logical rectangle (monitor-relative points) to exact
    /// physical pixels within `0..physical_width` x `0..physical_height`.
    pub fn logical_to_physical(&self, rect: RectF) -> PhysicalRect {
        if self.logical.width == 0 || self.logical.height == 0 {
            return PhysicalRect::default();
        }
        let sx = f64::from(self.physical_width) / f64::from(self.logical.width);
        let sy = f64::from(self.physical_height) / f64::from(self.logical.height);
        let x0 = (f64::from(rect.x) * sx).round().max(0.0) as u32;
        let y0 = (f64::from(rect.y) * sy).round().max(0.0) as u32;
        let x1 = (f64::from(rect.right()) * sx).round().max(0.0) as u32;
        let y1 = (f64::from(rect.bottom()) * sy).round().max(0.0) as u32;
        let x0 = x0.min(self.physical_width);
        let y0 = y0.min(self.physical_height);
        let x1 = x1.clamp(x0, self.physical_width);
        let y1 = y1.clamp(y0, self.physical_height);
        PhysicalRect {
            x: x0,
            y: y0,
            width: x1 - x0,
            height: y1 - y0,
        }
    }

    /// Convert a local logical point to the nearest physical pixel index.
    pub fn logical_point_to_physical(&self, p: Pt) -> (u32, u32) {
        if self.logical.width == 0
            || self.logical.height == 0
            || self.physical_width == 0
            || self.physical_height == 0
        {
            return (0, 0);
        }
        let sx = f64::from(self.physical_width) / f64::from(self.logical.width);
        let sy = f64::from(self.physical_height) / f64::from(self.logical.height);
        let px = (f64::from(p.x) * sx).floor().max(0.0) as u32;
        let py = (f64::from(p.y) * sy).floor().max(0.0) as u32;
        (
            px.min(self.physical_width - 1),
            py.min(self.physical_height - 1),
        )
    }

    /// Convert a floating-point logical point to physical pixel coordinates.
    pub fn logical_pt_to_physical_f32(&self, p: Pt) -> Pt {
        let (sx, sy) = self.scale_xy();
        Pt::new(p.x * sx, p.y * sy)
    }

    /// Convert a floating-point logical rect to physical pixel rect (f32).
    pub fn logical_rect_to_physical_f32(&self, r: RectF) -> RectF {
        let (sx, sy) = self.scale_xy();
        RectF::new(r.x * sx, r.y * sy, r.w * sx, r.h * sy)
    }

    /// Convert a physical pixel rectangle back into monitor-local logical points.
    pub fn physical_to_logical(&self, rect: PhysicalRect) -> RectF {
        if self.physical_width == 0 || self.physical_height == 0 {
            return RectF::default();
        }
        let sx = f64::from(self.logical.width) / f64::from(self.physical_width);
        let sy = f64::from(self.logical.height) / f64::from(self.physical_height);
        RectF {
            x: (f64::from(rect.x) * sx) as f32,
            y: (f64::from(rect.y) * sy) as f32,
            w: (f64::from(rect.width) * sx) as f32,
            h: (f64::from(rect.height) * sy) as f32,
        }
    }
}

/// Interactive handle on a selected crop region.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    NorthWest,
    North,
    NorthEast,
    East,
    SouthEast,
    South,
    SouthWest,
    West,
    Move,
}

impl Handle {
    /// All 8 perimeter resize handles in clockwise order starting at NW.
    pub const PERIMETER: [Handle; 8] = [
        Handle::NorthWest,
        Handle::North,
        Handle::NorthEast,
        Handle::East,
        Handle::SouthEast,
        Handle::South,
        Handle::SouthWest,
        Handle::West,
    ];

    /// Center point of a perimeter handle on `rect`.
    pub fn center(self, rect: RectF) -> Pt {
        let mid_x = rect.x + rect.w * 0.5;
        let mid_y = rect.y + rect.h * 0.5;
        match self {
            Handle::NorthWest => Pt::new(rect.x, rect.y),
            Handle::North => Pt::new(mid_x, rect.y),
            Handle::NorthEast => Pt::new(rect.right(), rect.y),
            Handle::East => Pt::new(rect.right(), mid_y),
            Handle::SouthEast => Pt::new(rect.right(), rect.bottom()),
            Handle::South => Pt::new(mid_x, rect.bottom()),
            Handle::SouthWest => Pt::new(rect.x, rect.bottom()),
            Handle::West => Pt::new(rect.x, mid_y),
            Handle::Move => Pt::new(mid_x, mid_y),
        }
    }
}

/// Hit-test a point against `rect`'s 8 handles (corners first, then edges, then
/// interior `Move`). `radius` is the hit tolerance in logical points.
pub fn hit_test_crop(rect: RectF, p: Pt, radius: f32) -> Option<Handle> {
    if rect.is_empty() {
        return None;
    }
    let corners = [
        Handle::NorthWest,
        Handle::NorthEast,
        Handle::SouthEast,
        Handle::SouthWest,
    ];
    for handle in corners {
        let c = handle.center(rect);
        if (p.x - c.x).abs() <= radius && (p.y - c.y).abs() <= radius {
            return Some(handle);
        }
    }
    if p.x >= rect.x + radius && p.x <= rect.right() - radius {
        if (p.y - rect.y).abs() <= radius {
            return Some(Handle::North);
        }
        if (p.y - rect.bottom()).abs() <= radius {
            return Some(Handle::South);
        }
    }
    if p.y >= rect.y + radius && p.y <= rect.bottom() - radius {
        if (p.x - rect.x).abs() <= radius {
            return Some(Handle::West);
        }
        if (p.x - rect.right()).abs() <= radius {
            return Some(Handle::East);
        }
    }
    if rect.contains(p) {
        return Some(Handle::Move);
    }
    None
}

/// Apply a drag delta `(dx, dy)` to an `origin` crop rectangle for `handle`,
/// normalizing flipped edges and clamping to `0..max_w` x `0..max_h`.
pub fn apply_handle_drag(
    origin: RectF,
    handle: Handle,
    dx: f32,
    dy: f32,
    max_w: f32,
    max_h: f32,
) -> RectF {
    if handle == Handle::Move {
        return origin.translated_clamped(dx, dy, max_w, max_h);
    }
    let mut x0 = origin.x;
    let mut y0 = origin.y;
    let mut x1 = origin.right();
    let mut y1 = origin.bottom();
    match handle {
        Handle::NorthWest => {
            x0 += dx;
            y0 += dy;
        }
        Handle::North => {
            y0 += dy;
        }
        Handle::NorthEast => {
            x1 += dx;
            y0 += dy;
        }
        Handle::East => {
            x1 += dx;
        }
        Handle::SouthEast => {
            x1 += dx;
            y1 += dy;
        }
        Handle::South => {
            y1 += dy;
        }
        Handle::SouthWest => {
            x0 += dx;
            y1 += dy;
        }
        Handle::West => {
            x0 += dx;
        }
        Handle::Move => unreachable!(),
    }
    let left = x0.min(x1).clamp(0.0, max_w);
    let right = x0.max(x1).clamp(0.0, max_w);
    let top = y0.min(y1).clamp(0.0, max_h);
    let bottom = y0.max(y1).clamp(0.0, max_h);
    RectF {
        x: left,
        y: top,
        w: (right - left).max(1.0).min(max_w - left),
        h: (bottom - top).max(1.0).min(max_h - top),
    }
}

/// Constrain vector `(from -> to)` to the nearest 45-degree angle (for Shift+Arrow).
pub fn constrain_angle_45(from: Pt, to: Pt) -> Pt {
    let dx = to.x - from.x;
    let dy = to.y - from.y;
    let len = (dx * dx + dy * dy).sqrt();
    if len < 1e-3 {
        return to;
    }
    let angle = dy.atan2(dx);
    let step = std::f32::consts::FRAC_PI_4;
    let snapped = (angle / step).round() * step;
    Pt::new(from.x + len * snapped.cos(), from.y + len * snapped.sin())
}

/// Constrain rectangle drag `(anchor -> to)` to a square (for Shift+Rect).
pub fn constrain_square(anchor: Pt, to: Pt) -> RectF {
    let dx = to.x - anchor.x;
    let dy = to.y - anchor.y;
    let side = dx.abs().max(dy.abs());
    let x1 = anchor.x + side * dx.signum();
    let y1 = anchor.y + side * dy.signum();
    RectF::from_points(anchor, Pt::new(x1, y1))
}

/// Constrain rectangle drag `(anchor -> to)` to a fixed aspect ratio when `aspect != Free`.
pub fn constrain_aspect(anchor: Pt, to: Pt, aspect: AspectPreset) -> RectF {
    let Some(ratio) = aspect.ratio() else {
        return RectF::from_points(anchor, to);
    };
    let dx = to.x - anchor.x;
    let dy = to.y - anchor.y;
    let sx = if dx < 0.0 { -1.0 } else { 1.0 };
    let sy = if dy < 0.0 { -1.0 } else { 1.0 };
    let abs_dx = dx.abs();
    let abs_dy = dy.abs();
    let (w, h) = if abs_dx >= abs_dy * ratio {
        (abs_dx, abs_dx / ratio)
    } else {
        (abs_dy * ratio, abs_dy)
    };
    RectF::from_points(anchor, Pt::new(anchor.x + w * sx, anchor.y + h * sy))
}

/// Exact axis-aligned Y-band sweep decomposition of the exterior veil around
/// 1..N selected `regions` inside `[0..vw] x [0..vh]`.
/// Produces non-overlapping quads with 100% uniform veil opacity (zero alpha double-blending).
pub fn compute_veil_quads(regions: &[RectF], vw: f32, vh: f32) -> Vec<RectF> {
    if vw <= 0.0 || vh <= 0.0 {
        return Vec::new();
    }
    let clipped: Vec<RectF> = regions
        .iter()
        .map(|r| r.clamped(vw, vh))
        .filter(|r| !r.is_empty())
        .collect();
    if clipped.is_empty() {
        return vec![RectF::new(0.0, 0.0, vw, vh)];
    }
    // Collect sorted unique Y boundaries.
    let mut ys = Vec::with_capacity(clipped.len() * 2 + 2);
    ys.push(0.0f32);
    ys.push(vh);
    for r in &clipped {
        ys.push(r.y);
        ys.push(r.bottom());
    }
    ys.sort_by(|a, b| a.total_cmp(b));
    ys.dedup_by(|a, b| (*a - *b).abs() < 0.5);

    let mut quads = Vec::with_capacity(clipped.len() * 4);
    let mut intervals: Vec<(f32, f32)> = Vec::with_capacity(clipped.len());
    for pair in ys.windows(2) {
        let y0 = pair[0];
        let y1 = pair[1];
        let h = y1 - y0;
        if h <= 0.25 {
            continue;
        }
        let mid_y = (y0 + y1) * 0.5;
        intervals.clear();
        for r in &clipped {
            if r.y <= mid_y && r.bottom() >= mid_y {
                intervals.push((r.x, r.right()));
            }
        }
        if intervals.is_empty() {
            quads.push(RectF::new(0.0, y0, vw, h));
            continue;
        }
        intervals.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut cursor_x = 0.0f32;
        for &(ix0, ix1) in &intervals {
            if ix0 > cursor_x + 0.25 {
                quads.push(RectF::new(cursor_x, y0, ix0 - cursor_x, h));
            }
            if ix1 > cursor_x {
                cursor_x = ix1;
            }
        }
        if vw > cursor_x + 0.25 {
            quads.push(RectF::new(cursor_x, y0, vw - cursor_x, h));
        }
    }
    quads
}

/// Exact arrow shaft end + triangular head `[tip, left_wing, right_wing]`,
/// shared 1:1 between Rune GPU preview (`canvas(Shape)`) and `veil-export`.
pub fn arrow_geometry(from: Pt, to: Pt, width: f32) -> Option<(Pt, [Pt; 3])> {
    let dx = to.x - from.x;
    let dy = to.y - from.y;
    let len = (dx * dx + dy * dy).sqrt();
    if len < 1.0 {
        return None;
    }
    let ux = dx / len;
    let uy = dy / len;
    let head = (width * 4.2).clamp(11.0, 34.0).min(len * 0.65);
    let wing = head * 0.56;
    let shaft_end = Pt::new(to.x - ux * (head * 0.72), to.y - uy * (head * 0.72));
    let base_x = to.x - ux * head;
    let base_y = to.y - uy * head;
    let left = Pt::new(base_x - uy * wing, base_y + ux * wing);
    let right = Pt::new(base_x + uy * wing, base_y - ux * wing);
    Some((shaft_end, [to, left, right]))
}

/// Perpendicular distance from `p` to line segment `a..b`.
pub fn point_to_segment_dist(p: Pt, a: Pt, b: Pt) -> f32 {
    let vx = b.x - a.x;
    let vy = b.y - a.y;
    let len2 = vx * vx + vy * vy;
    if len2 <= 1e-6 {
        return p.dist(a);
    }
    let t = (((p.x - a.x) * vx + (p.y - a.y) * vy) / len2).clamp(0.0, 1.0);
    let proj = Pt::new(a.x + t * vx, a.y + t * vy);
    p.dist(proj)
}

/// Ramer-Douglas-Peucker simplification followed by Catmull-Rom smoothing,
/// shared 1:1 between Rune live preview and `veil-export` CPU rasterization.
pub fn simplify_and_smooth(points: &[Pt], epsilon: f32) -> Vec<Pt> {
    if points.len() <= 2 {
        return points.to_vec();
    }
    let simplified = rdp(points, epsilon.max(0.5));
    if simplified.len() <= 2 {
        return simplified;
    }
    catmull_rom(&simplified, 4)
}

fn rdp(pts: &[Pt], epsilon: f32) -> Vec<Pt> {
    if pts.len() <= 2 {
        return pts.to_vec();
    }
    let first = pts[0];
    let last = pts[pts.len() - 1];
    let mut max_dist = 0.0f32;
    let mut split = 0usize;
    for (i, &p) in pts.iter().enumerate().skip(1).take(pts.len() - 2) {
        let d = point_to_segment_dist(p, first, last);
        if d > max_dist {
            max_dist = d;
            split = i;
        }
    }
    if max_dist > epsilon {
        let mut left = rdp(&pts[..=split], epsilon);
        let right = rdp(&pts[split..], epsilon);
        left.pop();
        left.extend(right);
        left
    } else {
        vec![first, last]
    }
}

fn catmull_rom(pts: &[Pt], subdivisions: usize) -> Vec<Pt> {
    let n = pts.len();
    let mut out = Vec::with_capacity((n - 1) * subdivisions + 1);
    for i in 0..n - 1 {
        let p0 = if i == 0 { pts[0] } else { pts[i - 1] };
        let p1 = pts[i];
        let p2 = pts[i + 1];
        let p3 = if i + 2 >= n { pts[n - 1] } else { pts[i + 2] };
        for s in 0..subdivisions {
            let t = s as f32 / subdivisions as f32;
            let t2 = t * t;
            let t3 = t2 * t;
            let x = 0.5
                * ((2.0 * p1.x)
                    + (-p0.x + p2.x) * t
                    + (2.0 * p0.x - 5.0 * p1.x + 4.0 * p2.x - p3.x) * t2
                    + (-p0.x + 3.0 * p1.x - 3.0 * p2.x + p3.x) * t3);
            let y = 0.5
                * ((2.0 * p1.y)
                    + (-p0.y + p2.y) * t
                    + (2.0 * p0.y - 5.0 * p1.y + 4.0 * p2.y - p3.y) * t2
                    + (-p0.y + 3.0 * p1.y - 3.0 * p2.y + p3.y) * t3);
            out.push(Pt::new(x, y));
        }
    }
    out.push(pts[n - 1]);
    out
}

/// Hit-test whether `pt` hits `ann` within `tolerance` points (for `V` Select tool).
pub fn hit_test_annotation(ann: &Annotation, pt: Pt, tolerance: f32) -> bool {
    match ann {
        Annotation::Arrow {
            from, to, width, ..
        } => point_to_segment_dist(pt, *from, *to) <= tolerance.max(*width * 1.5),
        Annotation::Rect {
            rect,
            width,
            filled,
            ..
        } => {
            if *filled {
                rect.contains(pt)
            } else {
                let tol = tolerance.max(*width);
                let outer = RectF::new(
                    rect.x - tol,
                    rect.y - tol,
                    rect.w + 2.0 * tol,
                    rect.h + 2.0 * tol,
                );
                let inner = RectF::new(
                    rect.x + tol,
                    rect.y + tol,
                    (rect.w - 2.0 * tol).max(0.0),
                    (rect.h - 2.0 * tol).max(0.0),
                );
                outer.contains(pt) && (inner.is_empty() || !inner.contains(pt))
            }
        }
        Annotation::Freehand { points, width, .. }
        | Annotation::Highlighter { points, width, .. } => {
            let tol = tolerance.max(*width * 0.75);
            if points.len() == 1 {
                return pt.dist(points[0]) <= tol;
            }
            points
                .windows(2)
                .any(|w| point_to_segment_dist(pt, w[0], w[1]) <= tol)
        }
        Annotation::Redact { rect, .. }
        | Annotation::Spotlight { rect }
        | Annotation::SmartErase { rect } => rect.contains(pt),
        Annotation::Text {
            pos, text, size, ..
        } => {
            let lines = text.lines().count().max(1) as f32;
            let max_cols = text.lines().map(|l| l.chars().count()).max().unwrap_or(1) as f32;
            let w = (max_cols * (*size * 0.62)).max(40.0) + 16.0;
            let h = lines * (*size * 1.35) + 10.0;
            RectF::new(pos.x - 6.0, pos.y - 4.0, w, h).contains(pt)
        }
        Annotation::Step { pos, radius, .. } => pt.dist(*pos) <= *radius + tolerance * 0.5,
    }
}

/// Translate an annotation in-place by `(dx, dy)`.
pub fn translate_annotation(ann: &mut Annotation, dx: f32, dy: f32) {
    match ann {
        Annotation::Arrow { from, to, .. } => {
            from.x += dx;
            from.y += dy;
            to.x += dx;
            to.y += dy;
        }
        Annotation::Rect { rect, .. }
        | Annotation::Redact { rect, .. }
        | Annotation::Spotlight { rect }
        | Annotation::SmartErase { rect } => {
            rect.x += dx;
            rect.y += dy;
        }
        Annotation::Freehand { points, .. } | Annotation::Highlighter { points, .. } => {
            for p in points {
                p.x += dx;
                p.y += dy;
            }
        }
        Annotation::Text { pos, .. } | Annotation::Step { pos, .. } => {
            pos.x += dx;
            pos.y += dy;
        }
    }
}

/// Scale an annotation from logical monitor space into physical capture pixels.
pub fn scale_annotation_to_physical(ann: &Annotation, monitor: &MonitorGeometry) -> Annotation {
    let (sx, sy) = monitor.scale_xy();
    let s = (sx + sy) * 0.5;
    match ann {
        Annotation::Arrow {
            from,
            to,
            color,
            width,
        } => Annotation::Arrow {
            from: monitor.logical_pt_to_physical_f32(*from),
            to: monitor.logical_pt_to_physical_f32(*to),
            color: *color,
            width: *width * s,
        },
        Annotation::Rect {
            rect,
            color,
            width,
            filled,
        } => Annotation::Rect {
            rect: monitor.logical_rect_to_physical_f32(*rect),
            color: *color,
            width: *width * s,
            filled: *filled,
        },
        Annotation::Freehand {
            points,
            color,
            width,
        } => Annotation::Freehand {
            points: points
                .iter()
                .map(|p| monitor.logical_pt_to_physical_f32(*p))
                .collect(),
            color: *color,
            width: *width * s,
        },
        Annotation::Highlighter {
            points,
            color,
            width,
        } => Annotation::Highlighter {
            points: points
                .iter()
                .map(|p| monitor.logical_pt_to_physical_f32(*p))
                .collect(),
            color: *color,
            width: *width * s,
        },
        Annotation::Redact { rect, kind } => Annotation::Redact {
            rect: monitor.logical_rect_to_physical_f32(*rect),
            kind: match *kind {
                crate::document::RedactKind::Pixelate { block_px } => {
                    crate::document::RedactKind::Pixelate {
                        block_px: ((block_px as f32) * s).round().max(2.0) as u32,
                    }
                }
                crate::document::RedactKind::Blur { radius } => crate::document::RedactKind::Blur {
                    radius: ((radius as f32) * s).round().max(1.0) as u32,
                },
            },
        },
        Annotation::Text {
            pos,
            text,
            color,
            size,
            bg,
        } => Annotation::Text {
            pos: monitor.logical_pt_to_physical_f32(*pos),
            text: text.clone(),
            color: *color,
            size: *size * s,
            bg: *bg,
        },
        Annotation::Step {
            pos,
            number,
            color,
            radius,
        } => Annotation::Step {
            pos: monitor.logical_pt_to_physical_f32(*pos),
            number: *number,
            color: *color,
            radius: *radius * s,
        },
        Annotation::Spotlight { rect } => Annotation::Spotlight {
            rect: monitor.logical_rect_to_physical_f32(*rect),
        },
        Annotation::SmartErase { rect } => Annotation::SmartErase {
            rect: monitor.logical_rect_to_physical_f32(*rect),
        },
    }
}

/// Placement of the contextual floating action bar relative to the crop.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ToolbarPlacement {
    Below,
    Above,
    InsideBottom,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ToolbarAnchor {
    pub x: f32,
    pub y: f32,
    pub placement: ToolbarPlacement,
}

/// Place a floating toolbar of `(bar_w, bar_h)` anchored to `crop` inside a
/// viewport `(view_w, view_h)`: prefers below, flips above if it would clip the
/// bottom edge, or tucks inside bottom-right if both outside edges are tight.
pub fn place_toolbar(
    crop: RectF,
    bar_w: f32,
    bar_h: f32,
    view_w: f32,
    view_h: f32,
) -> ToolbarAnchor {
    const GAP: f32 = 10.0;
    const EDGE: f32 = 10.0;

    let preferred_x = crop.right() - bar_w;
    let x = preferred_x.clamp(EDGE, (view_w - bar_w - EDGE).max(EDGE));

    if crop.bottom() + GAP + bar_h + EDGE <= view_h {
        ToolbarAnchor {
            x,
            y: crop.bottom() + GAP,
            placement: ToolbarPlacement::Below,
        }
    } else if crop.y - GAP - bar_h >= EDGE {
        ToolbarAnchor {
            x,
            y: crop.y - GAP - bar_h,
            placement: ToolbarPlacement::Above,
        }
    } else {
        let inside_x = (crop.right() - bar_w - GAP).clamp(EDGE, (view_w - bar_w - EDGE).max(EDGE));
        let inside_y =
            (crop.bottom() - bar_h - GAP).clamp(EDGE, (view_h - bar_h - EDGE).max(EDGE));
        ToolbarAnchor {
            x: inside_x,
            y: inside_y,
            placement: ToolbarPlacement::InsideBottom,
        }
    }
}

/// Placement of the `W x H` dimension badge near the top-left of `crop`.
pub fn place_dimension_badge(
    crop: RectF,
    badge_w: f32,
    badge_h: f32,
    view_w: f32,
    view_h: f32,
) -> Pt {
    const GAP: f32 = 8.0;
    const EDGE: f32 = 8.0;
    let x = crop.x.clamp(EDGE, (view_w - badge_w - EDGE).max(EDGE));
    let y = if crop.y - GAP - badge_h >= EDGE {
        crop.y - GAP - badge_h
    } else {
        (crop.y + GAP).clamp(EDGE, (view_h - badge_h - EDGE).max(EDGE))
    };
    Pt::new(x, y)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LoupeAnchor {
    pub x: f32,
    pub y: f32,
}

/// Place the 11x11 magnifying loupe near `cursor`, flipping horizontally or
/// vertically whenever it would cross the monitor edge.
pub fn place_loupe(
    cursor: Pt,
    loupe_w: f32,
    loupe_h: f32,
    view_w: f32,
    view_h: f32,
) -> LoupeAnchor {
    const OFFSET: f32 = 18.0;
    const EDGE: f32 = 10.0;
    let x = if cursor.x + OFFSET + loupe_w + EDGE <= view_w {
        cursor.x + OFFSET
    } else {
        (cursor.x - OFFSET - loupe_w).max(EDGE)
    };
    let y = if cursor.y + OFFSET + loupe_h + EDGE <= view_h {
        cursor.y + OFFSET
    } else {
        (cursor.y - OFFSET - loupe_h).max(EDGE)
    };
    LoupeAnchor { x, y }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pixel::Rgba8;

    fn monitor(logical_w: u32, logical_h: u32, phys_w: u32, phys_h: u32, scale: f64) -> MonitorGeometry {
        MonitorGeometry {
            wayland_name: 1,
            name: "DP-1".into(),
            logical: LogicalRect {
                x: 0,
                y: 0,
                width: logical_w,
                height: logical_h,
            },
            physical_width: phys_w,
            physical_height: phys_h,
            scale,
            transform: MonitorTransform::Normal,
            focused: true,
        }
    }

    #[test]
    fn logical_physical_conversion_handles_mixed_fractional_scales() {
        for (lw, lh, pw, ph, scale) in [
            (2560, 1440, 2560, 1440, 1.0),
            (2048, 1152, 2560, 1440, 1.25),
            (2560, 1440, 3840, 2160, 1.5),
            (1920, 1080, 3840, 2160, 2.0),
        ] {
            let m = monitor(lw, lh, pw, ph, scale);
            let full = m.logical_to_physical(RectF::new(0.0, 0.0, lw as f32, lh as f32));
            assert_eq!(full, PhysicalRect::new(0, 0, pw, ph));

            let half = m.logical_to_physical(RectF::new(100.0, 50.0, 200.0, 100.0));
            assert_eq!(half.x, (100.0 * scale).round() as u32);
            assert_eq!(half.y, (50.0 * scale).round() as u32);
            assert_eq!(half.width, (200.0 * scale).round() as u32);
            assert_eq!(half.height, (100.0 * scale).round() as u32);
        }
    }

    #[test]
    fn toolbar_flips_above_and_inside_when_crop_hits_edges() {
        let center = place_toolbar(RectF::new(300.0, 200.0, 400.0, 200.0), 260.0, 40.0, 1280.0, 720.0);
        assert_eq!(center.placement, ToolbarPlacement::Below);
        assert_eq!(center.y, 410.0);

        let bottom_flush = place_toolbar(RectF::new(300.0, 500.0, 400.0, 215.0), 260.0, 40.0, 1280.0, 720.0);
        assert_eq!(bottom_flush.placement, ToolbarPlacement::Above);
        assert_eq!(bottom_flush.y, 450.0);

        let full_screen = place_toolbar(RectF::new(0.0, 0.0, 1280.0, 720.0), 260.0, 40.0, 1280.0, 720.0);
        assert_eq!(full_screen.placement, ToolbarPlacement::InsideBottom);
        assert!(full_screen.y <= 720.0 - 40.0 - 10.0);
    }

    #[test]
    fn loupe_flips_away_from_right_and_bottom_edges() {
        let mid = place_loupe(Pt::new(100.0, 100.0), 156.0, 196.0, 1280.0, 720.0);
        assert_eq!(mid, LoupeAnchor { x: 118.0, y: 118.0 });

        let corner = place_loupe(Pt::new(1250.0, 700.0), 156.0, 196.0, 1280.0, 720.0);
        assert!(corner.x + 156.0 <= 1250.0);
        assert!(corner.y + 196.0 <= 700.0);
    }

    #[test]
    fn hit_test_and_handle_drag_work_for_corners_edges_and_move() {
        let r = RectF::new(100.0, 100.0, 200.0, 150.0);
        assert_eq!(hit_test_crop(r, Pt::new(100.0, 100.0), 8.0), Some(Handle::NorthWest));
        assert_eq!(hit_test_crop(r, Pt::new(300.0, 250.0), 8.0), Some(Handle::SouthEast));
        assert_eq!(hit_test_crop(r, Pt::new(200.0, 100.0), 8.0), Some(Handle::North));
        assert_eq!(hit_test_crop(r, Pt::new(200.0, 175.0), 8.0), Some(Handle::Move));
        assert_eq!(hit_test_crop(r, Pt::new(20.0, 20.0), 8.0), None);

        let moved = apply_handle_drag(r, Handle::Move, 1200.0, -500.0, 1280.0, 720.0);
        assert_eq!(moved, RectF::new(1080.0, 0.0, 200.0, 150.0));

        let resized = apply_handle_drag(r, Handle::SouthEast, -50.0, 25.0, 1280.0, 720.0);
        assert_eq!(resized, RectF::new(100.0, 100.0, 150.0, 175.0));
    }

    #[test]
    fn shared_arrow_smoothing_and_annotation_hit_test() {
        let (shaft_end, head) = arrow_geometry(Pt::new(0.0, 0.0), Pt::new(100.0, 0.0), 4.0).unwrap();
        assert!(shaft_end.x > 70.0 && shaft_end.x < 100.0);
        assert_eq!(head[0], Pt::new(100.0, 0.0));

        let snapped = constrain_angle_45(Pt::new(0.0, 0.0), Pt::new(100.0, 12.0));
        assert!(snapped.y.abs() < 1e-3);

        let raw = vec![
            Pt::new(0.0, 0.0),
            Pt::new(10.0, 0.2),
            Pt::new(20.0, 15.0),
            Pt::new(40.0, 5.0),
        ];
        let smooth = simplify_and_smooth(&raw, 1.5);
        assert!(smooth.len() >= 5);
        assert_eq!(smooth[0], raw[0]);
        assert_eq!(*smooth.last().unwrap(), raw[3]);

        let mut step = Annotation::Step {
            pos: Pt::new(50.0, 50.0),
            number: 1,
            color: Rgba8::rgb(229, 72, 77),
            radius: 14.0,
        };
        assert!(hit_test_annotation(&step, Pt::new(54.0, 52.0), 6.0));
        assert!(!hit_test_annotation(&step, Pt::new(100.0, 100.0), 6.0));
        translate_annotation(&mut step, 10.0, -5.0);
        assert!(hit_test_annotation(&step, Pt::new(60.0, 45.0), 6.0));
    }
}
