//! What comes out in the end.

use super::*;
use crate::config::FramePreset;
use crate::geometry::compute_veil_quads;

#[test]
fn several_regions_are_shown_pinned_and_laid_out() {
    let mut s = with_region();
    s.toggle_multi_region();
    s.drag((600.0, 300.0), (800.0, 450.0));
    assert_eq!(s.region_count(), 2);

    let all = s.all_crops();
    let veil: f32 = compute_veil_quads(&all, 1280.0, 720.0)
        .iter()
        .map(|q| q.w * q.h)
        .sum();
    let regions: f32 = all.iter().map(|r| r.w * r.h).sum();
    assert!((veil + regions - 1280.0 * 720.0).abs() < 1.0);
    assert_eq!(s.union_crop(), Some(RectF::new(100.0, 100.0, 700.0, 350.0)));

    s.draw(Tool::Arrow, (450.0, 350.0), (650.0, 350.0));
    let Some(SessionAction::PinMultiple(pins)) = s.confirm_pin() else {
        panic!("not two pins");
    };
    let at: Vec<_> = pins
        .iter()
        .map(|pin| (pin.logical_pos, pin.doc.crop, pin.doc.layers.len()))
        .collect();
    assert_eq!(
        at,
        [
            ((100.0, 100.0), PhysicalRect::new(200, 200, 800, 600), 1),
            ((600.0, 300.0), PhysicalRect::new(1200, 600, 400, 300), 1),
        ]
    );
    assert_eq!(
        s.build_document().extra_crops,
        [PhysicalRect::new(200, 200, 800, 600)]
    );
    s.cycle_multi_layout();
    assert_eq!(
        s.build_document().multi_layout,
        MultiLayout::StackHorizontal
    );
}

#[test]
fn a_document_has_what_was_chosen_for_the_file() {
    let mut s = with_region();
    s.set_export_format(ImageFormat::Webp);
    s.set_jpeg_quality(71);
    s.set_export_scale(ExportScale::Half);
    let doc = s.build_document();
    assert_eq!(
        (doc.export_format, doc.jpeg_quality, doc.export_scale),
        (Some(ImageFormat::Webp), Some(71), ExportScale::Half)
    );
    assert!(!doc.clean_frame);
    // Whatever is chosen for the frame, there is one then.
    type Choice = (fn(&mut SelectionSession), fn(&mut CleanFrameStyle));
    let choices: [Choice; 4] = [
        (
            |s| s.set_clean_frame_preset(FramePreset::Rose),
            |style| style.preset = FramePreset::Rose,
        ),
        (
            |s| s.set_clean_frame_padding(33),
            |style| style.padding = 33,
        ),
        (
            |s| s.set_clean_frame_radius(5),
            |style| style.corner_radius = 5,
        ),
        (
            |s| s.toggle_clean_frame_shadow(),
            |style| style.shadow = !style.shadow,
        ),
    ];
    for (choose, chosen) in choices {
        let mut s = with_region();
        let mut style = s.clean_frame_style;
        chosen(&mut style);
        choose(&mut s);
        let doc = s.build_document();
        assert_eq!((doc.clean_frame, doc.clean_frame_style), (true, style));
    }
}

#[test]
fn without_a_region_it_is_the_whole_screen() {
    let mut s = session();
    let whole = PhysicalRect::new(0, 0, 2560, 1440);
    assert!(matches!(s.confirm_copy(), Some(SessionAction::CopyPng(doc)) if doc.crop == whole));
    assert!(matches!(s.confirm_save_as(), Some(SessionAction::SaveAs(doc)) if doc.crop == whole));
    let Some(SessionAction::Pin(pin)) = s.confirm_pin() else {
        panic!()
    };
    assert_eq!((pin.logical_pos, pin.doc.crop), ((0.0, 0.0), whole));
}

#[test]
fn what_is_being_drawn_when_it_is_copied_is_copied() {
    let mut s = with_region();
    s.select_tool(Tool::Redact);
    s.down((150.0, 150.0));
    s.go((250.0, 200.0));
    let Some(SessionAction::CopyPng(doc)) = s.confirm_copy() else {
        panic!()
    };
    assert_eq!(
        rect_of(&doc.layers[0].annotation),
        RectF::new(300.0, 300.0, 200.0, 100.0)
    );
    s.up((250.0, 200.0));
    assert_eq!(s.layers.len(), 1);
}

