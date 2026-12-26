use std::f32::consts::PI;

use super::*;
use crate::document::{Annotation, FillStyle, ImageTransform, RedactKind, ShapeKind, TextBg};
use crate::pixel::Rgba8;

fn monitor(
    logical_w: u32,
    logical_h: u32,
    phys_w: u32,
    phys_h: u32,
    scale: f64,
) -> MonitorGeometry {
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
        picture: None,
    }
}

#[test]
fn a_picture_in_the_middle_of_the_screen_has_its_own_pixels() {
    // 600 × 7200 pixels, as tall as a screen of 1440 points.
    let picture = RectF::new(1220.0, 0.0, 120.0, 1440.0);
    let m = MonitorGeometry {
        picture: Some(picture),
        ..monitor(2560, 1440, 600, 7200, 1.0)
    };
    assert_eq!(m.scale_xy(), (5.0, 5.0));
    assert_eq!(
        (
            m.source_scale(),
            monitor(1280, 720, 2560, 1440, 2.0).source_scale()
        ),
        (1.0, 2.0)
    );
    let whole = PhysicalRect::new(0, 0, 600, 7200);
    assert_eq!(m.logical_to_physical(picture), whole);
    assert_eq!(
        m.logical_to_physical(RectF::new(0.0, 0.0, 2560.0, 1440.0)),
        whole
    );
    let part = RectF::new(1230.0, 100.0, 50.0, 20.0);
    assert_eq!(
        m.logical_to_physical(part),
        PhysicalRect::new(50, 500, 250, 100)
    );
    assert_eq!(
        m.physical_to_logical(PhysicalRect::new(50, 500, 250, 100)),
        part
    );
    // What is outside is nothing of the picture.
    assert_eq!(
        m.logical_to_physical(RectF::new(0.0, 0.0, 1220.0, 1440.0))
            .width,
        0
    );
    assert_eq!(m.logical_point_to_physical(Pt::new(1221.0, 2.0)), (5, 10));
    assert_eq!(m.logical_point_to_physical(Pt::new(3.0, 2.0)), (0, 10));
    assert_eq!(
        m.logical_point_to_physical(Pt::new(2559.0, 1439.9)),
        (599, 7199)
    );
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

/// A screen of 1706 and two thirds points says that it is 1706 wide, or 1707.
#[test]
fn pixels_stay_where_they_are_whatever_is_left_over_of_the_scale() {
    for points in [1706, 1707] {
        let m = monitor(points, 960, 2560, 1440, 1.5);
        assert_eq!(m.scale_xy(), (1.5, 1.5), "{points}");
        let part = PhysicalRect::new(2400, 300, 159, 30);
        let shown = m.physical_to_logical(part);
        assert_eq!(shown, RectF::new(1600.0, 200.0, 106.0, 20.0));
        assert_eq!(m.logical_to_physical(shown), part);
        assert_eq!(m.logical_point_to_physical(Pt::new(1700.0, 2.0)), (2550, 3));

        let whole = m.picture_rect();
        assert_eq!(
            m.logical_to_physical(whole),
            PhysicalRect::new(0, 0, 2560, 1440)
        );
        assert!((whole.w - 2560.0 / 1.5).abs() < 1e-3 && whole.h == 960.0);
    }
}

#[test]
fn the_scale_is_what_the_sizes_tell() {
    let exact = |pixels, points, said| pixels_per_point(pixels, points, said).unwrap();
    let both = |scale: f64| (scale, scale);
    // As sway leaves out what is over, KWin rounds it, and Windows has its dots per inch.
    assert_eq!(exact((2560, 1440), (1706, 960), 1.500586), both(1.5));
    assert_eq!(exact((2560, 1440), (1536, 864), 1.67), both(200.0 / 120.0));
    assert_eq!(
        exact((1920, 1080), (1739, 978), 106.0 / 96.0),
        both(106.0 / 96.0)
    );
    assert_eq!(exact((1366, 768), (1366, 768), 1.0), both(1.0));
    assert_eq!(exact((1366, 768), (546, 307), 2.5), both(2.5));
    // Nothing that is known makes these two sizes.
    assert_eq!(exact((2000, 1000), (1000, 250), 2.0), (2.0, 4.0));
    assert_eq!(pixels_per_point((2560, 1440), (0, 0), 1.0), None);
    let named = monitor(1536, 864, 2560, 1440, 1.67).with_exact_scale();
    assert!((named.scale - 5.0 / 3.0).abs() < 1e-9);
}

/// The last pixel of a screen is as far as a pointer gets, and what is there can be chosen too.
#[test]
fn a_pointer_on_the_last_pixel_means_the_edge() {
    let (corner, inside) = (Pt::new(2559.0, 1439.5), Pt::new(2557.5, 1000.0));
    let m = monitor(2560, 1440, 2560, 1440, 1.0);
    assert_eq!(m.pointed_at(corner), Pt::new(2560.0, 1440.0));
    assert_eq!(m.pointed_at(inside), inside);
    assert_eq!(m.pointed_at(Pt::new(-3.0, 9000.0)), Pt::new(0.0, 1440.0));

    let m = monitor(1706, 960, 2560, 1440, 1.5);
    let at = m.pointed_at(Pt::new(1705.99, 959.0));
    assert_eq!(
        m.logical_to_physical(RectF::from_points(Pt::default(), at))
            .width,
        2560
    );
    assert_eq!(m.pointed_at(Pt::new(1705.0, 958.0)), Pt::new(1705.0, 958.0));

    // The pixel before the last one is not the edge, however much of it there is in points.
    let m = monitor(213, 133, 320, 200, 1.5);
    let before = Pt::new(318.9 / 1.5, 198.9 / 1.5);
    assert_eq!(m.pointed_at(before), before);
    let last = m.pointed_at(Pt::new(319.0 / 1.5, 199.0 / 1.5));
    assert_eq!(m.logical_point_to_physical(last), (319, 199));
    assert_eq!((last.x * 1.5, last.y * 1.5), (320.0, 200.0));

    // A picture in the middle ends where it ends, and one that is larger than the screen goes on.
    let opened = |picture| MonitorGeometry {
        picture: Some(picture),
        ..monitor(1000, 800, 400, 400, 1.0)
    };
    let m = opened(RectF::new(300.0, 200.0, 400.0, 400.0));
    assert_eq!(m.pointed_at(Pt::new(900.0, 100.0)), Pt::new(700.0, 200.0));
    assert_eq!(m.pointed_at(Pt::new(699.5, 599.5)), Pt::new(699.5, 599.5));
    let m = opened(RectF::new(-300.0, -200.0, 1600.0, 1600.0));
    assert_eq!(m.pointed_at(Pt::new(999.5, 0.0)), Pt::new(999.5, 0.0));
}

/// Where the pointer goes in whole pixels, its place in points is a rounded one.
#[test]
fn a_pointer_on_the_corner_of_a_pixel_is_on_that_pixel() {
    for dpi in (96..=384).step_by(4).chain([106, 111, 143]) {
        let scale = f64::from(dpi) / 96.0;
        let points = (3000.0 / scale).round() as u32;
        let m = monitor(points, points, 3000, 3000, scale);
        for pixel in 0..3000 {
            let at = (f64::from(pixel) / scale) as f32;
            let found = m.logical_point_to_physical(Pt::new(at, at));
            assert_eq!(found, (pixel, pixel), "{dpi} dots per inch");
        }
    }
}

#[test]
fn toolbar_flips_above_and_inside_when_crop_hits_edges() {
    let center = place_toolbar(
        RectF::new(300.0, 200.0, 400.0, 200.0),
        260.0,
        40.0,
        1280.0,
        720.0,
    );
    assert_eq!(center.placement, ToolbarPlacement::Below);
    assert_eq!(center.y, 410.0);

    let bottom_flush = place_toolbar(
        RectF::new(300.0, 500.0, 400.0, 215.0),
        260.0,
        40.0,
        1280.0,
        720.0,
    );
    assert_eq!(bottom_flush.placement, ToolbarPlacement::Above);
    assert_eq!(bottom_flush.y, 450.0);

    let full_screen = place_toolbar(
        RectF::new(0.0, 0.0, 1280.0, 720.0),
        260.0,
        40.0,
        1280.0,
        720.0,
    );
    assert_eq!(full_screen.placement, ToolbarPlacement::InsideBottom);
    // What is told about a button goes below it.
    assert_eq!(full_screen.y, 720.0 - 40.0 - 32.0);
}

const SCREEN: RectF = RectF::new(0.0, 0.0, 1280.0, 720.0);

/// Regions can begin or end a pixel apart, or a pixel from the edge of the screen, and with many
/// pixels to a point that is not much.
#[test]
fn the_veil_is_exact_however_near_edges_are_to_each_other() {
    for apart in [0.5, 0.4, 0.25, 0.1] {
        let regions = [
            RectF::new(10.0, 10.0, 20.0, 20.0),
            RectF::new(50.0, 10.0 + apart, 20.0, 20.0),
            RectF::new(70.0 + apart, 60.0, 20.0, 20.0),
            RectF::new(apart, 70.0, 20.0, 30.0 - apart),
        ];
        let quads = compute_veil_quads(&regions, 100.0, 100.0);
        for region in regions {
            for quad in &quads {
                let both = region.intersection(*quad);
                assert!(both.w * both.h < 1e-3, "{quad:?} is over {region:?}");
            }
        }
        let area = |rects: &[RectF]| rects.iter().map(|rect| rect.w * rect.h).sum::<f32>();
        let all = area(&quads) + area(&regions);
        assert!((all - 10_000.0).abs() < 1e-2, "{all} at {apart}");
    }
}

#[test]
fn hit_test_and_handle_drag_work_for_corners_edges_and_move() {
    let r = RectF::new(100.0, 100.0, 200.0, 150.0);
    assert_eq!(
        hit_test_crop(r, Pt::new(100.0, 100.0), 8.0),
        Some(Handle::NorthWest)
    );
    assert_eq!(
        hit_test_crop(r, Pt::new(300.0, 250.0), 8.0),
        Some(Handle::SouthEast)
    );
    assert_eq!(
        hit_test_crop(r, Pt::new(200.0, 100.0), 8.0),
        Some(Handle::North)
    );
    assert_eq!(
        hit_test_crop(r, Pt::new(200.0, 175.0), 8.0),
        Some(Handle::Move)
    );
    assert_eq!(hit_test_crop(r, Pt::new(20.0, 20.0), 8.0), None);

    let moved = drag_box(r, Handle::Move, 1200.0, -500.0, None, SCREEN, 4.0);
    assert_eq!(moved, RectF::new(1080.0, 0.0, 200.0, 150.0));

    let resized = drag_box(r, Handle::SouthEast, -50.0, 25.0, None, SCREEN, 4.0);
    assert_eq!(resized, RectF::new(100.0, 100.0, 150.0, 175.0));
    let turned_over = drag_box(r, Handle::West, 260.0, 30.0, None, SCREEN, 4.0);
    assert_eq!(turned_over, RectF::new(300.0, 100.0, 60.0, 150.0));
    // At the edge of the screen there is only room on the side it came from.
    let last = drag_box(
        RectF::new(1270.0, 100.0, 10.0, 50.0),
        Handle::West,
        500.0,
        0.0,
        None,
        SCREEN,
        4.0,
    );
    assert_eq!(last, RectF::new(1276.0, 100.0, 4.0, 50.0));
}

#[test]
fn the_middle_of_a_region_moves_it_however_small_it_is() {
    for size in 4..=60 {
        let size = size as f32;
        for other in [size, 300.0] {
            let r = RectF::new(500.0, 300.0, size, other);
            assert_eq!(
                hit_test_crop(r, r.center(), 9.0),
                Some(Handle::Move),
                "{size} by {other}"
            );
            for (at, handle) in [
                (Pt::new(r.x - 1.0, r.center().y), Handle::West),
                (Pt::new(r.right() + 1.0, r.center().y), Handle::East),
                (Pt::new(r.center().x, r.y - 1.0), Handle::North),
                (Pt::new(r.center().x, r.bottom() + 1.0), Handle::South),
                (Pt::new(r.x - 8.0, r.y - 8.0), Handle::NorthWest),
            ] {
                assert_eq!(
                    hit_test_crop(r, at, 9.0),
                    Some(handle),
                    "{size} by {other} at {at:?}"
                );
            }
        }
    }
}

/// Numbers that look random and are the same every time.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, low: f32, high: f32) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        low + (high - low) * ((self.0 >> 40) as f32 / (1u64 << 24) as f32)
    }

    fn point(&mut self, inside: RectF) -> Pt {
        Pt::new(
            self.roll(inside.x, inside.right()),
            self.roll(inside.y, inside.bottom()),
        )
    }
}

