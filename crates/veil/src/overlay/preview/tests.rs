//! That the screen shows what will be in the file.

use veil_core::{
    Config, LogicalRect, MonitorGeometry, MonitorTransform, PALETTE_6, TextBg, TransformOp,
};
use veil_export::render_document;

use super::*;
use crate::fixture::synthetic_desktop;

/// A frozen screen of 1280 x 720 points.
fn frozen(scale: f64) -> SelectionSession {
    let (width, height) = ((1280.0 * scale) as u32, (720.0 * scale) as u32);
    let monitor = MonitorGeometry {
        display_id: 1,
        name: "DP-1".into(),
        logical: LogicalRect {
            x: 0,
            y: 0,
            width: 1280,
            height: 720,
        },
        physical_width: width,
        physical_height: height,
        scale,
        transform: MonitorTransform::Normal,
        focused: true,
        picture: None,
    };
    let frame = Arc::new(synthetic_desktop(width, height));
    SelectionSession::new(monitor, frame, &Config::default())
}

fn draw_something(session: &mut SelectionSession) {
    session.push_annotation(Annotation::Arrow {
        from: Pt::new(220.0, 180.0),
        to: Pt::new(760.0, 430.0),
        color: PALETTE_6[0],
        width: 4.0,
        double_headed: false,
        dashed: false,
    });
    session.push_annotation(Annotation::Highlighter {
        points: vec![Pt::new(300.0, 300.0), Pt::new(650.0, 310.0)],
        color: PALETTE_6[2],
        width: 18.0,
        opacity: 0.4,
    });
    session.push_annotation(Annotation::Redact {
        rect: RectF::new(420.5, 250.25, 160.0, 90.0),
        kind: RedactKind::Pixelate { block_px: 10 },
        inverse: false,
    });
    session.push_annotation(Annotation::Text {
        pos: Pt::new(260.0, 420.0),
        text: "Seen as it is saved".into(),
        color: PALETTE_6[5],
        size: 18.0,
        bg: TextBg::DarkPill,
        mono: false,
        wrap: Some(90.0),
        extent: None,
    });
}

/// What the region shows: the picture itself, and the pieces on it where they are placed.
fn seen(session: &SelectionSession, preview: &Preview) -> CaptureFrame {
    let mut bare = session.build_document();
    bare.layers.clear();
    let mut screen = render_document(&bare).unwrap();
    let shown = session.crop.unwrap();
    let across = screen.width as usize;
    let (sx, sy) = (
        screen.width as f32 / shown.w,
        screen.height as f32 / shown.h,
    );
    for (key, at, piece) in preview.placed(session) {
        let whole = |at: f32| {
            assert!((at - at.round()).abs() < 0.02, "{key} is at {at}");
            at.round() as usize
        };
        let (x, y) = (whole((at.x - shown.x) * sx), whole((at.y - shown.y) * sy));
        let (width, height) = (whole(at.w * sx), whole(at.h * sy));
        assert_eq!((width as u32, height as u32), piece.pixels.size());
        piece.pixels.with_rgba(|_, _, rgba| {
            let rows = screen.rgba.as_chunks_mut::<4>().0.chunks_exact_mut(across);
            for (row, pixels) in rows
                .skip(y)
                .zip(rgba.as_chunks::<4>().0.chunks_exact(width))
            {
                row[x..x + width].copy_from_slice(pixels);
            }
        });
    }
    screen
}

#[test]
fn the_screen_shows_what_is_saved() {
    for scale in [1.0, 1.25, 1.5, 2.0] {
        for turn in [None, Some(TransformOp::RotateCw), Some(TransformOp::FlipH)] {
            let mut session = frozen(scale);
            session.select_physical_region(PhysicalRect::new(200, 140, 660, 340));
            draw_something(&mut session);
            if let Some(turn) = turn {
                assert!(session.apply_transform(turn));
            }
            let mut preview = Preview::default();
            preview.follow(&session, 0.48, None);
            let file = render_document(&session.build_document()).unwrap();
            assert!(!preview.placed(&session).is_empty());
            assert!(
                seen(&session, &preview) == file,
                "scale {scale}, turned by {turn:?}"
            );
        }
    }
}

/// A picture of 1280 x 720 pixels that was opened and is shown there.
fn opened(shown: RectF) -> SelectionSession {
    let screen = frozen(1.0);
    let monitor = MonitorGeometry {
        picture: Some(shown),
        ..screen.monitor.clone()
    };
    let mut session = SelectionSession::new(monitor, screen.frame.clone(), &Config::default());
    session.select_fullscreen();
    draw_something(&mut session);
    session
}

