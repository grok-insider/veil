//! An opened picture, looked at from nearer by.

use super::*;

/// Twice as large as the screen both ways.
fn large() -> SelectionSession {
    let mut s = session_on(opened(5120, 2880, monitor(2560, 1440, 1.0)));
    s.open_with(PhysicalRect::new(0, 0, 5120, 2880));
    s
}

/// The place on the screen of a pixel of the picture.
fn seen(s: &SelectionSession, x: f32, y: f32) -> (f32, f32) {
    let at = s.monitor.to_pixels().back().point(Pt::new(x, y));
    (at.x, at.y)
}

#[test]
fn what_is_under_the_pointer_stays_there() {
    let mut s = large();
    for (x, y) in [
        (1280.0, 720.0),
        (300.0, 200.0),
        (2000.0, 1300.0),
        (1.0, 1.0),
        (2559.0, 1439.0),
    ] {
        let at = Pt::new(x, y);
        s.zoom_to_fit();
        s.on_pointer_move(at);
        let (px, py, _) = s.cursor_pixel().unwrap();
        for factor in [1.1, 1.5, 3.0, 0.7, 2.0, 0.9] {
            assert!(s.zoom_by(factor, at));
            let (nx, ny, _) = s.cursor_pixel().unwrap();
            // To the pixel of the screen, which was two of the picture.
            assert!(
                nx.abs_diff(px) <= 2 && ny.abs_diff(py) <= 2,
                "{at:?} {factor}: {nx},{ny} for {px},{py}"
            );
        }
    }
}

#[test]
fn the_picture_cannot_get_lost() {
    // Wide, high, small, tiny.
    for (width, height) in [(5120, 2880), (1200, 12000), (9000, 300), (400, 300), (2, 2)] {
        let mut s = session_on(opened(width, height, monitor(2560, 1440, 1.25)));
        let home = s.monitor.picture_rect();
        let (vw, vh) = s.view_size();
        let mut dice = 7u32;
        for i in 0..3000 {
            dice = dice.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let (a, b) = (
                (dice >> 20) as f32 / 4096.0,
                (dice >> 8 & 0xfff) as f32 / 4096.0,
            );
            let at = Pt::new(a * vw, b * vh);
            match i % 7 {
                0..3 => s.zoom_by(0.5 + b * 2.0, at),
                3 => s.pan((a - 0.5) * 9000.0, (b - 0.5) * 9000.0),
                4 => s.zoom_by(if a > 0.5 { 1e9 } else { 1e-9 }, at),
                5 => s.zoom_to_actual_size(at),
                _ => s.pan((a - 0.5) * 30.0, 0.0),
            };
            let picture = s.monitor.picture_rect();
            for (from, size, room, least) in [
                (picture.x, picture.w, vw, home.w),
                (picture.y, picture.h, vh, home.h),
            ] {
                assert!(size >= least - 0.01, "{picture:?}");
                if size <= room {
                    assert!(from >= -0.5 && from + size <= room + 0.5, "{picture:?}");
                } else {
                    assert!(from <= 101.0 && from + size >= room - 101.0, "{picture:?}");
                }
            }
            assert!(s.zoom_percent() <= 3200, "{} %", s.zoom_percent());
            assert_eq!(s.can_pan(), picture.w > vw + 0.5 || picture.h > vh + 0.5);
            assert!(s.cursor.is_none_or(|at| picture.grown(0.01).contains(at)));
        }
        s.zoom_to_fit();
        assert_eq!(s.monitor.picture_rect(), home);
        assert!(!s.zoom_by(0.5, Pt::new(9.0, 9.0)) && !s.zoom_by(f32::NAN, Pt::new(9.0, 9.0)));
        assert!(!s.can_undo());
    }
}

