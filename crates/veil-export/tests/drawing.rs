//! How each kind of layer comes out, and what it does to those below it.

use std::sync::Arc;

use veil_core::{
    Annotation, CaptureFrame, Document, ExportScale, FillStyle, ImageResize, ImageTransform,
    MultiLayout, PhysicalRect, Pt, RectF, RedactKind, Rgba8, ShapeKind, TextBg,
};
use veil_export::{
    Renderer, measure_text, render_document, render_document_arc, resize_frame_high_quality,
};

const RED: Rgba8 = Rgba8::rgb(229, 72, 77);
const YELLOW: Rgba8 = Rgba8::rgb(247, 209, 84);
const WHITE: Rgba8 = Rgba8::rgb(255, 255, 255);
const NOTHING: Rgba8 = Rgba8::new(0, 0, 0, 0);

fn flat(width: u32, height: u32, color: Rgba8) -> Arc<CaptureFrame> {
    let pixel = [color.r, color.g, color.b, color.a];
    let rgba = pixel.repeat((width * height) as usize);
    Arc::new(CaptureFrame::new(width, height, rgba).unwrap())
}

/// Every pixel different from those around it.
fn varied(width: u32, height: u32) -> Arc<CaptureFrame> {
    let pixel = |at: u32| [(at % width) as u8, (at / width) as u8, (at * 37) as u8, 255];
    let rgba: Vec<_> = (0..width * height).flat_map(pixel).collect();
    Arc::new(CaptureFrame::new(width, height, rgba).unwrap())
}

fn whole(frame: &Arc<CaptureFrame>) -> Document {
    let crop = PhysicalRect::new(0, 0, frame.width, frame.height);
    Document::new(Arc::clone(frame), crop)
}

fn arrow(from: Pt, to: Pt, width: f32) -> Annotation {
    Annotation::Arrow {
        from,
        to,
        color: RED,
        width,
        double_headed: false,
        dashed: false,
    }
}

fn boxed(rect: RectF, color: Rgba8, fill: FillStyle) -> Annotation {
    Annotation::Rect {
        rect,
        color,
        width: 4.0,
        fill,
        corner_radius: 0.0,
        dashed: false,
        shape: ShapeKind::Rect,
    }
}

fn text(pos: Pt, text: &str, color: Rgba8, size: f32, bg: TextBg) -> Annotation {
    Annotation::Text {
        pos,
        text: text.into(),
        color,
        size,
        bg,
        mono: false,
        wrap: None,
        extent: None,
    }
}

fn redact(rect: RectF, kind: RedactKind) -> Annotation {
    Annotation::Redact {
        rect,
        kind,
        inverse: false,
    }
}

const BLACK_BOX: RedactKind = RedactKind::Solid {
    color: Rgba8::rgb(12, 12, 14),
};

/// Where `out` differs from `ground` by more than a little: left, top, right and bottom.
fn ink(out: &CaptureFrame, ground: Rgba8) -> (u32, u32, u32, u32) {
    let mut found = (u32::MAX, u32::MAX, 0, 0);
    for y in 0..out.height {
        for x in 0..out.width {
            let pixel = out.sample(x, y);
            let apart = pixel.r.abs_diff(ground.r).max(pixel.g.abs_diff(ground.g));
            if apart.max(pixel.b.abs_diff(ground.b)) > 40 {
                found.0 = found.0.min(x);
                found.1 = found.1.min(y);
                found.2 = found.2.max(x + 1);
                found.3 = found.3.max(y + 1);
            }
        }
    }
    found
}

#[test]
fn a_capture_as_it_is_is_not_copied() {
    let frame = varied(64, 48);
    let mut doc = whole(&frame);
    assert!(Arc::ptr_eq(&frame, &render_document_arc(&doc).unwrap()));
    doc.crop = PhysicalRect::new(10, 8, 20, 16);
    let cut = render_document(&doc).unwrap();
    assert_eq!((cut.width, cut.height), (20, 16));
    assert_eq!(cut.sample(0, 0), frame.sample(10, 8));
    assert_eq!(cut.sample(19, 15), frame.sample(29, 23));
    doc.crop = PhysicalRect::default();
    assert!(render_document(&doc).is_err());
}

