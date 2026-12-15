//! Coordinate geometry, monitor scaling/transform math, resize handles,
//! window snap candidates, smart HUD placement, and shared vector geometry
//! (1:1 between Rune GPU preview and `veil-export` CPU rasterization).

use serde::{Deserialize, Serialize};

use crate::document::{
    Annotation, AspectPreset, FillStyle, ImageTransform, RedactKind, ShapeKind, TextBg, TransformOp,
};
use crate::pixel::apply_image_transform;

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
    /// Native display identifier (`wl_output` global name on Wayland, `HMONITOR` on Windows).
    pub display_id: i64,
    /// Output connector/device name (e.g. `DP-1` on Wayland, `\\.\DISPLAY1` on Windows).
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

/// Double-headed arrow geometry `(shaft_start, shaft_end, start_head, end_head)`
/// shared 1:1 between Rune GPU preview and `veil-export`.
pub fn double_arrow_geometry(
    from: Pt,
    to: Pt,
    width: f32,
) -> Option<(Pt, Pt, [Pt; 3], [Pt; 3])> {
    let dx = to.x - from.x;
    let dy = to.y - from.y;
    let len = (dx * dx + dy * dy).sqrt();
    if len < 2.0 {
        return None;
    }
    let ux = dx / len;
    let uy = dy / len;
    let head = (width * 4.2).clamp(11.0, 34.0).min(len * 0.38);
    let wing = head * 0.56;
    let shaft_start = Pt::new(from.x + ux * (head * 0.72), from.y + uy * (head * 0.72));
    let shaft_end = Pt::new(to.x - ux * (head * 0.72), to.y - uy * (head * 0.72));

    let s_base_x = from.x + ux * head;
    let s_base_y = from.y + uy * head;
    let start_head = [
        from,
        Pt::new(s_base_x + uy * wing, s_base_y - ux * wing),
        Pt::new(s_base_x - uy * wing, s_base_y + ux * wing),
    ];

    let e_base_x = to.x - ux * head;
    let e_base_y = to.y - uy * head;
    let end_head = [
        to,
        Pt::new(e_base_x - uy * wing, e_base_y + ux * wing),
        Pt::new(e_base_x + uy * wing, e_base_y - ux * wing),
    ];
    Some((shaft_start, shaft_end, start_head, end_head))
}

/// Polygon vertices for a rectangle with clamped corner radius `radius`.
pub fn rounded_rect_polygon(rect: RectF, radius: f32) -> Vec<Pt> {
    if rect.w < 1.0 || rect.h < 1.0 {
        return Vec::new();
    }
    let r = radius.max(0.0).min(rect.w * 0.5).min(rect.h * 0.5);
    if r <= 0.5 {
        return vec![
            Pt::new(rect.x, rect.y),
            Pt::new(rect.right(), rect.y),
            Pt::new(rect.right(), rect.bottom()),
            Pt::new(rect.x, rect.bottom()),
        ];
    }
    const ARC_STEPS: usize = 6;
    let mut pts = Vec::with_capacity((ARC_STEPS + 1) * 4);
    let corners = [
        (Pt::new(rect.right() - r, rect.y + r), -std::f32::consts::FRAC_PI_2, 0.0),
        (Pt::new(rect.right() - r, rect.bottom() - r), 0.0, std::f32::consts::FRAC_PI_2),
        (Pt::new(rect.x + r, rect.bottom() - r), std::f32::consts::FRAC_PI_2, std::f32::consts::PI),
        (Pt::new(rect.x + r, rect.y + r), std::f32::consts::PI, std::f32::consts::PI * 1.5),
    ];
    for (center, a0, a1) in corners {
        for s in 0..=ARC_STEPS {
            let a = a0 + (a1 - a0) * (s as f32 / ARC_STEPS as f32);
            let (sa, ca) = a.sin_cos();
            pts.push(Pt::new(center.x + r * ca, center.y + r * sa));
        }
    }
    pts
}

/// Polygon vertices approximating an axis-aligned ellipse inside `rect`.
pub fn ellipse_polygon(rect: RectF, segments: usize) -> Vec<Pt> {
    if rect.w < 1.0 || rect.h < 1.0 {
        return Vec::new();
    }
    let segs = segments.max(12);
    let cx = rect.x + rect.w * 0.5;
    let cy = rect.y + rect.h * 0.5;
    let rx = rect.w * 0.5;
    let ry = rect.h * 0.5;
    let mut pts = Vec::with_capacity(segs);
    for i in 0..segs {
        let theta = (i as f32 / segs as f32) * std::f32::consts::TAU;
        let (s, c) = theta.sin_cos();
        pts.push(Pt::new(cx + rx * c, cy + ry * s));
    }
    pts
}

/// Subdivide a polyline into discrete `(start, end)` dash segments of length `dash` separated by `gap`.
pub fn dash_polyline(points: &[Pt], closed: bool, dash: f32, gap: f32) -> Vec<(Pt, Pt)> {
    if points.len() < 2 {
        return Vec::new();
    }
    let dash = dash.max(2.0);
    let gap = gap.max(2.0);
    let period = dash + gap;
    let mut out = Vec::new();
    let edge_count = if closed { points.len() } else { points.len() - 1 };
    let mut phase = 0.0f32;
    for i in 0..edge_count {
        let a = points[i];
        let b = points[(i + 1) % points.len()];
        let seg_len = a.dist(b);
        if seg_len < 1e-3 {
            continue;
        }
        let ux = (b.x - a.x) / seg_len;
        let uy = (b.y - a.y) / seg_len;
        let mut t = 0.0f32;
        while t < seg_len {
            let mod_p = phase % period;
            if mod_p < dash {
                let rem_dash = dash - mod_p;
                let step = rem_dash.min(seg_len - t);
                let p0 = Pt::new(a.x + ux * t, a.y + uy * t);
                let p1 = Pt::new(a.x + ux * (t + step), a.y + uy * (t + step));
                if p0.dist(p1) >= 0.5 {
                    out.push((p0, p1));
                }
                t += step;
                phase += step;
            } else {
                let rem_gap = period - mod_p;
                let step = rem_gap.min(seg_len - t);
                t += step;
                phase += step;
            }
        }
    }
    out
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

/// Parameters for the causal `perfect-freehand`-style stroke outline engine
/// (inspired by Excalidraw / `perfect-freehand`), shared 1:1 between Rune GPU preview
/// (`FillRule::NonZero`) and `veil-export` CPU rasterization (`FillRule::Winding`).
#[derive(Clone, Copy, Debug)]
pub struct StrokeOptions {
    /// Base stroke diameter in points/pixels.
    pub size: f32,
    /// Velocity-based width modulation (`0.0` = uniform marker, `0.35..0.5` = organic pen nib).
    pub thinning: f32,
    /// Contour smoothing threshold (`0.0..1.0`).
    pub smoothing: f32,
    /// Causal input streamline factor (`0.0..1.0`; higher = smoother live tracking).
    pub streamline: f32,
    /// Optional entry taper length (`0.0` = full rounded/marker cap).
    pub start_taper: f32,
    /// Optional exit taper length (`0.0` = full rounded/marker cap).
    pub end_taper: f32,
    /// Whether the stroke is finished (snaps the tail to the exact release point).
    pub last: bool,
}

#[derive(Clone, Copy, Debug)]
struct StrokePoint {
    pt: Pt,
    vec: Pt,
    running_len: f32,
    pressure: f32,
}

#[inline]
fn lerp_pt(a: Pt, b: Pt, t: f32) -> Pt {
    Pt::new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t)
}

