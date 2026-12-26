//! Tools, their options and the layers they make.

use super::*;
use crate::config::FramePreset;
use crate::document::STROKE_PRESETS;

#[test]
fn a_tool_draws_with_its_options() {
    let mut s = with_region();
    s.set_color(PALETTE_6[4]);
    s.set_stroke_width(5.0);
    s.set_arrow_double(true);
    s.set_rect_fill(FillStyle::Tinted);
    s.set_shape_kind(ShapeKind::Ellipse);
    s.set_rect_corner_radius(8.0);
    s.set_redact_inverse(true);
    s.set_text_size(24.0);
    s.set_step_radius(20.0);
    s.set_spotlight_dim(0.4);
    for (i, tool) in DRAWING.into_iter().enumerate() {
        let at = (120.0 + 40.0 * i as f32, 150.0);
        s.draw(tool, at, (at.0 + 30.0, at.1 + 20.0));
    }
    // On the screen in points, in the file twice as large.
    for (layers, scale) in [(s.layers.clone(), 1.0), (s.build_document().layers, 2.0)] {
        let mut seen = 0;
        for layer in &layers {
            seen += 1;
            match &layer.annotation {
                Annotation::Arrow {
                    width,
                    double_headed,
                    color,
                    ..
                } => {
                    assert_eq!(
                        (*width, *double_headed, *color),
                        (5.0 * scale, true, PALETTE_6[4])
                    );
                }
                Annotation::Rect {
                    width,
                    fill,
                    shape,
                    corner_radius,
                    rect,
                    ..
                } => {
                    assert_eq!(
                        (*width, *fill, *shape),
                        (5.0 * scale, FillStyle::Tinted, ShapeKind::Ellipse)
                    );
                    assert_eq!(
                        (*corner_radius, rect.w, rect.h),
                        (8.0 * scale, 30.0 * scale, 20.0 * scale)
                    );
                }
                Annotation::Freehand { width, opacity, .. } => {
                    assert_eq!((*width, *opacity), (5.0 * scale, 1.0))
                }
                Annotation::Highlighter { width, opacity, .. } => {
                    assert_eq!((*width, *opacity), (21.0 * scale, 0.34));
                }
                // Always in pixels of the picture.
                Annotation::Redact { kind, inverse, .. } => {
                    assert_eq!(
                        (*kind, *inverse),
                        (RedactKind::Pixelate { block_px: 24 }, true)
                    );
                }
                Annotation::Text { size, text, .. } => {
                    assert_eq!((*size, text.as_str()), (24.0 * scale, "Some words"))
                }
                Annotation::Step { radius, number, .. } => {
                    assert_eq!((*radius, *number), (20.0 * scale, 1))
                }
                Annotation::Spotlight { dim_opacity, .. } => assert_eq!(*dim_opacity, 0.4),
                Annotation::SmartErase { rect } => assert_eq!(rect.w, 30.0 * scale),
                Annotation::Image { .. } => panic!("nobody pasted an image"),
            }
        }
        assert_eq!(seen, DRAWING.len());
    }
}

#[test]
fn drawing_selecting_moving_recoloring_and_undoing_annotations() {
    let mut s = session();
    s.select_fullscreen();
    s.draw(Tool::Arrow, (100.0, 100.0), (200.0, 150.0));
    s.select_tool(Tool::Step);
    s.click((300.0, 300.0));
    s.click((400.0, 300.0));
    assert_eq!((s.layers.len(), s.next_step_number()), (3, 3));

    s.select_tool(Tool::Select);
    s.drag((300.0, 300.0), (340.0, 320.0));
    assert_eq!(s.selected, Some(2));
    assert!(
        matches!(s.layers[1].annotation, Annotation::Step { pos, .. } if pos == Pt::new(340.0, 320.0))
    );
    s.set_color(PALETTE_6[4]);
    assert_eq!(s.layers[1].annotation.color(), Some(PALETTE_6[4]));
    assert!(s.delete_selected_annotation());
    assert_eq!(s.layers.len(), 2);
    assert!(s.undo());
    assert_eq!(s.layers.len(), 3);
}

/// Every kind of layer, one after the other.
fn one_of_each() -> SelectionSession {
    let mut s = session();
    s.select_fullscreen();
    for (i, tool) in DRAWING.into_iter().enumerate() {
        let at = (100.0 + 100.0 * i as f32, 150.0);
        s.draw(tool, at, (at.0 + 50.0, at.1 + 40.0));
    }
    let frame = CaptureFrame::new(40, 20, vec![9; 40 * 20 * 4]).unwrap();
    s.paste_image_layer(Arc::new(frame), Some(Pt::new(200.0, 500.0)));
    s
}

#[test]
fn a_locked_layer_stays_selected_and_as_it_is() {
    let mut s = one_of_each();
    for id in s.ids() {
        s.toggle_layer_locked(id);
        s.select_layer(Some(id));
        let (start, steps) = (s.state(), s.history.steps());
        assert!(!s.nudge(1, 1) && !s.nudge(10, 0));
        s.adjust_stroke_width(0.5);
        s.set_stroke_width(9.0);
        s.set_color(PALETTE_6[5]);
        s.adjust_redact_strength(4);
        s.set_text_size(50.0);
        assert!(!s.toggle_selected_style() && !s.set_layer_opacity(id, 0.5));
        assert!(!s.delete_selected_annotation());
        assert!(!s.reorder_layer(id, 0) && !s.reorder_layer(id, 99));
        assert!(!s.bring_selected_forward() && !s.send_selected_backward());
        assert_eq!(
            (s.state(), s.history.steps(), s.selected),
            (start, steps, Some(id))
        );
        s.toggle_layer_locked(id);
        assert!(s.nudge(1, 1));
    }
}