#[test]
fn a_solid_redaction_is_never_seen_through() {
    let frame = flat(3, 1, Rgba8::rgb(213, 91, 77));
    let mut doc = whole(&frame);
    let color = Rgba8::new(1, 2, 3, 0);
    doc.push(redact(
        RectF::new(1.1, 0.0, 0.8, 1.0),
        RedactKind::Solid { color },
    ));
    for opacity in [1.0, 0.1, 0.0] {
        doc.layers[0].opacity = opacity;
        let out = render_document(&doc).unwrap();
        assert_eq!(out.sample(1, 0), Rgba8::rgb(1, 2, 3), "at {opacity}");
        assert_eq!(out.sample(0, 0), frame.sample(0, 0));
        assert_eq!(out.sample(2, 0), frame.sample(2, 0));
    }
    doc.layers[0].visible = false;
    assert_eq!(render_document(&doc).unwrap(), *frame);
}

#[test]
fn nothing_outside_of_a_redaction_is_touched() {
    let frame = varied(64, 64);
    for kind in [
        RedactKind::Pixelate { block_px: 8 },
        RedactKind::Blur { radius: 6 },
        BLACK_BOX,
    ] {
        let mut doc = whole(&frame);
        doc.push(redact(RectF::new(16.0, 16.0, 24.0, 24.0), kind));
        let out = render_document(&doc).unwrap();
        for y in 0..64 {
            for x in 0..64 {
                let inside = (16..40).contains(&x) && (16..40).contains(&y);
                let same = out.sample(x, y) == frame.sample(x, y);
                assert!(inside || same, "{kind:?} touched {x},{y}");
            }
        }
    }
}

#[test]
fn several_inverse_redactions_leave_all_of_their_boxes_open() {
    let frame = varied(120, 90);
    let open = [
        RectF::new(10.0, 10.0, 30.0, 20.0),
        RectF::new(60.5, 40.5, 30.0, 30.0),
    ];
    for kind in [
        RedactKind::Pixelate { block_px: 8 },
        RedactKind::Blur { radius: 6 },
        BLACK_BOX,
    ] {
        let mut doc = whole(&frame);
        for rect in open {
            doc.push(Annotation::Redact {
                rect,
                kind,
                inverse: true,
            });
        }
        let out = render_document(&doc).unwrap();
        let mut shown = 0;
        for y in 0..90 {
            for x in 0..120 {
                // A pixel that is only partly in a box is not open.
                let inside = |rect: &RectF| {
                    let (x, y) = (x as f32, y as f32);
                    x >= rect.x
                        && y >= rect.y
                        && x + 1.0 <= rect.right()
                        && y + 1.0 <= rect.bottom()
                };
                let same = out.sample(x, y) == frame.sample(x, y);
                if open.iter().any(inside) {
                    assert!(same, "{kind:?} hides {x},{y}");
                } else {
                    shown += u32::from(same);
                }
            }
        }
        assert_eq!(shown, 0, "{kind:?}");
    }
}

#[test]
fn what_is_hidden_next_to_an_open_box_does_not_turn_dark() {
    // Low, so that there is much of it with nothing to hide.
    let frame = flat(900, 140, Rgba8::rgb(240, 241, 242));
    for kind in [
        RedactKind::Pixelate { block_px: 8 },
        RedactKind::Blur { radius: 6 },
    ] {
        let mut doc = whole(&frame);
        doc.push(Annotation::Redact {
            rect: RectF::new(40.0, 0.0, 820.0, 140.0),
            kind,
            inverse: true,
        });
        assert!(render_document(&doc).unwrap() == *frame, "{kind:?}");
    }
}

