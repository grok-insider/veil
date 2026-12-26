//! Regions and turning: the layers stay on the pixels they were put on.

use super::*;

/// Each of them does something else to the view, and all of them can be done after each other.
fn change_the_view(s: &mut SelectionSession, what: usize) -> String {
    let (vw, vh) = s.view_size();
    match what % 14 {
        turn @ 0..4 => format!("{:?} {}", TURNS[turn], s.apply_transform(TURNS[turn])),
        4 => format!("all of it {}", s.select_fullscreen()),
        5 => format!(
            "region {}",
            s.select_physical_region(PhysicalRect::new(301, 203, 777, 555))
        ),
        6 => {
            // By a place in the region where there is no layer.
            s.select_layer(None);
            let places =
                (0..400).map(|i| Pt::new(vw * (i % 20) as f32 / 20.0, vh * (i / 20) as f32 / 20.0));
            let Some(from) = places.into_iter().find(|at| {
                s.on_pointer_move(*at);
                s.hovered() == Some(Target::Region(Handle::Move))
            }) else {
                return "no room to drag".into();
            };
            s.drag((from.x, from.y), (from.x + 61.3, from.y + 23.7));
            format!("drag from {from:?}")
        }
        7 => format!("nudge {}", s.nudge(-7, 3)),
        8 => format!("reset {}", s.reset_transforms()),
        9 => format!("percent {}", s.set_resize_percent(75)),
        10 => format!("custom {}", s.set_resize_custom(Some(640), Some(360))),
        11 => {
            s.cycle_aspect_preset();
            format!("aspect {:?}", s.aspect_preset)
        }
        12 => format!("undo {}", s.undo()),
        _ => format!("redo {}", s.redo()),
    }
}

#[test]
fn a_redaction_stays_on_its_pixels_whatever_is_done_to_the_view() {
    for (scale, seed) in [
        (1.0, 1u32),
        (1.25, 2),
        (1.5, 3),
        (2.0, 4),
        (1.0, 5),
        (1.25, 6),
        (1.5, 7),
        (2.0, 8),
    ] {
        let mut s = session_on(monitor(2560, 1440, scale));
        s.drag((130.0, 90.0), (700.3, 460.7));
        s.draw(Tool::Redact, (240.3, 160.2), (420.9, 230.6));
        s.set_redact_inverse(true);
        s.draw(Tool::Redact, (440.3, 160.2), (460.9, 230.6));
        let hidden = redacted(&s);
        assert_eq!(hidden.len(), 2);
        // Its creation is not to be undone.
        let steps = s.history.steps();
        let mut dice = seed;
        let mut done = Vec::new();
        for _ in 0..200 {
            dice = dice.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let what = (dice >> 16) as usize;
            if what % 14 == 12 && s.history.steps() == steps {
                continue;
            }
            done.push(change_the_view(&mut s, what));
            assert_eq!(redacted(&s), hidden, "scale {scale}: {done:?}");
        }
    }
}

#[test]
fn turning_and_then_choosing_another_region_turns_the_layers_back() {
    for scale in [1.0, 1.25, 1.5, 2.0] {
        for turn in TURNS {
            for region in [
                PhysicalRect::new(0, 0, 2560, 1440),
                PhysicalRect::new(100, 60, 900, 800),
            ] {
                let mut s = session_on(monitor(2560, 1440, scale));
                s.drag((100.0, 100.0), (500.0, 400.0));
                s.draw(Tool::Redact, (150.0, 150.0), (250.0, 200.0));
                let hidden = redacted(&s);
                assert!(s.apply_transform(turn));
                assert!(s.select_physical_region(region));
                assert!(s.transform.is_identity());
                assert_eq!(s.build_document().crop, region);
                assert_eq!(redacted(&s), hidden, "{turn:?} {region:?}");
                assert_eq!(s.undo_all(), 4);
                assert_eq!(s.build_document().transform, ImageTransform::IDENTITY);
                assert_eq!(
                    (s.crop, s.layers.len(), s.phase.clone()),
                    (None, 0, SelectionPhase::Idle)
                );
            }
        }
    }
}

