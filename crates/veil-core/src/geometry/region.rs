//! Regions: their handles, what dragging them does, the veil around them and the panels beside them.

use super::{Pt, RectF};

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

/// Which handle of `rect` is at `p`: a corner, an edge, or its inside to move it. Edges are caught
/// from `radius` away, and on the inner side from no farther than a quarter of the size, so that a
/// small region has a middle to move it by.
pub fn hit_test_crop(rect: RectF, p: Pt, radius: f32) -> Option<Handle> {
    if rect.is_empty() || !rect.grown(radius).contains(p) {
        return None;
    }
    let near = |at: f32, low: f32, size: f32| {
        let inner = radius.min(size / 4.0);
        (at <= low + inner, at >= low + size - inner)
    };
    Some(
        match (near(p.x, rect.x, rect.w), near(p.y, rect.y, rect.h)) {
            ((true, _), (true, _)) => Handle::NorthWest,
            ((_, true), (true, _)) => Handle::NorthEast,
            ((true, _), (_, true)) => Handle::SouthWest,
            ((_, true), (_, true)) => Handle::SouthEast,
            ((true, _), _) => Handle::West,
            ((_, true), _) => Handle::East,
            (_, (true, _)) => Handle::North,
            (_, (_, true)) => Handle::South,
            _ => Handle::Move,
        },
    )
}

/// One axis of a box that starts at `fixed` and goes to `to`: which way it goes, and how far it can
/// before it leaves `low..high`. It goes the other way when there is no room for `least`.
fn way(fixed: f32, to: f32, low: f32, high: f32, least: f32) -> (f32, f32) {
    let (up, down) = (high - fixed, fixed - low);
    if (to >= fixed && up >= least) || down < least {
        (1.0, up.max(0.0))
    } else {
        (-1.0, down.max(0.0))
    }
}

/// The box from the corner `fixed` to the pointer at `to`, inside `bounds` and at least `least` wide
/// and high. With a `ratio` of width to height it is as large as it takes to reach the pointer.
pub fn box_between(fixed: Pt, to: Pt, ratio: Option<f32>, bounds: RectF, least: f32) -> RectF {
    let (least_w, least_h) =
        ratio.map_or((least, least), |r| (least * r.max(1.0), least / r.min(1.0)));
    let (sx, room_x) = way(fixed.x, to.x, bounds.x, bounds.right(), least_w);
    let (sy, room_y) = way(fixed.y, to.y, bounds.y, bounds.bottom(), least_h);
    let mut w = (to.x - fixed.x).abs().max(least_w);
    let mut h = (to.y - fixed.y).abs().max(least_h);
    if let Some(ratio) = ratio {
        w = w.max(h * ratio).min(room_x).min(room_y * ratio);
        h = w / ratio;
    }
    let far = Pt::new(fixed.x + sx * w.min(room_x), fixed.y + sy * h.min(room_y));
    RectF::from_points(fixed, far)
}

/// The box after `handle` was dragged by `(dx, dy)`. It turns over when the handle crosses to the
/// other side. With a `ratio`, dragging an edge widens it on both sides of its middle.
pub fn drag_box(
    from: RectF,
    handle: Handle,
    dx: f32,
    dy: f32,
    ratio: Option<f32>,
    bounds: RectF,
    least: f32,
) -> RectF {
    let corner = handle.center(from);
    let to = bounds.nearest(Pt::new(corner.x + dx, corner.y + dy));
    let middle = from.center();
    let edge = |fixed: Pt| {
        let across = matches!(handle, Handle::East | Handle::West);
        let end = if across {
            Pt::new(to.x, fixed.y)
        } else {
            Pt::new(fixed.x, to.y)
        };
        let free = box_between(fixed, end, None, bounds, least);
        match ratio {
            None if across => RectF::new(free.x, from.y, free.w, from.h),
            None => RectF::new(from.x, free.y, from.w, free.h),
            Some(ratio) => {
                let w = if across { free.w } else { free.h * ratio };
                let w = w
                    .max(least * ratio.max(1.0))
                    .min(bounds.w)
                    .min(bounds.h * ratio);
                let h = w / ratio;
                // What does not move is the fixed edge, and the middle of the other axis.
                let x = if !across {
                    middle.x - w * 0.5
                } else if free.x < fixed.x {
                    fixed.x - w
                } else {
                    fixed.x
                };
                let y = if across {
                    middle.y - h * 0.5
                } else if free.y < fixed.y {
                    fixed.y - h
                } else {
                    fixed.y
                };
                RectF::new(x, y, w, h).moved_inside(bounds)
            }
        }
    };
    match handle {
        Handle::Move => RectF::new(from.x + dx, from.y + dy, from.w, from.h).moved_inside(bounds),
        Handle::North => edge(Pt::new(middle.x, from.bottom())),
        Handle::South => edge(Pt::new(middle.x, from.y)),
        Handle::West => edge(Pt::new(from.right(), middle.y)),
        Handle::East => edge(Pt::new(from.x, middle.y)),
        _ => box_between(opposite_corner(from, handle), to, ratio, bounds, least),
    }
}