#[test]
fn a_redaction_hides_all_that_is_below_it_and_nothing_above() {
    let frame = flat(200, 100, WHITE);
    let secret = [
        text(Pt::new(30.0, 30.0), "secret", RED, 24.0, TextBg::None),
        arrow(Pt::new(20.0, 50.0), Pt::new(180.0, 50.0), 6.0),
        Annotation::Step {
            pos: Pt::new(100.0, 50.0),
            number: 1,
            color: RED,
            radius: 14.0,
        },
        Annotation::Image {
            rect: RectF::new(40.0, 20.0, 60.0, 60.0),
            frame: varied(60, 60),
            opacity: 1.0,
        },
    ];
    for layer in secret {
        for kind in [
            RedactKind::Pixelate { block_px: 8 },
            RedactKind::Blur { radius: 6 },
            BLACK_BOX,
        ] {
            let cover = redact(RectF::new(10.0, 10.0, 180.0, 80.0), kind);
            let shown = |layers: [&Annotation; 2]| {
                let mut doc = whole(&frame);
                layers.into_iter().for_each(|layer| doc.push(layer.clone()));
                render_document(&doc).unwrap()
            };
            let (below, above) = (shown([&layer, &cover]), shown([&cover, &layer]));
            let mut bare = whole(&frame);
            bare.push(layer.clone());
            let bare = render_document(&bare).unwrap();
            let same = |out: &CaptureFrame| {
                let pixels = (0..200 * 100).map(|at| (at % 200, at / 200));
                let drawn = pixels.filter(|(x, y)| bare.sample(*x, *y) != WHITE);
                drawn
                    .filter(|(x, y)| out.sample(*x, *y) == bare.sample(*x, *y))
                    .count()
            };
            assert_eq!(same(&below), 0, "{} below {kind:?}", layer.kind_label());
            assert!(same(&above) > 100, "{} above {kind:?}", layer.kind_label());
        }
    }
}

#[test]
fn a_text_is_as_large_as_its_size_says() {
    let frame = flat(400, 200, WHITE);
    for unit in [1.0, 1.5, 2.0] {
        let mut doc = whole(&frame);
        doc.px_per_pt = unit;
        let ground = Rgba8::rgb(0, 0, 0);
        doc.push(text(
            Pt::new(20.0, 20.0),
            "H",
            ground,
            32.0 * unit,
            TextBg::None,
        ));
        let (left, top, right, bottom) = ink(&render_document(&doc).unwrap(), WHITE);
        // The capitals of IBM Plex are 0.698 of its size high.
        let height = (bottom - top) as f32 / unit;
        assert!((21.5..23.5).contains(&height), "{height} pt at {unit}");
        // They stand in the middle of a line of 1.25 times the size.
        let middle = (top + bottom) as f32 / 2.0 / unit - 20.0 / unit;
        assert!((18.5..22.5).contains(&middle), "{middle} pt at {unit}");
        assert!(left > 20 && right < 20 + (32.0 * unit) as u32);
    }
}

#[test]
fn a_text_is_measured_as_it_is_drawn() {
    let ground = flat(1200, 900, WHITE);
    let hebrew = "\u{5e9}\u{5dc}\u{5d5}\u{5dd} \u{5dc}\u{5da} ".repeat(4);
    for (unit, size) in [(1.0, 16.0), (1.25, 24.0), (1.5, 13.0), (2.0, 40.0)] {
        for (words, room) in [
            ("Veil", None),
            ("two lines\nof a text\tand a tab", None),
            ("", None),
            ("", Some(size * 6.0)),
            ("more than there is room for", Some(size * 6.0)),
            ("https://example.org/nothing/to/break", Some(size * 6.0)),
            (hebrew.trim(), Some(size * 6.0)),
        ] {
            let mut doc = whole(&ground);
            doc.px_per_pt = unit;
            let place = Pt::new(100.0, 60.0);
            let mut layer = text(place, words, WHITE, size * unit, TextBg::DarkPill);
            if let Annotation::Text { wrap, .. } = &mut layer {
                *wrap = room.map(|room| room * unit);
            }
            doc.push(layer);
            let out = render_document(&doc).unwrap();
            let (left, top, right, bottom) = ink(&out, WHITE);
            let (width, height) = measure_text(words, size, false, room, unit);
            if let Some(room) = room.filter(|_| !words.is_empty()) {
                let lines = height / (size * 1.25).round();
                assert!(
                    width <= room && lines >= 2.0,
                    "{words:?}: {width} x {height}"
                );
            }
            let near = |found: u32, expected: f32| (found as f32 - expected).abs() <= 1.5;
            let (across, down) = (8.0 * unit, 5.0 * unit);
            assert!(near(left, 100.0 - across) && near(top, 60.0 - down));
            assert!(
                near(right, 100.0 + width * unit + across)
                    && near(bottom, 60.0 + height * unit + down),
                "{words:?} at {unit}: {width} x {height}, drawn to {right}, {bottom}"
            );
        }
    }
    for size in [0.0, -3.0, f32::NAN, f32::INFINITY] {
        assert_eq!(measure_text("Veil", size, false, None, 1.0), (0.0, 0.0));
    }
}