#[test]
fn moving_a_turned_region_moves_nothing_on_the_picture() {
    for turn in TURNS {
        for before in [true, false] {
            let mut s = session();
            s.drag((200.0, 150.0), (550.0, 375.0));
            let draw = |s: &mut SelectionSession| {
                let crop = s.crop.unwrap();
                let at = (crop.x + crop.w * 0.25, crop.y + crop.h * 0.4);
                s.draw(Tool::Redact, at, (at.0 + 60.0, at.1 + 30.0))
            };
            if before {
                draw(&mut s);
            }
            assert!(s.apply_transform(turn));
            if !before {
                draw(&mut s);
            }
            let (hidden, start) = (redacted(&s), s.state());
            let (region, seen) = (s.physical_crop(), s.crop.unwrap());
            let shown = rect_of(&s.layers[0].annotation);

            s.drag(
                (seen.x + 10.0, seen.y + 10.0),
                (seen.x + 210.0, seen.y + 70.0),
            );
            let moved = rect_of(&s.layers[0].annotation);
            assert!(
                (moved.x - shown.x - 200.0).abs() < 0.01 && (moved.y - shown.y - 60.0).abs() < 0.01
            );
            assert_eq!((redacted(&s), s.physical_crop()), (hidden.clone(), region));
            let (dx, dy) = (5, -3);
            assert!(s.nudge(dx, dy));
            let nudged = rect_of(&s.layers[0].annotation);
            assert!(
                (nudged.x - moved.x - 2.5).abs() < 0.01 && (nudged.y - moved.y + 1.5).abs() < 0.01
            );
            assert_eq!((redacted(&s), s.physical_crop()), (hidden.clone(), region));

            assert!(s.undo() && s.undo());
            assert_eq!(s.state(), start);
            assert!(s.redo() && s.redo());
            assert_eq!(redacted(&s), hidden);

            // In one go it can go further than it is large, as far as the screen goes.
            s.down((s.crop.unwrap().x + 10.0, s.crop.unwrap().y + 10.0));
            s.go((3000.0, 3000.0));
            let crop = s.crop.unwrap();
            assert_eq!((crop.right(), crop.bottom()), (1280.0, 720.0));
            s.up((3000.0, 3000.0));
            assert_eq!((s.crop, redacted(&s)), (Some(crop), hidden));
        }
    }
}

#[test]
fn sizes_turn_with_the_picture_and_come_back() {
    // All of a high screen, which has to be shown smaller when it lies on its side.
    for (width, height, scale) in [(2560, 1440, 1.0), (1440, 2560, 1.5), (3840, 2160, 2.0)] {
        let mut s = session_on(monitor(width, height, scale));
        s.select_fullscreen();
        for (i, tool) in DRAWING.into_iter().enumerate() {
            let at = (60.0 + 90.0 * (i % 5) as f32, 80.0 + 200.0 * (i / 5) as f32);
            s.draw(tool, at, (at.0 + 40.0, at.1 + 30.0));
        }
        let frame = CaptureFrame::new(40, 20, vec![9; 40 * 20 * 4]).unwrap();
        s.paste_image_layer(Arc::new(frame), None);
        let start = s.state();
        let sizes = |s: &SelectionSession| -> Vec<f32> {
            let mut sizes = Vec::new();
            for layer in s.build_document().layers {
                sizes.extend(match layer.annotation {
                    Annotation::Arrow { width, .. }
                    | Annotation::Freehand { width, .. }
                    | Annotation::Highlighter { width, .. } => vec![width],
                    Annotation::Rect { rect, width, .. } => vec![width, rect.w * rect.h],
                    Annotation::Text { size, .. } => vec![size],
                    Annotation::Step { radius, .. } => vec![radius],
                    Annotation::Redact { rect, .. }
                    | Annotation::Spotlight { rect, .. }
                    | Annotation::SmartErase { rect }
                    | Annotation::Image { rect, .. } => vec![rect.w * rect.h],
                });
            }
            sizes
        };
        let expected = sizes(&s);
        // There and back, and then all the way round.
        let round = [TransformOp::RotateCw; 4];
        for turn in [
            TransformOp::RotateCw,
            TransformOp::FlipV,
            TransformOp::RotateCcw,
            TransformOp::FlipH,
        ]
        .into_iter()
        .chain(round)
        {
            assert!(s.apply_transform(turn));
            assert_eq!(sizes(&s), expected, "{turn:?}");
        }
        assert!(s.transform.is_identity());
        let (view, kept, _) = s.state();
        assert_eq!(view, start.0);
        for (a, b) in std::iter::zip(&kept, &start.1) {
            if !matches!(a.annotation, Annotation::Text { .. }) {
                assert_eq!(a, b);
            }
        }
        s.undo_all();
        s.redo_all();
        assert_eq!(s.state().0, view);
    }
}

/// Otherwise every pixel would be smeared over two of them.
#[test]
fn a_turned_region_is_shown_pixel_for_pixel() {
    for scale in [1.0, 1.25, 1.5, 1.6, 1.75, 2.0, 2.4] {
        let mut s = session_on(monitor(2560, 1440, scale));
        s.select_physical_region(PhysicalRect::new(300, 200, 1000, 700));
        for turn in [TransformOp::FlipH, TransformOp::RotateCw] {
            s.apply_transform(turn);
            let (crop, (width, height)) = (s.crop.unwrap(), s.picture_dims());
            let off = |points: f32, pixels: u32| f64::from(points) * scale - f64::from(pixels);
            assert!(
                off(crop.w, width).abs() < 0.01 && off(crop.h, height).abs() < 0.01,
                "{crop:?} at {scale}"
            );
        }
    }
}

