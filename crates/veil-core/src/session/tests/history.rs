//! Undo and redo.

use super::*;
use crate::session::history::Change;

type Step = (&'static str, fn(&mut SelectionSession));

/// Everything that is one step for a person, done to a region with an arrow, a redaction and a text.
const STEPS: &[Step] = &[
    ("draw", |s| {
        s.select_tool(Tool::Rect);
        s.drag((200.0, 200.0), (260.0, 250.0));
    }),
    ("place a step", |s| {
        s.select_tool(Tool::Step);
        s.click((300.0, 300.0));
    }),
    ("move a layer", |s| {
        s.drag((150.0, 150.0), (190.0, 170.0));
    }),
    ("nudge a layer", |s| {
        s.select_layer(Some(2));
        for _ in 0..20 {
            s.nudge(1, 0);
        }
    }),
    ("resize a layer", |s| {
        s.select_layer(Some(2));
        s.drag((250.0, 280.0), (300.0, 320.0));
    }),
    ("a turn of the wheel", |s| {
        s.select_layer(Some(1));
        (0..5).for_each(|_| s.adjust_stroke_width(0.5));
    }),
    ("a colour", |s| {
        s.select_layer(Some(1));
        s.set_color(PALETTE_6[3]);
    }),
    ("a drag in the colour picker", |s| {
        s.select_layer(Some(1));
        s.begin_options_edit();
        (0..200).for_each(|i| s.set_color(Rgba8::rgb(i as u8, 7, 9)));
        s.end_options_edit(false);
    }),
    ("the kind of a redaction", |s| {
        s.select_layer(Some(2));
        s.set_redact_mode(RedactMode::Solid);
    }),
    ("an inverse redaction", |s| {
        s.select_layer(Some(2));
        s.set_redact_inverse(true);
    }),
    ("a text changed", |s| {
        s.try_begin_edit_text_at(Pt::new(404.0, 204.0));
        s.commit_text("Other words");
    }),
    ("a text left empty", |s| {
        s.try_begin_edit_text_at(Pt::new(404.0, 204.0));
        s.commit_text("  ");
    }),
    ("erase", |s| {
        s.select_tool(Tool::Eraser);
        s.drag((150.0, 150.0), (240.0, 250.0));
    }),
    ("delete", |s| {
        s.select_layer(Some(2));
        s.delete_selected_annotation();
    }),
    ("clear", |s| {
        s.clear_layers();
    }),
    ("duplicate", |s| {
        s.select_layer(Some(3));
        s.duplicate_selected_annotation();
    }),
    ("backward", |s| {
        s.select_layer(Some(3));
        s.send_selected_backward();
    }),
    ("reorder", |s| {
        s.reorder_layer(1, 1);
    }),
    ("hide", |s| {
        s.toggle_layer_visible(2);
    }),
    ("lock", |s| {
        s.toggle_layer_locked(2);
    }),
    ("opacity", |s| {
        s.set_layer_opacity(3, 0.5);
    }),
    ("an image", |s| {
        let frame = CaptureFrame::new(40, 20, vec![9; 40 * 20 * 4]).unwrap();
        s.paste_image_layer(Arc::new(frame), None);
    }),
    ("turn", |s| {
        s.apply_transform(TransformOp::RotateCw);
    }),
    ("mirror", |s| {
        s.apply_transform(TransformOp::FlipH);
    }),
    ("percent", |s| {
        s.set_resize_percent(50);
    }),
    ("a size typed in", |s| {
        for (w, h) in [(16, 16), (160, 16), (160, 120)] {
            s.set_resize_custom(Some(w), Some(h));
        }
    }),
    ("full screen", |s| {
        s.select_fullscreen();
    }),
    ("the last region", |s| {
        s.select_physical_region(PhysicalRect::new(10, 10, 300, 300));
    }),
    ("move the region", |s| {
        s.drag((480.0, 120.0), (600.0, 200.0));
    }),
    ("resize the region", |s| {
        s.drag((500.0, 400.0), (600.0, 500.0));
    }),
    ("nudge the region", |s| {
        for _ in 0..30 {
            s.nudge(0, 1);
        }
    }),
    ("resize the region with the keys", |s| {
        for _ in 0..30 {
            s.resize_region(-1, 0);
        }
    }),
    ("aspect", |s| s.set_aspect_preset(AspectPreset::Ratio1x1)),
    ("a region elsewhere", |s| {
        s.drag((700.0, 100.0), (900.0, 300.0));
    }),
    ("one more region", |s| {
        s.shift_held = true;
        s.drag((700.0, 100.0), (900.0, 300.0));
        s.shift_held = false;
    }),
    ("put away", |s| {
        s.put_away();
    }),
    ("escape", |s| {
        s.on_escape();
    }),
];

fn annotated() -> SelectionSession {
    let mut s = with_region();
    assert_eq!(s.draw(Tool::Arrow, (150.0, 150.0), (200.0, 160.0)), 1);
    assert_eq!(s.draw(Tool::Redact, (210.0, 230.0), (250.0, 280.0)), 2);
    assert_eq!(s.draw(Tool::Text, (400.0, 200.0), (400.0, 200.0)), 3);
    s.history = History::default();
    s
}

#[test]
fn everything_a_person_does_is_one_step() {
    for (name, act) in STEPS {
        let mut s = annotated();
        let start = s.state();
        act(&mut s);
        let done = s.state();
        assert_ne!(done, start, "{name} does nothing");
        assert_eq!(s.history.steps(), 1, "{name}");
        for _ in 0..3 {
            assert!(s.undo(), "{name}");
            assert_eq!(s.state(), start, "{name}: undo");
            assert!(!s.can_undo() && !s.undo());
            assert!(s.redo(), "{name}");
            assert_eq!(s.state(), done, "{name}: redo");
            assert!(!s.can_redo() && !s.redo());
        }
        s.undo();
        let settled = if s.crop.is_some() {
            SelectionPhase::Selected
        } else {
            SelectionPhase::Idle
        };
        assert_eq!(s.phase, settled, "{name}");
    }
}

#[test]
fn steps_after_each_other_are_undone_one_by_one() {
    // Every one of them after every other one. What the second one does may not be what it would
    // have been: the layer it looks for can be gone.
    let begin = annotated();
    let start = begin.state();
    for (first, act) in STEPS {
        for (second, then) in STEPS {
            let mut s = begin.clone();
            act(&mut s);
            let between = s.state();
            s.history.end_run();
            s.select_tool(Tool::Select);
            then(&mut s);
            let end = s.state();
            while s.history.steps() > 1 {
                assert!(s.undo());
            }
            assert_eq!(s.state(), between, "{first}, {second}");
            s.undo_all();
            assert_eq!(s.state(), start, "{first}, {second}");
            s.redo_all();
            assert_eq!(s.state(), end, "{first}, {second}");
        }
    }
}

#[test]
fn what_goes_on_is_one_step_and_something_else_is_another() {
    let mut s = annotated();
    let start = s.state();
    s.select_layer(Some(1));
    s.nudge(1, 0);
    s.nudge(10, 0);
    let nudged = s.state();
    s.adjust_stroke_width(0.5);
    s.adjust_stroke_width(0.5);
    let wider = s.state();
    s.nudge(0, 1);
    s.set_color(PALETTE_6[2]);
    s.nudge(0, 1);
    s.nudge(0, 1);
    assert_eq!(s.history.steps(), 5);
    (0..3).for_each(|_| assert!(s.undo()));
    assert_eq!(s.state(), wider);
    assert!(s.undo());
    assert_eq!(s.state(), nudged);
    assert!(s.undo());
    assert_eq!(s.state(), start);

    // Nor do two layers belong together, nor two drags.
    let mut s = annotated();
    s.select_layer(Some(1));
    s.nudge(1, 0);
    s.select_layer(Some(2));
    s.nudge(1, 0);
    s.select_layer(None);
    s.nudge(1, 0);
    s.drag((480.0, 120.0), (500.0, 130.0));
    s.nudge(1, 0);
    s.nudge(1, 0);
    assert_eq!(s.history.steps(), 5);
}

#[test]
fn a_colour_picker_that_is_given_up_leaves_nothing() {
    let mut s = annotated();
    s.select_layer(Some(1));
    let (start, tools) = (s.state(), s.tools);
    s.begin_options_edit();
    for i in 0..50 {
        s.set_color(Rgba8::rgb(i, i, i));
    }
    assert_eq!(s.history.steps(), 1);
    s.end_options_edit(true);
    assert_eq!((s.state(), s.tools, s.can_undo()), (start, tools, false));

    // With nothing selected there is nothing to undo, only the choice for what comes next.
    s.select_layer(None);
    s.begin_options_edit();
    s.set_color(Rgba8::rgb(1, 2, 3));
    s.end_options_edit(false);
    assert_eq!((s.tools.color, s.can_undo()), (Rgba8::rgb(1, 2, 3), false));
}

/// Whoever only tries a colour can still redo what was undone before.
#[test]
fn a_colour_that_is_given_up_leaves_what_can_be_redone() {
    let mut s = annotated();
    s.select_layer(Some(1));
    s.nudge(5, 0);
    let moved = s.state();
    s.undo();
    s.begin_options_edit();
    s.set_color(PALETTE_6[3]);
    s.set_color(PALETTE_6[4]);
    s.end_options_edit(true);
    assert!(s.redo());
    assert_eq!(s.state(), moved);
}

/// Otherwise Ctrl+Z would seem to do nothing.
#[test]
fn what_brings_everything_back_is_no_step() {
    let back_and_forth: [Step; 5] = [
        ("move a layer", |s| {
            s.nudge(10, 0);
            s.nudge(1, 1);
            s.nudge(-1, -1);
            s.nudge(-10, 0);
        }),
        ("the wheel", |s| {
            s.adjust_stroke_width(0.5);
            s.adjust_stroke_width(-0.5);
        }),
        ("a colour", |s| {
            let (_, tools) = s.options();
            s.begin_options_edit();
            s.set_color(PALETTE_6[3]);
            s.set_color(tools.color);
            s.end_options_edit(false);
        }),
        ("move the region", |s| {
            s.select_layer(None);
            s.nudge(0, 1);
            s.nudge(0, -1);
        }),
        ("resize the region", |s| {
            s.select_layer(None);
            s.resize_region(10, 0);
            s.resize_region(-10, 0);
        }),
    ];
    for (name, act) in back_and_forth {
        let mut s = annotated();
        s.select_layer(Some(1));
        s.set_arrow_double(true);
        let after = s.state();
        s.undo();
        let start = s.state();
        act(&mut s);
        assert_eq!((s.state(), s.can_undo()), (start, false), "{name}");
        assert!(s.redo(), "{name}");
        assert_eq!(s.state(), after, "{name}");
    }
}

/// A text is moved, and its lines are broken anew, when there is not enough room for it.
#[test]
fn the_wheel_brings_back_how_it_was() {
    for scale in [1.0, 1.25, 1.6667] {
        let mut s = session_on(monitor(2560, 1440, scale));
        s.drag((100.0, 100.0), (500.0, 400.0));
        for tool in [Tool::Arrow, Tool::Rect, Tool::Highlighter, Tool::Step] {
            s.draw(tool, (150.0, 150.0), (250.0, 220.0));
        }
        s.select_tool(Tool::Text);
        s.click((380.0, 300.0));
        let text = s.commit_text(&"words that go on ".repeat(4)).unwrap();
        s.set_text_extent(text, 110.3, 92.1);
        s.select_tool(Tool::Select);
        for id in s.ids() {
            s.select_layer(Some(id));
            let (start, steps) = (s.state(), s.history.steps());
            s.adjust_stroke_width(1.0);
            assert_eq!(s.history.steps(), steps + 1);
            for by in [2.0, -3.5, 0.5] {
                assert_ne!(s.state(), start, "{id} at {scale}");
                s.adjust_stroke_width(by);
            }
            let end = (s.state(), s.history.steps());
            assert_eq!(end, (start, steps), "{id} at {scale}");
        }
    }
}

/// Also one that had to be moved because it turned out to be wider than it was thought to be.
#[test]
fn a_text_that_was_measured_comes_back_exactly() {
    for more in 0..20 {
        let mut s = session_on(monitor(2560, 1440, 1.0));
        s.drag((100.0, 100.0), (1000.0, 600.0));
        s.select_tool(Tool::Text);
        s.click((900.0, 300.0));
        let id = s.commit_text("Words at the edge").unwrap();
        s.set_text_extent(id, 120.0 + 0.37 * more as f32, 23.0);
        s.select_layer(Some(id));
        let start = s.state();
        assert!(s.nudge(200, 0) && s.undo());
        assert_eq!(s.state(), start);
    }
}

/// Nor does a region forget the shape it had before the one that was chosen for it.
#[test]
fn what_leaves_everything_as_it_is_is_no_step() {
    let mut s = session();
    s.drag((1000.0, 100.0), (1280.0, 400.0));
    let drawn = s.state();
    s.set_aspect_preset(AspectPreset::Ratio1x1);
    let (there, steps) = (s.state(), s.history.steps());
    let nothing: [Step; 3] = [
        ("moving it further than there is room", |s| {
            s.nudge(10, 0);
        }),
        ("making it larger than there is room", |s| {
            s.resize_region(10, 0);
        }),
        ("a drag there and back", |s| {
            s.down((1100.0, 200.0));
            s.go((900.0, 300.0));
            s.up((1100.0, 200.0));
        }),
    ];
    for (name, act) in nothing {
        act(&mut s);
        assert_eq!(
            (s.state(), s.history.steps()),
            (there.clone(), steps),
            "{name}"
        );
    }
    s.set_aspect_preset(AspectPreset::Free);
    assert_eq!(s.state(), drawn);
}

#[test]
fn nothing_is_typed_without_a_region() {
    let mut s = with_region();
    s.select_tool(Tool::Text);
    s.click((200.0, 200.0));
    assert!(s.editing.is_some());
    assert!(s.undo());
    assert_eq!((s.crop, s.editing), (None, None));
    assert_eq!((s.commit_text("Lost"), s.layers.len()), (None, 0));
}

#[test]
fn undo_after_escape_brings_everything_back() {
    let mut s = annotated();
    s.apply_transform(TransformOp::RotateCw);
    s.set_resize_percent(150);
    let work = s.state();
    assert!(s.on_escape().is_none());
    assert_eq!((s.crop, s.layers.len(), s.region_count()), (None, 0, 0));
    assert!(s.transform.is_identity() && s.resize == ImageResize::Original);
    assert!(s.undo());
    assert_eq!(
        (s.state(), s.phase.clone()),
        (work.clone(), SelectionPhase::Selected)
    );
    // Its history is there as well.
    assert!(s.undo() && s.undo());
    assert!(s.transform.is_identity());
    s.redo_all();
    assert_eq!(s.crop, None);

    // A new region after it starts from nothing, and the old one is still two steps away.
    s.drag((700.0, 300.0), (900.0, 500.0));
    assert_eq!(s.layers.len(), 0);
    assert!(s.undo() && s.undo());
    assert_eq!(s.state(), work);
}

#[test]
fn undo_after_a_region_elsewhere_brings_the_last_one_back() {
    let mut s = annotated();
    let work = s.state();
    s.drag((700.0, 300.0), (900.0, 500.0));
    assert_ne!(s.state(), work);
    assert!(s.undo());
    assert_eq!(s.state(), work);
}

#[test]
fn what_is_put_away_leaves_a_session_like_a_new_one() {
    let mut s = annotated();
    s.apply_transform(TransformOp::RotateCcw);
    s.set_resize_custom(Some(300), Some(200));
    s.detected_qr = Some("https://example.com".into());
    s.select_tool(Tool::Text);
    s.click((300.0, 250.0));
    assert!(s.editing.is_some());
    let revisions = (s.transform_rev, s.annotations_rev);
    assert!(s.put_away());
    assert!(s.transform_rev > revisions.0 && s.annotations_rev > revisions.1);
    assert_eq!(
        (s.editing, s.selected, s.detected_qr.clone(), s.snap_level),
        (None, None, None, 0)
    );
    assert!(!s.put_away());

    s.select_tool(Tool::Select);
    s.drag((700.0, 300.0), (900.0, 500.0));
    let mut new = session();
    new.drag((700.0, 300.0), (900.0, 500.0));
    let (a, b) = (s.build_document(), new.build_document());
    assert_eq!(
        (a.crop, a.transform, a.resize, a.layers.len()),
        (b.crop, b.transform, b.resize, 0)
    );
    assert_eq!(s.crop, new.crop);
}

#[test]
fn a_moved_stroke_is_not_kept_twice() {
    let mut s = with_region();
    s.select_tool(Tool::Freehand);
    s.down((120.0, 120.0));
    for i in 0..3000 {
        let turn = i as f32 * 0.05;
        s.go((
            300.0 + turn.sin() * 100.0,
            250.0 + (turn * 1.3).cos() * 100.0,
        ));
    }
    s.up((300.0, 250.0));
    s.select_tool(Tool::Select);
    let on = s.layers[0].annotation.points().unwrap()[40];
    s.drag((on.x, on.y), (on.x + 30.0, on.y + 10.0));
    assert_eq!(s.selected, Some(1));
    for _ in 0..10 {
        s.nudge(1, 0);
    }
    assert_eq!(s.history.steps(), 4);
    let held: usize = s
        .history
        .done
        .iter()
        .flatten()
        .filter(|change| !matches!(change, Change::Place { .. }))
        .count();
    assert_eq!(held, 2, "only the region and the stroke itself");
}

#[test]
fn clearing_leaves_what_is_locked() {
    let mut s = annotated();
    s.toggle_layer_locked(2);
    s.select_layer(Some(1));
    assert!(s.clear_layers());
    assert_eq!((s.ids(), s.selected), (vec![2], None));
    assert!(!s.clear_layers());
    assert!(s.undo());
    assert_eq!(s.ids(), [1, 2, 3]);
}

#[test]
fn the_next_step_has_the_next_number() {
    let mut s = with_region();
    let numbers = |s: &SelectionSession| -> Vec<u32> {
        let number = |layer: &Layer| match layer.annotation {
            Annotation::Step { number, .. } => Some(number),
            _ => None,
        };
        s.layers.iter().filter_map(number).collect()
    };
    s.select_tool(Tool::Step);
    for x in [150.0, 200.0, 250.0] {
        s.click((x, 200.0));
    }
    assert_eq!(numbers(&s), [1, 2, 3]);
    // Undo and delete give the number back.
    s.undo();
    s.click((300.0, 200.0));
    assert_eq!(numbers(&s), [1, 2, 3]);
    s.select_layer(Some(s.layers[1].id));
    s.duplicate_selected_annotation();
    assert_eq!(numbers(&s), [1, 2, 3, 4]);
    s.delete_selected_annotation();
    assert_eq!(s.next_step_number(), 4);
    // Counted anew.
    s.reset_step_counter();
    assert_eq!(s.next_step_number(), 1);
    s.select_tool(Tool::Step);
    s.click((350.0, 200.0));
    s.click((400.0, 200.0));
    assert_eq!(numbers(&s), [1, 2, 3, 1, 2]);
    // Escape, and it all starts again, but what comes back is as it was.
    s.put_away();
    assert_eq!(s.next_step_number(), 1);
    s.undo();
    assert_eq!(
        (numbers(&s), s.next_step_number()),
        (vec![1, 2, 3, 1, 2], 3)
    );
}

#[test]
fn undo_keeps_what_is_looked_at_and_what_is_selected() {
    let mut s = annotated();
    s.select_layer(Some(1));
    s.nudge(1, 0);
    s.nudge(0, 1);
    s.undo();
    assert_eq!(s.selected, Some(1));
    s.duplicate_selected_annotation();
    assert_eq!(s.selected, Some(4));
    s.undo();
    assert_eq!(s.selected, None);
}