#[test]
fn the_strength_buttons_keep_the_kind_of_the_selected_redaction() {
    let mut s = with_region();
    let kind = |s: &SelectionSession, id: u64| match s.layer(id).unwrap().annotation {
        Annotation::Redact { kind, .. } => kind,
        ref other => panic!("{other:?}"),
    };
    let blocks = s.draw(Tool::Redact, (150.0, 150.0), (200.0, 200.0));
    s.set_redact_mode(RedactMode::Blur);
    let blur = s.draw(Tool::Redact, (250.0, 150.0), (300.0, 200.0));
    s.set_redact_mode(RedactMode::Solid);
    let solid = s.draw(Tool::Redact, (350.0, 150.0), (400.0, 200.0));
    let RedactKind::Blur { radius } = kind(&s, blur) else {
        panic!()
    };
    // The tool draws solid ones now, and still each keeps its own kind.
    s.select_layer(Some(blocks));
    s.adjust_redact_strength(2);
    assert_eq!(kind(&s, blocks), RedactKind::Pixelate { block_px: 28 });
    s.select_layer(Some(blur));
    s.adjust_redact_strength(-2);
    assert_eq!(kind(&s, blur), RedactKind::Blur { radius: radius - 4 });
    s.select_layer(Some(solid));
    let steps = s.history.steps();
    s.adjust_redact_strength(2);
    assert_eq!(
        (kind(&s, solid), s.history.steps()),
        (
            RedactKind::Solid {
                color: s.tools.solid_redact_color
            },
            steps
        )
    );
    assert_eq!(s.tools.redact_mode, RedactMode::Solid);
    // To their limits and not over them.
    s.select_layer(Some(blocks));
    s.adjust_redact_strength(i32::MIN);
    assert_eq!(kind(&s, blocks), RedactKind::Pixelate { block_px: 8 });
    s.adjust_redact_strength(i32::MAX);
    assert_eq!(kind(&s, blocks), RedactKind::Pixelate { block_px: 96 });
    // And nothing can be seen through any of them.
    let erased = s.draw(Tool::SmartErase, (420.0, 150.0), (460.0, 200.0));
    for id in [blocks, blur, solid, erased] {
        assert!(!s.set_layer_opacity(id, 0.5));
        assert_eq!(s.layer(id).unwrap().opacity, 1.0);
    }
}

#[test]
fn the_options_shown_are_those_of_the_selected_layer() {
    let mut s = one_of_each();
    let tools: Vec<Tool> = s
        .ids()
        .into_iter()
        .map(|id| {
            s.select_layer(Some(id));
            s.options().0
        })
        .collect();
    assert_eq!(tools[..9], DRAWING);
    assert_eq!(tools[9], Tool::Select);

    let step = s.ids()[6];
    s.select_layer(Some(step));
    s.set_step_radius(30.0);
    s.adjust_stroke_width(1.0);
    assert_eq!(s.options().1.step_radius, 32.0);
}

/// A choice changes nothing but what it is for, and there it can be read again.
#[test]
fn a_choice_is_for_the_selected_layer_and_for_the_next_one_of_its_kind() {
    type Choice = (Tool, fn(&mut SelectionSession), fn(&mut ToolChoices));
    let choices: [Choice; 18] = [
        (
            Tool::Arrow,
            |s| s.set_color(PALETTE_6[3]),
            |t| t.color = PALETTE_6[3],
        ),
        (
            Tool::Arrow,
            |s| s.set_stroke_width(7.0),
            |t| t.stroke_width = 7.0,
        ),
        (
            Tool::Arrow,
            |s| s.set_arrow_double(true),
            |t| t.arrow_double = true,
        ),
        (
            Tool::Arrow,
            |s| s.set_arrow_dashed(true),
            |t| t.arrow_dashed = true,
        ),
        (
            Tool::Rect,
            |s| s.set_shape_kind(ShapeKind::Ellipse),
            |t| t.shape_kind = ShapeKind::Ellipse,
        ),
        (
            Tool::Rect,
            |s| s.set_rect_fill(FillStyle::Solid),
            |t| t.rect_fill = FillStyle::Solid,
        ),
        (
            Tool::Rect,
            |s| s.set_rect_corner_radius(9.0),
            |t| t.rect_corner_radius = 9.0,
        ),
        (
            Tool::Rect,
            |s| s.set_rect_dashed(true),
            |t| t.rect_dashed = true,
        ),
        (
            Tool::Freehand,
            |s| s.set_stroke_opacity(0.5),
            |t| t.stroke_opacity = 0.5,
        ),
        (
            Tool::Highlighter,
            |s| s.set_stroke_opacity(0.5),
            |t| t.highlighter_opacity = 0.5,
        ),
        (
            Tool::Redact,
            |s| s.set_redact_mode(RedactMode::Blur),
            |t| t.redact_mode = RedactMode::Blur,
        ),
        (
            Tool::Redact,
            |s| s.set_redact_inverse(true),
            |t| t.redact_inverse = true,
        ),
        (
            Tool::Redact,
            |s| s.adjust_redact_strength(6),
            |t| t.pixelate_block_px += 6,
        ),
        (
            Tool::Text,
            |s| s.set_text_size(30.0),
            |t| t.text_size = 30.0,
        ),
        (
            Tool::Text,
            |s| s.set_text_bg(TextBg::TintedPill),
            |t| t.text_bg = TextBg::TintedPill,
        ),
        (
            Tool::Text,
            |s| s.set_text_mono(true),
            |t| t.text_mono = true,
        ),
        (
            Tool::Step,
            |s| s.set_step_radius(25.0),
            |t| t.step_radius = 25.0,
        ),
        (
            Tool::Spotlight,
            |s| s.set_spotlight_dim(0.4),
            |t| t.spotlight_dim = 0.4,
        ),
    ];
    for (at, (tool, choose, chosen)) in choices.into_iter().enumerate() {
        let with = |mut choices: ToolChoices| {
            chosen(&mut choices);
            choices
        };
        let mut s = with_region();
        let [other, id] = [150.0, 300.0].map(|x| s.draw(tool, (x, 150.0), (x + 100.0, 220.0)));
        let (own, drawn) = (s.tools, s.state());
        s.select_layer(Some(id));
        let before = s.options().1;
        choose(&mut s);
        assert_eq!(s.tools, with(own), "choice {at}: the tool");
        // Whatever the tool is set to now, the layer has it.
        s.use_tools(own);
        assert_eq!(s.options(), (tool, with(before)), "choice {at}: the layer");
        s.select_layer(Some(other));
        assert_eq!(s.options(), (tool, before), "choice {at}: another layer");
        assert!(s.undo());
        assert_eq!(s.state(), drawn, "choice {at}: undo");

        s.select_tool(tool);
        let own = s.tools;
        choose(&mut s);
        assert_eq!(s.options(), (tool, with(own)), "choice {at}: in hand");
        assert_eq!(s.state(), drawn, "choice {at}: what is drawn already");
    }
}

