//! Annotations: how large they are, what the pointer touches, and going from one space to another.
//!
//! An annotation is in points on the screen or in pixels of the picture. `unit` tells how many of
//! its own units a point of the tools is, for what has a fixed size: the head of a thin arrow, the
//! room around a text, the smallest and the largest sizes.

use super::region::{Handle, drag_box, opposite_corner, snap_to_45};
use super::shapes::{
    arrow_geometry, double_arrow_geometry, ellipse_polygon, point_to_segment_dist,
    rounded_rect_polygon,
};
use super::{Affine, Pt, RectF};
use crate::document::{Annotation, FillStyle, ShapeKind, TextBg};

/// The limits of the size of a text and of the radius of a step, in points of the tools.
pub const TEXT_SIZES: (f32, f32) = (11.0, 72.0);
pub const STEP_RADII: (f32, f32) = (10.0, 40.0);

impl Annotation {
    /// Goes the way of `map`, with its sizes in proportion. A text stays upright: when the picture
    /// is turned, it is its middle that stays on the same spot.
    pub fn go(&mut self, map: &Affine) {
        match self {
            Self::Arrow {
                from, to, width, ..
            } => {
                *from = map.point(*from);
                *to = map.point(*to);
                *width = map.size(*width);
            }
            Self::Rect {
                rect,
                width,
                corner_radius,
                ..
            } => {
                *rect = map.rect(*rect);
                *width = map.size(*width);
                *corner_radius = map.size(*corner_radius);
            }
            Self::Freehand { points, width, .. } | Self::Highlighter { points, width, .. } => {
                for point in points {
                    *point = map.point(*point);
                }
                *width = map.size(*width);
            }
            Self::Text {
                pos,
                text,
                size,
                mono,
                wrap,
                extent,
                ..
            } => {
                let (w, h) = text_extent(text, *size, *mono, *wrap, *extent);
                *pos = if map.turns() {
                    let middle = map.point(Pt::new(pos.x + w * 0.5, pos.y + h * 0.5));
                    Pt::new(middle.x - map.size(w) * 0.5, middle.y - map.size(h) * 0.5)
                } else {
                    map.point(*pos)
                };
                *size = map.size(*size);
                *wrap = wrap.map(|wrap| map.size(wrap));
                *extent = extent.map(|(w, h)| (map.size(w), map.size(h)));
            }
            Self::Step { pos, radius, .. } => {
                *pos = map.point(*pos);
                *radius = map.size(*radius);
            }
            Self::Redact { rect, .. }
            | Self::Spotlight { rect, .. }
            | Self::SmartErase { rect }
            | Self::Image { rect, .. } => *rect = map.rect(*rect),
        }
    }

    /// The points of a pen or marker stroke.
    pub fn points(&self) -> Option<&Vec<Pt>> {
        match self {
            Self::Freehand { points, .. } | Self::Highlighter { points, .. } => Some(points),
            _ => None,
        }
    }

    pub(crate) fn points_mut(&mut self) -> Option<&mut Vec<Pt>> {
        match self {
            Self::Freehand { points, .. } | Self::Highlighter { points, .. } => Some(points),
            _ => None,
        }
    }

    /// A copy, but for the points of a stroke, which can be thousands.
    pub(crate) fn without_points(&self) -> Self {
        match *self {
            Self::Freehand {
                color,
                width,
                opacity,
                ..
            } => Self::Freehand {
                points: Vec::new(),
                color,
                width,
                opacity,
            },
            Self::Highlighter {
                color,
                width,
                opacity,
                ..
            } => Self::Highlighter {
                points: Vec::new(),
                color,
                width,
                opacity,
            },
            _ => self.clone(),
        }
    }

    /// A text gets larger or smaller as a whole: its lines end where they did.
    pub(crate) fn resize_text(&mut self, new: f32) {
        if let Self::Text {
            size, wrap, extent, ..
        } = self
        {
            let factor = new / *size;
            *size = new;
            *wrap = wrap.map(|wrap| wrap * factor);
            *extent = extent.map(|(w, h)| (w * factor, h * factor));
        }
    }

