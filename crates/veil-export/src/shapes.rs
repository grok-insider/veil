//! The outlines of arrows, boxes, strokes and badges.
//!
//! They are worked out in points, as on the screen, and enlarged to pixels afterwards. What has a
//! smallest or a largest size has the same one on every screen that way.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use veil_core::geometry::{arrow_geometry, dash_polyline, double_arrow_geometry, stroke_outlines};
use veil_core::{Annotation, FillStyle, Pt, RectF, Rgba8, ShapeKind};

use crate::area::{Area, Canvas};
use crate::blend::{Marker, mark, over};
use crate::fill::{Outline, fill};
use crate::tiles::{SIDE, Tiles};

/// Something of one colour.
pub(crate) struct Shape {
    outlines: Vec<Outline>,
    color: [u8; 3],
    alpha: u8,
}

/// The outlines of an arrow, a box or a stroke with their colours, from the lowest up, with `unit`
/// pixels to a point. They are what goes into the file, for a screen that shows a layer while it
/// is still being drawn. What is inside goes by the way around: clockwise is in, back is out.
pub fn outlines(annotation: &Annotation, unit: f32) -> Vec<(Vec<Vec<Pt>>, Rgba8)> {
    let shapes = shapes(annotation, unit, 1.0).into_iter();
    shapes
        .map(|shape| {
            let [r, g, b] = shape.color;
            let outlines = shape.outlines.into_iter().map(|outline| outline.points);
            (outlines.collect(), Rgba8::new(r, g, b, shape.alpha))
        })
        .collect()
}

impl Shape {
    fn new(outlines: Vec<Vec<Pt>>, color: Rgba8, opacity: f32) -> Self {
        Self {
            outlines: outlines.into_iter().map(Outline::new).collect(),
            color: [color.r, color.g, color.b],
            alpha: (f32::from(color.a) * opacity).round() as u8,
        }
    }

    /// All the pixels it may be in.
    pub fn area(&self) -> Area {
        let areas = self.outlines.iter().map(|outline| outline.area);
        areas.fold(Area::default(), Area::joined)
    }

    pub fn paint(&self, canvas: &mut Canvas<'_>, clip: Area, marker: Option<Marker>) {
        let (outlines, alpha) = (self.outlines.iter(), u32::from(self.alpha));
        fill(outlines, clip.and(canvas.area), |y, x, covered| {
            let row = canvas.row_mut(y, x, x + covered.len() as i32);
            for (pixel, covered) in row.iter_mut().zip(covered).filter(|(_, share)| **share > 0) {
                let strength = alpha * u32::from(*covered);
                match marker {
                    Some(marker) => mark(pixel, self.color, strength, marker),
                    None => over(pixel, self.color, strength),
                }
            }
        });
    }

    /// Whether most of what is below it is light or dark.
    pub fn surface(&self, canvas: &Canvas<'_>) -> Marker {
        let (mut light, mut all) = (0u64, 0u64);
        fill(self.outlines.iter(), canvas.area, |y, x, covered| {
            let row = canvas.row(y, x, x + covered.len() as i32);
            for ([r, g, b, a], covered) in row.iter().zip(covered) {
                let share = u64::from(*covered) * u64::from(*a);
                let luma = 299 * u32::from(*r) + 587 * u32::from(*g) + 114 * u32::from(*b);
                all += share;
                light += if luma > 127_500 { share } else { 0 };
            }
        });
        if light * 2 < all {
            Marker::OnDark
        } else {
            Marker::OnLight
        }
    }

    /// Mark where it is. The parts of a long stroke may each have a little room around them.
    pub fn mark(&self, tiles: &mut Tiles) {
        let is_large = |outline: &&Outline| {
            let area = outline.area;
            area.width().max(area.height()) > SIDE as usize
        };
        for outline in self.outlines.iter().filter(|outline| !is_large(outline)) {
            tiles.mark(outline.area);
        }
        let large = self.outlines.iter().filter(is_large);
        fill(large, tiles.area, |y, x, covered| {
            tiles.mark_row(y, x, covered);
        });
    }
}