/// Looking at a picture from nearer by is for the GPU alone, once it has all of the pixels.
#[test]
fn a_zoom_asks_the_exporter_for_nothing() {
    let mut session = opened(RectF::new(0.0, 0.0, 1280.0, 720.0));
    let mut preview = Preview::default();
    preview.follow(&session, 0.48, None);
    let asked = preview.count;
    let places = |preview: &Preview, session: &SelectionSession| -> Vec<RectF> {
        let placed = preview.placed(session).into_iter();
        placed.map(|(_, at, _)| at).collect()
    };
    let before = places(&preview, &session);
    assert!(session.zoom_by(2.0, Pt::new(640.0, 360.0)));
    preview.follow(&session, 0.48, None);
    assert_eq!(preview.count, asked);
    let after = places(&preview, &session);
    for (before, after) in before.iter().zip(&after) {
        assert!(
            (after.w - before.w * 2.0).abs() < 0.01,
            "{before:?} {after:?}"
        );
    }
    let shown = session.crop.unwrap();
    assert_eq!((shown.w, shown.h), (2560.0, 1440.0));
}

/// Rune keeps every pixel it is given on the graphics card, and an opened picture can have far more
/// of them than the screen.
#[test]
fn a_picture_that_is_shown_small_takes_no_more_pixels_than_are_seen() {
    let mut session = opened(RectF::new(320.0, 180.0, 640.0, 360.0));
    let mut preview = Preview::default();
    let middle = Pt::new(640.0, 360.0);
    for shrink in [2, 1] {
        preview.follow(&session, 0.48, None);
        let placed = preview.placed(&session);
        assert!(!placed.is_empty());
        for (key, _, piece) in placed {
            let PhysicalRect { width, height, .. } = piece.area;
            let size = (width.div_ceil(shrink), height.div_ceil(shrink));
            assert_eq!(piece.pixels.size(), size, "{key}");
        }
        assert!(session.zoom_by(2.0, middle));
    }
    // What is outside of the screen is left out.
    assert!(session.zoom_by(2.0, middle));
    preview.follow(&session, 0.48, None);
    let placed = preview.placed(&session).len();
    let there = preview.pieces(&session, session.crop.unwrap()).len();
    assert!(there > 0 && there < placed, "{there} of {placed}");
}

/// Nothing is drawn yet where the region was not before.
#[test]
fn what_a_region_gains_is_covered_where_something_is_hidden() {
    let mut session = frozen(1.0);
    session.select_physical_region(PhysicalRect::new(100, 100, 300, 300));
    session.push_annotation(Annotation::Redact {
        rect: RectF::new(300.0, 200.0, 300.0, 100.0),
        kind: RedactKind::Pixelate { block_px: 10 },
        inverse: false,
    });
    let mut preview = Preview::default();
    preview.follow(&session, 0.48, None);
    assert!(preview.covers(&session).is_empty());
    session.select_physical_region(PhysicalRect::new(100, 100, 400, 300));
    let covers = preview.covers(&session).into_iter().map(|(at, _)| at);
    assert_eq!(
        covers.collect::<Vec<_>>(),
        [RectF::new(400.0, 200.0, 100.0, 100.0)]
    );
}

/// The picture is under its pieces already. One that lets the ground show must not do it twice.
#[test]
fn a_clear_picture_is_on_the_ground_only_once() {
    let mut frame = CaptureFrame::blank(300, 200);
    for pixel in frame.rgba.as_chunks_mut::<4>().0 {
        *pixel = [200, 100, 50, 128];
    }
    let pixels = pixels_on_ground(&frame);
    pixels.with_rgba(|_, _, rgba| {
        let mixed = |channel: u32, ground: u32| ((channel * 128 + ground * 127 + 127) / 255) as u8;
        assert_eq!(
            rgba[..4],
            [mixed(200, 11), mixed(100, 13), mixed(50, 17), 255]
        );
    });
}

#[test]
fn what_did_not_change_is_the_same_on_the_graphics_card() {
    let mut session = frozen(1.0);
    session.select_fullscreen();
    let boxed = |x: f32| Annotation::Redact {
        rect: RectF::new(x, 100.0, 60.0, 60.0),
        kind: RedactKind::Pixelate { block_px: 10 },
        inverse: false,
    };
    session.push_annotation(boxed(50.0));
    let mut preview = Preview::default();
    preview.follow(&session, 0.48, None);
    let before: Vec<_> = {
        let placed = preview.placed(&session).into_iter();
        placed.map(|(_, _, piece)| piece.pixels.id()).collect()
    };
    session.push_annotation(boxed(1000.0));
    preview.follow(&session, 0.48, None);
    let after = preview.placed(&session);
    assert!(after.len() > before.len());
    let same = |before: &u64| {
        let after = after.iter();
        after
            .map(|(_, _, piece)| piece.pixels.id())
            .any(|id| id == *before)
    };
    assert!(before.iter().all(same));
}

#[test]
fn an_answer_for_a_picture_that_is_turned_since_is_not_shown() {
    let mut session = frozen(1.0);
    session.select_physical_region(PhysicalRect::new(200, 140, 660, 340));
    draw_something(&mut session);
    let mut preview = Preview::default();
    preview.follow(&session, 0.48, None);
    let old = preview.drawn.clone();
    session.apply_transform(TransformOp::RotateCw);
    preview.follow(&session, 0.48, None);
    let studio = preview.studio.as_ref().unwrap();
    lock(&studio.desk).drawn = old;
    preview.drawn = None;
    preview.take();
    assert!(preview.drawn.is_none());
}