#[test]
fn the_layers_follow_and_nothing_drifts() {
    let mut s = large();
    for (i, tool) in DRAWING.into_iter().enumerate() {
        let at = (200.0 + 220.0 * i as f32, 300.0);
        s.draw(tool, at, (at.0 + 170.0, at.1 + 133.3));
    }
    let (start, layers) = (s.state(), s.layers.clone());
    let pixel = |s: &SelectionSession, i: usize| s.kept[i].annotation.clone();
    let mut dice = 99u32;
    for i in 0..10_000 {
        dice = dice.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let (a, b) = (
            (dice >> 20) as f32 / 4096.0,
            (dice >> 8 & 0xfff) as f32 / 4096.0,
        );
        if i % 3 == 0 {
            s.pan((a - 0.5) * 900.0, (b - 0.5) * 900.0);
        } else {
            s.zoom_by(0.6 + b, Pt::new(a * 2560.0, b * 1440.0));
        }
        if i % 500 == 0 {
            // Each of them is where its pixels are.
            for (index, layer) in s.layers.iter().enumerate() {
                let mut there = pixel(&s, index);
                there.go(&s.monitor.to_pixels().back());
                assert_eq!(layer.annotation, there);
            }
        }
    }
    assert_eq!(s.state(), start);
    s.zoom_to_fit();
    assert_eq!((s.state(), s.layers.clone()), (start, layers));
}

#[test]
fn what_is_drawn_from_nearby_is_the_same_in_the_file() {
    let draw = |s: &mut SelectionSession| {
        for (i, tool) in DRAWING.into_iter().enumerate() {
            let (x, y) = (2000.0 + 60.0 * i as f32, 1400.0);
            let (from, to) = (seen(s, x, y), seen(s, x + 48.0, y + 32.0));
            s.draw(tool, from, to);
        }
        s.build_document()
    };
    let far = draw(&mut large());
    for zoom in [1.5, 2.0, 7.3] {
        let mut s = large();
        s.zoom_by(zoom, Pt::new(1130.0, 700.0));
        let near = draw(&mut s);
        for (a, b) in std::iter::zip(&far.layers, &near.layers) {
            let (x, y) = (
                crate::geometry::annotation_bounds(&a.annotation, far.px_per_pt),
                crate::geometry::annotation_bounds(&b.annotation, near.px_per_pt),
            );
            let off = (x.x - y.x)
                .abs()
                .max((x.y - y.y).abs())
                .max((x.w - y.w).abs())
                .max((x.h - y.h).abs());
            // A pixel of the screen is two of the picture.
            assert!(off <= 4.0, "{zoom}: {a:?} {b:?}");
            match (&a.annotation, &b.annotation) {
                (Annotation::Arrow { width: a, .. }, Annotation::Arrow { width: b, .. })
                | (Annotation::Rect { width: a, .. }, Annotation::Rect { width: b, .. })
                | (Annotation::Freehand { width: a, .. }, Annotation::Freehand { width: b, .. })
                | (
                    Annotation::Highlighter { width: a, .. },
                    Annotation::Highlighter { width: b, .. },
                )
                | (Annotation::Text { size: a, .. }, Annotation::Text { size: b, .. })
                | (Annotation::Step { radius: a, .. }, Annotation::Step { radius: b, .. }) => {
                    assert!((a - b).abs() < 0.02, "{a} {b}");
                }
                (Annotation::Redact { kind: a, .. }, Annotation::Redact { kind: b, .. }) => {
                    assert_eq!(a, b)
                }
                (a, b) => assert_eq!(std::mem::discriminant(a), std::mem::discriminant(b)),
            }
        }
    }
}

#[test]
fn a_region_can_be_made_to_the_pixel_from_nearby() {
    let mut s = large();
    s.put_away();
    s.zoom_by(1000.0, Pt::new(1280.0, 720.0));
    assert_eq!(s.zoom_percent(), 3200);
    let (from, to) = (seen(&s, 2550.0, 1430.0), seen(&s, 2561.0, 1449.0));
    s.drag(from, to);
    assert_eq!(
        s.build_document().crop,
        PhysicalRect::new(2550, 1430, 11, 19)
    );
    s.zoom_to_fit();
    assert_eq!(
        s.build_document().crop,
        PhysicalRect::new(2550, 1430, 11, 19)
    );
}