/// Whatever the picture is saved as, half as large or on a screen with twice the pixels.
#[test]
fn the_lines_of_a_text_end_at_the_same_words_at_any_size() {
    let words = "It is not the same whether a line ends here or there, iIl|WM 0123 (at all).";
    for (size, room) in [(18.0, 200.0), (13.0, 91.3), (24.0, 402.7)] {
        let lines = |unit: f32| {
            let (width, height) = measure_text(words, size, false, Some(room), unit);
            assert!(width <= room, "{width} of {room} at {unit}");
            (height / (size * 1.25).round()).round() as u32
        };
        let usual = lines(1.0);
        assert!(usual > 1);
        for unit in [0.5, 0.75, 1.25, 1.5, 5.0 / 3.0, 2.0, 3.0] {
            assert_eq!(lines(unit), usual, "{size} at {unit}");
        }
    }
}

#[test]
fn texts_of_any_size_are_drawn_whole() {
    let ground = flat(900, 700, WHITE);
    let dark = Rgba8::rgb(20, 20, 24);
    // Larger than a sheet of the engine's letters, more letters than one holds, and one long line.
    let many: String = (0..60).map(|at| format!("line {at} of them\n")).collect();
    let long = "abcdefghij".repeat(2000);
    for (words, size, (across, down)) in [
        ("Wg", 700.0, (890, 690)),
        ("W", 2000.0, (890, 690)),
        (&many, 90.0, (550, 640)),
        (&long, 200.0, (890, 230)),
    ] {
        let mut doc = whole(&ground);
        doc.push(text(Pt::default(), words, dark, size, TextBg::None));
        let out = render_document(&doc).unwrap();
        let (left, top, right, bottom) = ink(&out, WHITE);
        assert!(left < 60 && right > across, "{size}: {left} to {right}");
        assert!(top < 500 && bottom > down, "{size}: {top} to {bottom}");
        let full = out
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| **pixel == [20, 20, 24, 255]);
        assert!(full.count() > 20_000, "{size}");
    }
}

#[test]
fn a_tab_is_a_gap_and_not_a_box() {
    let frame = flat(300, 60, WHITE);
    let drawn = |words: &str| {
        let mut doc = whole(&frame);
        let ground = Rgba8::rgb(0, 0, 0);
        doc.push(text(Pt::new(10.0, 10.0), words, ground, 20.0, TextBg::None));
        render_document(&doc).unwrap()
    };
    let out = drawn("a\t\tb");
    let (left, _, right, _) = ink(&out, WHITE);
    assert!(right - left > 30, "{left} to {right}");
    let columns = (left..right).filter(|x| (0..60).any(|y| out.sample(*x, y).r < 200));
    assert!(
        columns.count() < 24,
        "there is something where the tabs are"
    );
    assert_eq!(drawn("\t"), *frame);
}