#[test]
fn a_change_of_size_undone_is_exactly_undone() {
    let mut s = one_of_each();
    let start = s.state();
    for id in s.ids() {
        s.select_layer(Some(id));
        (0..100).for_each(|_| s.adjust_stroke_width(0.5));
        (0..200).for_each(|_| s.adjust_stroke_width(-0.5));
        s.set_stroke_width(f32::NAN);
        s.set_text_size(f32::INFINITY);
        s.set_step_radius(-5.0);
        for layer in &s.layers {
            let bounds = s.layer_bounds(layer.id).unwrap();
            assert!(
                bounds.x.is_finite() && bounds.y.is_finite() && bounds.w > 0.0 && bounds.h > 0.0,
                "{layer:?}"
            );
        }
    }
    while s.state() != start {
        assert!(s.undo());
    }
}

#[test]
fn a_blackout_has_a_colour_of_its_own() {
    let mut s = with_region();
    s.set_color(PALETTE_6[0]);
    s.set_redact_mode(RedactMode::Solid);
    let black = s.tools.solid_redact_color;
    for (tool, color) in [(Tool::Arrow, PALETTE_6[0]), (Tool::Redact, black)] {
        s.select_tool(tool);
        assert_eq!(s.options().1.color, color, "{tool:?}");
    }
    let bar = s.draw(Tool::Redact, (200.0, 200.0), (300.0, 250.0));
    let color_of = |s: &SelectionSession| s.layer(bar).unwrap().annotation.color();
    assert_eq!(color_of(&s), Some(black));
    // The next one is like the one that was changed, and nothing else is.
    s.select_layer(Some(bar));
    s.set_color(PALETTE_6[3]);
    s.select_tool(Tool::Redact);
    assert_eq!(s.options().1.color, PALETTE_6[3]);
    s.select_tool(Tool::Arrow);
    assert_eq!(s.options().1.color, PALETTE_6[0]);
    s.set_color(PALETTE_6[1]);
    assert_eq!(s.tools.solid_redact_color, PALETTE_6[3]);
    assert_eq!(color_of(&s), Some(PALETTE_6[3]));
    s.select_tool(Tool::Redact);
    s.set_color(PALETTE_6[2]);
    s.select_layer(Some(bar));
    assert_eq!(s.options().1.solid_redact_color, PALETTE_6[3]);
}

#[test]
fn the_wheel_changes_no_width_that_nobody_sees() {
    let mut s = with_region();
    for tool in [Tool::Redact, Tool::Spotlight, Tool::SmartErase] {
        s.select_tool(tool);
        let before = s.tools;
        s.adjust_stroke_width(2.0);
        assert_eq!(s.tools, before);
    }
}

#[test]
fn a_copy_is_beside_its_layer_and_the_next_step() {
    let mut s = one_of_each();
    for id in s.ids() {
        s.select_layer(Some(id));
        let was = s.layer_bounds(id).unwrap();
        assert!(s.duplicate_selected_annotation());
        let copy = s.selected.unwrap();
        assert!(copy > id);
        let is = s.layer_bounds(copy).unwrap();
        assert!(
            (is.x - was.x - 16.0).abs() < 0.1 && (is.y - was.y - 16.0).abs() < 0.1,
            "{was:?} {is:?}"
        );
        assert!((is.w - was.w).abs() < 0.1 && (is.h - was.h).abs() < 0.1);
    }
    // In the corner of the region it goes the other way.
    let mut s = with_region();
    s.draw(Tool::Redact, (460.0, 360.0), (498.0, 398.0));
    s.select_layer(Some(1));
    s.duplicate_selected_annotation();
    assert_eq!(
        rect_of(&s.layers[1].annotation),
        RectF::new(444.0, 344.0, 38.0, 38.0)
    );
}