/// The box of a text in the document, seen from the corner of the region as it is turned.
fn text_box(s: &SelectionSession) -> (RectF, RectF) {
    let doc = s.build_document();
    let text = doc
        .layers
        .iter()
        .find(|layer| matches!(layer.annotation, Annotation::Text { .. }))
        .unwrap();
    let bounds = crate::geometry::annotation_bounds(&text.annotation, doc.px_per_pt);
    let (w, h) = doc
        .transform
        .transformed_dims(doc.crop.width, doc.crop.height);
    (
        bounds,
        RectF::new(doc.crop.x as f32, doc.crop.y as f32, w as f32, h as f32),
    )
}

#[test]
fn a_text_stays_where_it_was_and_inside_the_region_when_it_is_turned() {
    let turns = [
        (TransformOp::RotateCw, 1),
        (TransformOp::RotateCcw, 1),
        (TransformOp::FlipH, 0),
        (TransformOp::FlipV, 0),
    ];
    for (turn, quarter) in turns {
        for at in [
            (110.0, 110.0),
            (375.0, 360.0),
            (250.0, 250.0),
            (380.0, 112.0),
        ] {
            let mut s = with_region();
            s.select_tool(Tool::Text);
            s.click(at);
            s.commit_text("Hello there");
            let (was, region) = text_box(&s);
            assert!(region.contains_rect(was), "{was:?} {region:?}");
            assert!(s.apply_transform(turn));
            let (is, turned) = text_box(&s);
            assert!(
                turned.grown(0.1).contains_rect(is),
                "{turn:?} {at:?}: {is:?} in {turned:?}"
            );
            assert_eq!((was.w, was.h), (is.w, is.h));
            // Its middle is on the same spot of the picture, unless it had to come in.
            let doc = s.build_document();
            let middle = covered(&doc, RectF::from_points(is.center(), is.center()));
            let off = Pt::new(middle.x, middle.y).dist(was.center());
            let had_to = if quarter == 1 { was.w * 0.5 } else { 1.0 };
            assert!(off <= had_to, "{turn:?} {at:?}: {off}");
            // And turned back, it is where it was.
            assert!(s.undo());
            assert_eq!(text_box(&s).0, was);
        }
    }
    // Lines that are wider than the region when it is turned are broken anew.
    let mut s = with_region();
    s.select_tool(Tool::Text);
    s.click((110.0, 150.0));
    s.commit_text(&"words that go on ".repeat(5));
    let was = text_box(&s).0;
    assert!(was.w > 300.0 && s.apply_transform(TransformOp::RotateCw));
    let (is, turned) = text_box(&s);
    assert!(turned.grown(0.1).contains_rect(is), "{is:?} in {turned:?}");
    assert!(s.undo());
    assert_eq!(text_box(&s).0, was);
}

/// A pasted screenshot is many megabytes, and one of them is enough.
#[test]
fn an_image_is_turned_with_the_picture_and_held_once() {
    let mut s = with_region();
    let pixels: Vec<u8> = (0..30 * 20 * 4).map(|i| i as u8).collect();
    let frame = CaptureFrame::new(30, 20, pixels).unwrap();
    assert!(s.paste_image_layer(Arc::new(frame.clone()), Some(Pt::new(200.0, 200.0))));
    let pasted = |s: &SelectionSession| match &s.build_document().layers[0].annotation {
        Annotation::Image { frame, rect, .. } => (frame.clone(), *rect),
        other => panic!("{other:?}"),
    };
    let first = Arc::downgrade(&pasted(&s).0);
    assert!(s.apply_transform(TransformOp::RotateCw));
    let (turned, rect) = pasted(&s);
    assert_eq!(
        (turned.width, turned.height, rect.w, rect.h),
        (20, 30, 20.0, 30.0)
    );
    assert_eq!(turned.sample(19, 0), frame.sample(0, 0));
    assert!(first.upgrade().is_none());
    assert!(s.undo());
    assert_eq!(*pasted(&s).0, frame);
    assert!(s.redo());
    assert_eq!(pasted(&s), (turned, rect));
}