#[test]
fn a_box_with_a_ratio_keeps_it_at_every_edge_and_by_every_handle() {
    let mut dice = Dice(7);
    for ratio in [1.0f32, 4.0 / 3.0, 16.0 / 9.0, 9.0 / 16.0] {
        for _ in 0..2000 {
            let made = box_between(
                dice.point(SCREEN),
                dice.point(SCREEN),
                Some(ratio),
                SCREEN,
                4.0,
            );
            let handle = Handle::PERIMETER[dice.roll(0.0, 7.99) as usize];
            let (dx, dy) = (dice.roll(-1500.0, 1500.0), dice.roll(-900.0, 900.0));
            let dragged = drag_box(made, handle, dx, dy, Some(ratio), SCREEN, 4.0);
            for r in [made, dragged] {
                assert!(
                    (r.w / r.h / ratio - 1.0).abs() < 1e-3,
                    "{r:?} is not {ratio}, by {handle:?} from {made:?}"
                );
                assert!(SCREEN.grown(0.01).contains_rect(r), "{r:?} is outside");
                assert!(r.w > 3.99 && r.h > 3.99, "{r:?} is too small");
            }
            // Without a ratio it goes where the pointer goes, and stays on the screen as well.
            let free = drag_box(made, handle, dx, dy, None, SCREEN, 4.0);
            assert!(
                SCREEN.grown(0.01).contains_rect(free) && free.w > 3.99 && free.h > 3.99,
                "{free:?}"
            );
        }
    }
}