#[test]
fn a_pasted_image_keeps_its_shape_and_fits() {
    for (width, height) in [(200, 100), (4000, 100), (30, 9000), (1, 1), (2560, 1440)] {
        for scale in [1.0, 1.5] {
            let mut s = session_on(monitor(2560, 1440, scale));
            let frame = Arc::new(
                CaptureFrame::new(width, height, vec![9; (width * height * 4) as usize]).unwrap(),
            );
            // Without a region it makes one, and one undo takes both back.
            assert!(s.paste_image_layer(frame.clone(), None));
            assert_eq!(
                (s.selected, s.phase.clone()),
                (Some(1), SelectionPhase::Selected)
            );
            let rect = rect_of(&s.build_document().layers[0].annotation);
            let shape = rect.w * height as f32 / (rect.h * width as f32);
            assert!((shape - 1.0).abs() < 0.02, "{width}x{height}: {rect:?}");
            assert!(
                rect.w <= width as f32 && rect.w <= 2560.0 * 0.66 && rect.h <= 1440.0 * 0.66,
                "{rect:?}"
            );
            assert!(s.undo());
            assert_eq!((s.crop, s.layers.len(), s.can_undo()), (None, 0, false));
            // At the pointer, but inside of the region.
            s.drag((100.0, 100.0), (500.0, 400.0));
            assert!(s.paste_image_layer(frame.clone(), Some(Pt::new(499.0, 399.0))));
            assert!(
                s.crop
                    .unwrap()
                    .grown(0.01)
                    .contains_rect(rect_of(&s.layers[0].annotation))
            );
        }
    }
    let mut s = session();
    assert!(!s.paste_image_layer(Arc::new(CaptureFrame::new(0, 0, vec![]).unwrap()), None));
    assert!(!s.can_undo());
}

#[test]
fn a_text_can_be_typed_changed_and_left() {
    let mut s = with_region();
    s.select_tool(Tool::Text);
    s.click((200.0, 200.0));
    assert_eq!(
        s.editing,
        Some(Editing {
            pos: Pt::new(200.0, 200.0),
            seen_at: Pt::new(200.0, 200.0),
            layer: None
        })
    );
    assert_eq!(s.commit_text(" Hello \n"), Some(1));
    assert_eq!((s.editing, s.commit_text("again")), (None, None));
    // Measured, it is as large as it was measured; changed, nobody knows.
    s.set_text_extent(1, 60.0, 20.0);
    let bounds = s.layer_bounds(1).unwrap();
    assert!(
        (bounds.w - 76.0).abs() < 0.1 && (bounds.h - 30.0).abs() < 0.1,
        "{bounds:?}"
    );
    assert!(
        matches!(s.build_document().layers[0].annotation, Annotation::Text { extent: Some((w, _)), .. } if (w - 120.0).abs() < 0.1)
    );
    let steps = s.history.steps();
    assert_eq!(
        s.try_begin_edit_text_at(Pt::new(210.0, 210.0)).as_deref(),
        Some("Hello")
    );
    assert_eq!((s.selected, s.commit_text("Hello")), (Some(1), Some(1)));
    assert_eq!(s.history.steps(), steps);
    s.try_begin_edit_text_at(Pt::new(210.0, 210.0));
    s.commit_text("Bye");
    assert!(
        matches!(&s.layers[0].annotation, Annotation::Text { extent: None, text, .. } if text == "Bye")
    );
    s.undo();
    assert!(
        matches!(&s.layers[0].annotation, Annotation::Text { extent: Some(_), text, .. } if text == "Hello")
    );
    // Nothing typed is nothing to keep.
    s.click((300.0, 300.0));
    assert_eq!((s.commit_text("   "), s.layers.len()), (None, 1));
    assert_eq!(s.try_begin_edit_text_at(Pt::new(400.0, 390.0)), None);
}

/// How wide the lines of the text on top may get, on the monitor and in the file.
fn room(s: &SelectionSession) -> (Option<f32>, Option<f32>) {
    let doc = s.build_document();
    let room = |layers: &[Layer]| match layers.last().unwrap().annotation {
        Annotation::Text { wrap, .. } => wrap,
        _ => unreachable!(),
    };
    (room(&s.layers), room(&doc.layers))
}

#[test]
fn the_lines_of_a_text_go_as_far_as_its_region() {
    let mut s = with_region();
    s.toggle_multi_region();
    s.drag((600.0, 100.0), (900.0, 400.0));
    assert_eq!(s.region_count(), 2);
    let long = "words that go on and on ".repeat(8);
    s.select_tool(Tool::Text);
    // With as much room at the end as there is around a text on a ground of its own.
    for (at, edge) in [((200.0, 150.0), 500.0), ((650.0, 150.0), 900.0)] {
        s.click(at);
        let wide = edge - 8.0 - at.0;
        assert_eq!(s.typing_room(), Some(wide));
        let id = s.commit_text(&long).unwrap();
        assert_eq!(room(&s), (Some(wide), Some(wide * 2.0)));
        let bounds = s.layer_bounds(id).unwrap();
        assert!(bounds.right() <= edge && bounds.h > 60.0, "{bounds:?}");
    }
}