#[test]
fn several_regions_are_not_turned() {
    let mut s = with_region();
    s.toggle_multi_region();
    s.drag((700.0, 100.0), (900.0, 300.0));
    assert_eq!(s.region_count(), 2);
    let start = s.state();
    for turn in TURNS {
        assert!(!s.apply_transform(turn));
    }
    assert!(s.why_not_turn().is_some());
    assert_eq!(s.state(), start);
    let (doc, regions) = (s.build_document(), s.all_crops());
    assert_eq!(
        doc.all_crops(),
        regions
            .iter()
            .map(|r| s.monitor.logical_to_physical(*r))
            .collect::<Vec<_>>()
    );
    // With one of them left it works, and undoing that brings the other one back.
    assert!(s.on_escape().is_none());
    assert_eq!((s.region_count(), s.why_not_turn()), (1, None));
    assert!(s.apply_transform(TransformOp::RotateCw));
    assert!(s.undo() && s.undo());
    assert_eq!(s.state(), start);
}

#[test]
fn what_is_turned_can_be_moved_but_not_resized() {
    let mut s = with_region();
    assert!(s.can_resize_region());
    s.apply_transform(TransformOp::RotateCw);
    let crop = s.crop.unwrap();
    for handle in Handle::PERIMETER {
        let at = handle.center(crop);
        s.on_pointer_move(at);
        assert_eq!(
            s.hovered(),
            Some(Target::Region(Handle::Move)),
            "{handle:?}"
        );
    }
    assert!(!s.can_resize_region());
    assert!(!s.resize_region(5, 5));
}

/// The picture is there as it was taken, with what was drawn on it where it was.
#[test]
fn a_new_region_can_be_made_beside_a_turned_one() {
    for scale in [1.0, 1.25, 1.5, 2.0] {
        for turn in TURNS {
            let mut s = session_on(monitor(2560, 1440, scale));
            s.drag((100.0, 100.0), (400.0, 300.0));
            s.draw(Tool::Redact, (150.0, 150.0), (250.0, 200.0));
            s.draw(Tool::Text, (220.0, 170.0), (220.0, 170.0));
            let (straight, hidden) = (s.kept.clone(), redacted(&s));
            assert!(s.apply_transform(turn));
            let turned = (s.state(), s.crop);
            let steps = s.history.steps();

            s.down((600.0, 450.0));
            s.go((700.0, 500.0));
            assert_eq!(s.phase, SelectionPhase::DraggingNew);
            assert_eq!(redacted(&s), hidden);
            s.lose((700.0, 500.0));
            assert_eq!((s.state(), s.crop), turned, "given up");
            s.down((600.0, 450.0));
            s.go((700.0, 500.0));
            s.up((601.0, 451.0));
            assert_eq!((s.state(), s.crop), turned, "too small");
            assert_eq!(s.history.steps(), steps);

            s.drag((600.0, 450.0), (700.0, 520.0));
            let region = RectF::new(600.0, 450.0, 100.0, 70.0);
            assert_eq!(
                s.physical_crop(),
                Some(s.monitor.logical_to_physical(region)),
                "{turn:?} at {scale}"
            );
            assert!(s.transform.is_identity());
            assert_eq!(redacted(&s), hidden);
            assert!(same_places(&s.kept, &straight), "{turn:?} at {scale}");
            let made = s.state();
            assert!(s.undo());
            assert_eq!((s.state(), s.crop), turned);
            assert!(s.redo());
            assert_eq!(s.state(), made);
        }
    }
}

#[test]
fn a_click_beside_a_turned_region_is_one_beside_any_region() {
    let there = RectF::new(700.0, 400.0, 300.0, 200.0);
    for (at, taken) in [((800.0, 500.0), Some(there)), ((1200.0, 100.0), None)] {
        let mut s = with_region();
        s.set_windows(vec![window(there)]);
        s.apply_transform(TransformOp::RotateCw);
        let turned = s.state();
        // A second region is not possible.
        s.hold_modifiers(true, false);
        s.click(at);
        s.drag((800.0, 600.0), (900.0, 700.0));
        assert_eq!(s.state(), turned);
        s.hold_modifiers(false, false);
        s.click(at);
        assert_eq!((s.crop, s.transform.is_identity()), (taken, true));
        assert!(s.undo());
        assert_eq!(s.state(), turned);
        // Once something is drawn, it takes nothing away.
        s.draw(Tool::Rect, (250.0, 200.0), (350.0, 300.0));
        let drawn = s.state();
        s.click(at);
        assert_eq!(s.state(), drawn);
    }
}

/// Only the region is another one. The text would be in a place where nobody put it.
#[test]
fn a_text_does_not_go_along_to_another_region() {
    for turn in TURNS {
        let mut s = with_region();
        s.draw(Tool::Text, (300.0, 250.0), (300.0, 250.0));
        let straight = s.kept.clone();
        assert!(s.apply_transform(turn));
        assert!(s.select_physical_region(PhysicalRect::new(1600, 900, 300, 200)));
        assert!(same_places(&s.kept, &straight), "{turn:?}");
    }
}