/// The opposite edge stays where it is, and so does the middle of the other axis.
#[test]
fn an_edge_with_a_ratio_is_pulled_away_from_the_opposite_one() {
    let from = RectF::new(500.0, 300.0, 160.0, 90.0);
    for (handle, dx, dy, to) in [
        (Handle::East, 32.0, 0.0, (500.0, 291.0, 192.0, 108.0)),
        (Handle::West, -32.0, 0.0, (468.0, 291.0, 192.0, 108.0)),
        (Handle::South, 0.0, 18.0, (484.0, 300.0, 192.0, 108.0)),
        (Handle::North, 0.0, -18.0, (484.0, 282.0, 192.0, 108.0)),
        // And beyond it to the other side.
        (Handle::East, -320.0, 0.0, (340.0, 300.0, 160.0, 90.0)),
        (Handle::South, 0.0, -180.0, (500.0, 210.0, 160.0, 90.0)),
    ] {
        let now = drag_box(from, handle, dx, dy, Some(16.0 / 9.0), SCREEN, 4.0);
        let to = RectF::new(to.0, to.1, to.2, to.3);
        assert!(
            now.grown(0.01).contains_rect(to) && to.grown(0.01).contains_rect(now),
            "{handle:?}: {now:?} and not {to:?}"
        );
    }
}

#[test]
fn a_line_snapped_to_45_degrees_stays_inside() {
    let mut dice = Dice(11);
    for _ in 0..4000 {
        let (from, to) = (dice.point(SCREEN), dice.point(SCREEN));
        let end = snap_to_45(from, to, SCREEN);
        assert!(SCREEN.contains(end), "{end:?}");
        let (dx, dy) = ((end.x - from.x).abs(), (end.y - from.y).abs());
        assert!(
            dx < 0.01 || dy < 0.01 || (dx - dy).abs() < 0.01,
            "{from:?} to {end:?}"
        );
        assert!(from.dist(end) <= from.dist(to) + 0.01);
    }
}

#[test]
fn shared_arrow_smoothing_and_annotation_hit_test() {
    let (shaft_end, head) = arrow_geometry(Pt::new(0.0, 0.0), Pt::new(100.0, 0.0), 4.0).unwrap();
    assert!(shaft_end.x > 70.0 && shaft_end.x < 100.0);
    assert_eq!(head[0], Pt::new(100.0, 0.0));

    let snapped = snap_to_45(Pt::new(0.0, 0.0), Pt::new(100.0, 12.0), SCREEN);
    assert!(snapped.y.abs() < 1e-3);

    let mut step = Annotation::Step {
        pos: Pt::new(50.0, 50.0),
        number: 1,
        color: Rgba8::rgb(229, 72, 77),
        radius: 14.0,
    };
    assert_eq!(touch(&step, Pt::new(54.0, 52.0), 6.0, 1.0), Some(Touch::On));
    assert_eq!(touch(&step, Pt::new(100.0, 100.0), 6.0, 1.0), None);
    step.go(&Affine::moving(10.0, -5.0));
    assert_eq!(touch(&step, Pt::new(60.0, 45.0), 6.0, 1.0), Some(Touch::On));
}

/// A hand that goes back and forth and round and round, as it is seen `per_move` points at a time.
fn scribble(dice: &mut Dice, moves: usize, per_move: f32) -> Vec<Pt> {
    let mut at = Pt::new(600.0, 360.0);
    let (mut angle, mut bend) = (0.0f32, 0.1f32);
    (0..moves)
        .map(|i| {
            if i % 23 == 0 {
                bend = dice.roll(-0.6, 0.6);
            }
            if i % 57 == 0 {
                angle += PI * dice.roll(0.5, 1.0);
            }
            angle += bend * per_move / 6.0;
            at = Pt::new(at.x + angle.cos() * per_move, at.y + angle.sin() * per_move);
            // A mouse goes from one pixel to the next.
            Pt::new(at.x.round(), at.y.round())
        })
        .collect()
}