#[test]
fn a_scaled_monitor_gives_the_same_picture_twice_as_large() {
    let drawn = |unit: f32| {
        let (width, height) = ((420.0 * unit) as u32, (300.0 * unit) as u32);
        let mut doc = whole(&flat(width, height, Rgba8::rgb(245, 246, 248)));
        doc.px_per_pt = unit;
        let at = |x: f32, y: f32| Pt::new(x * unit, y * unit);
        for (row, width) in [2.0, 3.5, 6.5, 12.0, 24.0].into_iter().enumerate() {
            let y = 24.0 + 34.0 * row as f32;
            for (column, dashed) in [false, true].into_iter().enumerate() {
                let x = 20.0 + 150.0 * column as f32;
                doc.push(Annotation::Arrow {
                    from: at(x, y),
                    to: at(x + 120.0, y + 8.0),
                    color: RED,
                    width: width * unit,
                    double_headed: row % 2 == 1,
                    dashed,
                });
            }
        }
        for (column, bg) in [TextBg::DarkPill, TextBg::TintedPill]
            .into_iter()
            .enumerate()
        {
            let pos = at(20.0 + 160.0 * column as f32, 200.0);
            doc.push(text(pos, "Note 123", YELLOW, 18.0 * unit, bg));
        }
        doc.push(Annotation::Step {
            pos: at(380.0, 200.0),
            number: 7,
            color: RED,
            radius: 14.0 * unit,
        });
        doc.push(Annotation::Freehand {
            points: (0..40)
                .map(|step| {
                    at(
                        320.0 + 2.0 * step as f32,
                        60.0 + (step as f32 * 0.4).sin() * 20.0,
                    )
                })
                .collect(),
            color: RED,
            width: 2.0 * unit,
            opacity: 1.0,
        });
        doc.clean_frame = true;
        doc.extra_crops = vec![doc.crop];
        doc.multi_layout = MultiLayout::StackVertical;
        render_document(&doc).unwrap()
    };
    let (once, twice) = (drawn(1.0), drawn(2.0));
    assert_eq!(
        (twice.width, twice.height),
        (once.width * 2, once.height * 2)
    );
    let half = resize_frame_high_quality(&twice, once.width, once.height);
    let off: u64 = half
        .rgba
        .iter()
        .zip(&once.rgba[..])
        .map(|(a, b)| u64::from(a.abs_diff(*b)))
        .sum();
    let mean = off as f64 / once.rgba.len() as f64;
    assert!(mean < 1.0, "a mean difference of {mean}");
    // Not only on the whole: no spot is drawn at one size and missing at the other.
    let blocks = |out: &CaptureFrame| {
        let small = out.shrunk(out.width / 6, out.height / 6);
        small.rgba.to_vec()
    };
    let most = blocks(&half)
        .iter()
        .zip(blocks(&once))
        .map(|(a, b)| a.abs_diff(b))
        .max();
    assert!(most < Some(40), "a spot differs by {most:?}");
}

#[test]
fn colours_stay_what_they_are_where_there_is_no_capture() {
    let mut doc = Document::new(flat(300, 100, WHITE), PhysicalRect::new(0, 0, 100, 100));
    doc.extra_crops.push(PhysicalRect::new(200, 0, 100, 100));
    doc.push(Annotation::Highlighter {
        points: vec![Pt::new(50.0, 30.0), Pt::new(250.0, 30.0)],
        color: YELLOW,
        width: 14.0,
        opacity: 0.4,
    });
    doc.push(boxed(
        RectF::new(120.0, 50.0, 40.0, 40.0),
        Rgba8::new(255, 255, 255, 128),
        FillStyle::Solid,
    ));
    doc.push(arrow(Pt::new(90.0, 60.0), Pt::new(115.0, 95.0), 3.5));
    let out = render_document(&doc).unwrap();
    assert_eq!(out.sample(150, 30), Rgba8::new(247, 209, 84, 102));
    assert_eq!(out.sample(140, 70), Rgba8::new(255, 255, 255, 128));
    assert_eq!(out.sample(150, 5), NOTHING);
    // The soft edge of the arrow is as red as the rest of it.
    let soft = (100..120).flat_map(|x| (50..100).map(move |y| (x, y)));
    let soft: Vec<_> = soft
        .map(|(x, y)| out.sample(x, y))
        .filter(|pixel| (1..255).contains(&pixel.a))
        .collect();
    assert!(soft.len() > 10);
    assert!(soft.iter().all(|pixel| Rgba8 { a: 255, ..*pixel } == RED));
}