/// One below the other a few letters could not be read, so it goes to the left while it grows.
#[test]
fn a_text_that_begins_near_the_edge_has_enough_room() {
    let mut s = with_region();
    s.select_tool(Tool::Text);
    s.click((470.0, 380.0));
    assert_eq!(s.typing_room(), Some(180.0));
    assert_eq!(s.typing_region(), s.crop);
    // Whoever shows it moves it.
    s.text_seen_at(Pt::new(312.0, 349.0));
    assert_eq!(s.editing.unwrap().pos, Pt::new(470.0, 380.0));
    let id = s.commit_text("Some more words than one line has").unwrap();
    s.set_text_extent(id, 180.0, 46.0);
    let pos = |s: &SelectionSession| match s.layer(id).unwrap().annotation {
        Annotation::Text { pos, .. } => pos,
        _ => unreachable!(),
    };
    assert_eq!((pos(&s), room(&s).0), (Pt::new(312.0, 349.0), Some(180.0)));
    // It has as much when it is changed.
    s.select_tool(Tool::Select);
    assert!(s.try_begin_edit_text_at(Pt::new(320.0, 355.0)).is_some());
    assert_eq!(s.typing_room(), Some(180.0));
    let steps = s.history.steps();
    s.commit_text("Some more words than one line has");
    assert_eq!(s.history.steps(), steps);

    // A region that is no wider than a few letters has no room for lines.
    let mut s = session();
    s.drag((100.0, 100.0), (160.0, 400.0));
    s.select_tool(Tool::Text);
    s.click((110.0, 150.0));
    assert_eq!(s.typing_room(), None);
    s.commit_text("Out");
    assert_eq!((room(&s), s.typing_room()), ((None, None), None));
}

#[test]
fn a_text_stays_in_its_region_while_its_letters_get_larger() {
    let mut s = with_region();
    s.select_tool(Tool::Text);
    s.click((300.0, 340.0));
    let id = s.commit_text(&"words that go on ".repeat(4)).unwrap();
    // In the region that ends at 500, 400.
    s.set_text_extent(id, 190.0, 46.0);
    s.select_layer(Some(id));
    let region = s.crop.unwrap().grown(0.1);
    let mut was = s.layer_bounds(id).unwrap();
    for _ in 0..6 {
        s.adjust_stroke_width(1.0);
        let now = s.layer_bounds(id).unwrap();
        assert!(region.contains_rect(now), "{now:?}");
        assert!(now.h > was.h, "{now:?} after {was:?}");
        was = now;
    }
    // One that was put over the edge is left there.
    s.select_tool(Tool::Select);
    s.select_layer(Some(id));
    let middle = was.center();
    s.drag((middle.x, middle.y), (middle.x + 60.0, middle.y));
    s.select_layer(Some(id));
    let left = s.layer_bounds(id).unwrap().x;
    s.adjust_stroke_width(-1.0);
    s.set_text_extent(id, 200.0, 90.0);
    assert!((s.layer_bounds(id).unwrap().x - left).abs() < 0.1);
}

#[test]
fn larger_letters_are_a_larger_text_with_the_same_lines() {
    let mut s = with_region();
    s.select_tool(Tool::Text);
    s.click((150.0, 150.0));
    let id = s.commit_text(&"words that go on ".repeat(8)).unwrap();
    s.set_text_extent(id, 200.0, 69.0);
    let shown = |s: &SelectionSession| match s.layer(id).unwrap().annotation {
        Annotation::Text {
            size, wrap, extent, ..
        } => (size, wrap.unwrap(), extent.unwrap()),
        _ => unreachable!(),
    };
    let (size, wrap, (w, h)) = shown(&s);
    s.select_layer(Some(id));
    s.set_text_size(size * 1.5);
    let near = |a: f32, b: f32| (a - b).abs() < 0.01;
    let is_larger = |s: &SelectionSession, by: f32| {
        let now = shown(s);
        near(now.0, size * by)
            && near(now.1, wrap * by)
            && near(now.2.0 / by, w)
            && near(now.2.1 / by, h)
    };
    assert!(is_larger(&s, 1.5));
    s.undo();
    assert!(is_larger(&s, 1.0));
    // With its corner as well.
    let bounds = s.layer_bounds(id).unwrap();
    s.select_tool(Tool::Select);
    s.select_layer(Some(id));
    let by = (bounds.w * 0.25, bounds.h * 0.25);
    let corner = (bounds.right(), bounds.bottom());
    s.drag(corner, (corner.0 + by.0, corner.1 + by.1));
    let now = shown(&s);
    assert!(now.0 > size * 1.2 && is_larger(&s, now.0 / size), "{now:?}");
}