    /// Whether the lines of a text would end where they do if they could be as wide as `room`.
    pub(crate) fn breaks_alike(&self, room: Option<f32>, unit: f32) -> bool {
        let Self::Text {
            text,
            size,
            mono,
            wrap,
            extent,
            ..
        } = self
        else {
            return true;
        };
        let same = match (*wrap, room) {
            (Some(wrap), Some(room)) => (wrap - room).abs() < unit * 0.5,
            (wrap, room) => wrap == room,
        };
        let (w, h) = text_extent(text, *size, *mono, *wrap, *extent);
        let line = (size / unit * 1.25).round() * unit;
        let is_whole = h < (text.lines().count() as f32 + 0.5) * line;
        same || is_whole && room.is_none_or(|room| w <= room)
    }
}

/// The room between a text and the edge of what is drawn behind it, or of what the pointer hits.
pub(crate) fn text_margin(bg: TextBg, unit: f32) -> (f32, f32) {
    let (across, down) = if bg == TextBg::None {
        (2.0, 2.0)
    } else {
        (8.0, 5.0)
    };
    (across * unit, down * unit)
}

/// The width and height of a text: measured, or estimated for IBM Plex.
fn text_extent(
    text: &str,
    size: f32,
    mono: bool,
    wrap: Option<f32>,
    measured: Option<(f32, f32)>,
) -> (f32, f32) {
    measured.unwrap_or_else(|| {
        // In sizes of the letters. There is always room for one of them on a line.
        let room = wrap.map_or(f32::INFINITY, |wrap| (wrap / size).max(1.0));
        let (mut widest, mut lines) = (1.0_f32, 0.0_f32);
        for line in text.lines() {
            lines += 1.0;
            let mut used = 0.0;
            for word in line.split_inclusive(' ') {
                let (word, space) = word.split_at(word.trim_end().len());
                let width = line_ems(word, mono);
                if used > 0.0 && used + width > room {
                    lines += 1.0;
                    used = 0.0;
                }
                used += width;
                if width > room {
                    // It goes on below as often as it has to.
                    let more = (width / room).ceil() - 1.0;
                    lines += more;
                    widest = room;
                    used -= more * room;
                }
                widest = widest.max(used);
                used += line_ems(space, mono);
            }
        }
        (widest * size, lines.max(1.0) * size * 1.25)
    })
}

fn line_ems(line: &str, mono: bool) -> f32 {
    if mono {
        return line.chars().count() as f32 * 0.6;
    }
    line.chars()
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
        .sum()
}

/// The two ends of the line of an arrow, and its heads, as it is drawn where a point is `unit` long.
fn arrow_parts(
    from: Pt,
    to: Pt,
    width: f32,
    double_headed: bool,
    unit: f32,
) -> (Pt, Pt, Vec<[Pt; 3]>) {
    let near = |p: Pt| Pt::new(p.x / unit, p.y / unit);
    let far = |p: Pt| Pt::new(p.x * unit, p.y * unit);
    let (a, b, thick) = (near(from), near(to), width / unit);
    let parts = if double_headed {
        double_arrow_geometry(a, b, thick)
            .map(|(start, end, first, last)| (start, end, vec![first, last]))
    } else {
        arrow_geometry(a, b, thick).map(|(end, head)| (a, end, vec![head]))
    };
    let Some((start, end, heads)) = parts else {
        return (from, to, Vec::new());
    };
    (
        far(start),
        far(end),
        heads.into_iter().map(|head| head.map(far)).collect(),
    )
}

fn bounds_of(points: impl IntoIterator<Item = Pt>) -> RectF {
    let mut points = points.into_iter();
    let Some(first) = points.next() else {
        return RectF::default();
    };
    let (low, high) = points.fold((first, first), |(low, high), p| {
        (
            Pt::new(low.x.min(p.x), low.y.min(p.y)),
            Pt::new(high.x.max(p.x), high.y.max(p.y)),
        )
    });
    RectF::from_points(low, high)
}