/// The way from a point to a line, worked out in the simplest manner.
fn to_line(p: Pt, line: &[Pt]) -> f32 {
    line.windows(2)
        .map(|w| point_to_segment_dist(p, w[0], w[1]))
        .fold(p.dist(line[0]), f32::min)
}

/// How often outlines go around a point. The non-zero rule fills it unless that is zero.
fn winding(outlines: &[Vec<Pt>], p: Pt) -> i32 {
    let edges = outlines
        .iter()
        .flat_map(|o| (0..o.len()).map(move |i| (o[i], o[(i + 1) % o.len()])));
    edges
        .map(|(a, b)| {
            let side = (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x);
            i32::from(a.y <= p.y && b.y > p.y && side > 0.0)
                - i32::from(a.y > p.y && b.y <= p.y && side < 0.0)
        })
        .sum()
}

#[test]
fn a_stroke_covers_its_line_without_holes_and_nothing_else() {
    let mut dice = Dice(5);
    let mut lines: Vec<Vec<Pt>> = (0..12)
        .map(|i| scribble(&mut dice, 40 + i * 25, 3.0 + i as f32))
        .collect();
    lines.extend(lines.clone().iter().map(|line| reduce_line(line, 0.15)));
    let at = |x: f32, y: f32| Pt::new(100.0 + x, 100.0 + y);
    lines.push(vec![at(0.0, 0.0)]);
    lines.push(vec![at(0.0, 0.0), at(0.0, 0.0), at(160.0, 0.0)]);
    // There and back again, and around in less room than the stroke is wide.
    lines.push(vec![
        at(0.0, 0.0),
        at(50.0, 0.0),
        at(100.0, 0.0),
        at(50.0, 2.0),
        at(5.0, 4.0),
    ]);
    lines.push(
        (0..60)
            .map(|i| at(6.0 * (i as f32 * 0.3).cos(), 6.0 * (i as f32 * 0.3).sin()))
            .collect(),
    );
    for line in &lines {
        for width in [1.5, 6.0, 24.0, 48.0] {
            let outlines = stroke_outlines(line, width);
            let cut = line.len() / 2;
            let mut pieces = stroke_outlines(&line[..=cut], width);
            pieces.extend(stroke_outlines(&line[cut..], width));
            let r = width * 0.5;
            for _ in 0..150 {
                let on = line[dice.roll(0.0, line.len() as f32 - 0.01) as usize];
                let p = Pt::new(
                    on.x + dice.roll(-1.3, 1.3) * r,
                    on.y + dice.roll(-1.3, 1.3) * r,
                );
                let far = to_line(p, line);
                if (far - r).abs() > 0.02 * r + 0.01 {
                    assert_eq!(
                        winding(&outlines, p) != 0,
                        far < r,
                        "{p:?} is {far} from a line {width} wide: {line:?}"
                    );
                    assert_eq!(winding(&pieces, p) != 0, far < r, "cut in two at {cut}");
                }
            }
        }
    }
    assert!(stroke_outlines(&[], 4.0).is_empty());
}

#[test]
fn a_reduced_line_is_as_near_as_promised_and_much_shorter() {
    let mut dice = Dice(9);
    for _ in 0..20 {
        let raw = scribble(&mut dice, 1600, 1.6);
        let mut pen = Pen::new(raw[0]);
        let mut points = vec![raw[0]];
        for &to in &raw[1..] {
            pen.draw(&mut points, to, 1.5);
        }
        let reduced = reduce_line(&points, 0.3);
        assert_eq!(
            (reduced.first(), reduced.last()),
            (points.first(), points.last())
        );
        assert!(
            reduced.len() * 5 < raw.len() * 2,
            "{} of {}",
            reduced.len(),
            raw.len()
        );
        for p in &points {
            assert!(to_line(*p, &reduced) <= 0.301, "{p:?}");
        }
    }
    let one = [Pt::new(3.0, 4.0)];
    assert_eq!(reduce_line(&one, 0.3), one);
    assert!(reduce_line(&[], 0.3).is_empty());
}

#[test]
fn what_the_pen_has_drawn_stays_where_it_is() {
    let mut dice = Dice(21);
    let raw = scribble(&mut dice, 600, 3.0);
    let mut pen = Pen::new(raw[0]);
    let mut points = vec![raw[0]];
    for &to in &raw[1..] {
        let before = points.clone();
        pen.draw(&mut points, to, 1.5);
        let settled = before.len().saturating_sub(2);
        assert_eq!(points[..settled], before[..settled]);
        assert_eq!(points.last(), Some(&to), "the line reaches the pointer");
    }
    // It goes where the pointer went, without its jitter.
    for to in &raw {
        assert!(to_line(*to, &points) < 6.0);
    }

    // Straight, only what comes after that is, and then on as before.
    let before = points.clone();
    for to in [Pt::new(900.0, 100.0), Pt::new(950.0, 90.0)] {
        pen.draw_straight(&mut points, to, |from| Pt::new(to.x, from.y));
        assert_eq!(points[..before.len()], before);
        assert_eq!(points.len(), before.len() + 1);
    }
    let corner = points[points.len() - 1];
    assert_eq!(corner, Pt::new(950.0, before[before.len() - 1].y));
    pen.draw(&mut points, Pt::new(960.0, 300.0), 1.5);
    assert_eq!(points[before.len()], corner);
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
    let ab = annotation_bounds(&arrow, 1.0);
    assert!(ab.x <= 10.0 && ab.right() >= 110.0 && ab.y <= 20.0 && ab.bottom() >= 80.0);

    let pen = Annotation::Freehand {
        points: vec![Pt::new(30.0, 40.0), Pt::new(90.0, 55.0)],
        color: Rgba8::rgb(0, 255, 0),
        width: 4.0,
        opacity: 1.0,
    };
    let pb = annotation_bounds(&pen, 1.0);
    assert!(pb.x < 30.0 && pb.right() > 90.0 && pb.y < 40.0 && pb.bottom() > 55.0);

    let text = Annotation::Text {
        pos: Pt::new(50.0, 60.0),
        text: "Hello".into(),
        color: Rgba8::rgb(255, 255, 255),
        size: 18.0,
        bg: TextBg::DarkPill,
        mono: false,
        wrap: None,
        extent: None,
    };
    let tb = annotation_bounds(&text, 1.0);
    assert!(tb.w > 40.0 && tb.h > 20.0);

    // Proportional IBM Plex Sans metrics: "WWW" must be noticeably wider than "iii".
    let narrow = annotation_bounds(
        &Annotation::Text {
            pos: Pt::new(10.0, 10.0),
            text: "iiiiii".into(),
            color: Rgba8::rgb(255, 255, 255),
            size: 20.0,
            bg: TextBg::None,
            mono: false,
            wrap: None,
            extent: None,
        },
        1.0,
    );
    let wide = annotation_bounds(
        &Annotation::Text {
            pos: Pt::new(10.0, 10.0),
            text: "WWWWWW".into(),
            color: Rgba8::rgb(255, 255, 255),
            size: 20.0,
            bg: TextBg::None,
            mono: false,
            wrap: None,
            extent: None,
        },
        1.0,
    );
    assert!(wide.w > narrow.w * 2.0);
}