/// Otherwise it would be cut off for good: nothing else breaks its lines anew.
#[test]
fn a_text_that_is_changed_goes_as_far_as_its_region_now() {
    let mut s = with_region();
    s.select_tool(Tool::Text);
    s.click((300.0, 200.0));
    let id = s.commit_text("Short").unwrap();
    s.set_text_extent(id, 50.0, 23.0);
    s.select_tool(Tool::Select);
    s.drag((310.0, 210.0), (160.0, 210.0));
    assert_eq!(room(&s).0, Some(192.0));
    // It would not look different, so there is nothing to undo.
    let steps = s.history.steps();
    assert!(s.try_begin_edit_text_at(Pt::new(160.0, 210.0)).is_some());
    assert_eq!(s.typing_room(), Some(342.0));
    s.commit_text("Short");
    assert_eq!((s.history.steps(), room(&s).0), (steps, Some(192.0)));

    assert!(s.try_begin_edit_text_at(Pt::new(160.0, 210.0)).is_some());
    let long = "Not that short any more, but for a whole line of it";
    s.commit_text(long);
    assert_eq!(room(&s).0, Some(342.0));
    s.set_text_extent(id, 330.0, 46.0);
    s.drag((160.0, 210.0), (230.0, 210.0));
    let steps = s.history.steps();
    assert!(s.try_begin_edit_text_at(Pt::new(230.0, 210.0)).is_some());
    s.commit_text(long);
    assert_eq!((s.history.steps(), room(&s).0), (steps + 1, Some(272.0)));
    s.undo();
    assert_eq!(room(&s).0, Some(342.0));
}

#[test]
fn a_text_that_goes_away_while_it_is_changed_does_not_write_over_another() {
    type Meanwhile = fn(&mut SelectionSession);
    let away: [Meanwhile; 4] = [
        |s| {
            s.undo();
        },
        |s| {
            s.delete_layer(3);
        },
        |s| {
            s.clear_layers();
        },
        |s| {
            s.reorder_layer(3, 0);
        },
    ];
    for (i, meanwhile) in away.into_iter().enumerate() {
        let mut s = with_region();
        s.draw(Tool::Redact, (150.0, 150.0), (200.0, 200.0));
        s.draw(Tool::Arrow, (150.0, 250.0), (200.0, 300.0));
        s.draw(Tool::Text, (300.0, 200.0), (300.0, 200.0));
        let others: Vec<Layer> = s.layers[..2].to_vec();
        assert!(s.try_begin_edit_text_at(Pt::new(305.0, 205.0)).is_some());
        meanwhile(&mut s);
        let id = s.commit_text("New words").unwrap();
        assert_eq!(id == 3, i == 3);
        let text = s.layer(id).unwrap();
        assert!(
            matches!(&text.annotation, Annotation::Text { text, pos, .. } if text == "New words" && *pos == Pt::new(300.0, 200.0))
        );
        for other in others {
            assert!(i == 2 || s.layer(other.id) == Some(&other), "{other:?}");
        }
    }
}

#[test]
fn a_text_being_typed_goes_with_the_picture() {
    let mut s = with_region();
    s.select_tool(Tool::Text);
    s.click((200.0, 200.0));
    s.apply_transform(TransformOp::FlipH);
    // Mirrored around the middle of the region, which is at 300.
    assert_eq!(s.editing.unwrap().pos, Pt::new(400.0, 200.0));
    s.undo();
    assert_eq!(s.editing.unwrap().pos, Pt::new(200.0, 200.0));
}

#[test]
fn the_eyedropper_takes_a_colour_with_or_without_a_region() {
    let color = Rgba8::rgb(0x9C, 0xC4, 0xFF);
    let mut pixels = vec![0u8; 2560 * 1440 * 4];
    let at = (100 * 2560 + 200) * 4;
    pixels[at..at + 4].copy_from_slice(&[0x9C, 0xC4, 0xFF, 0xFF]);
    let frame = Arc::new(CaptureFrame::new(2560, 1440, pixels).unwrap());
    for region in [false, true] {
        let mut s =
            SelectionSession::new(monitor(2560, 1440, 2.0), frame.clone(), &Config::default());
        s.on_pointer_move(Pt::new(100.0, 50.0));
        assert_eq!(s.cursor_pixel(), Some((200, 100, color)));
        if region {
            s.select_fullscreen();
        }
        let start = s.state();
        s.select_tool(Tool::Arrow);
        s.select_tool(Tool::Eyedropper);
        assert_eq!((s.hovered(), s.hovered_snap()), (Some(Target::Color), None));
        s.click((100.0, 50.0));
        assert_eq!((s.tools.color, s.tools.active), (color, Tool::Arrow));
        assert_eq!(s.picked_color_feedback, Some(("#9CC4FF".into(), color)));
        assert_eq!(s.state(), start);
        s.down((300.0, 300.0));
        assert_eq!(s.picked_color_feedback, None);
    }
}

#[test]
fn choices_are_kept_between_captures() {
    let mut s = with_region();
    s.select_tool(Tool::Highlighter);
    s.set_color(PALETTE_6[1]);
    s.set_stroke_width(6.5);
    s.set_redact_mode(RedactMode::Blur);
    s.set_redact_inverse(true);
    s.set_text_size(30.0);
    s.select_tool(Tool::Eyedropper);
    let choices = s.tool_choices();
    assert_eq!(choices.active, Tool::Highlighter);

    let stored = toml::to_string(&choices).unwrap();
    let mut next = session();
    next.use_tools(toml::from_str(&stored).unwrap());
    assert_eq!(next.tool_choices(), choices);
    assert_eq!(
        (next.tools.color, next.tools.active),
        (PALETTE_6[1], Tool::Highlighter)
    );
    // The first drag is still a region, whatever the tool.
    next.drag((100.0, 100.0), (300.0, 300.0));
    assert!(next.has_region() && next.layers.is_empty());

    // What is not in the file, or makes no sense, is as if nothing had been chosen.
    let odd: ToolChoices = toml::from_str(
        "active = 'eraser'\nstroke_width = -3.0\ntext_size = nan\npixelate_block_px = 0",
    )
    .unwrap();
    let mut next = session();
    let fresh = next.tool_choices();
    next.use_tools(odd);
    let used = next.tool_choices();
    assert_eq!(
        (used.active, used.stroke_width, used.color),
        (Tool::Select, 1.5, fresh.color)
    );
    assert!(used.text_size >= 11.0 && used.pixelate_block_px >= 4);
}