#[inline]
fn dot_pt(a: Pt, b: Pt) -> f32 {
    a.x * b.x + a.y * b.y
}

#[inline]
fn rot_around(p: Pt, center: Pt, angle: f32) -> Pt {
    let (s, c) = angle.sin_cos();
    let dx = p.x - center.x;
    let dy = p.y - center.y;
    Pt::new(center.x + dx * c - dy * s, center.y + dx * s + dy * c)
}

fn circle_polygon(center: Pt, radius: f32, segments: usize) -> Vec<Pt> {
    let r = radius.max(0.5);
    let mut out = Vec::with_capacity(segments);
    for i in 0..segments {
        let theta = (i as f32 / segments as f32) * std::f32::consts::TAU;
        let (s, c) = theta.sin_cos();
        out.push(Pt::new(center.x + r * c, center.y + r * s));
    }
    out
}

/// Stage 1 (`perfect-freehand` `getStrokePoints`): causal streamline filtering +
/// velocity-simulated pressure. Each output point depends ONLY on earlier points so
/// already-drawn segments never jump or readjust while drawing.
fn build_stroke_points(points: &[Pt], opts: StrokeOptions) -> Vec<StrokePoint> {
    if points.is_empty() {
        return Vec::new();
    }
    let size = opts.size.max(1.0);
    let t = 0.15 + (1.0 - opts.streamline.clamp(0.0, 0.99)) * 0.85;

    let mut clean: Vec<Pt> = Vec::with_capacity(points.len() + 1);
    clean.push(points[0]);
    for &p in &points[1..] {
        if let Some(&prev) = clean.last()
            && prev.dist(p) >= 0.05
        {
            clean.push(p);
        }
    }
    if clean.len() == 1 {
        return vec![StrokePoint {
            pt: clean[0],
            vec: Pt::new(1.0, 0.0),
            running_len: 0.0,
            pressure: 0.5,
        }];
    }

    // If only 2 points (e.g. Shift-constrained straight line or fast flick), insert intermediate
    // points along the segment so taper and outline caps have smooth geometry.
    let mut src = clean;
    if src.len() == 2 {
        let a = src[0];
        let b = src[1];
        let d = a.dist(b);
        let steps = (d / (size * 0.5).max(4.0)).ceil().clamp(2.0, 32.0) as usize;
        src = (0..=steps)
            .map(|i| lerp_pt(a, b, i as f32 / steps as f32))
            .collect();
    }

    let mut out = Vec::with_capacity(src.len());
    out.push(StrokePoint {
        pt: src[0],
        vec: Pt::new(1.0, 0.0),
        running_len: 0.0,
        pressure: 0.5,
    });

    let last_idx = src.len() - 1;
    let mut running_len = 0.0f32;
    let mut prev_pressure = 0.5f32;

    for (i, &raw) in src.iter().enumerate().skip(1) {
        let is_last = i == last_idx;
        let prev = out[out.len() - 1].pt;
        let pt = if opts.last && is_last {
            raw
        } else {
            lerp_pt(prev, raw, t)
        };
        let dx = prev.x - pt.x;
        let dy = prev.y - pt.y;
        let dist = (dx * dx + dy * dy).sqrt();
        if dist < 0.25 && !is_last {
            continue;
        }
        if dist < 1e-4 {
            continue;
        }
        let vec = Pt::new(dx / dist, dy / dist);
        running_len += dist;
        let pressure = if opts.thinning.abs() > 1e-4 {
            // Smooth velocity-based pressure: fast strokes taper slightly thinner,
            // slow deliberate strokes feel slightly fuller, clamped to avoid noisy extremes.
            let sp = (dist / (size * 2.2).max(6.0)).min(1.0);
            let rp = (1.0 - sp).min(1.0);
            let next_p = (prev_pressure + (rp - prev_pressure) * (sp * 0.275)).clamp(0.15, 0.95);
            prev_pressure = next_p;
            next_p
        } else {
            0.5
        };
        out.push(StrokePoint {
            pt,
            vec,
            running_len,
            pressure,
        });
    }

    if out.len() >= 2 {
        out[0].vec = out[1].vec;
    }
    out
}

/// Smooth a closed polygon using Excalidraw's quadratic midpoint Bézier technique
/// (`M mid0 Q p1 mid1 Q p2 mid2 ... Z`), subdivided cleanly into smooth contour points.
fn smooth_closed_polygon(poly: &[Pt]) -> Vec<Pt> {
    let n = poly.len();
    if n < 3 {
        return poly.to_vec();
    }
    // Remove degenerate duplicates first.
    let mut clean: Vec<Pt> = Vec::with_capacity(n);
    for &p in poly {
        if clean.last().is_none_or(|prev| prev.dist(p) > 0.15) {
            clean.push(p);
        }
    }
    if clean.len() >= 2 && clean[0].dist(*clean.last().unwrap()) <= 0.15 {
        clean.pop();
    }
    let m = clean.len();
    if m < 3 {
        return clean;
    }
    let mut out: Vec<Pt> = Vec::with_capacity(m * 3);
    for i in 0..m {
        let p0 = clean[i];
        let p1 = clean[(i + 1) % m];
        let p2 = clean[(i + 2) % m];
        let mid0 = lerp_pt(p0, p1, 0.5);
        let mid1 = lerp_pt(p1, p2, 0.5);
        let chord_len = mid0.dist(p1) + p1.dist(mid1);
        let steps = (chord_len / 6.0).ceil().clamp(1.0, 6.0) as usize;
        for s in 0..steps {
            let u = s as f32 / steps as f32;
            let inv = 1.0 - u;
            let q = Pt::new(
                inv * inv * mid0.x + 2.0 * inv * u * p1.x + u * u * mid1.x,
                inv * inv * mid0.y + 2.0 * inv * u * p1.y + u * u * mid1.y,
            );
            if out.last().is_none_or(|prev| prev.dist(q) > 0.3) {
                out.push(q);
            }
        }
    }
    out
}