/// One of every kind, none of them with the values a new one has.
fn one_of_each() -> Vec<Annotation> {
    let color = Rgba8::rgb(229, 72, 77);
    let frame = |w: u32, h: u32| {
        let rgba: Vec<u8> = (0..w * h)
            .flat_map(|i| [i as u8, (i / 7) as u8, 9, 255])
            .collect();
        std::sync::Arc::new(crate::frame::CaptureFrame::new(w, h, rgba).unwrap())
    };
    let line = vec![
        Pt::new(210.0, 120.0),
        Pt::new(260.0, 190.0),
        Pt::new(330.0, 150.0),
    ];
    let text = |bg, wrap, extent| Annotation::Text {
        pos: Pt::new(300.0, 200.0),
        text: "Two lines\nof text".into(),
        color,
        size: 24.0,
        bg,
        mono: true,
        wrap,
        extent,
    };
    let redact = |kind, inverse| Annotation::Redact {
        rect: RectF::new(140.0, 90.0, 220.0, 60.0),
        kind,
        inverse,
    };
    vec![
        Annotation::Arrow {
            from: Pt::new(120.0, 140.0),
            to: Pt::new(340.0, 220.0),
            color,
            width: 3.5,
            double_headed: true,
            dashed: true,
        },
        Annotation::Rect {
            rect: RectF::new(150.0, 100.0, 200.0, 80.0),
            color,
            width: 5.0,
            fill: FillStyle::Tinted,
            corner_radius: 9.0,
            dashed: true,
            shape: ShapeKind::Ellipse,
        },
        Annotation::Freehand {
            points: line.clone(),
            color,
            width: 4.5,
            opacity: 0.7,
        },
        Annotation::Highlighter {
            points: line,
            color,
            width: 18.0,
            opacity: 0.4,
        },
        redact(RedactKind::Pixelate { block_px: 21 }, true),
        redact(RedactKind::Blur { radius: 9 }, false),
        redact(RedactKind::Solid { color }, true),
        text(TextBg::TintedPill, Some(90.0), None),
        text(TextBg::None, None, Some((131.0, 62.0))),
        Annotation::Step {
            pos: Pt::new(200.0, 160.0),
            number: 7,
            color,
            radius: 19.0,
        },
        Annotation::Spotlight {
            rect: RectF::new(180.0, 110.0, 90.0, 70.0),
            dim_opacity: 0.44,
        },
        Annotation::SmartErase {
            rect: RectF::new(180.0, 110.0, 90.0, 70.0),
        },
        Annotation::Image {
            rect: RectF::new(180.0, 110.0, 90.0, 30.0),
            frame: frame(30, 10),
            opacity: 0.8,
        },
    ]
}

/// What is left of an annotation when where it is and how large it is do not count.
fn looks(ann: &Annotation) -> Annotation {
    let mut ann = ann.clone();
    match &mut ann {
        Annotation::Arrow {
            from, to, width, ..
        } => (*from, *to, *width) = Default::default(),
        Annotation::Rect {
            rect,
            width,
            corner_radius,
            ..
        } => (*rect, *width, *corner_radius) = Default::default(),
        Annotation::Freehand { points, width, .. }
        | Annotation::Highlighter { points, width, .. } => {
            (*points, *width) = Default::default();
        }
        Annotation::Text {
            pos,
            size,
            wrap,
            extent,
            ..
        } => {
            (*pos, *size) = Default::default();
            *wrap = wrap.map(|_| 0.0);
            *extent = extent.map(|_| (0.0, 0.0));
        }
        Annotation::Step { pos, radius, .. } => (*pos, *radius) = Default::default(),
        Annotation::Redact { rect, .. }
        | Annotation::Spotlight { rect, .. }
        | Annotation::SmartErase { rect }
        | Annotation::Image { rect, .. } => *rect = RectF::default(),
    }
    ann
}

#[test]
fn moving_turning_and_resizing_change_nothing_else() {
    let turn = Affine::turning(
        ImageTransform {
            quarter_turns: 1,
            flip_h: true,
        },
        1280,
        720,
    );
    for ann in one_of_each() {
        let mut gone = ann.clone();
        gone.go(&turn.then(Affine::scaling(1.5, 1.5, 30.0, 40.0)));
        assert_ne!(gone, ann);
        assert_eq!(looks(&gone), looks(&ann));
        for (handle, _) in annotation_handles(&ann, 1.0) {
            for keep_shape in [false, true] {
                let still = resize_annotation(&ann, handle, (0.0, 0.0), keep_shape, SCREEN, 1.0);
                assert_eq!(still, ann, "nothing was dragged");
                let resized =
                    resize_annotation(&ann, handle, (23.0, 11.0), keep_shape, SCREEN, 1.0);
                assert_eq!(looks(&resized), looks(&ann));
            }
        }
    }
}