/// Whoever goes to another screen has the same tools in hand there.
#[test]
fn what_was_chosen_goes_along_to_another_screen() {
    let mut here = session();
    here.select_tool(Tool::Highlighter);
    here.set_color(PALETTE_6[1]);
    here.select_tool(Tool::Eyedropper);
    here.window_snap_enabled = false;
    here.toggle_ruler();
    here.toggle_multi_region();
    here.set_aspect_preset(AspectPreset::Ratio1x1);
    here.cycle_multi_layout();
    here.set_export_format(ImageFormat::Jpeg);
    here.set_jpeg_quality(55);
    here.set_export_scale(ExportScale::Half);
    here.set_clean_frame_padding(48);
    here.cycle_record_audio();
    let mut there = session();
    assert_ne!(there.choices(), here.choices());
    there.take_over(here.choices());
    assert_eq!(there.choices(), here.choices());
    assert!(!there.undo());

    // The eyedropper is for one colour here as well, and the next region has that shape.
    there.click((300.0, 300.0));
    assert_eq!(there.tools.active, Tool::Highlighter);
    there.drag((100.0, 100.0), (400.0, 200.0));
    let region = there.physical_crop().unwrap();
    assert_eq!(region.width, region.height);

    // What there is already stays as it is.
    let mut there = with_region();
    let before = there.state();
    there.take_over(here.choices());
    assert_eq!(there.state(), before);
    assert_eq!(there.tools.active, Tool::Eyedropper);

    // A stroke goes on as it was begun.
    let mut there = with_region();
    there.select_tool(Tool::Arrow);
    there.down((150.0, 150.0));
    there.go((200.0, 200.0));
    there.take_over(here.choices());
    there.up((250.0, 200.0));
    assert!(matches!(
        there.layers[0].annotation,
        Annotation::Arrow { .. }
    ));
    assert_eq!(there.tools.active, Tool::Arrow);
}

#[test]
fn layers_can_be_selected_one_after_the_other() {
    let mut s = with_region();
    assert!(!s.select_next_layer(true) && s.selected.is_none());
    let boxes = [(150.0, 150.0), (200.0, 200.0), (250.0, 250.0)];
    let ids = boxes.map(|at| s.draw(Tool::Rect, at, (at.0 + 40.0, at.1 + 40.0)));
    s.select_tool(Tool::Arrow);
    // It begins with the one on top, and stops at both ends.
    let mut seen = Vec::new();
    for above in [false, false, false, false, true, true, true] {
        assert!(s.select_next_layer(above));
        seen.push(s.selected.unwrap());
    }
    let [low, middle, top] = ids;
    assert_eq!(seen, [top, middle, low, low, middle, top, top]);
    assert_eq!(s.tools.active, Tool::Select);
}

#[test]
fn a_width_is_for_whatever_is_in_hand_or_selected() {
    let lit = |s: &SelectionSession| s.width_among(&STROKE_PRESETS);
    // The box around a thin line is larger than the line.
    let size_of = |ann: &Annotation| match ann {
        Annotation::Arrow { width, .. }
        | Annotation::Rect { width, .. }
        | Annotation::Freehand { width, .. }
        | Annotation::Highlighter { width, .. } => *width,
        Annotation::Text { size, .. } => *size,
        Annotation::Step { radius, .. } => *radius,
        _ => panic!("{ann:?}"),
    };
    for tool in [
        Tool::Arrow,
        Tool::Rect,
        Tool::Freehand,
        Tool::Highlighter,
        Tool::Text,
        Tool::Step,
    ] {
        let mut sizes = Vec::new();
        for (at, width) in STROKE_PRESETS.into_iter().enumerate() {
            let mut s = with_region();
            s.select_tool(tool);
            s.set_stroke_width(width);
            assert_eq!(lit(&s), Some(at), "{tool:?} in hand");
            let id = s.draw(tool, (200.0, 200.0), (260.0, 240.0));
            sizes.push(size_of(&s.layer(id).unwrap().annotation));
            s.select_layer(Some(id));
            assert_eq!(lit(&s), Some(at), "{tool:?} that was drawn");
            let next = (at + 1) % STROKE_PRESETS.len();
            s.set_stroke_width(STROKE_PRESETS[next]);
            assert_eq!(lit(&s), Some(next), "{tool:?} that was changed");
        }
        assert!(sizes.is_sorted_by(|a, b| a < b), "{tool:?} {sizes:?}");
    }
    let mut s = with_region();
    for tool in [Tool::Redact, Tool::Spotlight, Tool::SmartErase] {
        s.select_tool(tool);
        assert!(!s.has_width() && lit(&s).is_none());
    }
    // None of them when it is none of them.
    s.select_tool(Tool::Arrow);
    s.set_stroke_width(12.0);
    assert!(s.has_width() && lit(&s).is_none());
}