#[test]
fn redactions_keep_to_the_capture() {
    let mut doc = Document::new(flat(300, 100, WHITE), PhysicalRect::new(0, 0, 100, 100));
    doc.extra_crops.push(PhysicalRect::new(200, 0, 100, 100));
    let rect = RectF::new(60.0, 20.0, 180.0, 60.0);
    for layer in [
        redact(rect, RedactKind::Pixelate { block_px: 12 }),
        redact(rect, RedactKind::Blur { radius: 8 }),
        Annotation::SmartErase { rect },
    ] {
        let kind = layer.kind_label();
        doc.layers.clear();
        doc.push(layer);
        let out = render_document(&doc).unwrap();
        for x in 0..300 {
            let expected = if (100..200).contains(&x) {
                NOTHING
            } else {
                WHITE
            };
            for y in 0..100 {
                assert_eq!(out.sample(x, y), expected, "{kind} at {x},{y}");
            }
        }
        // Something that was drawn between the regions is hidden as well.
        doc.layers.insert(0, doc.layers[0].clone());
        doc.layers[0].annotation = arrow(Pt::new(110.0, 50.0), Pt::new(190.0, 50.0), 6.0);
        let out = render_document(&doc).unwrap();
        let red = (100..200).filter(|x| out.sample(*x, 50) == RED).count();
        assert_eq!(red, 0, "{kind}");
    }
}

#[test]
fn a_spotlight_dims_the_capture_and_nothing_else() {
    let frame = flat(300, 100, Rgba8::rgb(200, 200, 200));
    let spot = |x: f32| Annotation::Spotlight {
        rect: RectF::new(x, 20.0, 40.0, 40.0),
        dim_opacity: 0.58,
    };
    let dimmed = Rgba8::rgb(84, 84, 84);
    let bright = Rgba8::rgb(200, 200, 200);

    // Whatever is drawn stays as bright as it is, before the spotlight or after it.
    for order in [[0, 1], [1, 0]] {
        let layers = [
            spot(20.0),
            boxed(RectF::new(200.0, 20.0, 50.0, 50.0), RED, FillStyle::Solid),
        ];
        let mut doc = whole(&frame);
        let order = order.into_iter();
        order.for_each(|at: usize| doc.push(layers[at].clone()));
        let out = render_document(&doc).unwrap();
        assert_eq!(out.sample(30, 30), bright);
        assert_eq!(out.sample(120, 30), dimmed);
        assert_eq!(out.sample(220, 40), RED);
    }

    // One that is not on the capture does nothing.
    let mut doc = Document::new(Arc::clone(&frame), PhysicalRect::new(0, 0, 100, 100));
    doc.push(spot(150.0));
    assert_eq!(render_document(&doc).unwrap().sample(50, 50), bright);

    // One in one region dims the others too, however they are laid out.
    doc.extra_crops.push(PhysicalRect::new(140, 0, 100, 100));
    for layout in [
        MultiLayout::Spatial,
        MultiLayout::StackHorizontal,
        MultiLayout::StackVertical,
    ] {
        doc.multi_layout = layout;
        let pictures = Renderer::pictures(&doc);
        let mut renderer = Renderer::new();
        for x in [50, 210] {
            let at = PhysicalRect::new(x, 50, 1, 1);
            let picture = (0..pictures.len())
                .filter_map(|picture| renderer.area(&doc, picture, at))
                .next();
            assert_eq!(picture.unwrap().sample(0, 0), dimmed, "{layout:?} at {x}");
        }
    }
}

#[test]
fn a_marker_leaves_letters_readable() {
    let (dark, light) = (Rgba8::rgb(20, 22, 26), Rgba8::rgb(250, 250, 252));
    for (ground, letters) in [(light, dark), (dark, light)] {
        let mut doc = whole(&flat(200, 60, ground));
        doc.push(boxed(
            RectF::new(80.0, 24.0, 20.0, 12.0),
            letters,
            FillStyle::Solid,
        ));
        doc.push(Annotation::Highlighter {
            points: vec![Pt::new(20.0, 30.0), Pt::new(180.0, 30.0)],
            color: YELLOW,
            width: 24.0,
            opacity: 0.4,
        });
        let out = render_document(&doc).unwrap();
        let (letter, marked) = (out.sample(90, 30), out.sample(50, 30));
        let luma = |c: Rgba8| i32::from(c.r) + i32::from(c.g) + i32::from(c.b);
        let before = (luma(letters) - luma(ground)).abs();
        let after = (luma(letter) - luma(marked)).abs();
        assert!(after * 3 > before * 2, "on {ground:?}: {after} of {before}");
        // It is still seen, and as yellow.
        assert_ne!(marked, ground);
        assert!(
            marked.r > marked.b + 20 && marked.g > marked.b + 20,
            "{marked:?}"
        );
    }
}