/// The box around everything an annotation draws.
pub fn annotation_bounds(ann: &Annotation, unit: f32) -> RectF {
    match ann {
        Annotation::Arrow {
            from,
            to,
            width,
            double_headed,
            ..
        } => {
            let (_, _, heads) = arrow_parts(*from, *to, *width, *double_headed, unit);
            bounds_of([*from, *to].into_iter().chain(heads.into_iter().flatten()))
                .grown((*width * 0.5).max(3.0 * unit))
        }
        Annotation::Rect { rect, width, .. } => rect.grown((*width * 0.5).max(unit)),
        Annotation::Freehand { points, width, .. }
        | Annotation::Highlighter { points, width, .. } => {
            bounds_of(points.iter().copied()).grown((*width * 0.55).max(4.0 * unit))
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
            mono,
            wrap,
            extent,
            ..
        } => {
            let (w, h) = text_extent(text, *size, *mono, *wrap, *extent);
            let (across, down) = text_margin(*bg, unit);
            RectF::new(
                pos.x - across,
                pos.y - down,
                w + across * 2.0,
                h + down * 2.0,
            )
        }
        Annotation::Step { pos, radius, .. } => RectF::new(pos.x, pos.y, 0.0, 0.0).grown(*radius),
    }
}

/// Interactive resize / endpoint handle on a selected annotation in `Select` mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnnotationHandle {
    /// A corner of the box, or an edge of what can be stretched one way.
    Box(Handle),
    /// Tail endpoint (`from`) of an `Annotation::Arrow`.
    ArrowStart,
    /// Tip endpoint (`to`) of an `Annotation::Arrow`.
    ArrowEnd,
}

/// The handles of what keeps its proportions.
const CORNERS: [Handle; 4] = [
    Handle::NorthWest,
    Handle::NorthEast,
    Handle::SouthEast,
    Handle::SouthWest,
];

/// The handles of an annotation and where they are.
pub fn annotation_handles(ann: &Annotation, unit: f32) -> Vec<(AnnotationHandle, Pt)> {
    let around = |handles: &[Handle], rect: RectF| {
        handles
            .iter()
            .map(|&h| (AnnotationHandle::Box(h), h.center(rect)))
            .collect()
    };
    match ann {
        Annotation::Arrow { from, to, .. } => {
            vec![
                (AnnotationHandle::ArrowStart, *from),
                (AnnotationHandle::ArrowEnd, *to),
            ]
        }
        Annotation::Rect { rect, .. }
        | Annotation::Redact { rect, .. }
        | Annotation::Spotlight { rect, .. }
        | Annotation::SmartErase { rect }
        | Annotation::Image { rect, .. } => around(&Handle::PERIMETER, *rect),
        Annotation::Text { .. }
        | Annotation::Freehand { .. }
        | Annotation::Highlighter { .. }
        | Annotation::Step { .. } => around(&CORNERS, annotation_bounds(ann, unit)),
    }
}

/// The handle of an annotation at `pt`, the nearest one within `radius`. On the inner side they
/// reach a quarter of the size at most, so that something small can still be moved.
pub fn hit_test_annotation_handle(
    ann: &Annotation,
    pt: Pt,
    radius: f32,
    unit: f32,
) -> Option<AnnotationHandle> {
    let inner = match ann {
        Annotation::Arrow { from, to, .. } => {
            let between = pt.dist(*from) + pt.dist(*to) < from.dist(*to) + radius;
            if between {
                from.dist(*to) / 4.0
            } else {
                radius
            }
        }
        _ => {
            let bounds = annotation_bounds(ann, unit);
            if bounds.contains(pt) {
                bounds.w.min(bounds.h) / 4.0
            } else {
                radius
            }
        }
    };
    annotation_handles(ann, unit)
        .into_iter()
        .map(|(handle, at)| (handle, pt.dist(at)))
        .filter(|(_, far)| *far <= radius.min(inner))
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(handle, _)| handle)
}