#[test]
fn a_drag_in_the_picker_that_is_given_up_leaves_the_frame_as_it_was() {
    let mut s = with_region();
    let before = (s.clean_frame, s.clean_frame_style);
    for given_up in [true, false] {
        s.begin_options_edit();
        for color in PALETTE_6 {
            s.clean_frame_style.custom_color = color;
            s.set_clean_frame_preset(FramePreset::Custom);
        }
        s.end_options_edit(given_up);
        let now = (s.clean_frame, s.clean_frame_style);
        assert_eq!(now == before, given_up);
    }
}

#[test]
fn what_is_chosen_while_something_is_drawn_is_not_for_an_older_layer() {
    for tool in DRAWING {
        let mut s = with_region();
        let old = s.draw(Tool::Rect, (300.0, 300.0), (340.0, 340.0));
        s.select_tool(tool);
        // Its row in the list of layers was used.
        s.select_layer(Some(old));
        s.down((150.0, 150.0));
        s.go((200.0, 200.0));
        s.up((200.0, 200.0));
        s.set_color(PALETTE_6[3]);
        let layer = &s.layer(old).unwrap().annotation;
        assert_ne!(layer.color(), Some(PALETTE_6[3]), "{tool:?}");
    }
}

#[test]
fn a_picture_that_arrives_late_does_not_disturb() {
    let picture = || Arc::new(CaptureFrame::new(40, 20, vec![9; 40 * 20 * 4]).unwrap());
    let mut s = with_region();
    s.select_tool(Tool::Freehand);
    s.down((120.0, 120.0));
    s.go((160.0, 130.0));
    s.go((200.0, 120.0));
    assert!(s.paste_image_layer(picture(), None));
    assert_eq!((s.tools.active, s.selected), (Tool::Select, Some(2)));
    s.go((300.0, 300.0));
    s.up((300.0, 300.0));
    assert_eq!(s.layer_bounds(2).unwrap().center(), Pt::new(300.0, 250.0));

    s.select_tool(Tool::Text);
    s.click((150.0, 300.0));
    let typing = s.editing;
    assert!(typing.is_some());
    assert!(s.paste_image_layer(picture(), None));
    assert_eq!((s.editing, s.tools.active), (typing, Tool::Text));
    s.commit_text("Hello");
    let kinds: Vec<&str> = s
        .layers
        .iter()
        .map(|layer| match layer.annotation {
            Annotation::Freehand { .. } => "stroke",
            Annotation::Image { .. } => "picture",
            Annotation::Text { .. } => "text",
            _ => "something else",
        })
        .collect();
    assert_eq!(kinds, ["stroke", "picture", "picture", "text"]);
}

#[test]
fn an_inverse_redaction_keeps_its_rectangle_through_everything() {
    let mut s = with_region();
    s.set_redact_inverse(true);
    let id = s.draw(Tool::Redact, (200.0, 200.0), (300.0, 260.0));
    let inverse = |s: &SelectionSession| {
        let shown = matches!(
            s.layer(id).unwrap().annotation,
            Annotation::Redact { inverse: true, .. }
        );
        shown
            && matches!(
                s.build_document().layers[0].annotation,
                Annotation::Redact { inverse: true, .. }
            )
    };
    let kept = redacted(&s);
    assert_eq!(kept, [RectF::new(400.0, 400.0, 200.0, 120.0)]);
    for turn in TURNS {
        s.apply_transform(turn);
        assert!(inverse(&s));
        assert_eq!(redacted(&s), kept);
    }
    s.reset_transforms();
    s.select_layer(Some(id));
    s.nudge(4, 0);
    s.adjust_redact_strength(2);
    s.toggle_selected_style();
    assert!(inverse(&s));
    s.drag((302.0, 260.0), (322.0, 280.0));
    assert!(inverse(&s));
    assert_eq!(redacted(&s), [RectF::new(404.0, 400.0, 240.0, 160.0)]);
    s.set_redact_inverse(false);
    assert!(!inverse(&s));
}

#[test]
fn layers_are_ordered_hidden_and_locked_by_their_id() {
    let mut s = with_region();
    for i in 0..4 {
        s.draw(
            Tool::Rect,
            (120.0 + 50.0 * i as f32, 150.0),
            (150.0 + 50.0 * i as f32, 190.0),
        );
    }
    s.select_layer(Some(2));
    assert!(s.send_selected_backward());
    assert_eq!((s.ids(), s.selected), (vec![2, 1, 3, 4], Some(2)));
    assert!(!s.send_selected_backward());
    assert!(s.reorder_layer(2, 99));
    assert_eq!(s.ids(), [1, 3, 4, 2]);
    assert!(!s.bring_selected_forward());
    assert!(s.reorder_layer(4, 0));
    assert_eq!(s.ids(), [4, 1, 3, 2]);
    assert!(!s.reorder_layer(77, 0));
    // What cannot be seen is not selected.
    assert!(s.toggle_layer_visible(2));
    assert_eq!(s.selected, None);
    assert!(s.toggle_layer_visible(2));
    s.select_layer(Some(77));
    assert_eq!(s.selected, None);
    (0..3).for_each(|_| assert!(s.undo()));
    assert_eq!(s.ids(), [1, 3, 4, 2]);
}