/// Stage 2 (`perfect-freehand` `getStrokeOutlinePoints`): convert raw pointer samples into a
/// single closed, smooth, self-overlap-free outline polygon suitable for `FillRule::NonZero` /
/// `FillRule::Winding`.
pub fn stroke_outline(points: &[Pt], opts: StrokeOptions) -> Vec<Pt> {
    let pts = build_stroke_points(points, opts);
    if pts.is_empty() {
        return Vec::new();
    }
    let size = opts.size.max(1.0);
    let base_radius = size * 0.5;
    let total_len = pts.last().map_or(0.0, |p| p.running_len);

    // Single dot or tiny tap -> clean crisp circle.
    if pts.len() == 1 || total_len < size * 0.12 {
        return circle_polygon(pts[0].pt, base_radius, 16);
    }

    let min_dist = (size * opts.smoothing.clamp(0.0, 1.0) * 0.25).max(0.5);
    let min_dist_sq = min_dist * min_dist;
    let apply_taper = total_len > size * 2.5;

    let radius_at = |sp: &StrokePoint| -> f32 {
        let mut r = size * (0.5 - opts.thinning * (0.5 - sp.pressure));
        r = r.clamp(size * 0.32, size * 0.60);
        if apply_taper {
            if opts.start_taper > 0.0 && sp.running_len < opts.start_taper {
                let u = (sp.running_len / opts.start_taper).clamp(0.0, 1.0);
                // Smooth cubic ease-out taper from 0.28..1.0 so entry is crisp, never invisible.
                let k = 0.28 + 0.72 * (1.0 - (1.0 - u).powi(3));
                r *= k;
            }
            let dist_end = (total_len - sp.running_len).max(0.0);
            if opts.end_taper > 0.0 && dist_end < opts.end_taper {
                let u = (dist_end / opts.end_taper).clamp(0.0, 1.0);
                let k = 0.20 + 0.80 * (1.0 - (1.0 - u).powi(3));
                r *= k;
            }
        }
        r.max(0.45)
    };

    let mut left_pts: Vec<Pt> = Vec::with_capacity(pts.len() + 16);
    let mut right_pts: Vec<Pt> = Vec::with_capacity(pts.len() + 16);
    let mut prev_left = pts[0].pt;
    let mut prev_right = pts[0].pt;
    let mut prev_vec = pts[0].vec;
    let mut first_radius = base_radius;
    let mut last_radius = base_radius;

    let last_idx = pts.len() - 1;
    for (i, sp) in pts.iter().enumerate() {
        let r = radius_at(sp);
        if i == 0 {
            first_radius = r;
        }
        if i == last_idx {
            last_radius = r;
        }

        // Smooth tangent by blending slightly with previous vector on non-corner segments so
        // curves bend naturally without polygonal kinks.
        let dot = dot_pt(prev_vec, sp.vec);
        let is_sharp_corner = i > 0 && i < last_idx && dot < 0.0;
        let eff_vec = if i == 0 || is_sharp_corner {
            sp.vec
        } else {
            let bx = prev_vec.x * 0.25 + sp.vec.x * 0.75;
            let by = prev_vec.y * 0.25 + sp.vec.y * 0.75;
            let blen = (bx * bx + by * by).sqrt();
            if blen > 1e-4 {
                Pt::new(bx / blen, by / blen)
            } else {
                sp.vec
            }
        };

        let perp = Pt::new(-eff_vec.y, eff_vec.x);
        let off = Pt::new(perp.x * r, perp.y * r);

        if is_sharp_corner {
            // Insert a smooth 6-step rounded corner cap around the pivot to prevent
            // self-folding bowtie inversions on hairpin turns.
            let prev_perp = Pt::new(-prev_vec.y * r, prev_vec.x * r);
            let pivot = sp.pt;
            let start_l = Pt::new(pivot.x - prev_perp.x, pivot.y - prev_perp.y);
            let start_r = Pt::new(pivot.x + prev_perp.x, pivot.y + prev_perp.y);
            let steps = 6usize;
            for step in 0..=steps {
                let t = step as f32 / steps as f32;
                let tl = rot_around(start_l, pivot, -std::f32::consts::PI * t);
                let tr = rot_around(start_r, pivot, std::f32::consts::PI * t);
                left_pts.push(tl);
                right_pts.push(tr);
            }
            prev_left = *left_pts.last().unwrap();
            prev_right = *right_pts.last().unwrap();
            prev_vec = sp.vec;
            continue;
        }

        let next_left = Pt::new(sp.pt.x - off.x, sp.pt.y - off.y);
        let next_right = Pt::new(sp.pt.x + off.x, sp.pt.y + off.y);

        if i == 0 || i == last_idx {
            left_pts.push(next_left);
            right_pts.push(next_right);
            prev_left = next_left;
            prev_right = next_right;
        } else {
            let dlx = next_left.x - prev_left.x;
            let dly = next_left.y - prev_left.y;
            if dlx * dlx + dly * dly > min_dist_sq {
                left_pts.push(next_left);
                prev_left = next_left;
            }
            let drx = next_right.x - prev_right.x;
            let dry = next_right.y - prev_right.y;
            if drx * drx + dry * dry > min_dist_sq {
                right_pts.push(next_right);
                prev_right = next_right;
            }
        }
        prev_vec = eff_vec;
    }

    if left_pts.is_empty() || right_pts.is_empty() {
        return circle_polygon(pts[0].pt, base_radius, 16);
    }

    let first_pt = pts[0].pt;
    let last_pt = pts[last_idx].pt;
    let mut start_cap: Vec<Pt> = Vec::with_capacity(10);
    let mut end_cap: Vec<Pt> = Vec::with_capacity(10);

    // Start cap (connecting right_pts[0] -> left_pts[0], bulging outward backward along +vec).
    if apply_taper && opts.start_taper > 0.0 {
        let tip = Pt::new(
            first_pt.x + pts[0].vec.x * (first_radius * 0.9),
            first_pt.y + pts[0].vec.y * (first_radius * 0.9),
        );
        start_cap.push(tip);
    } else {
        let steps = 8usize;
        let start_from = right_pts[0];
        for step in 1..steps {
            let t = step as f32 / steps as f32;
            start_cap.push(rot_around(start_from, first_pt, -std::f32::consts::PI * t));
        }
    }

    // End cap (connecting left_pts.last -> right_pts.last, bulging outward forward along -vec).
    if apply_taper && opts.end_taper > 0.0 {
        let end_vec = pts[last_idx].vec;
        let tip = Pt::new(
            last_pt.x - end_vec.x * (last_radius * 1.15),
            last_pt.y - end_vec.y * (last_radius * 1.15),
        );
        end_cap.push(tip);
    } else {
        let steps = 8usize;
        let end_from = *left_pts.last().unwrap();
        for step in 1..steps {
            let t = step as f32 / steps as f32;
            end_cap.push(rot_around(end_from, last_pt, -std::f32::consts::PI * t));
        }
    }

    let mut raw_poly =
        Vec::with_capacity(start_cap.len() + left_pts.len() + end_cap.len() + right_pts.len());
    raw_poly.extend_from_slice(&start_cap);
    raw_poly.extend_from_slice(&left_pts);
    raw_poly.extend_from_slice(&end_cap);
    raw_poly.extend(right_pts.into_iter().rev());

    smooth_closed_polygon(&raw_poly)
}

/// Smooth organic freehand pen outline (Excalidraw / `perfect-freehand` style):
/// causal streamline tracking (zero retroactive wobble), subtle velocity thinning,
/// crisp rounded nib caps, rounded hairpin corners, and quadratic-smoothed closed contour.
pub fn freehand_outline(points: &[Pt], width: f32, last: bool) -> Vec<Pt> {
    let size = width.max(1.5);
    stroke_outline(
        points,
        StrokeOptions {
            size,
            thinning: 0.32,
            smoothing: 0.55,
            streamline: 0.52,
            start_taper: 0.0,
            end_taper: 0.0,
            last,
        },
    )
}

/// Uniform-width translucent highlighter outline: zero velocity thinning, silky streamline,
/// crisp rounded marker caps, and a single closed contour (zero circular overlap blobs at
/// vertices under `FillRule::NonZero` / `FillRule::Winding`).
pub fn highlighter_outline(points: &[Pt], width: f32, last: bool) -> Vec<Pt> {
    let size = width.max(6.0);
    stroke_outline(
        points,
        StrokeOptions {
            size,
            thinning: 0.0,
            smoothing: 0.65,
            streamline: 0.55,
            start_taper: 0.0,
            end_taper: 0.0,
            last,
        },
    )
}