#[test]
fn turning_goes_where_the_pixels_go() {
    let (w, h) = (5u32, 3u32);
    let rgba: Vec<u8> = (0..w * h).flat_map(|i| [i as u8, 0, 0, 255]).collect();
    let frame = crate::frame::CaptureFrame::new(w, h, rgba).unwrap();
    for n in 0..8 {
        let turn = ImageTransform {
            quarter_turns: n % 4,
            flip_h: n >= 4,
        };
        let turned = crate::frame::apply_image_transform(&frame, turn);
        let map = Affine::turning(turn, w, h);
        for y in 0..h {
            for x in 0..w {
                let to = map.point(Pt::new(x as f32 + 0.5, y as f32 + 0.5));
                assert_eq!(
                    turned.sample(to.x as u32, to.y as u32),
                    frame.sample(x, y),
                    "{turn:?} at {x}, {y}"
                );
            }
        }
        // To the 256th of a pixel in the largest picture there is, and back, without a trace.
        let mut dice = Dice(u64::from(n) + 1);
        let (w, h) = (16_384, 9_999);
        let (there, back) = (
            Affine::turning(turn, w, h),
            Affine::turning(turn, w, h).back(),
        );
        for _ in 0..500 {
            let grid = |v: f32| (v * 256.0).round() / 256.0;
            let p = dice.point(RectF::new(-200.0, -200.0, 17_000.0, 11_000.0));
            let p = Pt::new(grid(p.x), grid(p.y));
            assert_eq!(back.point(there.point(p)), p);
            let r = RectF::new(p.x, p.y, 17.0 + 3.0 / 256.0, 1.0);
            assert_eq!(back.rect(there.rect(r)), r);
        }
    }
}

#[test]
fn a_turned_text_stays_upright_with_its_middle_on_the_same_spot() {
    for ann in one_of_each()
        .into_iter()
        .filter(|a| matches!(a, Annotation::Text { .. }))
    {
        for n in 0..8 {
            let map = Affine::turning(
                ImageTransform {
                    quarter_turns: n % 4,
                    flip_h: n >= 4,
                },
                1280,
                720,
            )
            .then(Affine::scaling(0.5, 0.5, 9.0, 7.0));
            let mut turned = ann.clone();
            turned.go(&map);
            let (before, after) = (
                annotation_bounds(&ann, 1.0),
                annotation_bounds(&turned, 0.5),
            );
            assert!(
                map.point(before.center()).dist(after.center()) < 0.01,
                "{before:?} {after:?}"
            );
            assert!(
                (after.w - before.w * 0.5).abs() < 0.01 && (after.h - before.h * 0.5).abs() < 0.01
            );
        }
    }
}

/// Points on what an annotation draws, a little inside of its edges, worked out without the code
/// that is tried.
fn ink(ann: &Annotation) -> Vec<Pt> {
    let mut ink = Vec::new();
    // A line as thick as it is drawn, with round ends.
    let mut line = |a: Pt, b: Pt, width: f32| {
        let steps = (a.dist(b) / 3.0).ceil() as usize + 1;
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            let at = Pt::new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t);
            for angle in 0..12 {
                let (sin, cos) = (angle as f32 * std::f32::consts::FRAC_PI_6).sin_cos();
                ink.push(Pt::new(
                    at.x + cos * width * 0.49,
                    at.y + sin * width * 0.49,
                ));
            }
        }
    };
    match ann {
        Annotation::Arrow {
            from, to, width, ..
        } => {
            let (shaft, head) = arrow_geometry(*from, *to, *width).unwrap();
            line(*from, shaft, *width);
            for i in 0..=20 {
                for j in 0..=20 - i {
                    let (a, b) = (i as f32 / 20.0, j as f32 / 20.0);
                    let c = 1.0 - a - b;
                    ink.push(Pt::new(
                        head[0].x * a + head[1].x * b + head[2].x * c,
                        head[0].y * a + head[1].y * b + head[2].y * c,
                    ));
                }
            }
        }
        Annotation::Rect {
            rect,
            width,
            fill,
            shape,
            ..
        } => {
            let outline = match shape {
                ShapeKind::Rect => rounded_rect_polygon(*rect, 0.0),
                ShapeKind::Ellipse => ellipse_polygon(*rect, 48),
            };
            for i in 0..outline.len() {
                line(outline[i], outline[(i + 1) % outline.len()], *width);
            }
            if *fill != FillStyle::Outline {
                let middle = rect.center();
                for p in &outline {
                    line(middle, *p, 1.0);
                }
            }
        }
        _ => unreachable!(),
    }
    ink
}

#[test]
fn whatever_is_drawn_is_touched_and_nothing_far_from_it_is() {
    let color = Rgba8::rgb(255, 0, 0);
    let mut shapes = Vec::new();
    for width in [1.5, 6.5, 8.0, 24.0] {
        for (w, h) in [
            (800.0, 40.0),
            (800.0, 20.0),
            (60.0, 600.0),
            (6.0, 6.0),
            (90.0, 90.0),
            (5.0, 300.0),
        ] {
            for shape in [ShapeKind::Rect, ShapeKind::Ellipse] {
                for fill in [FillStyle::Outline, FillStyle::Tinted] {
                    let rect = RectF::new(120.0, 60.0, w, h);
                    shapes.push(Annotation::Rect {
                        rect,
                        color,
                        width,
                        fill,
                        corner_radius: 0.0,
                        dashed: false,
                        shape,
                    });
                }
            }
        }
        for to in [
            Pt::new(500.0, 120.0),
            Pt::new(140.0, 90.0),
            Pt::new(122.0, 640.0),
        ] {
            let from = Pt::new(120.0, 80.0);
            shapes.push(Annotation::Arrow {
                from,
                to,
                color,
                width,
                double_headed: false,
                dashed: false,
            });
        }
    }
    let tolerance = 10.0;
    for ann in &shapes {
        let ink = ink(ann);
        for &p in &ink {
            assert!(touch(ann, p, 0.05, 1.0).is_some(), "{p:?} is on {ann:?}");
        }
        let bounds = annotation_bounds(ann, 1.0);
        let mut dice = Dice(3);
        for _ in 0..60 {
            let p = dice.point(bounds.grown(30.0));
            let far = ink.iter().map(|i| i.dist(p)).fold(f32::INFINITY, f32::min);
            if touch(ann, p, tolerance, 1.0).is_some() {
                assert!(
                    bounds.grown(tolerance).contains(p),
                    "{p:?} is outside the bounds of {ann:?}"
                );
                // Between two points of ink there can be a bit more.
                let filled = matches!(
                    ann,
                    Annotation::Rect {
                        fill: FillStyle::Tinted,
                        ..
                    }
                ) && bounds.contains(p);
                assert!(
                    filled || far <= tolerance + 1.5,
                    "{p:?} is {far} from {ann:?}"
                );
            } else {
                assert!(far > tolerance - 1.5, "{p:?} is only {far} from {ann:?}");
            }
        }
    }
}

