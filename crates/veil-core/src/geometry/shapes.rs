//! The outlines of arrows, boxes, ellipses, dashes and strokes, the same on the screen and in the file.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use super::{Pt, RectF};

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
pub fn double_arrow_geometry(from: Pt, to: Pt, width: f32) -> Option<(Pt, Pt, [Pt; 3], [Pt; 3])> {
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
        (
            Pt::new(rect.right() - r, rect.y + r),
            -std::f32::consts::FRAC_PI_2,
            0.0,
        ),
        (
            Pt::new(rect.right() - r, rect.bottom() - r),
            0.0,
            std::f32::consts::FRAC_PI_2,
        ),
        (
            Pt::new(rect.x + r, rect.bottom() - r),
            std::f32::consts::FRAC_PI_2,
            std::f32::consts::PI,
        ),
        (
            Pt::new(rect.x + r, rect.y + r),
            std::f32::consts::PI,
            std::f32::consts::PI * 1.5,
        ),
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

/// The dashes along a line, `dash` long and `gap` apart, each from one point to another. A corner
/// breaks a dash in two, and what is left of it goes on after the corner.
pub fn dash_polyline(points: &[Pt], closed: bool, dash: f32, gap: f32) -> Vec<(Pt, Pt)> {
    /// What remains of a dash or of an edge below this is rounding.
    const NOTHING: f32 = 1e-3;
    if points.len() < 2 {
        return Vec::new();
    }
    let lengths = [dash.max(2.0), gap.max(2.0)];
    let mut in_gap = 0;
    let mut left = lengths[in_gap];
    let mut dashes = Vec::new();
    let edges = if closed {
        points.len()
    } else {
        points.len() - 1
    };
    for i in 0..edges {
        let (a, b) = (points[i], points[(i + 1) % points.len()]);
        let length = a.dist(b);
        if !length.is_finite() || length < NOTHING {
            continue;
        }
        let mut along = 0.0;
        // It counts down what is left instead of asking where in the pattern it is: a remainder
        // that rounds to just below a boundary would give steps too short to move at all.
        while length - along > NOTHING {
            let step = left.min(length - along);
            if in_gap == 0 && step >= 0.5 {
                dashes.push((
                    lerp_pt(a, b, along / length),
                    lerp_pt(a, b, (along + step) / length),
                ));
            }
            along += step;
            left -= step;
            if left <= NOTHING {
                in_gap ^= 1;
                left = lengths[in_gap];
            }
        }
    }
    dashes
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

fn lerp_pt(a: Pt, b: Pt, t: f32) -> Pt {
    Pt::new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t)
}

/// The outlines of a stroke `width` wide along `points`, with round ends and corners. Fill them
/// together, by the non-zero rule: they overlap wherever the stroke turns in less room than it is
/// wide, and nothing gets darker there.
///
/// A stroke that is cut at one of its points looks the same as in one piece, so one that is still
/// being drawn can be outlined a few dozen points at a time.
pub fn stroke_outlines(points: &[Pt], width: f32) -> Vec<Vec<Pt>> {
    let r = width.max(0.1) * 0.5;
    let mut line: Vec<Pt> = Vec::with_capacity(points.len());
    for &p in points {
        if line.last().is_none_or(|last| last.dist(p) > r * 1e-3) {
            line.push(p);
        }
    }
    let Some(&first) = line.first() else {
        return Vec::new();
    };
    if line.len() == 1 {
        let mut dot = Vec::new();
        arc(&mut dot, first, r, 0.0, TAU);
        return vec![dot];
    }
    let angle = |i: usize| (line[i + 1].y - line[i].y).atan2(line[i + 1].x - line[i].x);
    let mut outlines = Vec::new();
    // One side in the order of the line, and the other one to be put backwards behind it.
    let (mut there, mut back) = (Vec::new(), Vec::new());
    let mut ahead = angle(0);
    arc(&mut there, first, r, ahead + FRAC_PI_2, PI);
    let mut length = first.dist(line[1]);
    // How much of the inner side of an edge the corner before it takes away.
    let mut taken = 0.0;
    for i in 1..line.len() {
        let corner = line[i];
        let next = line.get(i + 1).map(|p| (angle(i), corner.dist(*p)));
        if let Some((next, next_length)) = next {
            let turn = (next - ahead + PI).rem_euclid(TAU) - PI;
            let takes = r * (turn.abs() * 0.5).tan();
            if turn.abs() < FRAC_PI_2 && taken + takes < length && takes < next_length {
                let side = if turn > 0.0 { FRAC_PI_2 } else { -FRAC_PI_2 };
                let reach = r / (turn * 0.5).cos();
                let (inner, outer) = if turn > 0.0 {
                    (&mut back, &mut there)
                } else {
                    (&mut there, &mut back)
                };
                inner.push(around(corner, ahead + turn * 0.5 + side, reach));
                if turn.abs() <= STEP {
                    outer.push(around(corner, ahead + turn * 0.5 - side, reach));
                } else {
                    arc(outer, corner, r, ahead - side, turn);
                }
                (ahead, length, taken) = (next, next_length, takes);
                continue;
            }
        }
        // The line ends, or there is no room for the inner side of the corner, and it would turn
        // over and leave a hole. It ends round, and goes on from there as another outline.
        arc(&mut there, corner, r, ahead - FRAC_PI_2, PI);
        there.extend(back.drain(..).rev());
        outlines.push(std::mem::take(&mut there));
        if let Some((next, next_length)) = next {
            arc(&mut there, corner, r, next + FRAC_PI_2, PI);
            (ahead, length, taken) = (next, next_length, 0.0);
        }
    }
    outlines
}

/// The angle from one point of an arc to the next. It cannot be seen that they are straight between.
const STEP: f32 = PI / 18.0;

fn around(center: Pt, angle: f32, r: f32) -> Pt {
    let (sin, cos) = angle.sin_cos();
    Pt::new(center.x + r * cos, center.y + r * sin)
}

fn arc(to: &mut Vec<Pt>, center: Pt, r: f32, from: f32, turn: f32) {
    let steps = (turn.abs() / STEP).ceil().max(1.0);
    to.extend((0..=steps as usize).map(|i| around(center, from + turn * i as f32 / steps, r)));
}

/// Leaves out the points that are less than `error` away from the line through the others.
pub fn reduce_line(points: &[Pt], error: f32) -> Vec<Pt> {
    /// The line is looked at in parts of this many points, which bounds the work: a line can be made
    /// so that every point is compared with every other.
    const PART: usize = 512;
    let Some(last) = points.len().checked_sub(1) else {
        return Vec::new();
    };
    let mut keep = vec![false; points.len()];
    let mut parts: Vec<(usize, usize)> = (0..last)
        .step_by(PART)
        .map(|from| (from, (from + PART).min(last)))
        .collect();
    keep[0] = true;
    while let Some((from, to)) = parts.pop() {
        keep[to] = true;
        let farthest = (from + 1..to)
            .map(|i| {
                (
                    i,
                    point_to_segment_dist(points[i], points[from], points[to]),
                )
            })
            .max_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((i, far)) = farthest
            && far > error
        {
            parts.extend([(from, i), (i, to)]);
        }
    }
    std::iter::zip(points, keep)
        .filter(|(_, keep)| *keep)
        .map(|(p, _)| *p)
        .collect()
}

/// Smooths a line while it is drawn. What has been drawn stays where it is: only the last two points
/// change when the pointer moves on.
#[derive(Clone, Debug)]
pub struct Pen {
    /// How many points will not change any more.
    settled: usize,
    /// The last two places of a pointer without its jitter.
    before: Pt,
    last: Pt,
    /// Where the pointer was when they were taken.
    pointer: Pt,
    /// The last point is the end of a straight line that was drawn with the pointer here.
    straight: Option<Pt>,
}

impl Pen {
    /// How much of the way to the pointer the line goes at once.
    const FOLLOW: f32 = 0.56;
    /// How far the pointer has to go before the line goes on from its straight end. Nobody lets go of
    /// the key and of the button at the same moment.
    const LEAVE: f32 = 4.0;

    pub fn new(at: Pt) -> Self {
        Self {
            settled: 1,
            before: at,
            last: at,
            pointer: at,
            straight: None,
        }
    }

    /// Goes on to `to`. Moves of less than `least` are not drawn on their own.
    pub fn draw(&mut self, points: &mut Vec<Pt>, to: Pt, least: f32) {
        if let Some(from) = self.straight {
            if from.dist(to) < Self::LEAVE {
                return;
            }
            self.straight = None;
            self.settled = points.len();
        }
        points.truncate(self.settled);
        if self.pointer.dist(to) >= least {
            let next = lerp_pt(self.last, to, Self::FOLLOW);
            // A curve from the middle of one edge to the middle of the next has no corners.
            let (from, end) = (
                lerp_pt(self.before, self.last, 0.5),
                lerp_pt(self.last, next, 0.5),
            );
            let bend = Pt::new(
                from.x + end.x - self.last.x * 2.0,
                from.y + end.y - self.last.y * 2.0,
            );
            let steps = (bend.dist(Pt::default()) / least)
                .sqrt()
                .ceil()
                .clamp(1.0, 16.0);
            points.extend((1..=steps as usize).map(|i| {
                let t = i as f32 / steps;
                lerp_pt(lerp_pt(from, self.last, t), lerp_pt(self.last, end, t), t)
            }));
            self.settled = points.len();
            (self.before, self.last, self.pointer) = (self.last, next, to);
        }
        points.extend([self.last, to]);
    }

    /// Goes on in a straight line from where the line was when that began. The pointer is at `to`, and
    /// `end` tells where the line ends from where it starts.
    pub fn draw_straight(&mut self, points: &mut Vec<Pt>, to: Pt, end: impl FnOnce(Pt) -> Pt) {
        if self.straight.replace(to).is_none() {
            self.settled = points.len();
        }
        points.truncate(self.settled);
        let end = end(points.last().copied().unwrap_or(self.last));
        (self.before, self.last, self.pointer) = (end, end, end);
        points.push(end);
    }
}