/// Tight logical bounding box enclosing any `Annotation` (used for Select-mode hover
/// preview outlines and active selection frames).
pub fn annotation_bounds(ann: &Annotation) -> RectF {
    match ann {
        Annotation::Arrow {
            from,
            to,
            width,
            double_headed,
            ..
        } => {
            let mut min_x = from.x.min(to.x);
            let mut min_y = from.y.min(to.y);
            let mut max_x = from.x.max(to.x);
            let mut max_y = from.y.max(to.y);
            if *double_headed {
                if let Some((_, _, h0, h1)) = double_arrow_geometry(*from, *to, *width) {
                    for p in h0.into_iter().chain(h1) {
                        min_x = min_x.min(p.x);
                        min_y = min_y.min(p.y);
                        max_x = max_x.max(p.x);
                        max_y = max_y.max(p.y);
                    }
                }
            } else if let Some((_, head)) = arrow_geometry(*from, *to, *width) {
                for p in head {
                    min_x = min_x.min(p.x);
                    min_y = min_y.min(p.y);
                    max_x = max_x.max(p.x);
                    max_y = max_y.max(p.y);
                }
            }
            let pad = (*width * 0.5).max(3.0);
            RectF::new(
                min_x - pad,
                min_y - pad,
                (max_x - min_x + pad * 2.0).max(8.0),
                (max_y - min_y + pad * 2.0).max(8.0),
            )
        }
        Annotation::Rect { rect, width, .. } => {
            let pad = (*width * 0.5).max(1.0);
            RectF::new(
                rect.x - pad,
                rect.y - pad,
                (rect.w + pad * 2.0).max(8.0),
                (rect.h + pad * 2.0).max(8.0),
            )
        }
        Annotation::Freehand { points, width, .. }
        | Annotation::Highlighter { points, width, .. } => {
            let Some(&first) = points.first() else {
                return RectF::default();
            };
            let (mut min_x, mut min_y) = (first.x, first.y);
            let (mut max_x, mut max_y) = (first.x, first.y);
            for &p in points {
                min_x = min_x.min(p.x);
                min_y = min_y.min(p.y);
                max_x = max_x.max(p.x);
                max_y = max_y.max(p.y);
            }
            let pad = (*width * 0.55).max(4.0);
            RectF::new(
                min_x - pad,
                min_y - pad,
                (max_x - min_x + pad * 2.0).max(10.0),
                (max_y - min_y + pad * 2.0).max(10.0),
            )
        }
        Annotation::Redact { rect, .. }
        | Annotation::Spotlight { rect, .. }
        | Annotation::SmartErase { rect }
        | Annotation::Image { rect, .. } => *rect,
        Annotation::Text {
            pos,
            text,
            size,
            bg,
            ..
        } => {
            let lines = text.lines().count().max(1) as f32;
            let max_w = text
                .lines()
                .map(|l| estimate_text_line_width(l, *size))
                .fold(0.0f32, f32::max);
            let has_bg = *bg != TextBg::None;
            let pad_x = if has_bg { 8.0 } else { 2.0 };
            let pad_y = if has_bg { 5.0 } else { 2.0 };
            let w = max_w.max(24.0) + pad_x * 2.0;
            let h = lines * (*size * 1.25).round() + pad_y * 2.0;
            RectF::new(pos.x - pad_x, pos.y - pad_y, w, h)
        }
        Annotation::Step { pos, radius, .. } => {
            RectF::new(pos.x - *radius, pos.y - *radius, *radius * 2.0, *radius * 2.0)
        }
    }
}

/// Proportional glyph width estimate tuned to IBM Plex Sans SemiBold so `Text` hit-testing
/// and selection boxes match rendered text tightly without depending on a font rasterizer.
fn estimate_text_line_width(line: &str, size: f32) -> f32 {
    let ems: f32 = line
        .chars()
        .map(|c| match c {
            ' ' | '\t' => 0.28,
            'i' | 'l' | 'j' | 'I' | '!' | '|' | '.' | ',' | ':' | ';' | '\'' | '`' => 0.30,
            'f' | 'r' | 't' | '(' | ')' | '[' | ']' | '{' | '}' | '/' | '\\' | '-' | '"' => 0.39,
            'W' | 'M' => 0.90,
            'm' | 'w' => 0.83,
            'A'..='Z' => 0.68,
            '0'..='9' => 0.60,
            'a'..='z' => 0.56,
            _ => 0.66,
        })
        .sum();
    ems * size
}

/// Interactive resize / endpoint handle on a selected annotation in `Select` mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnnotationHandle {
    /// Box resize handle (8-way for Rect/Redact/Spotlight/SmartErase; 4 corners for Text/Freehand/Highlighter/Step).
    Box(Handle),
    /// Tail endpoint (`from`) of an `Annotation::Arrow`.
    ArrowStart,
    /// Tip endpoint (`to`) of an `Annotation::Arrow`.
    ArrowEnd,
}

/// Corner-only handles used for proportional scaling (`Text`, `Freehand`, `Highlighter`, `Step`).
pub const CORNER_HANDLES: [Handle; 4] = [
    Handle::NorthWest,
    Handle::NorthEast,
    Handle::SouthEast,
    Handle::SouthWest,
];

/// Return the interactive handles and their logical coordinates for `ann`.
pub fn annotation_handles(ann: &Annotation) -> Vec<(AnnotationHandle, Pt)> {
    match ann {
        Annotation::Arrow { from, to, .. } => vec![
            (AnnotationHandle::ArrowStart, *from),
            (AnnotationHandle::ArrowEnd, *to),
        ],
        Annotation::Rect { rect, .. }
        | Annotation::Redact { rect, .. }
        | Annotation::Spotlight { rect, .. }
        | Annotation::SmartErase { rect }
        | Annotation::Image { rect, .. } => Handle::PERIMETER
            .iter()
            .map(|&h| (AnnotationHandle::Box(h), h.center(*rect)))
            .collect(),
        Annotation::Text { .. }
        | Annotation::Freehand { .. }
        | Annotation::Highlighter { .. }
        | Annotation::Step { .. } => {
            let b = annotation_bounds(ann);
            CORNER_HANDLES
                .iter()
                .map(|&h| (AnnotationHandle::Box(h), h.center(b)))
                .collect()
        }
    }
}

/// Hit-test interactive handles on a selected annotation within `radius` logical points.
pub fn hit_test_annotation_handle(
    ann: &Annotation,
    pt: Pt,
    radius: f32,
) -> Option<AnnotationHandle> {
    let mut best: Option<(AnnotationHandle, f32)> = None;
    for (handle, pos) in annotation_handles(ann) {
        let d = pt.dist(pos);
        if d <= radius && best.is_none_or(|(_, bd)| d < bd) {
            best = Some((handle, d));
        }
    }
    best.map(|(h, _)| h)
}