#[test]
fn a_spotlight_is_firm_at_its_border_and_lets_through_in_the_middle() {
    let spot = Annotation::Spotlight {
        rect: RectF::new(100.0, 100.0, 300.0, 200.0),
        dim_opacity: 0.5,
    };
    assert_eq!(
        touch(&spot, Pt::new(103.0, 180.0), 10.0, 1.0),
        Some(Touch::On)
    );
    assert_eq!(
        touch(&spot, Pt::new(250.0, 200.0), 10.0, 1.0),
        Some(Touch::Through)
    );
    assert_eq!(touch(&spot, Pt::new(90.0, 200.0), 10.0, 1.0), None);
    let tinted = Annotation::Rect {
        rect: RectF::new(100.0, 100.0, 300.0, 200.0),
        color: Rgba8::rgb(9, 9, 9),
        width: 4.0,
        fill: FillStyle::Tinted,
        corner_radius: 0.0,
        dashed: false,
        shape: ShapeKind::Ellipse,
    };
    assert_eq!(
        touch(&tinted, Pt::new(250.0, 200.0), 10.0, 1.0),
        Some(Touch::Tint)
    );
    assert_eq!(
        touch(&tinted, Pt::new(104.0, 200.0), 10.0, 1.0),
        Some(Touch::On)
    );
    assert_eq!(touch(&tinted, Pt::new(105.0, 105.0), 10.0, 1.0), None);
    let kind = RedactKind::Pixelate { block_px: 12 };
    for (inverse, middle) in [(true, Touch::Through), (false, Touch::On)] {
        let redact = Annotation::Redact {
            rect: RectF::new(100.0, 100.0, 300.0, 200.0),
            kind,
            inverse,
        };
        assert_eq!(
            touch(&redact, Pt::new(250.0, 200.0), 10.0, 1.0),
            Some(middle)
        );
        assert_eq!(
            touch(&redact, Pt::new(103.0, 180.0), 10.0, 1.0),
            Some(Touch::On)
        );
    }
}

#[test]
fn monospaced_text_is_as_wide_as_its_letters() {
    let text = |text: &str, mono| Annotation::Text {
        pos: Pt::new(0.0, 0.0),
        text: text.into(),
        color: Rgba8::rgb(0, 0, 0),
        size: 20.0,
        bg: TextBg::None,
        mono,
        wrap: None,
        extent: None,
    };
    let width = |ann: &Annotation| annotation_bounds(ann, 1.0).w - 4.0;
    // Every letter of IBM Plex Mono is 600 of 1000 units wide.
    assert!((width(&text("iiiiiiiiii", true)) - 120.0).abs() < 0.01);
    assert!((width(&text("WWWWWWWWWW", true)) - 120.0).abs() < 0.01);
    assert!(width(&text("iiiiiiiiii", false)) < 70.0);
}

/// Ten letters fit on a line.
#[test]
fn a_text_that_nobody_has_measured_is_as_high_as_its_lines() {
    let text = |text: &str| Annotation::Text {
        pos: Pt::new(0.0, 0.0),
        text: text.into(),
        color: Rgba8::rgb(0, 0, 0),
        size: 20.0,
        bg: TextBg::None,
        mono: true,
        wrap: Some(120.5),
        extent: None,
    };
    for (words, longest, lines) in [
        ("", 1.0, 1.0),
        ("word", 4.0, 1.0),
        ("ten letter", 10.0, 1.0),
        ("ten letters", 7.0, 2.0),
        ("ten letter in every  line", 10.0, 3.0),
        ("one\nten letters\n\nfive", 7.0, 5.0),
        ("a word oftwentyfiveletters is", 10.0, 4.0),
    ] {
        let bounds = annotation_bounds(&text(words), 1.0);
        // One letter is as wide as its size at least.
        let width = f32::max(longest * 12.0, 20.0);
        assert!(
            (bounds.w - 4.0 - width).abs() < 0.6,
            "{words:?}: {bounds:?}"
        );
        assert_eq!(bounds.h - 4.0, lines * 25.0, "{words:?}");
    }
}