/// What there is to draw for a layer made of shapes, from the lowest up.
pub(crate) fn shapes(annotation: &Annotation, unit: f32, opacity: f32) -> Vec<Shape> {
    let pen = Pen { unit };
    match annotation {
        Annotation::Arrow {
            from,
            to,
            color,
            width,
            double_headed,
            dashed,
        } => {
            let (from, to, width) = (pen.point(*from), pen.point(*to), width / unit);
            let arrow = if *double_headed {
                double_arrow_geometry(from, to, width)
                    .map(|(start, end, head, other)| (start, end, vec![head.into(), other.into()]))
            } else {
                arrow_geometry(from, to, width).map(|(end, head)| (from, end, vec![head.into()]))
            };
            let Some((start, end, heads)) = arrow else {
                return Vec::new();
            };
            let mut outlines = if *dashed {
                pen.dashes(&[start, end], false, width)
            } else {
                vec![pen.stroke(&[start, end], width)]
            };
            outlines.extend(heads.into_iter().map(clockwise));
            vec![Shape::new(pen.pixels(outlines), *color, opacity)]
        }
        Annotation::Rect {
            rect,
            color,
            width,
            fill,
            corner_radius,
            dashed,
            shape,
        } => {
            if !(rect.w >= 1.0 && rect.h >= 1.0) {
                return Vec::new();
            }
            let (at, width) = (pen.point(Pt::new(rect.x, rect.y)), width / unit);
            let rect = RectF::new(at.x, at.y, rect.w / unit, rect.h / unit);
            let edge = |out: f32| match shape {
                ShapeKind::Rect => pen.rounded(rect, *corner_radius / unit, out),
                ShapeKind::Ellipse => pen.ellipse(rect, out),
            };
            if *fill == FillStyle::Solid {
                return vec![Shape::new(pen.pixels(vec![edge(0.0)]), *color, opacity)];
            }
            let mut inside = edge(if *dashed { 0.0 } else { -width / 2.0 });
            let tint = (*fill == FillStyle::Tinted).then(|| {
                let tint = Rgba8 { a: 48, ..*color };
                Shape::new(pen.pixels(vec![inside.clone()]), tint, opacity)
            });
            let line = if *dashed {
                pen.dashes(&inside, true, width)
            } else {
                inside.reverse();
                vec![edge(width / 2.0), inside]
            };
            tint.into_iter()
                .chain([Shape::new(pen.pixels(line), *color, opacity)])
                .collect()
        }
        // Nothing about them has a smallest size, so they are the same worked out in pixels.
        Annotation::Freehand {
            points,
            color,
            width,
            opacity: own,
        }
        | Annotation::Highlighter {
            points,
            color,
            width,
            opacity: own,
        } => vec![Shape::new(
            stroke_outlines(points, *width),
            *color,
            own * opacity,
        )],
        _ => Vec::new(),
    }
}

/// A disc of `radius` pixels.
pub(crate) fn disc(center: Pt, radius: f32, color: Rgba8) -> Shape {
    let pen = Pen { unit: 1.0 };
    let outline = pen.arc(center, radius, 0.0, TAU).collect();
    Shape::new(vec![outline], color, 1.0)
}

/// A box with round corners, all in pixels.
pub(crate) fn plate(rect: RectF, radius: f32, color: Rgba8) -> Shape {
    let outline = Pen { unit: 1.0 }.rounded(rect, radius, 0.0);
    Shape::new(vec![outline], color, 1.0)
}

/// Draws in points.
struct Pen {
    unit: f32,
}

impl Pen {
    fn point(&self, pixel: Pt) -> Pt {
        Pt::new(pixel.x / self.unit, pixel.y / self.unit)
    }

    fn pixels(&self, mut outlines: Vec<Vec<Pt>>) -> Vec<Vec<Pt>> {
        for point in outlines.iter_mut().flatten() {
            *point = Pt::new(point.x * self.unit, point.y * self.unit);
        }
        outlines
    }

    /// The way around `center` between two angles, in steps too small to be seen as such.
    fn arc(&self, center: Pt, radius: f32, from: f32, to: f32) -> impl Iterator<Item = Pt> + use<> {
        /// How far the middle of a step may be from the circle, in pixels.
        const OFF: f32 = 0.05;
        let radius = radius.max(0.0);
        let step = (8.0 * OFF / (radius * self.unit).max(1.0)).sqrt();
        let steps = ((to - from).abs() / step).ceil().clamp(1.0, 1024.0) as u32;
        (0..=steps).map(move |step| {
            let (sin, cos) = (from + (to - from) * step as f32 / steps as f32).sin_cos();
            Pt::new(center.x + radius * cos, center.y + radius * sin)
        })
    }