/// What an annotation becomes when one of its handles is dragged by `(dx, dy)`, always seen from
/// what it was at the press: nothing adds up on the way, and a drag of nothing changes nothing.
pub fn resize_annotation(
    original: &Annotation,
    handle: AnnotationHandle,
    (dx, dy): (f32, f32),
    keep_shape: bool,
    bounds: RectF,
    unit: f32,
) -> Annotation {
    let mut ann = original.clone();
    if (dx, dy) == (0.0, 0.0) {
        return ann;
    }
    match (&mut ann, handle) {
        (
            Annotation::Arrow { from, to, .. },
            AnnotationHandle::ArrowStart | AnnotationHandle::ArrowEnd,
        ) => {
            let (moved, other) = if handle == AnnotationHandle::ArrowStart {
                (from, *to)
            } else {
                (to, *from)
            };
            let end = bounds.nearest(Pt::new(moved.x + dx, moved.y + dy));
            *moved = if keep_shape {
                snap_to_45(other, end, bounds)
            } else {
                end
            };
        }
        (
            Annotation::Rect { rect, .. }
            | Annotation::Redact { rect, .. }
            | Annotation::Spotlight { rect, .. }
            | Annotation::SmartErase { rect },
            AnnotationHandle::Box(handle),
        ) => {
            let ratio = (keep_shape && !rect.is_empty()).then(|| rect.w / rect.h);
            *rect = drag_box(*rect, handle, dx, dy, ratio, bounds, 6.0 * unit);
        }
        (Annotation::Image { rect, .. }, AnnotationHandle::Box(handle)) => {
            let locked = (keep_shape || CORNERS.contains(&handle)) && !rect.is_empty();
            let ratio = locked.then(|| rect.w / rect.h);
            *rect = drag_box(*rect, handle, dx, dy, ratio, bounds, 6.0 * unit);
        }
        (Annotation::Text { size, .. }, AnnotationHandle::Box(handle)) => {
            let fixed = opposite_corner(annotation_bounds(original, unit), handle);
            let factor = pull(annotation_bounds(original, unit), handle, dx, dy);
            let new = (*size * factor).clamp(TEXT_SIZES.0 * unit, TEXT_SIZES.1 * unit);
            ann.resize_text(new);
            let corner = opposite_corner(annotation_bounds(&ann, unit), handle);
            ann.go(&Affine::moving(
                f64::from(fixed.x - corner.x),
                f64::from(fixed.y - corner.y),
            ));
        }
        (Annotation::Step { radius, .. }, AnnotationHandle::Box(handle)) => {
            // It grows from its middle: half the way of the opposite corner.
            let factor = 2.0 * pull(annotation_bounds(original, unit), handle, dx, dy) - 1.0;
            *radius = (*radius * factor).clamp(STEP_RADII.0 * unit, STEP_RADII.1 * unit);
        }
        (
            Annotation::Freehand { points, .. } | Annotation::Highlighter { points, .. },
            AnnotationHandle::Box(h),
        ) => {
            let bounds = annotation_bounds(original, unit);
            let (fixed, corner) = (opposite_corner(bounds, h), h.center(bounds));
            let factor = |by: f32, size: f32| (1.0 + by / size).clamp(0.15, 6.0);
            let (mut sx, mut sy) = (
                factor(dx, corner.x - fixed.x),
                factor(dy, corner.y - fixed.y),
            );
            if keep_shape {
                sx = pull(bounds, h, dx, dy).clamp(0.15, 6.0);
                sy = sx;
            }
            for p in points {
                *p = Pt::new(
                    fixed.x + (p.x - fixed.x) * sx,
                    fixed.y + (p.y - fixed.y) * sy,
                );
            }
        }
        _ => {}
    }
    ann
}