#[test]
fn annotation_resize_handles_work_for_boxes_arrows_text_strokes_and_steps() {
    let corner = AnnotationHandle::Box(Handle::SouthEast);
    let resize = |ann: &Annotation, handle, by, keep_shape| {
        resize_annotation(ann, handle, by, keep_shape, SCREEN, 1.0)
    };
    let all = one_of_each();

    let rect = Annotation::SmartErase {
        rect: RectF::new(100.0, 100.0, 120.0, 80.0),
    };
    assert_eq!(annotation_handles(&rect, 1.0).len(), 8);
    assert_eq!(
        hit_test_annotation_handle(&rect, Pt::new(220.0, 180.0), 8.0, 1.0),
        Some(corner)
    );
    assert_eq!(
        resize(&rect, corner, (80.0, 60.0), false),
        Annotation::SmartErase {
            rect: RectF::new(100.0, 100.0, 200.0, 140.0)
        }
    );

    // An arrow is aimed by its ends, and Shift keeps it straight.
    let arrow = &all[0];
    assert_eq!(annotation_handles(arrow, 1.0).len(), 2);
    let Annotation::Arrow { from, to, .. } =
        resize(arrow, AnnotationHandle::ArrowEnd, (10.0, -75.0), true)
    else {
        panic!("expected Arrow");
    };
    assert_eq!(from, Pt::new(120.0, 140.0));
    assert!((to.y - 140.0).abs() < 1e-3 && to.x > 340.0, "{to:?}");

    // A text gets larger letters, and its other corner stays.
    let text = &all[8];
    let before = annotation_bounds(text, 1.0);
    let larger = resize(text, corner, (before.w, before.h), false);
    let after = annotation_bounds(&larger, 1.0);
    assert!(matches!(larger, Annotation::Text { size, .. } if (size - 48.0).abs() < 0.01));
    assert!((after.x - before.x).abs() < 0.01 && (after.y - before.y).abs() < 0.01);
    assert!(
        (after.w - 4.0 - (before.w - 4.0) * 2.0).abs() < 0.01,
        "{before:?} {after:?}"
    );

    let stroke = &all[2];
    let before = annotation_bounds(stroke, 1.0);
    let after = annotation_bounds(&resize(stroke, corner, (before.w, before.h), true), 1.0);
    assert!(after.w > before.w * 1.5);

    let step = Annotation::Step {
        pos: Pt::new(200.0, 200.0),
        number: 1,
        color: Rgba8::rgb(255, 0, 0),
        radius: 14.0,
    };
    let Annotation::Step { radius, .. } = resize(&step, corner, (14.0, 14.0), false) else {
        panic!("expected Step");
    };
    assert!((radius - 28.0).abs() < 0.01);

    // A picture keeps its shape wherever its corner is dragged to.
    let image = &all[12];
    for handle in [
        Handle::NorthWest,
        Handle::NorthEast,
        Handle::SouthEast,
        Handle::SouthWest,
    ] {
        for by in [
            (5000.0, 40.0),
            (-5000.0, -5000.0),
            (3.0, 600.0),
            (-85.0, 0.0),
        ] {
            let Annotation::Image { rect, .. } =
                resize(image, AnnotationHandle::Box(handle), by, false)
            else {
                panic!("expected Image");
            };
            assert!(
                (rect.w / rect.h - 3.0).abs() < 1e-3 && SCREEN.grown(0.01).contains_rect(rect),
                "{rect:?}"
            );
        }
    }
}

#[test]
fn something_small_can_be_moved_and_not_only_resized() {
    let boxes = one_of_each().into_iter().map(|mut ann| {
        let bounds = annotation_bounds(&ann, 1.0);
        ann.go(&Affine::scaling(
            12.0 / f64::from(bounds.w.min(bounds.h)),
            12.0 / f64::from(bounds.w.min(bounds.h)),
            40.0,
            40.0,
        ));
        ann
    });
    for ann in boxes {
        let middle = match &ann {
            Annotation::Arrow { from, to, .. } => {
                Pt::new((from.x + to.x) * 0.5, (from.y + to.y) * 0.5)
            }
            _ => annotation_bounds(&ann, 1.0).center(),
        };
        assert_eq!(
            hit_test_annotation_handle(&ann, middle, 9.0, 1.0),
            None,
            "{ann:?}"
        );
    }
}

#[test]
fn dashes_end_whatever_the_width_and_the_length() {
    // A line that never ends takes the whole program with it, so it is tried on a thread of its own.
    let (done, wait) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut lines = 0u32;
        let mut check = |points: &[Pt], closed: bool, width: f32| {
            let (dash, gap) = ((width * 2.5).max(8.0), (width * 1.8).max(6.0));
            let ends = if closed {
                points.len()
            } else {
                points.len() - 1
            };
            let around: f32 = (0..ends)
                .map(|i| points[i].dist(points[(i + 1) % points.len()]))
                .sum();
            let dashes = dash_polyline(points, closed, dash, gap);
            // One dash more for the start, and one for every corner that breaks one in two.
            let most = around / (dash + gap) + 2.0 + ends as f32;
            assert!(
                (dashes.len() as f32) <= most,
                "{} dashes of {dash} in {around}",
                dashes.len()
            );
            let drawn: f32 = dashes.iter().map(|(a, b)| a.dist(*b)).sum();
            let share = around * dash / (dash + gap);
            assert!(
                (drawn - share).abs() <= dash + ends as f32,
                "{drawn} drawn of {share}, dash {dash}, around {around}"
            );
            lines += 1;
        };
        for half in 2..=96 {
            for scale in [1.0, 1.25, 1.5, 2.0] {
                let width = half as f32 * 0.5 * scale;
                let mut length = 1.0f32;
                while length < 9000.0 {
                    check(
                        &[
                            Pt::new(10.0, 20.0),
                            Pt::new(10.0 + length * 0.8, 20.0 + length * 0.6),
                        ],
                        false,
                        width,
                    );
                    length = length * 1.09 + 0.37;
                }
            }
            let width = half as f32 * 0.5;
            for (w, h) in [(40.0, 30.0), (333.0, 222.0), (1919.0, 1079.0)] {
                let rect = RectF::new(3.5, 7.25, w, h);
                check(&rounded_rect_polygon(rect, 0.0), true, width);
                check(&rounded_rect_polygon(rect, 12.0), true, width);
                check(&ellipse_polygon(rect, 48), true, width);
            }
        }
        done.send(lines).unwrap();
    });
    let lines = wait
        .recv_timeout(std::time::Duration::from_secs(60))
        .expect("every line ends");
    assert!(lines > 30_000);
    let nowhere = [
        Pt::new(f32::NAN, 0.0),
        Pt::new(50.0, 0.0),
        Pt::new(50.0, f32::INFINITY),
    ];
    assert!(dash_polyline(&nowhere, true, 8.0, 6.0).is_empty());
}

#[test]
fn shapes_have_as_many_corners_as_they_need() {
    let rr = rounded_rect_polygon(RectF::new(10.0, 20.0, 100.0, 60.0), 8.0);
    assert!(rr.len() >= 16);
    let el = ellipse_polygon(RectF::new(0.0, 0.0, 80.0, 40.0), 24);
    assert_eq!(el.len(), 24);
    let dashes = dash_polyline(&[Pt::new(0.0, 0.0), Pt::new(100.0, 0.0)], false, 10.0, 10.0);
    assert_eq!(dashes.len(), 5);
    assert!(double_arrow_geometry(Pt::new(0.0, 0.0), Pt::new(100.0, 0.0), 3.5).is_some());
}