pub(super) fn opposite_corner(rect: RectF, corner: Handle) -> Pt {
    let c = corner.center(rect);
    Pt::new(rect.x + rect.right() - c.x, rect.y + rect.bottom() - c.y)
}

/// The end of a line from `from` to `to` turned to the nearest multiple of 45 degrees. A line that
/// starts in `bounds` is no longer than there is room for in them.
pub fn snap_to_45(from: Pt, to: Pt, bounds: RectF) -> Pt {
    let (dx, dy) = (to.x - from.x, to.y - from.y);
    let length = from.dist(to);
    if length < 1e-3 {
        return to;
    }
    let eighths = (dy.atan2(dx) / std::f32::consts::FRAC_PI_4).round();
    let (sin, cos) = (eighths * std::f32::consts::FRAC_PI_4).sin_cos();
    let room = |at: f32, way: f32, low: f32, high: f32| {
        if at < low || at > high || way.abs() < 1e-3 {
            f32::INFINITY
        } else {
            (if way > 0.0 { high - at } else { low - at }) / way
        }
    };
    let length = length
        .min(room(from.x, cos, bounds.x, bounds.right()))
        .min(room(from.y, sin, bounds.y, bounds.bottom()));
    bounds.nearest(Pt::new(from.x + length * cos, from.y + length * sin))
}

/// The veil around the regions, on a screen of `vw` by `vh` points: rectangles that cover all but
/// them and have nothing in common, so that it is as dark everywhere.
pub fn compute_veil_quads(regions: &[RectF], vw: f32, vh: f32) -> Vec<RectF> {
    /// Edges nearer to each other than this are one and the same, but for the rounding.
    const SAME: f32 = 0.01;
    if vw <= 0.0 || vh <= 0.0 {
        return Vec::new();
    }
    let clipped: Vec<RectF> = regions
        .iter()
        .map(|region| region.clamped(vw, vh))
        .filter(|region| !region.is_empty())
        .collect();
    let mut edges: Vec<f32> = clipped
        .iter()
        .flat_map(|region| [region.y, region.bottom()])
        .chain([0.0, vh])
        .collect();
    edges.sort_by(f32::total_cmp);
    edges.dedup_by(|edge, last| *edge - *last < SAME);

    let mut quads = Vec::new();
    for band in edges.windows(2) {
        let (y, h) = (band[0], band[1] - band[0]);
        let middle = y + h * 0.5;
        let mut open: Vec<(f32, f32)> = clipped
            .iter()
            .filter(|region| region.y <= middle && region.bottom() >= middle)
            .map(|region| (region.x, region.right()))
            .collect();
        open.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut dark_from = 0.0_f32;
        for (from, to) in open.into_iter().chain([(vw, vw)]) {
            if from - dark_from > SAME {
                quads.push(RectF::new(dark_from, y, from - dark_from, h));
            }
            dark_from = dark_from.max(to);
        }
    }
    quads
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
/// Below it there is room for what is told about its buttons, which would
/// otherwise go over the ones above.
pub fn place_toolbar(
    crop: RectF,
    bar_w: f32,
    bar_h: f32,
    view_w: f32,
    view_h: f32,
) -> ToolbarAnchor {
    const GAP: f32 = 10.0;
    const EDGE: f32 = 10.0;
    const TIP: f32 = 32.0;

    let preferred_x = crop.right() - bar_w;
    let x = preferred_x.clamp(EDGE, (view_w - bar_w - EDGE).max(EDGE));

    if crop.bottom() + GAP + bar_h + TIP <= view_h {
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
        let inside_y = (crop.bottom() - bar_h - GAP).clamp(EDGE, (view_h - bar_h - TIP).max(EDGE));
        ToolbarAnchor {
            x: inside_x,
            y: inside_y,
            placement: ToolbarPlacement::InsideBottom,
        }
    }
}