/// How much larger a box gets when its corner is pulled by `(dx, dy)` away from the opposite one.
fn pull(bounds: RectF, corner: Handle, dx: f32, dy: f32) -> f32 {
    let (at, fixed) = (corner.center(bounds), opposite_corner(bounds, corner));
    let (w, h) = (at.x - fixed.x, at.y - fixed.y);
    (1.0 + (dx * w + dy * h) / (w * w + h * h)).max(0.0)
}

/// How the pointer meets an annotation, from what it means first to what it means last.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Touch {
    On,
    /// In the middle of a tinted shape. There is ink, but what is below can be seen.
    Tint,
    /// In the middle of a spotlight, or of what a redaction leaves to be seen. There is nothing.
    Through,
}

/// Whether the pointer at `pt` touches what `ann` draws. Lines are caught from `tolerance` away.
pub fn touch(ann: &Annotation, pt: Pt, tolerance: f32, unit: f32) -> Option<Touch> {
    let mut middle = Touch::On;
    let far = match ann {
        Annotation::Arrow {
            from,
            to,
            width,
            double_headed,
            ..
        } => {
            let (start, end, heads) = arrow_parts(*from, *to, *width, *double_headed, unit);
            let head = heads
                .iter()
                .map(|head| to_polygon(head, pt))
                .fold(f32::INFINITY, f32::min);
            (point_to_segment_dist(pt, start, end) - width * 0.5).min(head)
        }
        Annotation::Rect {
            rect,
            width,
            fill,
            shape,
            corner_radius,
            ..
        } => {
            let outline = match shape {
                ShapeKind::Rect => rounded_rect_polygon(*rect, *corner_radius),
                ShapeKind::Ellipse => ellipse_polygon(*rect, 48),
            };
            let to_edge = if outline.is_empty() {
                pt.dist(rect.center())
            } else {
                to_polygon(&outline, pt)
            };
            let to_line = to_edge.abs() - width * 0.5;
            if *fill == FillStyle::Tinted && to_line > tolerance {
                middle = Touch::Tint;
            }
            if *fill == FillStyle::Outline {
                to_line
            } else {
                to_edge.min(to_line)
            }
        }
        Annotation::Freehand { points, width, .. }
        | Annotation::Highlighter { points, width, .. } => {
            let line = points
                .windows(2)
                .map(|w| point_to_segment_dist(pt, w[0], w[1]));
            let dot = points.first().map_or(f32::INFINITY, |p| pt.dist(*p));
            line.fold(dot, f32::min) - width * 0.5
        }
        Annotation::Step { pos, radius, .. } => pt.dist(*pos) - radius + tolerance * 0.5,
        Annotation::Redact { rect, .. }
        | Annotation::Spotlight { rect, .. }
        | Annotation::SmartErase { rect }
        | Annotation::Image { rect, .. } => {
            let hollow = matches!(
                ann,
                Annotation::Spotlight { .. } | Annotation::Redact { inverse: true, .. }
            );
            let border = tolerance.min(rect.w.min(rect.h) / 4.0);
            if hollow && rect.grown(-border).contains(pt) {
                middle = Touch::Through;
            }
            return rect.contains(pt).then_some(middle);
        }
        Annotation::Text { .. } => {
            return annotation_bounds(ann, unit)
                .contains(pt)
                .then_some(Touch::On);
        }
    };
    (far <= tolerance).then_some(middle)
}

/// How far `pt` is from the outline of a polygon without dents. Inside it is less than nothing.
fn to_polygon(outline: &[Pt], pt: Pt) -> f32 {
    let mut far = f32::INFINITY;
    let (mut left, mut right) = (false, false);
    for (i, &a) in outline.iter().enumerate() {
        let b = outline[(i + 1) % outline.len()];
        far = far.min(point_to_segment_dist(pt, a, b));
        let side = (b.x - a.x) * (pt.y - a.y) - (b.y - a.y) * (pt.x - a.x);
        left |= side < 0.0;
        right |= side > 0.0;
    }
    // Inside is on the same side of every edge.
    if left && right { far } else { -far }
}