/// Whether all layers are where they were, but for the rounding of a text that was turned.
fn same_places(layers: &[Layer], others: &[Layer]) -> bool {
    let middle =
        |layer: &Layer| crate::geometry::annotation_bounds(&layer.annotation, 1.0).center();
    layers.len() == others.len()
        && layers
            .iter()
            .zip(others)
            .all(|(a, b)| a.id == b.id && middle(a).dist(middle(b)) < 0.05)
}

#[test]
fn a_region_is_never_empty() {
    let (vw, vh) = (1280.0, 720.0);
    let regions = [
        ((0.0, 0.0), (300.0, 200.0)),
        ((980.0, 520.0), (1280.0, 720.0)),
        ((500.0, 0.0), (800.0, 720.0)),
        ((0.0, 300.0), (1280.0, 500.0)),
        ((400.0, 300.0), (600.0, 400.0)),
    ];
    for (from, to) in regions {
        for handle in Handle::PERIMETER {
            for (dx, dy) in [
                (-2.0, -2.0),
                (2.0, 2.0),
                (-2.0, 2.0),
                (2.0, -2.0),
                (0.0, 0.0),
            ] {
                let mut s = session();
                s.drag(from, to);
                let at = handle.center(s.crop.unwrap());
                s.drag((at.x, at.y), (at.x + dx * vw, at.y + dy * vh));
                let crop = s.crop.expect("the region is gone");
                assert!(
                    crop.w >= 4.0 && crop.h >= 4.0,
                    "{handle:?} {dx} {dy}: {crop:?}"
                );
                assert!(RectF::new(0.0, 0.0, vw, vh).contains_rect(crop), "{crop:?}");
                assert_eq!(s.build_document().crop, s.monitor.logical_to_physical(crop));
            }
        }
    }
}

#[test]
fn a_region_that_is_still_too_small_is_not_copied() {
    let mut s = session();
    s.down((600.0, 300.0));
    s.go((620.0, 330.0));
    s.go((601.0, 300.0));
    assert!(s.confirm_copy().is_none() && s.confirm_save().is_none() && s.confirm_pin().is_none());
    s.go((700.0, 400.0));
    let Some(SessionAction::CopyPng(doc)) = s.confirm_copy() else {
        panic!("nothing was copied");
    };
    assert_eq!(doc.crop, PhysicalRect::new(1200, 600, 200, 200));
}

#[test]
fn a_button_held_beside_the_region_does_not_take_it_away_from_what_is_done_with_it() {
    let region = PhysicalRect::new(200, 200, 400, 400);
    let mut s = session();
    s.drag((100.0, 100.0), (300.0, 300.0));
    assert_eq!(s.physical_crop(), Some(region));
    s.down((600.0, 500.0));
    let Some(SessionAction::CopyPng(doc)) = s.confirm_copy() else {
        panic!("nothing was copied");
    };
    assert_eq!(doc.crop, region);
    s.up((600.0, 500.0));
    assert_eq!(s.physical_crop(), Some(region));
    // Once it is let go it is a click.
    s.drag((600.0, 500.0), (600.0, 500.0));
    assert_eq!(s.physical_crop(), None);
    // Without a region there is nothing yet, and perhaps there is one on another screen.
    s.down((600.0, 500.0));
    assert!(s.confirm_copy().is_none() && s.confirm_pin().is_none());
    s.go((900.0, 700.0));
    assert!(s.confirm_copy().is_some());
}

#[test]
fn an_aspect_preset_returns_to_the_region_that_was_drawn() {
    let regions = [
        ((100.0, 100.0), (500.0, 340.0)),
        ((1080.0, 100.0), (1280.0, 720.0)),
        ((0.0, 700.0), (900.0, 720.0)),
        ((3.0, 5.0), (11.0, 12.0)),
        ((0.0, 0.0), (1280.0, 720.0)),
    ];
    for (from, to) in regions {
        let mut s = session();
        s.drag(from, to);
        let drawn = s.physical_crop().unwrap();
        for _ in 0..3 {
            for _ in 0..AspectPreset::ALL.len() {
                s.cycle_aspect_preset();
                let region = s.physical_crop().unwrap();
                let ratio = s
                    .aspect_preset
                    .ratio()
                    .unwrap_or(drawn.width as f32 / drawn.height as f32);
                // To the pixel.
                let off = (region.width as f32 - region.height as f32 * ratio).abs();
                assert!(off <= ratio.max(1.0), "{:?}: {region:?}", s.aspect_preset);
            }
            assert_eq!(
                (s.aspect_preset, s.physical_crop()),
                (AspectPreset::Free, Some(drawn))
            );
        }
        // Undo brings the preset back with the region.
        s.set_aspect_preset(AspectPreset::Ratio9x16);
        s.set_aspect_preset(AspectPreset::Ratio1x1);
        s.undo();
        assert_eq!(s.aspect_preset, AspectPreset::Ratio9x16);
        s.undo();
        assert_eq!(
            (s.aspect_preset, s.physical_crop()),
            (AspectPreset::Free, Some(drawn))
        );
    }
}