    /// A rectangle whose sides are moved outwards by `out`, and its corners with them.
    fn rounded(&self, rect: RectF, radius: f32, out: f32) -> Vec<Pt> {
        let (left, top) = (rect.x - out, rect.y - out);
        let (right, bottom) = (rect.right() + out, rect.bottom() + out);
        let half = (right - left).min(bottom - top) / 2.0;
        if half.is_nan() || half <= 0.0 {
            return Vec::new();
        }
        let corner = radius.min(rect.w / 2.0).min(rect.h / 2.0);
        let radius = if corner > 0.5 {
            (corner + out).clamp(0.0, half)
        } else {
            0.0
        };
        [
            (right - radius, top + radius, -FRAC_PI_2),
            (right - radius, bottom - radius, 0.0),
            (left + radius, bottom - radius, FRAC_PI_2),
            (left + radius, top + radius, PI),
        ]
        .into_iter()
        .flat_map(|(x, y, from)| self.arc(Pt::new(x, y), radius, from, from + FRAC_PI_2))
        .collect()
    }

    /// The ellipse in `rect`, or the line that is `out` outside of it all around.
    fn ellipse(&self, rect: RectF, out: f32) -> Vec<Pt> {
        let (rx, ry) = (rect.w / 2.0, rect.h / 2.0);
        if rx.min(ry) + out <= 0.0 {
            return Vec::new();
        }
        let center = Pt::new(rect.x + rx, rect.y + ry);
        self.arc(Pt::new(0.0, 0.0), rx.max(ry), 0.0, TAU)
            .map(|round| {
                let (cos, sin) = (round.x / rx.max(ry), round.y / rx.max(ry));
                let (across, down) = (cos * ry, sin * rx);
                let out = out / across.hypot(down).max(f32::MIN_POSITIVE);
                Pt::new(
                    center.x + cos * rx + across * out,
                    center.y + sin * ry + down * out,
                )
            })
            .collect()
    }

    fn dashes(&self, points: &[Pt], closed: bool, width: f32) -> Vec<Vec<Pt>> {
        let (dash, gap) = ((width * 2.5).max(8.0), (width * 1.8).max(6.0));
        let mut dashes: Vec<Vec<Pt>> = Vec::new();
        for (from, to) in dash_polyline(points, closed, dash, gap) {
            // Around a corner a dash comes in pieces.
            match dashes.last_mut() {
                Some(dash) if dash.last().is_some_and(|end| end.dist(from) < 0.01) => dash.push(to),
                _ => dashes.push(vec![from, to]),
            }
        }
        dashes.iter().map(|dash| self.stroke(dash, width)).collect()
    }

    /// The outline of a line along `points` with round corners and ends.
    fn stroke(&self, points: &[Pt], width: f32) -> Vec<Pt> {
        let half = width / 2.0;
        let mut outline = Vec::new();
        let back = points.iter().rev().skip(1);
        let mut way = points.iter().chain(back).copied().peekable();
        let Some(mut at) = way.next() else {
            return outline;
        };
        let start = at;
        let angle = |from: Pt, to: Pt| (to.y - from.y).atan2(to.x - from.x);
        let side = |at: Pt, angle: f32| {
            let (sin, cos) = (angle - FRAC_PI_2).sin_cos();
            Pt::new(at.x + half * cos, at.y + half * sin)
        };
        let first = way.peek().map_or(0.0, |next| angle(start, *next));
        // There and back on the left hand side, with a turn around every point on the way.
        while let Some(next) = way.next() {
            let along = angle(at, next);
            let after = way.peek().map_or(first, |after| angle(next, *after));
            outline.extend([side(at, along), side(next, along)]);
            let turn = (after - along).rem_euclid(TAU);
            if turn <= PI + 1e-3 {
                let from = along - FRAC_PI_2;
                outline.extend(self.arc(next, half, from, from + turn));
            } else {
                // On the inner side of a corner.
                outline.push(next);
            }
            at = next;
        }
        outline
    }
}

/// `outline` the way around that a clock goes.
fn clockwise(mut outline: Vec<Pt>) -> Vec<Pt> {
    let after = outline.iter().skip(1).chain(outline.first());
    let area: f32 = outline
        .iter()
        .zip(after)
        .map(|(a, b)| a.x * b.y - b.x * a.y)
        .sum();
    if area < 0.0 {
        outline.reverse();
    }
    outline
}