#[test]
fn erased_places_next_to_each_other_are_filled_as_one() {
    let ground = Rgba8::rgb(20, 22, 26);
    let mut frame = (*flat(200, 120, ground)).clone();
    let first = RectF::new(30.0, 30.0, 80.0, 50.0);
    let second = RectF::new(70.0, 45.0, 80.0, 50.0);
    // Letters in both places, and one that only just reaches the edge of the second.
    let letters = (36..88).flat_map(|y| (36..144).map(move |x| (x, y)));
    let letters = letters.filter(|(x, y)| {
        let inside = |rect: RectF| {
            rect.contains(Pt::new(*x as f32 - 6.0, *y as f32 - 6.0))
                && rect.contains(Pt::new(*x as f32 + 6.0, *y as f32 + 6.0))
        };
        (x + y) % 3 == 0 && (inside(first) || inside(second))
    });
    for (x, y) in letters.chain([(120, 44), (121, 44)]) {
        let at = ((y * 200 + x) * 4) as usize;
        frame.rgba[at..at + 4].copy_from_slice(&[245, 245, 245, 255]);
    }
    let mut doc = whole(&Arc::new(frame));
    doc.push(Annotation::SmartErase { rect: first });
    // Something else in between does not keep them apart.
    doc.push(arrow(Pt::new(10.0, 10.0), Pt::new(20.0, 20.0), 3.0));
    doc.push(Annotation::SmartErase { rect: second });
    let out = render_document(&doc).unwrap();
    for (x, y) in (30..95).flat_map(|y| (30..150).map(move |x| (x, y))) {
        let at = Pt::new(x as f32, y as f32);
        if first.contains(at) || second.contains(at) {
            let pixel = out.sample(x, y);
            let off = pixel.r.abs_diff(ground.r).max(pixel.g.abs_diff(ground.g));
            assert!(off <= 2, "{pixel:?} at {x},{y}");
        }
    }
    assert_eq!(out.sample(120, 44), Rgba8::rgb(245, 245, 245));
}

#[test]
fn an_erased_place_takes_what_was_drawn_there_with_it() {
    let ground = Rgba8::rgb(240, 240, 240);
    let mut doc = whole(&flat(200, 100, ground));
    doc.push(arrow(Pt::new(20.0, 50.0), Pt::new(180.0, 50.0), 6.0));
    doc.push(Annotation::SmartErase {
        rect: RectF::new(80.0, 30.0, 40.0, 40.0),
    });
    let mut above = doc.clone();
    above.layers.swap(0, 1);
    let is_red = |doc: &Document| render_document(doc).unwrap().sample(100, 38) == RED;
    let line = |doc: &Document| render_document(doc).unwrap().sample(100, 50);
    assert!(!is_red(&doc) && line(&above) == RED);
    // The line runs into the hole from both sides, so it is filled with more or less of it.
    assert!(line(&doc).g > RED.g, "{:?}", line(&doc));
}

#[test]
fn layers_are_drawn_in_their_order() {
    let mut doc = whole(&flat(80, 60, Rgba8::rgb(25, 25, 25)));
    let (orange, blue) = (Rgba8::rgb(245, 166, 35), Rgba8::rgb(40, 120, 230));
    let pasted = |x: f32, y: f32, color, opacity| Annotation::Image {
        rect: RectF::new(x, y, 20.0, 20.0),
        frame: flat(20, 20, color),
        opacity,
    };
    doc.push(boxed(
        RectF::new(10.0, 10.0, 30.0, 30.0),
        orange,
        FillStyle::Solid,
    ));
    doc.push(pasted(15.0, 15.0, RED, 1.0));
    doc.push(redact(RectF::new(20.0, 20.0, 10.0, 10.0), BLACK_BOX));
    doc.push(pasted(45.0, 10.0, blue, 0.5));
    let out = render_document(&doc).unwrap();
    assert_eq!(out.sample(12, 12), orange);
    assert_eq!(out.sample(17, 17), RED);
    assert_eq!(out.sample(24, 24), Rgba8::rgb(12, 12, 14));
    assert_eq!(out.sample(55, 20), Rgba8::rgb(33, 73, 128));
}