#[test]
fn holding_space_moves_the_picture() {
    let mut s = large();
    // While it fits there is nothing to move.
    assert!(!s.can_pan() && !s.hold(true));
    s.zoom_by(3.0, Pt::new(1280.0, 720.0));
    let (view, picture) = (s.view.clone(), s.monitor.picture_rect());
    assert!(s.hold(true));
    s.on_pointer_move(Pt::new(1000.0, 700.0));
    assert_eq!(s.hovered(), Some(Target::Picture));
    s.down((1000.0, 700.0));
    s.go((1100.0, 650.0));
    assert_eq!(s.phase, SelectionPhase::Panning);
    let moved = s.monitor.picture_rect();
    assert_eq!((moved.x - picture.x, moved.y - picture.y), (100.0, -50.0));
    s.up((1100.0, 650.0));
    assert_eq!(
        (s.monitor.picture_rect(), s.region_count(), s.can_undo()),
        (moved, 1, false)
    );
    // Still held, it goes on, until it is taken away.
    s.down((500.0, 500.0));
    s.go((600.0, 600.0));
    s.lose((600.0, 600.0));
    assert_eq!(s.monitor.picture_rect(), moved);
    s.hold(false);
    assert_eq!(s.hovered(), Some(Target::Screen));
    assert_ne!(s.view, view);

    // In the middle of a drag nothing is zoomed under it.
    s.select_tool(Tool::Arrow);
    s.down((1000.0, 700.0));
    s.go((1200.0, 800.0));
    let view = s.view.clone();
    assert!(
        !s.zoom_by(2.0, Pt::new(9.0, 9.0))
            && !s.pan(50.0, 50.0)
            && !s.zoom_to_actual_size(Pt::new(9.0, 9.0))
    );
    s.zoom_to_fit();
    assert_eq!(s.view, view);
    s.up((1200.0, 800.0));
    assert_eq!(s.layers.len(), 1);
}

#[test]
fn undo_leaves_the_zoom_alone() {
    let mut s = large();
    s.draw(Tool::Redact, (1000.0, 700.0), (1100.0, 760.0));
    s.drag((3.0, 720.0), (400.0, 720.0));
    s.zoom_by(4.0, Pt::new(1050.0, 730.0));
    let (picture, hidden) = (s.monitor.picture_rect(), redacted(&s));
    let shown = rect_of(&s.layers[0].annotation);
    s.undo();
    s.redo();
    assert_eq!(
        (s.monitor.picture_rect(), rect_of(&s.layers[0].annotation)),
        (picture, shown)
    );
    assert_eq!(redacted(&s), hidden);
    // What is turned is seen whole again, and can then be looked at from nearby as well.
    s.apply_transform(TransformOp::RotateCw);
    assert_eq!(redacted(&s), hidden);
    let (vw, vh) = s.view_size();
    assert!(RectF::new(0.0, 0.0, vw, vh).contains_rect(s.crop.unwrap()));
    s.zoom_by(5.0, rect_of(&s.layers[0].annotation).center());
    s.pan(-60.0, 40.0);
    assert!(s.can_pan());
    assert_eq!(redacted(&s), hidden);
    let at = rect_of(&s.layers[0].annotation).center();
    s.on_pointer_move(at);
    let (x, y, _) = s.cursor_pixel().unwrap();
    assert!(hidden[0].contains(Pt::new(x as f32, y as f32)));
    s.undo_all();
    assert_eq!(s.layers.len(), 0);
}

#[test]
fn what_is_turned_and_moved_back_can_still_be_seen() {
    let mut s = session_on(opened(900, 1600, monitor(2560, 1440, 1.0)));
    s.open_with(PhysicalRect::new(100, 100, 500, 300));
    s.apply_transform(TransformOp::RotateCw);
    let at = s.crop.unwrap().center();
    s.drag((at.x, at.y), (2500.0, 1400.0));
    let corner = Pt::new(s.crop.unwrap().right(), s.crop.unwrap().bottom());
    s.zoom_by(20.0, corner);
    let screen = RectF::new(0.0, 0.0, 2560.0, 1440.0);
    for undo in [true, false, true] {
        assert!(if undo { s.undo() } else { s.redo() });
        let seen = s.crop.unwrap().intersection(screen);
        assert!(seen.w > 1000.0 && seen.h > 1000.0, "{:?}", s.crop);
    }
}

#[test]
fn a_frozen_screen_has_no_zoom() {
    let mut s = with_region();
    let monitor = s.monitor.clone();
    assert!(!s.can_zoom() && !s.can_pan());
    assert!(!s.zoom_by(2.0, Pt::new(200.0, 200.0)) && !s.zoom_to_fit() && !s.pan(5.0, 5.0));
    assert!(!s.zoom_to_actual_size(Pt::new(200.0, 200.0)));
    assert_eq!((s.monitor.clone(), s.zoom_percent()), (monitor, 100));
    assert!(!s.hold(true));
}