/// Resize or re-point `original` by dragging `handle` from `start` to `current`.
/// Pure function so live dragging never accumulates floating-point drift and `Esc` reverts cleanly.
pub fn resize_annotation(
    original: &Annotation,
    handle: AnnotationHandle,
    start: Pt,
    current: Pt,
    keep_aspect: bool,
    max_w: f32,
    max_h: f32,
) -> Annotation {
    let clamped = Pt::new(current.x.clamp(0.0, max_w), current.y.clamp(0.0, max_h));
    match (original, handle) {
        (
            Annotation::Arrow {
                to,
                color,
                width,
                double_headed,
                dashed,
                ..
            },
            AnnotationHandle::ArrowStart,
        ) => {
            let new_from = if keep_aspect {
                constrain_angle_45(*to, clamped)
            } else {
                clamped
            };
            Annotation::Arrow {
                from: new_from,
                to: *to,
                color: *color,
                width: *width,
                double_headed: *double_headed,
                dashed: *dashed,
            }
        }
        (
            Annotation::Arrow {
                from,
                color,
                width,
                double_headed,
                dashed,
                ..
            },
            AnnotationHandle::ArrowEnd,
        ) => {
            let new_to = if keep_aspect {
                constrain_angle_45(*from, clamped)
            } else {
                clamped
            };
            Annotation::Arrow {
                from: *from,
                to: new_to,
                color: *color,
                width: *width,
                double_headed: *double_headed,
                dashed: *dashed,
            }
        }
        (
            Annotation::Rect {
                rect,
                color,
                width,
                fill,
                corner_radius,
                dashed,
                shape,
            },
            AnnotationHandle::Box(h),
        ) => Annotation::Rect {
            rect: resize_box_rect(*rect, h, clamped, keep_aspect, max_w, max_h),
            color: *color,
            width: *width,
            fill: *fill,
            corner_radius: *corner_radius,
            dashed: *dashed,
            shape: *shape,
        },
        (Annotation::Redact { rect, kind }, AnnotationHandle::Box(h)) => Annotation::Redact {
            rect: resize_box_rect(*rect, h, clamped, keep_aspect, max_w, max_h),
            kind: *kind,
        },
        (Annotation::Spotlight { rect, dim_opacity }, AnnotationHandle::Box(h)) => {
            Annotation::Spotlight {
                rect: resize_box_rect(*rect, h, clamped, keep_aspect, max_w, max_h),
                dim_opacity: *dim_opacity,
            }
        }
        (Annotation::SmartErase { rect }, AnnotationHandle::Box(h)) => Annotation::SmartErase {
            rect: resize_box_rect(*rect, h, clamped, keep_aspect, max_w, max_h),
        },
        (
            Annotation::Image {
                rect,
                frame,
                opacity,
            },
            AnnotationHandle::Box(h),
        ) => {
            let lock = keep_aspect
                || matches!(
                    h,
                    Handle::NorthWest | Handle::NorthEast | Handle::SouthEast | Handle::SouthWest
                );
            Annotation::Image {
                rect: resize_box_rect(*rect, h, clamped, lock, max_w, max_h),
                frame: frame.clone(),
                opacity: *opacity,
            }
        }
        (
            Annotation::Text {
                pos,
                text,
                color,
                size,
                bg,
                mono,
            },
            AnnotationHandle::Box(h),
        ) => {
            let b = annotation_bounds(original);
            let anchor = opposite_corner(b, h);
            let orig_d = start.dist(anchor).max(16.0);
            let cur_d = clamped.dist(anchor).max(8.0);
            let scale = (cur_d / orig_d).clamp(0.3, 4.0);
            let new_size = (*size * scale).clamp(11.0, 72.0);
            let ratio = new_size / size.max(1.0);
            // Keep the opposite corner pinned smoothly while scaling font size.
            let new_pos = Pt::new(
                (anchor.x + (pos.x - anchor.x) * ratio).clamp(0.0, max_w),
                (anchor.y + (pos.y - anchor.y) * ratio).clamp(0.0, max_h),
            );
            Annotation::Text {
                pos: new_pos,
                text: text.clone(),
                color: *color,
                size: new_size,
                bg: *bg,
                mono: *mono,
            }
        }
        (
            Annotation::Step {
                pos,
                number,
                color,
                radius,
            },
            AnnotationHandle::Box(_),
        ) => {
            let start_d = start.dist(*pos).max(8.0);
            let cur_d = clamped.dist(*pos).max(6.0);
            let new_radius = (*radius * (cur_d / start_d)).clamp(10.0, 40.0);
            Annotation::Step {
                pos: *pos,
                number: *number,
                color: *color,
                radius: new_radius,
            }
        }
        (
            Annotation::Freehand {
                points,
                color,
                width,
                opacity,
            },
            AnnotationHandle::Box(h),
        ) => Annotation::Freehand {
            points: scale_stroke_points(points, annotation_bounds(original), h, clamped, keep_aspect),
            color: *color,
            width: *width,
            opacity: *opacity,
        },
        (
            Annotation::Highlighter {
                points,
                color,
                width,
                opacity,
            },
            AnnotationHandle::Box(h),
        ) => Annotation::Highlighter {
            points: scale_stroke_points(points, annotation_bounds(original), h, clamped, keep_aspect),
            color: *color,
            width: *width,
            opacity: *opacity,
        },
        _ => original.clone(),
    }
}

fn opposite_corner(b: RectF, h: Handle) -> Pt {
    match h {
        Handle::NorthWest => Pt::new(b.right(), b.bottom()),
        Handle::NorthEast => Pt::new(b.x, b.bottom()),
        Handle::SouthEast => Pt::new(b.x, b.y),
        Handle::SouthWest => Pt::new(b.right(), b.y),
        _ => Pt::new(b.x + b.w * 0.5, b.y + b.h * 0.5),
    }
}

fn resize_box_rect(
    r: RectF,
    h: Handle,
    pt: Pt,
    keep_aspect: bool,
    max_w: f32,
    max_h: f32,
) -> RectF {
    const MIN_DIM: f32 = 6.0;
    let out = match h {
        Handle::NorthWest | Handle::NorthEast | Handle::SouthEast | Handle::SouthWest => {
            let anchor = opposite_corner(r, h);
            if keep_aspect && r.w > 1.0 && r.h > 1.0 {
                let ratio = r.w / r.h;
                let dx = pt.x - anchor.x;
                let dy = pt.y - anchor.y;
                let sx = if dx < 0.0 { -1.0 } else { 1.0 };
                let sy = if dy < 0.0 { -1.0 } else { 1.0 };
                let mut w = dx.abs();
                let mut h_val = dy.abs();
                if w / ratio > h_val {
                    h_val = w / ratio;
                } else {
                    w = h_val * ratio;
                }
                RectF::from_points(anchor, Pt::new(anchor.x + sx * w, anchor.y + sy * h_val))
            } else {
                RectF::from_points(anchor, pt)
            }
        }
        Handle::North => {
            let bot = r.bottom();
            let (y0, y1) = if pt.y <= bot { (pt.y, bot) } else { (bot, pt.y) };
            RectF::new(r.x, y0, r.w, y1 - y0)
        }
        Handle::South => {
            let top = r.y;
            let (y0, y1) = if pt.y >= top { (top, pt.y) } else { (pt.y, top) };
            RectF::new(r.x, y0, r.w, y1 - y0)
        }
        Handle::West => {
            let right = r.right();
            let (x0, x1) = if pt.x <= right { (pt.x, right) } else { (right, pt.x) };
            RectF::new(x0, r.y, x1 - x0, r.h)
        }
        Handle::East => {
            let left = r.x;
            let (x0, x1) = if pt.x >= left { (left, pt.x) } else { (pt.x, left) };
            RectF::new(x0, r.y, x1 - x0, r.h)
        }
        Handle::Move => r,
    };
    let clamped = out.clamped(max_w, max_h);
    RectF::new(
        clamped.x,
        clamped.y,
        clamped.w.max(MIN_DIM),
        clamped.h.max(MIN_DIM),
    )
}