#[test]
fn a_pasted_picture_keeps_its_pixels_unless_it_is_resized() {
    let frame = flat(100, 80, WHITE);
    let picture = varied(30, 20);
    let drawn = |rect: RectF, frame: &Arc<CaptureFrame>| {
        let mut doc = whole(&flat(100, 80, WHITE));
        doc.push(Annotation::Image {
            rect,
            frame: Arc::clone(frame),
            opacity: 1.0,
        });
        render_document(&doc).unwrap()
    };
    for (x, y) in [(10.0, 10.0), (10.4, 9.6), (-7.5, -3.0), (85.0, 70.0)] {
        let out = drawn(RectF::new(x, y, 30.0, 20.0), &picture);
        let (left, top) = (x.round() as i64, y.round() as i64);
        for at in 0..100 * 80 {
            let (px, py) = (at % 100, at / 100);
            let (sx, sy) = (i64::from(px) - left, i64::from(py) - top);
            let inside = (0..30).contains(&sx) && (0..20).contains(&sy);
            let expected = if inside {
                picture.sample(sx as u32, sy as u32)
            } else {
                WHITE
            };
            assert_eq!(out.sample(px, py), expected, "{px},{py} with it at {x},{y}");
        }
    }
    let larger = drawn(RectF::new(20.0, 20.0, 60.0, 40.0), &flat(3, 2, RED));
    assert_eq!(larger.sample(20, 20), RED);
    assert_eq!(larger.sample(79, 59), RED);
    assert_eq!(larger.sample(80, 60), frame.sample(80, 60));
}

#[test]
fn regions_keep_their_places_or_stand_in_a_row_or_a_column() {
    let frame = varied(320, 220);
    let mut doc = Document::new(Arc::clone(&frame), PhysicalRect::new(180, 70, 100, 100));
    doc.extra_crops.push(PhysicalRect::new(20, 20, 60, 50));
    doc.multi_gap = 10;
    let size = |doc: &Document| {
        let out = render_document(doc).unwrap();
        (out.width, out.height)
    };
    let out = render_document(&doc).unwrap();
    assert_eq!((out.width, out.height), (260, 150));
    assert_eq!(out.sample(10, 10), frame.sample(30, 30));
    assert_eq!(out.sample(170, 60), frame.sample(190, 80));
    for (x, y) in [(130, 75), (10, 130), (200, 10)] {
        assert_eq!(out.sample(x, y), NOTHING, "{x},{y} is in no region");
    }
    doc.multi_layout = MultiLayout::StackHorizontal;
    assert_eq!(size(&doc), (170, 100));
    doc.px_per_pt = 2.0;
    assert_eq!(size(&doc), (180, 100));
    doc.multi_layout = MultiLayout::StackVertical;
    let out = render_document(&doc).unwrap();
    assert_eq!((out.width, out.height), (100, 170));
    // Each is in the middle of the column.
    assert_eq!(out.sample(20, 0), frame.sample(20, 20));
    assert_eq!(out.sample(19, 0), NOTHING);
    assert_eq!(out.sample(0, 70), frame.sample(180, 70));
    doc.export_scale = ExportScale::Half;
    assert_eq!(size(&doc), (50, 85));
}

#[test]
fn a_turned_region_is_turned_before_it_is_drawn_on() {
    let frame = varied(80, 60);
    let mut doc = Document::new(Arc::clone(&frame), PhysicalRect::new(10, 20, 30, 40));
    doc.transform = ImageTransform {
        quarter_turns: 1,
        flip_h: true,
    };
    // Places are those in the turned region, from the corner of the region on.
    doc.push(redact(RectF::new(10.0, 20.0, 5.0, 5.0), BLACK_BOX));
    let out = render_document(&doc).unwrap();
    assert_eq!((out.width, out.height), (40, 30));
    assert_eq!(out.sample(2, 2), Rgba8::rgb(12, 12, 14));
    assert_eq!(out.sample(39, 0), frame.sample(39, 20));
    assert_eq!(out.sample(0, 29), frame.sample(10, 59));
    doc.resize = ImageResize::ScalePercent(200);
    let out = render_document(&doc).unwrap();
    assert_eq!((out.width, out.height), (80, 60));
}