#[test]
fn an_aspect_preset_holds_for_new_regions_and_for_every_handle() {
    let mut s = session();
    s.set_aspect_preset(AspectPreset::Ratio16x9);
    assert!(!s.can_undo());
    let shape = |s: &SelectionSession| {
        let region = s.physical_crop().unwrap();
        let off = (region.width as f32 - region.height as f32 * 16.0 / 9.0).abs();
        assert!(off <= 2.0 && s.has_its_aspect(), "{region:?}");
        region
    };
    // Into every corner of the screen, where one side has more room than the other.
    for to in [
        (1279.0, 100.0),
        (1270.0, 719.0),
        (3.0, 700.0),
        (0.0, 0.0),
        (700.0, 0.0),
    ] {
        s.drag((640.0, 80.0), to);
        shape(&s);
        s.put_away();
    }
    s.drag((400.0, 200.0), (720.0, 380.0));
    for handle in Handle::PERIMETER {
        for (dx, dy) in [
            (40.0, 30.0),
            (-60.0, -20.0),
            (900.0, 900.0),
            (-900.0, -900.0),
        ] {
            let before = s.state();
            let at = handle.center(s.crop.unwrap());
            s.drag((at.x, at.y), (at.x + dx, at.y + dy));
            shape(&s);
            assert!(s.history.steps() > 0);
            while s.state() != before {
                assert!(s.undo());
            }
        }
    }
    for (dw, dh) in [
        (1, 0),
        (0, 1),
        (-10, 0),
        (0, -10),
        (9999, 0),
        (0, 9999),
        (-9999, 0),
    ] {
        s.resize_region(dw, dh);
        shape(&s);
    }
    // A window is taken as it is.
    s.put_away();
    s.set_windows(vec![window(RectF::new(100.0, 80.0, 500.0, 400.0))]);
    s.click((200.0, 200.0));
    assert!(s.has_region() && !s.has_its_aspect());
}

#[test]
fn a_custom_size_keeps_the_shape_of_the_region() {
    let same_shape = |s: &SelectionSession| {
        let ((w, h), (rw, rh)) = (s.output_pixel_dims(), s.picture_dims());
        let (across, down) = (w as f32 / rw as f32, h as f32 / rh as f32);
        assert!((across / down - 1.0).abs() < 0.02, "{w}x{h} for {rw}x{rh}");
    };
    let mut s = with_region();
    s.set_resize_custom(Some(400), None);
    same_shape(&s);
    // Smaller and smaller and back in one drag: the size is what it was.
    s.down((500.0, 400.0));
    for to in [
        (300.0, 390.0),
        (130.0, 130.0),
        (500.0, 200.0),
        (500.0, 400.0),
    ] {
        s.go(to);
        same_shape(&s);
    }
    s.up((500.0, 400.0));
    assert_eq!(s.output_pixel_dims(), (400, 300));

    s.drag((500.0, 400.0), (500.0, 250.0));
    assert_eq!(s.output_pixel_dims(), (400, 150));
    s.apply_transform(TransformOp::RotateCw);
    assert_eq!(s.output_pixel_dims(), (150, 400));
    s.apply_transform(TransformOp::FlipH);
    assert_eq!(s.output_pixel_dims(), (150, 400));
    s.undo();
    s.undo();
    assert_eq!(s.output_pixel_dims(), (400, 150));
    s.set_aspect_preset(AspectPreset::Ratio1x1);
    same_shape(&s);
    s.drag((900.0, 100.0), (1000.0, 600.0));
    same_shape(&s);

    // Without the lock it is what was asked for.
    s.resize_lock_aspect = false;
    s.set_resize_custom(Some(500), Some(500));
    s.select_fullscreen();
    assert_eq!(s.output_pixel_dims(), (500, 500));
}

#[test]
fn a_region_that_is_turned_keeps_its_shape() {
    let mut s = with_region();
    s.apply_transform(TransformOp::RotateCw);
    let turned = s.state();
    s.set_aspect_preset(AspectPreset::Ratio16x9);
    s.cycle_aspect_preset();
    assert!(s.why_not_reshape().is_some());
    assert_eq!((s.aspect_preset, s.state()), (AspectPreset::Free, turned));
    s.reset_transforms();
    assert!(s.why_not_reshape().is_none());
    s.set_aspect_preset(AspectPreset::Ratio16x9);
    assert_eq!(s.aspect_preset, AspectPreset::Ratio16x9);
    assert_eq!(s.output_pixel_dims(), (800, 450));
}