fn scale_stroke_points(
    points: &[Pt],
    orig_bounds: RectF,
    h: Handle,
    pt: Pt,
    keep_aspect: bool,
) -> Vec<Pt> {
    if points.is_empty() || orig_bounds.w < 1.0 || orig_bounds.h < 1.0 {
        return points.to_vec();
    }
    let anchor = opposite_corner(orig_bounds, h);
    let orig_dx = match h {
        Handle::NorthWest | Handle::SouthWest => -orig_bounds.w,
        _ => orig_bounds.w,
    };
    let orig_dy = match h {
        Handle::NorthWest | Handle::NorthEast => -orig_bounds.h,
        _ => orig_bounds.h,
    };
    let mut sx = ((pt.x - anchor.x) / orig_dx).clamp(0.15, 6.0);
    let mut sy = ((pt.y - anchor.y) / orig_dy).clamp(0.15, 6.0);
    if keep_aspect {
        let s = (sx + sy) * 0.5;
        sx = s;
        sy = s;
    }
    points
        .iter()
        .map(|p| Pt::new(anchor.x + (p.x - anchor.x) * sx, anchor.y + (p.y - anchor.y) * sy))
        .collect()
}

/// Ramer-Douglas-Peucker simplification followed by Catmull-Rom smoothing,
/// kept for utility compatibility.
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
            fill,
            shape,
            ..
        } => {
            let filled = *fill != FillStyle::Outline;
            match shape {
                ShapeKind::Rect => {
                    if filled {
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
                ShapeKind::Ellipse => {
                    let rx = (rect.w * 0.5).max(1.0);
                    let ry = (rect.h * 0.5).max(1.0);
                    let cx = rect.x + rx;
                    let cy = rect.y + ry;
                    let tol = tolerance.max(*width);
                    let nx = (pt.x - cx) / rx;
                    let ny = (pt.y - cy) / ry;
                    let d = (nx * nx + ny * ny).sqrt();
                    let min_r = rx.min(ry).max(1.0);
                    let norm_tol = tol / min_r;
                    if filled {
                        d <= 1.0 + norm_tol
                    } else {
                        (d - 1.0).abs() <= norm_tol
                    }
                }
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
        | Annotation::Spotlight { rect, .. }
        | Annotation::SmartErase { rect }
        | Annotation::Image { rect, .. } => rect.contains(pt),
        Annotation::Text { .. } => annotation_bounds(ann).contains(pt),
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
        | Annotation::Spotlight { rect, .. }
        | Annotation::SmartErase { rect }
        | Annotation::Image { rect, .. } => {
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

fn transform_pt_in_rect(p: Pt, op: TransformOp, old_rect: RectF, new_rect: RectF) -> Pt {
    let u = (p.x - old_rect.x) / old_rect.w.max(1.0);
    let v = (p.y - old_rect.y) / old_rect.h.max(1.0);
    let (u2, v2) = match op {
        TransformOp::RotateCw => (1.0 - v, u),
        TransformOp::RotateCcw => (v, 1.0 - u),
        TransformOp::FlipH => (1.0 - u, v),
        TransformOp::FlipV => (u, 1.0 - v),
    };
    Pt::new(new_rect.x + u2 * new_rect.w, new_rect.y + v2 * new_rect.h)
}

fn transform_rect_in_rect(r: RectF, op: TransformOp, old_rect: RectF, new_rect: RectF) -> RectF {
    let p0 = transform_pt_in_rect(Pt::new(r.x, r.y), op, old_rect, new_rect);
    let p1 = transform_pt_in_rect(Pt::new(r.right(), r.bottom()), op, old_rect, new_rect);
    RectF::from_points(p0, p1)
}

/// Transform `ann` from `old_rect` coordinates into `new_rect` under discrete D4 `op`,
/// keeping every vector, text, step, redaction, and image layer locked to the canvas pixels.
pub fn transform_annotation_in_rect(
    ann: &mut Annotation,
    op: TransformOp,
    old_rect: RectF,
    new_rect: RectF,
) {
    match ann {
        Annotation::Arrow { from, to, .. } => {
            *from = transform_pt_in_rect(*from, op, old_rect, new_rect);
            *to = transform_pt_in_rect(*to, op, old_rect, new_rect);
        }
        Annotation::Rect { rect, .. }
        | Annotation::Redact { rect, .. }
        | Annotation::Spotlight { rect, .. }
        | Annotation::SmartErase { rect } => {
            *rect = transform_rect_in_rect(*rect, op, old_rect, new_rect);
        }
        Annotation::Image { rect, frame, .. } => {
            *rect = transform_rect_in_rect(*rect, op, old_rect, new_rect);
            let t = ImageTransform::IDENTITY.compose(op);
            *frame = std::sync::Arc::new(apply_image_transform(frame, t));
        }
        Annotation::Freehand { points, .. } | Annotation::Highlighter { points, .. } => {
            for p in points {
                *p = transform_pt_in_rect(*p, op, old_rect, new_rect);
            }
        }
        Annotation::Text { pos, .. } | Annotation::Step { pos, .. } => {
            *pos = transform_pt_in_rect(*pos, op, old_rect, new_rect);
        }
    }
}

/// Map an annotation from logical `src_rect` into physical output space anchored at
/// `(dst_x, dst_y)` with size `(dst_w, dst_h)` (used for transformed crops).
pub fn map_annotation_rect_to_physical(
    ann: &Annotation,
    src_rect: RectF,
    dst_x: u32,
    dst_y: u32,
    dst_w: u32,
    dst_h: u32,
) -> Annotation {
    let sx = dst_w.max(1) as f32 / src_rect.w.max(1.0);
    let sy = dst_h.max(1) as f32 / src_rect.h.max(1.0);
    let s = (sx + sy) * 0.5;
    let dx = dst_x as f32;
    let dy = dst_y as f32;
    let map_pt = |p: Pt| Pt::new(dx + (p.x - src_rect.x) * sx, dy + (p.y - src_rect.y) * sy);
    let map_rect = |r: RectF| {
        RectF::new(
            dx + (r.x - src_rect.x) * sx,
            dy + (r.y - src_rect.y) * sy,
            r.w * sx,
            r.h * sy,
        )
    };
    scale_annotation_with(ann, map_pt, map_rect, s)
}

fn scale_annotation_with(
    ann: &Annotation,
    map_pt: impl Fn(Pt) -> Pt,
    map_rect: impl Fn(RectF) -> RectF,
    s: f32,
) -> Annotation {
    match ann {
        Annotation::Arrow {
            from,
            to,
            color,
            width,
            double_headed,
            dashed,
        } => Annotation::Arrow {
            from: map_pt(*from),
            to: map_pt(*to),
            color: *color,
            width: *width * s,
            double_headed: *double_headed,
            dashed: *dashed,
        },
        Annotation::Rect {
            rect,
            color,
            width,
            fill,
            corner_radius,
            dashed,
            shape,
        } => Annotation::Rect {
            rect: map_rect(*rect),
            color: *color,
            width: *width * s,
            fill: *fill,
            corner_radius: *corner_radius * s,
            dashed: *dashed,
            shape: *shape,
        },
        Annotation::Freehand {
            points,
            color,
            width,
            opacity,
        } => Annotation::Freehand {
            points: points.iter().map(|p| map_pt(*p)).collect(),
            color: *color,
            width: *width * s,
            opacity: *opacity,
        },
        Annotation::Highlighter {
            points,
            color,
            width,
            opacity,
        } => Annotation::Highlighter {
            points: points.iter().map(|p| map_pt(*p)).collect(),
            color: *color,
            width: *width * s,
            opacity: *opacity,
        },
        Annotation::Redact { rect, kind } => Annotation::Redact {
            rect: map_rect(*rect),
            kind: match *kind {
                RedactKind::Pixelate { block_px } => RedactKind::Pixelate {
                    block_px: ((block_px as f32) * s).round().max(2.0) as u32,
                },
                RedactKind::Blur { radius } => RedactKind::Blur {
                    radius: ((radius as f32) * s).round().max(1.0) as u32,
                },
                RedactKind::Solid { color } => RedactKind::Solid { color },
            },
        },
        Annotation::Text {
            pos,
            text,
            color,
            size,
            bg,
            mono,
        } => Annotation::Text {
            pos: map_pt(*pos),
            text: text.clone(),
            color: *color,
            size: *size * s,
            bg: *bg,
            mono: *mono,
        },
        Annotation::Step {
            pos,
            number,
            color,
            radius,
        } => Annotation::Step {
            pos: map_pt(*pos),
            number: *number,
            color: *color,
            radius: *radius * s,
        },
        Annotation::Spotlight { rect, dim_opacity } => Annotation::Spotlight {
            rect: map_rect(*rect),
            dim_opacity: *dim_opacity,
        },
        Annotation::SmartErase { rect } => Annotation::SmartErase {
            rect: map_rect(*rect),
        },
        Annotation::Image {
            rect,
            frame,
            opacity,
        } => Annotation::Image {
            rect: map_rect(*rect),
            frame: frame.clone(),
            opacity: *opacity,
        },
    }
}

/// Scale an annotation from logical monitor space into physical capture pixels.
pub fn scale_annotation_to_physical(ann: &Annotation, monitor: &MonitorGeometry) -> Annotation {
    let (sx, sy) = monitor.scale_xy();
    let s = (sx + sy) * 0.5;
    scale_annotation_with(
        ann,
        |p| monitor.logical_pt_to_physical_f32(p),
        |r| monitor.logical_rect_to_physical_f32(r),
        s,
    )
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
            display_id: 1,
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

    #[test]
    fn freehand_and_highlighter_outlines_are_causal_smooth_and_convex_capped() {
        // 1. Causal streamline: appending points at the tail must NOT retroactively move
        // earlier interior stroke points.
        let mut pts: Vec<Pt> = (0..12)
            .map(|i| Pt::new(10.0 + i as f32 * 8.0, 50.0 + (i as f32 * 0.4).sin() * 14.0))
            .collect();
        let before = build_stroke_points(
            &pts,
            StrokeOptions {
                size: 4.0,
                thinning: 0.32,
                smoothing: 0.55,
                streamline: 0.52,
                start_taper: 0.0,
                end_taper: 0.0,
                last: false,
            },
        );
        pts.push(Pt::new(120.0, 95.0));
        pts.push(Pt::new(145.0, 20.0));
        let after = build_stroke_points(
            &pts,
            StrokeOptions {
                size: 4.0,
                thinning: 0.32,
                smoothing: 0.55,
                streamline: 0.52,
                start_taper: 0.0,
                end_taper: 0.0,
                last: false,
            },
        );
        assert!(after.len() > before.len());
        for i in 0..before.len() {
            assert!(
                before[i].pt.dist(after[i].pt) < 1e-4,
                "stroke point {i} shifted retroactively: {:?} vs {:?}",
                before[i].pt,
                after[i].pt
            );
        }

        // 2. Highlighter: uniform ribbon with convex outward rounded caps (no concave bow-tie)
        // regardless of dense slow vs sparse fast sampling.
        let dense: Vec<Pt> = (0..=80).map(|i| Pt::new(100.0 + i as f32 * 2.0, 200.0)).collect();
        let sparse = vec![Pt::new(100.0, 200.0), Pt::new(260.0, 200.0)];
        for stroke in [&dense, &sparse] {
            let poly = highlighter_outline(stroke, 16.0, true);
            assert!(poly.len() >= 16);
            assert!(poly.iter().all(|p| p.x.is_finite() && p.y.is_finite()));
            let min_x = poly.iter().map(|p| p.x).fold(f32::INFINITY, f32::min);
            let max_x = poly.iter().map(|p| p.x).fold(f32::NEG_INFINITY, f32::max);
            let min_y = poly.iter().map(|p| p.y).fold(f32::INFINITY, f32::min);
            let max_y = poly.iter().map(|p| p.y).fold(f32::NEG_INFINITY, f32::max);
            // Convex caps must protrude outward past [100, 260] by ~radius (8 px).
            assert!(min_x < 94.0, "start cap not convex outward: min_x={min_x}");
            assert!(max_x > 266.0, "end cap not convex outward: max_x={max_x}");
            let height = max_y - min_y;
            assert!((height - 16.0).abs() < 1.5, "expected uniform 16px ribbon height, got {height}");
        }

        // 3. Sharp 180-degree hairpin turn & single dot produce clean finite closed polygons.
        let hairpin = vec![
            Pt::new(10.0, 10.0),
            Pt::new(60.0, 10.0),
            Pt::new(110.0, 10.0),
            Pt::new(60.0, 12.0),
            Pt::new(15.0, 14.0),
        ];
        let hp = freehand_outline(&hairpin, 4.0, true);
        assert!(hp.len() >= 12);
        assert!(hp.iter().all(|p| p.x.is_finite() && p.y.is_finite()));

        let dot = freehand_outline(&[Pt::new(40.0, 40.0)], 4.0, true);
        assert_eq!(dot.len(), 16);
    }

    #[test]
    fn annotation_bounds_covers_all_annotation_kinds() {
        let arrow = Annotation::Arrow {
            from: Pt::new(10.0, 20.0),
            to: Pt::new(110.0, 80.0),
            color: Rgba8::rgb(255, 0, 0),
            width: 4.0,
            double_headed: false,
            dashed: false,
        };
        let ab = annotation_bounds(&arrow);
        assert!(ab.x <= 10.0 && ab.right() >= 110.0 && ab.y <= 20.0 && ab.bottom() >= 80.0);

        let pen = Annotation::Freehand {
            points: vec![Pt::new(30.0, 40.0), Pt::new(90.0, 55.0)],
            color: Rgba8::rgb(0, 255, 0),
            width: 4.0,
            opacity: 1.0,
        };
        let pb = annotation_bounds(&pen);
        assert!(pb.x < 30.0 && pb.right() > 90.0 && pb.y < 40.0 && pb.bottom() > 55.0);

        let text = Annotation::Text {
            pos: Pt::new(50.0, 60.0),
            text: "Hello".into(),
            color: Rgba8::rgb(255, 255, 255),
            size: 18.0,
            bg: TextBg::DarkPill,
            mono: false,
        };
        let tb = annotation_bounds(&text);
        assert!(tb.w > 40.0 && tb.h > 20.0);

        // Proportional IBM Plex Sans metrics: "WWW" must be noticeably wider than "iii".
        let narrow = annotation_bounds(&Annotation::Text {
            pos: Pt::new(10.0, 10.0),
            text: "iiiiii".into(),
            color: Rgba8::rgb(255, 255, 255),
            size: 20.0,
            bg: TextBg::None,
            mono: false,
        });
        let wide = annotation_bounds(&Annotation::Text {
            pos: Pt::new(10.0, 10.0),
            text: "WWWWWW".into(),
            color: Rgba8::rgb(255, 255, 255),
            size: 20.0,
            bg: TextBg::None,
            mono: false,
        });
        assert!(wide.w > narrow.w * 2.0);
    }

    #[test]
    fn annotation_resize_handles_work_for_boxes_arrows_text_strokes_and_steps() {
        // 1. Rect 8-way resize including aspect lock and flipping across opposite edge.
        let rect = Annotation::Rect {
            rect: RectF::new(100.0, 100.0, 120.0, 80.0),
            color: Rgba8::rgb(255, 0, 0),
            width: 3.0,
            fill: FillStyle::Outline,
            corner_radius: 0.0,
            dashed: false,
            shape: ShapeKind::Rect,
        };
        let handles = annotation_handles(&rect);
        assert_eq!(handles.len(), 8);
        assert_eq!(
            hit_test_annotation_handle(&rect, Pt::new(220.0, 180.0), 8.0),
            Some(AnnotationHandle::Box(Handle::SouthEast))
        );
        let resized = resize_annotation(
            &rect,
            AnnotationHandle::Box(Handle::SouthEast),
            Pt::new(220.0, 180.0),
            Pt::new(300.0, 240.0),
            false,
            1280.0,
            720.0,
        );
        let Annotation::Rect { rect: rr, .. } = resized else {
            panic!("expected Rect");
        };
        assert_eq!(rr, RectF::new(100.0, 100.0, 200.0, 140.0));

        // 2. Arrow 2-endpoint handles with 45-degree Shift snap.
        let arrow = Annotation::Arrow {
            from: Pt::new(100.0, 100.0),
            to: Pt::new(200.0, 100.0),
            color: Rgba8::rgb(255, 0, 0),
            width: 3.5,
            double_headed: false,
            dashed: false,
        };
        assert_eq!(annotation_handles(&arrow).len(), 2);
        let aimed = resize_annotation(
            &arrow,
            AnnotationHandle::ArrowEnd,
            Pt::new(200.0, 100.0),
            Pt::new(300.0, 112.0),
            true,
            1280.0,
            720.0,
        );
        let Annotation::Arrow { from, to, .. } = aimed else {
            panic!("expected Arrow");
        };
        assert_eq!(from, Pt::new(100.0, 100.0));
        assert!((to.y - 100.0).abs() < 1e-3 && to.x > 290.0);

        // 3. Text corner resize scales font size cleanly.
        let txt = Annotation::Text {
            pos: Pt::new(100.0, 100.0),
            text: "Scale me".into(),
            color: Rgba8::rgb(255, 255, 255),
            size: 18.0,
            bg: TextBg::DarkPill,
            mono: false,
        };
        let tb = annotation_bounds(&txt);
        let bigger_txt = resize_annotation(
            &txt,
            AnnotationHandle::Box(Handle::SouthEast),
            Pt::new(tb.right(), tb.bottom()),
            Pt::new(tb.x + tb.w * 2.0, tb.y + tb.h * 2.0),
            false,
            1280.0,
            720.0,
        );
        let Annotation::Text { size, .. } = bigger_txt else {
            panic!("expected Text");
        };
        assert!(size > 30.0 && size <= 72.0, "expected scaled text size, got {size}");

        // 4. Freehand & Step corner scaling.
        let stroke = Annotation::Freehand {
            points: vec![Pt::new(100.0, 100.0), Pt::new(150.0, 150.0)],
            color: Rgba8::rgb(0, 255, 0),
            width: 3.5,
            opacity: 1.0,
        };
        let sb = annotation_bounds(&stroke);
        let scaled_stroke = resize_annotation(
            &stroke,
            AnnotationHandle::Box(Handle::SouthEast),
            Pt::new(sb.right(), sb.bottom()),
            Pt::new(sb.x + sb.w * 2.0, sb.y + sb.h * 2.0),
            true,
            1280.0,
            720.0,
        );
        assert!(annotation_bounds(&scaled_stroke).w > sb.w * 1.5);

        let step = Annotation::Step {
            pos: Pt::new(200.0, 200.0),
            number: 1,
            color: Rgba8::rgb(255, 0, 0),
            radius: 14.0,
        };
        let big_step = resize_annotation(
            &step,
            AnnotationHandle::Box(Handle::SouthEast),
            Pt::new(214.0, 214.0),
            Pt::new(228.0, 228.0),
            false,
            1280.0,
            720.0,
        );
        let Annotation::Step { radius, .. } = big_step else {
            panic!("expected Step");
        };
        assert!((radius - 28.0).abs() < 1.0);
    }

    #[test]
    fn shared_shapes_and_transform_roundtrips_hold() {
        let rr = rounded_rect_polygon(RectF::new(10.0, 20.0, 100.0, 60.0), 8.0);
        assert!(rr.len() >= 16);
        let el = ellipse_polygon(RectF::new(0.0, 0.0, 80.0, 40.0), 24);
        assert_eq!(el.len(), 24);
        let dashes = dash_polyline(&[Pt::new(0.0, 0.0), Pt::new(100.0, 0.0)], false, 10.0, 10.0);
        assert_eq!(dashes.len(), 5);
        assert!(double_arrow_geometry(Pt::new(0.0, 0.0), Pt::new(100.0, 0.0), 3.5).is_some());

        // Ellipse hit-test excludes corners outside ellipse radius.
        let ell_ann = Annotation::Rect {
            rect: RectF::new(100.0, 100.0, 100.0, 100.0),
            color: Rgba8::rgb(255, 0, 0),
            width: 3.0,
            fill: FillStyle::Solid,
            corner_radius: 0.0,
            dashed: false,
            shape: ShapeKind::Ellipse,
        };
        assert!(hit_test_annotation(&ell_ann, Pt::new(150.0, 150.0), 4.0));
        assert!(!hit_test_annotation(&ell_ann, Pt::new(101.0, 101.0), 2.0));

        // 4x RotateCw transforms an Arrow back to its exact original endpoints.
        let orig = Annotation::Arrow {
            from: Pt::new(120.0, 140.0),
            to: Pt::new(340.0, 220.0),
            color: Rgba8::rgb(255, 0, 0),
            width: 3.5,
            double_headed: true,
            dashed: true,
        };
        let mut cur = orig.clone();
        let r0 = RectF::new(100.0, 100.0, 400.0, 200.0);
        let r1 = RectF::new(200.0, 50.0, 200.0, 400.0);
        let rects = [r0, r1, r0, r1, r0];
        for w in rects.windows(2) {
            transform_annotation_in_rect(&mut cur, TransformOp::RotateCw, w[0], w[1]);
        }
        let Annotation::Arrow { from, to, .. } = cur else {
            unreachable!();
        };
        let Annotation::Arrow {
            from: f0, to: t0, ..
        } = orig
        else {
            unreachable!();
        };
        assert!(from.dist(f0) < 1e-3 && to.dist(t0) < 1e-3);
    }
}