#[test]
fn a_recording_is_made_where_the_region_is_on_the_screen() {
    let mut s = with_region();
    for turn in [None, Some(TransformOp::RotateCw), Some(TransformOp::FlipH)] {
        if let Some(turn) = turn {
            s.apply_transform(turn);
        }
        let expected = (
            PhysicalRect::new(200, 200, 800, 600),
            RectF::new(100.0, 100.0, 400.0, 300.0),
        );
        let Some(SessionAction::StartRecording {
            rect,
            logical_rect,
            kind: RecordKind::Gif,
            ..
        }) = s.confirm_record(RecordKind::Gif)
        else {
            panic!("no recording");
        };
        assert_eq!((rect, logical_rect), expected);
        let Some(SessionAction::StartScrolling {
            rect, logical_rect, ..
        }) = s.confirm_scrolling()
        else {
            panic!()
        };
        assert_eq!((rect, logical_rect), expected);
    }
    // An opened picture is not on the screen.
    let mut s = session_on(opened(300, 200, monitor(2560, 1440, 1.0)));
    assert!(
        !s.can_record()
            && s.confirm_record(RecordKind::Video).is_none()
            && s.confirm_scrolling().is_none()
    );
}

#[test]
fn the_size_of_the_file_is_told_beforehand() {
    let mut s = with_region();
    assert_eq!(s.output_pixel_dims(), (800, 600));
    s.set_resize_percent(200);
    assert_eq!(s.output_pixel_dims(), (1600, 1200));
    s.apply_transform(TransformOp::RotateCw);
    assert_eq!(
        (s.picture_dims(), s.output_pixel_dims()),
        ((600, 800), (1200, 1600))
    );
    s.set_resize_percent(100);
    s.export_scale = ExportScale::Logical1x;
    assert_eq!(s.output_pixel_dims(), (300, 400));
}

#[test]
fn a_size_is_that_of_all_regions_together() {
    for (layout, whole) in [(0, (1000, 300)), (1, (724, 300)), (2, (500, 524))] {
        for typed_first in [true, false] {
            let mut s = session();
            s.drag((100.0, 100.0), (350.0, 250.0));
            let type_it = |s: &mut SelectionSession| {
                assert!(s.set_resize_custom(Some(400), None));
            };
            if typed_first {
                type_it(&mut s);
            }
            s.toggle_multi_region();
            s.drag((500.0, 100.0), (600.0, 200.0));
            (0..layout).for_each(|_| s.cycle_multi_layout());
            if !typed_first {
                type_it(&mut s);
            }
            assert_eq!(s.picture_dims(), whole);
            let height = (400.0 * whole.1 as f32 / whole.0 as f32).round() as u32;
            assert_eq!(s.output_pixel_dims(), (400, height));
            // Which of them has the handles makes no difference.
            for _ in 0..3 {
                s.click((150.0, 150.0));
                s.click((550.0, 150.0));
                assert_eq!(s.output_pixel_dims(), (400, height));
            }
        }
    }
}

#[test]
fn every_pin_has_its_share_of_the_size() {
    let mut s = session();
    s.drag((100.0, 100.0), (350.0, 250.0));
    s.toggle_multi_region();
    s.drag((500.0, 100.0), (600.0, 200.0));
    s.set_resize_custom(Some(400), None);
    let Some(SessionAction::PinMultiple(pins)) = s.confirm_pin() else {
        panic!("not two pins");
    };
    let sizes: Vec<_> = pins
        .iter()
        .map(|PinTarget { doc, .. }| {
            let (w, h) = (doc.crop.width, doc.crop.height);
            doc.resize
                .resolve_dimensions(w, h, doc.export_scale, doc.source_scale)
        })
        .collect();
    assert_eq!(sizes, [(200, 120), (80, 80)]);
}

#[test]
fn a_typed_size_is_back_when_the_region_is() {
    let mut s = session();
    s.drag((100.0, 100.0), (500.0, 300.0));
    s.set_resize_custom(Some(400), None);
    for _ in 0..3 {
        assert_eq!(s.output_pixel_dims(), (400, 200));
        s.drag((500.0, 200.0), (300.0, 200.0));
        assert_eq!(s.output_pixel_dims(), (400, 400));
        s.drag((300.0, 200.0), (500.0, 200.0));
    }
    s.set_resize_custom(None, Some(100));
    s.drag((500.0, 200.0), (300.0, 200.0));
    assert_eq!(s.output_pixel_dims(), (100, 100));
}

#[test]
fn a_size_takes_the_place_of_another() {
    let mut s = with_region();
    let now = |s: &SelectionSession| (s.output_pixel_dims(), s.percent(), s.usual_size());
    assert_eq!(now(&s), ((800, 600), Some(100), Some(ExportScale::Native)));
    s.set_resize_percent(150);
    assert_eq!(now(&s), ((1200, 900), Some(150), None));
    s.set_export_scale(ExportScale::Half);
    assert_eq!(now(&s), ((400, 300), Some(50), Some(ExportScale::Half)));
    s.set_resize_percent(100);
    assert_eq!(now(&s), ((800, 600), Some(100), Some(ExportScale::Native)));
    s.set_resize_custom(Some(200), None);
    assert_eq!(now(&s), ((200, 150), None, None));
    s.cycle_export_scale();
    assert_eq!(now(&s), ((800, 600), Some(100), Some(ExportScale::Native)));
    s.cycle_export_scale();
    assert_eq!(now(&s), ((400, 300), None, Some(ExportScale::Logical1x)));
}