#[test]
fn a_side_that_is_typed_brings_the_other_one_along() {
    let mut s = with_region();
    assert!(s.set_resize_custom(Some(200), None));
    assert_eq!(s.output_pixel_dims(), (200, 150));
    assert!(s.set_resize_custom(None, Some(600)));
    assert_eq!(s.output_pixel_dims(), (800, 600));
    // It stops where a side is as large as it can be, and is still not stretched.
    assert!(s.set_resize_custom(None, Some(9_000)));
    assert_eq!(s.output_pixel_dims(), (8192, 6144));
    assert!(s.set_resize_custom(Some(1), None));
    assert_eq!(s.output_pixel_dims(), (1, 1));
    assert!(
        s.set_resize_custom(Some(500), Some(100)),
        "both as they were typed"
    );
    assert_eq!(s.output_pixel_dims(), (500, 100));
    for nothing in [
        (None, None),
        (Some(0), None),
        (Some(0), Some(0)),
        (Some(500), Some(100)),
    ] {
        assert!(!s.set_resize_custom(nothing.0, nothing.1), "{nothing:?}");
    }
    s.resize_lock_aspect = false;
    assert!(s.set_resize_custom(Some(640), None));
    assert_eq!(s.output_pixel_dims(), (640, 100));
    assert!(s.undo());
    assert_eq!(
        s.output_pixel_dims(),
        (800, 600),
        "a size being typed is one step"
    );
}

#[test]
fn resetting_is_one_step() {
    let mut s = with_region();
    s.draw(Tool::Redact, (150.0, 150.0), (250.0, 200.0));
    let plain = s.state();
    s.apply_transform(TransformOp::RotateCw);
    s.set_resize_percent(50);
    let turned = s.state();
    assert!(s.reset_transforms());
    assert_eq!(s.state(), plain);
    assert!(!s.reset_transforms());
    assert!(s.undo());
    assert_eq!(s.state(), turned);
}

#[test]
fn the_pointer_and_the_file_agree_on_an_opened_picture() {
    // Larger than the monitor both ways, narrow and very long, and smaller than it.
    let sizes = [
        (1200, 4000),
        (5120, 2880),
        (1200, 12000),
        (600, 7200),
        (640, 400),
        (3, 2),
    ];
    for (width, height) in sizes {
        for scale in [1.0, 1.25, 2.0] {
            let mut s = session_on(opened(width, height, monitor(2560, 1440, scale)));
            s.open_with(PhysicalRect::new(0, 0, width, height));
            assert!(!s.can_undo());
            let picture = s.monitor.picture_rect();
            assert_eq!(s.crop, Some(picture));
            // A redaction from a pixel under the pointer to another one.
            let at = |x: f32, y: f32| (picture.x + picture.w * x, picture.y + picture.h * y);
            let (from, to) = (at(0.25, 0.3), at(0.75, 0.6));
            if (to.0 - from.0).min(to.1 - from.1) < 4.0 {
                continue;
            }
            s.on_pointer_move(Pt::new(from.0, from.1));
            let first = s.cursor_pixel().unwrap();
            s.on_pointer_move(Pt::new(to.0, to.1));
            let last = s.cursor_pixel().unwrap();
            s.draw(Tool::Redact, from, to);
            let rect = redacted(&s)[0];
            let per_point = width as f32 / picture.w;
            assert!(
                (rect.x - first.0 as f32).abs() <= per_point.max(1.0),
                "{rect:?} {first:?}"
            );
            assert!(
                (rect.right() - last.0 as f32).abs() <= per_point.max(1.0),
                "{rect:?} {last:?}"
            );
            assert!((rect.y - first.1 as f32).abs() <= per_point.max(1.0));
            assert!((rect.bottom() - last.1 as f32).abs() <= per_point.max(1.0));
        }
    }
}

