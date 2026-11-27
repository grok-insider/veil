//! Coordinate geometry, monitor scaling/transform math, resize handles, and
//! smart HUD placement (floating action bar + magnifying loupe).

use serde::{Deserialize, Serialize};

/// 2D point in logical display points (or canvas coordinates).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Pt {
    pub x: f32,
    pub y: f32,
}

impl Pt {
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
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
    // Edge bands (easier to grab than a single tiny point on wide selections).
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
        let inside_y = (crop.bottom() - bar_h - GAP).clamp(EDGE, (view_h - bar_h - EDGE).max(EDGE));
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
}