#[test]
fn nothing_leaves_an_opened_picture() {
    let mut s = session_on(opened(800, 600, monitor(2560, 1440, 1.0)));
    let picture = s.monitor.picture_rect();
    s.set_windows(vec![WindowCandidate {
        address: "0x1".into(),
        class: "editor".into(),
        title: String::new(),
        rect: RectF::new(0.0, 0.0, 1300.0, 700.0),
    }]);
    // The pointer stays on it, and so do regions, whatever they are made with.
    for pt in [
        Pt::new(0.0, 0.0),
        Pt::new(2560.0, 1440.0),
        Pt::new(-50.0, 720.0),
    ] {
        s.on_pointer_move(pt);
        assert!(picture.contains(s.cursor.unwrap()));
        assert!(
            s.hovered_snap()
                .is_none_or(|(rect, _)| picture.contains_rect(rect))
        );
    }
    s.drag((100.0, 100.0), (2500.0, 1400.0));
    assert_eq!(s.crop, Some(picture));
    s.put_away();
    s.drag((700.0, 500.0), (1000.0, 700.0));
    for (dx, dy) in [(5000, 5000), (-9000, -9000)] {
        s.nudge(dx, dy);
        assert!(picture.contains_rect(s.crop.unwrap()));
    }
    for handle in Handle::PERIMETER {
        let at = handle.center(s.crop.unwrap());
        s.drag((at.x, at.y), (at.x * 3.0 - 2000.0, at.y * 3.0 - 1400.0));
        assert!(picture.contains_rect(s.crop.unwrap()));
    }
    s.select_fullscreen();
    let id = s.draw(Tool::Arrow, (1000.0, 600.0), (2500.0, 1400.0));
    assert!(
        picture
            .grown(8.0)
            .contains_rect(s.layer_bounds(id).unwrap())
    );
}

#[test]
fn a_nudge_is_a_pixel_at_every_scale() {
    for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
        let mut s = session_on(monitor(2560, 1440, scale));
        assert!(!s.nudge(1, 1));
        s.drag((100.0, 100.0), (300.0, 200.0));
        let from = s.physical_crop().unwrap();
        for i in 1..=30 {
            assert!(s.nudge(1, -1));
            assert_eq!(
                s.physical_crop(),
                Some(PhysicalRect {
                    x: from.x + i,
                    y: from.y - i,
                    ..from
                })
            );
        }
        assert!(s.resize_region(1, 10));
        assert!(s.resize_region(-3, 0));
        let size = s.physical_crop().unwrap();
        assert_eq!(
            (size.width, size.height),
            (from.width - 2, from.height + 10)
        );
        assert!(s.undo() && s.undo());
        assert_eq!(s.physical_crop(), Some(from));
        // It stops at the edge.
        assert!(s.nudge(-9999, -9999));
        assert_eq!(s.physical_crop(), Some(PhysicalRect { x: 0, y: 0, ..from }));
        assert!(!s.nudge(-1, 0));
        s.resize_region(i32::MIN, i32::MAX);
        assert_eq!(s.physical_crop(), Some(PhysicalRect::new(0, 0, 1, 1440)));
    }
}

#[test]
fn an_initial_region_is_not_something_to_undo() {
    let mut s = session();
    s.open_with(PhysicalRect::new(100, 100, 50, 60));
    assert_eq!(
        (s.physical_crop(), s.phase.clone()),
        (
            Some(PhysicalRect::new(100, 100, 50, 60)),
            SelectionPhase::Selected
        )
    );
    assert!(!s.can_undo() && !s.undo());
    let mut s = session();
    s.open_with(PhysicalRect::new(9999, 9999, 50, 60));
    assert_eq!((s.crop, s.phase.clone()), (None, SelectionPhase::Idle));
}

#[test]
fn a_turned_view_shows_the_pixel_under_the_pointer() {
    // Every pixel has its own colour.
    let (width, height) = (320u32, 180u32);
    let pixels: Vec<u8> = (0..width * height)
        .flat_map(|i| [i as u8, (i >> 8) as u8, 77, 255])
        .collect();
    let frame = Arc::new(CaptureFrame::new(width, height, pixels).unwrap());
    let whole = PhysicalRect::new(0, 0, width, height);
    let on = [
        (
            monitor(width, height, 1.0),
            PhysicalRect::new(40, 30, 60, 50),
        ),
        // Where the picture is, and where it is shown once it is turned, have little in common.
        (opened(width, height, monitor(200, 900, 1.0)), whole),
        (opened(width, height, monitor(2560, 900, 2.0)), whole),
    ];
    for (turn, (monitor, region)) in TURNS
        .into_iter()
        .flat_map(|turn| on.clone().map(|on| (turn, on)))
    {
        let mut s = SelectionSession::new(monitor, frame.clone(), &Config::default());
        s.open_with(region);
        s.apply_transform(turn);
        let crop = s.crop.unwrap();
        let region = frame.crop(region).unwrap();
        let turned = crate::frame::apply_image_transform(&region, s.transform);
        for (i, j) in [
            (0, 0),
            (1, 0),
            (0, 1),
            (13, 7),
            (turned.width - 1, turned.height - 1),
        ] {
            let per_pixel = (crop.w / turned.width as f32, crop.h / turned.height as f32);
            let at = Pt::new(
                crop.x + (i as f32 + 0.5) * per_pixel.0,
                crop.y + (j as f32 + 0.5) * per_pixel.1,
            );
            s.on_pointer_move(at);
            assert_eq!(
                s.cursor_pixel().unwrap().2,
                turned.sample(i, j),
                "{turn:?} {i} {j}"
            );
        }
    }
}
