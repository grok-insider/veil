//! Presses, drags and what comes in the middle of them.

use super::*;
use crate::geometry::AnnotationHandle;

/// A press that something can come in the middle of: the tool, where it goes down and where it goes.
type Drag = (&'static str, Tool, (f32, f32), (f32, f32));

const DRAGS: &[Drag] = &[
    ("a new region", Tool::Select, (700.0, 100.0), (900.0, 300.0)),
    ("the region", Tool::Select, (480.0, 120.0), (500.0, 160.0)),
    ("an edge", Tool::Select, (500.0, 250.0), (620.0, 260.0)),
    (
        "a corner over the other one",
        Tool::Select,
        (500.0, 400.0),
        (20.0, 10.0),
    ),
    (
        "an arrow moved",
        Tool::Select,
        (170.0, 154.0),
        (230.0, 200.0),
    ),
    (
        "a redaction resized",
        Tool::Select,
        (250.0, 280.0),
        (300.0, 330.0),
    ),
    ("a new arrow", Tool::Arrow, (300.0, 300.0), (400.0, 350.0)),
    ("a new shape", Tool::Rect, (300.0, 300.0), (400.0, 350.0)),
    ("a stroke", Tool::Freehand, (300.0, 300.0), (400.0, 350.0)),
    (
        "a marker",
        Tool::Highlighter,
        (300.0, 300.0),
        (400.0, 350.0),
    ),
    (
        "a new redaction",
        Tool::Redact,
        (300.0, 300.0),
        (400.0, 350.0),
    ),
    ("a new text", Tool::Text, (300.0, 300.0), (310.0, 305.0)),
    ("a new step", Tool::Step, (300.0, 300.0), (330.0, 305.0)),
    (
        "a spotlight",
        Tool::Spotlight,
        (300.0, 300.0),
        (400.0, 350.0),
    ),
    ("a heal", Tool::SmartErase, (300.0, 300.0), (400.0, 350.0)),
    ("the eraser", Tool::Eraser, (150.0, 150.0), (240.0, 260.0)),
    (
        "the eyedropper",
        Tool::Eyedropper,
        (300.0, 300.0),
        (310.0, 305.0),
    ),
    (
        "outside with a tool",
        Tool::Arrow,
        (800.0, 300.0),
        (900.0, 400.0),
    ),
];

/// An arrow, a redaction and a spotlight, of which the redaction is selected.
fn three_layers() -> SelectionSession {
    let mut s = with_region();
    s.draw(Tool::Arrow, (150.0, 150.0), (200.0, 160.0));
    s.draw(Tool::Redact, (210.0, 230.0), (250.0, 280.0));
    s.draw(Tool::Spotlight, (400.0, 150.0), (450.0, 180.0));
    s.select_layer(Some(2));
    s
}

fn begin(s: &mut SelectionSession, (_, tool, from, to): Drag) {
    if tool != Tool::Select {
        s.select_tool(tool);
    }
    s.down(from);
    s.go(((from.0 + to.0) * 0.5, (from.1 + to.1) * 0.5));
}

#[test]
fn a_drag_that_is_taken_away_changes_nothing() {
    for &drag in DRAGS {
        for region in [false, true] {
            for turned in [false, true] {
                let mut s = three_layers();
                if region {
                    s.shift_held = true;
                    s.drag((600.0, 500.0), (700.0, 600.0));
                    s.shift_held = false;
                    s.drag((490.0, 390.0), (490.0, 390.0));
                    s.select_layer(Some(2));
                } else if turned {
                    s.apply_transform(TransformOp::FlipH);
                }
                let (start, steps) = (s.state(), s.history.steps());
                let settled = s.phase.clone();
                begin(&mut s, drag);
                s.lose(drag.3);
                assert_eq!(
                    (s.state(), s.history.steps()),
                    (start.clone(), steps),
                    "{}",
                    drag.0
                );
                assert_eq!(
                    (s.phase.clone(), s.draft.clone()),
                    (settled.clone(), None),
                    "{}",
                    drag.0
                );
                // The next move is only a move.
                s.go((640.0, 360.0));
                s.up((640.0, 360.0));
                assert_eq!(s.state(), start, "{}", drag.0);
            }
        }
    }
}

type Act = (&'static str, fn(&mut SelectionSession));

/// What can come in the middle of a drag.
const MIDDLE: &[Act] = &[
    ("undo", |s| {
        s.undo();
    }),
    ("redo", |s| {
        s.redo();
    }),
    ("delete", |s| {
        s.delete_selected_annotation();
    }),
    ("delete another", |s| {
        s.delete_layer(1);
    }),
    ("clear", |s| {
        s.clear_layers();
    }),
    ("duplicate", |s| {
        s.duplicate_selected_annotation();
    }),
    ("backward", |s| {
        s.send_selected_backward();
    }),
    ("to the front", |s| {
        s.reorder_layer(1, 99);
    }),
    ("hide", |s| {
        s.toggle_layer_visible(2);
    }),
    ("lock", |s| {
        s.toggle_layer_locked(2);
    }),
    ("the wheel", |s| s.adjust_stroke_width(0.5)),
    ("arrow keys", |s| {
        s.nudge(3, 3);
        s.resize_region(3, 3);
    }),
    ("a colour", |s| s.set_color(PALETTE_6[4])),
    ("a slider", |s| {
        s.begin_options_edit();
        s.set_stroke_width(9.0);
        s.end_options_edit(true);
    }),
    ("strength", |s| s.adjust_redact_strength(4)),
    ("turn", |s| {
        s.apply_transform(TransformOp::RotateCw);
    }),
    ("full screen", |s| {
        s.select_fullscreen();
    }),
    ("the last region", |s| {
        s.select_physical_region(PhysicalRect::new(0, 0, 200, 200));
    }),
    ("another tool", |s| s.select_tool(Tool::Rect)),
    ("paste", |s| {
        let frame = CaptureFrame::new(4, 4, vec![9; 64]).unwrap();
        s.paste_image_layer(Arc::new(frame), None);
    }),
    ("aspect", |s| s.cycle_aspect_preset()),
    ("percent", |s| {
        s.set_resize_percent(50);
    }),
    ("another layer selected", |s| s.select_layer(Some(3))),
    ("escape", |s| {
        s.on_escape();
    }),
    ("put away", |s| {
        s.put_away();
    }),
    ("the button goes down again", |s| s.down((300.0, 380.0))),
    ("copy", |s| {
        s.confirm_copy();
    }),
    ("edit a text", |s| {
        s.try_begin_edit_text_at(Pt::new(300.0, 300.0));
    }),
    ("multi region", |s| s.toggle_multi_region()),
    ("space", |s| {
        s.hold(true);
    }),
];

#[test]
fn whatever_comes_in_the_middle_of_a_drag_harms_no_other_layer() {
    let mut layers = three_layers();
    layers.history = History::default();
    let (start, before) = (layers.state(), layers.layers.clone());
    for &drag in DRAGS {
        for (name, act) in MIDDLE {
            let what = format!("{} during {}", name, drag.0);
            let mut s = layers.clone();
            begin(&mut s, drag);
            act(&mut s);
            s.go(drag.3);
            s.up(drag.3);

            let mut ids = s.ids();
            ids.sort_unstable();
            ids.dedup();
            assert_eq!(ids.len(), s.layers.len(), "{what}: {:?}", s.ids());
            // The arrow and the spotlight are only changed by what is meant for them.
            for id in [1, 3] {
                let same = s.layer(id).map(|layer| &layer.annotation)
                    == before.iter().find(|l| l.id == id).map(|l| &l.annotation);
                let meant = drag.0 == "an arrow moved" && id == 1
                    || drag.0 == "the eraser"
                    || ["delete another", "clear", "put away", "turn", "escape"].contains(name);
                assert!(same || meant, "{what}: layer {id} changed");
            }
            assert!(
                s.draft.is_none()
                    && matches!(s.phase, SelectionPhase::Selected | SelectionPhase::Idle),
                "{what}"
            );
            assert_eq!(
                s.phase == SelectionPhase::Selected,
                s.crop.is_some(),
                "{what}"
            );
            let end = s.state();
            s.undo_all();
            assert_eq!(s.state(), start, "{what}: undo");
            s.redo_all();
            assert_eq!(s.state(), end, "{what}: redo");
        }
    }
}

#[test]
fn escape_gives_up_the_drag_and_nothing_else() {
    for &drag in DRAGS {
        if matches!(drag.1, Tool::Text | Tool::Eyedropper) || drag.0.starts_with("outside") {
            continue;
        }
        let mut s = three_layers();
        let start = s.state();
        begin(&mut s, drag);
        s.go(drag.3);
        assert!(s.on_escape().is_none());
        assert_eq!(
            (s.state(), s.phase.clone()),
            (start.clone(), SelectionPhase::Selected),
            "{}",
            drag.0
        );
        s.go((640.0, 700.0));
        s.up((640.0, 700.0));
        assert_eq!(s.state(), start, "{}", drag.0);
    }
}

#[test]
fn a_drag_that_is_given_up_leaves_the_same_layer_selected() {
    let mut s = three_layers();
    let start = s.selected;
    assert!(start.is_some());
    let other = s.layers.iter().find(|layer| Some(layer.id) != start);
    let other = s.layer_bounds(other.unwrap().id).unwrap().center();
    for (from, to) in [
        ((480.0, 380.0), (560.0, 420.0)),
        ((500.0, 400.0), (560.0, 420.0)),
        ((800.0, 500.0), (900.0, 600.0)),
        ((other.x, other.y), (other.x + 30.0, other.y + 30.0)),
    ] {
        s.down(from);
        s.go(to);
        assert!(s.cancel_drag(), "{from:?}");
        assert_eq!(s.selected, start, "{from:?}");
        s.down(from);
        s.lose(from);
        assert_eq!(s.selected, start, "{from:?} without moving");
    }
}

#[test]
fn delete_and_duplicate_mean_the_layer_that_is_dragged() {
    for (what, left) in [
        (
            SelectionSession::delete_selected_annotation as fn(&mut SelectionSession) -> bool,
            vec![2, 3],
        ),
        (
            SelectionSession::duplicate_selected_annotation,
            vec![1, 2, 3, 4],
        ),
    ] {
        let mut s = three_layers();
        s.select_layer(Some(3));
        let at = s.layer_bounds(1).unwrap().center();
        s.down((at.x, at.y));
        s.go((at.x + 30.0, at.y + 30.0));
        assert_eq!(s.selected, Some(1));
        let bounds = s.layer_bounds(3);
        assert!(what(&mut s));
        assert_eq!((s.ids(), s.layer_bounds(3)), (left, bounds));
    }
}

#[test]
fn escape_during_the_second_region_leaves_the_first_one() {
    let mut s = with_region();
    let start = s.state();
    s.toggle_multi_region();
    s.down((700.0, 100.0));
    s.go((800.0, 300.0));
    assert_eq!((s.region_count(), s.has_region()), (2, false));
    assert!(s.on_escape().is_none());
    assert_eq!((s.region_count(), s.state()), (1, start.clone()));
    s.go((900.0, 400.0));
    s.up((900.0, 400.0));
    assert_eq!((s.state(), s.has_region()), (start, true));
}

#[test]
fn escape_goes_from_the_text_to_the_overlay_step_by_step() {
    let mut s = three_layers();
    s.select_tool(Tool::Text);
    s.click((300.0, 300.0));
    assert!(s.editing.is_some());
    assert!(s.on_escape().is_none());
    assert_eq!((s.editing, s.tools.active), (None, Tool::Text));
    assert!(s.on_escape().is_none());
    assert_eq!(s.tools.active, Tool::Select);
    s.select_layer(Some(1));
    assert!(s.on_escape().is_none());
    assert_eq!((s.selected, s.crop.is_some()), (None, true));
    assert!(s.on_escape().is_none());
    assert_eq!((s.crop, s.phase.clone()), (None, SelectionPhase::Idle));
    assert!(matches!(s.on_escape(), Some(SessionAction::Cancel)));

    // A tool that is still in hand from the last capture does not keep the overlay open.
    let mut s = session();
    s.select_tool(Tool::Arrow);
    assert!(matches!(s.on_escape(), Some(SessionAction::Cancel)));
    // The eyedropper is put down first.
    s.select_tool(Tool::Eyedropper);
    assert!(s.on_escape().is_none());
    assert_eq!(s.tools.active, Tool::Arrow);

    let mut s = session_with(monitor(2560, 1440, 2.0), |config| {
        config.general.escape_always_cancels = true
    });
    s.select_fullscreen();
    s.select_tool(Tool::Arrow);
    assert!(matches!(s.on_escape(), Some(SessionAction::Cancel)));
}

#[test]
fn a_stray_click_beside_an_annotated_region_only_deselects() {
    let mut s = three_layers();
    s.set_windows(vec![window(RectF::new(600.0, 80.0, 400.0, 400.0))]);
    let start = s.state();
    assert!(s.click((700.0, 200.0)).is_none());
    assert_eq!((s.state(), s.selected), (start.clone(), None));
    // Nor is a jitter of the hand a region.
    s.down((700.0, 200.0));
    s.go((702.0, 201.0));
    s.up((702.0, 201.0));
    assert_eq!(s.state(), start);
    // Nor something flat.
    s.drag((700.0, 200.0), (800.0, 200.5));
    assert_eq!(s.state(), start);

    // With nothing drawn yet, a click chooses again, and that can be undone.
    let mut s = with_region();
    s.set_windows(vec![window(RectF::new(600.0, 80.0, 400.0, 400.0))]);
    let start = s.state();
    s.click((700.0, 200.0));
    assert_eq!(
        (s.crop, s.last_crop_from_snap),
        (Some(RectF::new(600.0, 80.0, 400.0, 400.0)), true)
    );
    assert!(s.undo());
    assert_eq!((s.state(), s.last_crop_from_snap), (start.clone(), false));
    s.click((1200.0, 700.0));
    assert_eq!(s.crop, None);
    assert!(s.undo());
    assert_eq!(s.state(), start);
}

/// More regions take nothing away.
#[test]
fn a_click_with_shift_adds_a_window_also_when_something_is_drawn() {
    let mut s = three_layers();
    s.set_windows(vec![window(RectF::new(600.0, 80.0, 400.0, 400.0))]);
    let start = s.state();
    s.shift_held = true;
    // There is no window here.
    s.click((1200.0, 700.0));
    assert_eq!(s.state(), start);
    s.click((700.0, 200.0));
    assert_eq!((s.region_count(), s.layers.len()), (2, 3));
    assert!(s.undo());
    assert_eq!(s.state(), start);
}

#[test]
fn a_click_takes_what_is_under_it() {
    let mut s = session();
    s.set_windows(vec![window(RectF::new(100.0, 80.0, 500.0, 400.0))]);
    s.on_pointer_move(Pt::new(200.0, 200.0));
    assert_eq!(s.hovered_window().unwrap().class, "ghostty");
    s.click((200.0, 200.0));
    assert_eq!(
        (s.crop, s.phase.clone()),
        (
            Some(RectF::new(100.0, 80.0, 500.0, 400.0)),
            SelectionPhase::Selected
        )
    );
    // Another click would take all of the screen, but not once it was moved.
    assert!(s.last_crop_from_snap);
    s.drag((300.0, 200.0), (310.0, 200.0));
    assert!(!s.last_crop_from_snap);

    let whole = RectF::new(0.0, 0.0, 1280.0, 720.0);
    let mut s = session();
    s.on_pointer_move(Pt::new(640.0, 360.0));
    let (rect, label) = s.hovered_snap().unwrap();
    assert_eq!((rect, label.as_str()), (whole, "Display DP-1"));
    s.click((640.0, 360.0));
    assert_eq!(s.crop, Some(whole));

    let mut s = session();
    s.set_windows(vec![window(whole)]);
    s.click((400.0, 300.0));
    assert_eq!(s.crop, Some(whole));

    // Not when that is turned off.
    let mut s = session();
    s.toggle_window_snap();
    s.click((400.0, 300.0));
    assert_eq!((s.crop, s.can_undo()), (None, false));
}

/// From the window to the panels in it and to the whole screen, and round again.
#[test]
fn the_wheel_goes_through_what_a_click_can_take() {
    let (width, height) = (1280, 720);
    let panel = RectF::new(300.0, 200.0, 240.0, 160.0);
    let pixels = (0..width * height).flat_map(|at| {
        let middle = Pt::new((at % width) as f32 + 0.5, (at / width) as f32 + 0.5);
        let shade = if panel.contains(middle) { 90 } else { 12 };
        [shade, shade, shade, 255]
    });
    let rgba: Vec<u8> = pixels.collect();
    let frame = Arc::new(CaptureFrame::new(width, height, rgba).unwrap());
    let above = |rect: RectF| {
        let on = monitor(width, height, 1.0);
        let mut s = SelectionSession::new(on, frame.clone(), &Config::default());
        s.set_windows(vec![window(rect)]);
        s.on_pointer_move(panel.center());
        s
    };
    let (whole, about) = (
        RectF::new(0.0, 0.0, 1280.0, 720.0),
        RectF::new(100.0, 100.0, 800.0, 500.0),
    );
    let mut s = above(about);
    for (steps, rect, label) in [
        (0, about, "ghostty · term · 1/2"),
        (1, panel, "Panel 240 × 160 · 2/3"),
        (1, whole, "Display DP-1 · 3/3"),
        (1, about, "ghostty · term · 1/2"),
        (-1, whole, "Display DP-1 · 3/3"),
        (-1, panel, "Panel 240 × 160 · 2/3"),
    ] {
        s.step_snap_level(steps);
        assert_eq!(s.hovered_snap(), Some((rect, label.into())));
    }
    s.click((420.0, 280.0));
    assert_eq!(s.crop, Some(panel));
    // All of the screen is there once, also when a window is as large.
    for (rect, label) in [
        (whole, "ghostty · term"),
        (RectF { h: 600.0, ..whole }, "ghostty · term · 1/2"),
        (RectF { w: 900.0, ..whole }, "ghostty · term · 1/2"),
    ] {
        assert_eq!(above(rect).hovered_snap(), Some((rect, label.into())));
    }
}

#[test]
fn at_the_border_of_two_windows_it_is_the_one_under_the_pointer() {
    let window = |name: &str, x: f32| WindowCandidate {
        address: name.into(),
        class: name.into(),
        title: String::new(),
        rect: RectF::new(x, 0.0, 640.0, 720.0),
    };
    for level in 0..2 {
        let mut s = session();
        s.set_windows(vec![window("left", 0.0), window("right", 640.0)]);
        let steps = (0..60)
            .chain((0..60).rev())
            .map(|step| 632.6 + step as f32 * 0.25);
        for x in steps {
            s.on_pointer_move(Pt::new(x, 300.0));
            let name = if x < 640.0 { "left" } else { "right" };
            assert_eq!(s.hovered_window().unwrap().class, name, "at {x}");
            if s.snap_level == 0 {
                assert!(s.hovered_snap().unwrap().1.starts_with(name), "at {x}");
            }
            s.snap_level = level;
        }
        s.snap_level = 0;
        s.click((640.5, 300.0));
        assert_eq!(s.crop, Some(RectF::new(640.0, 0.0, 640.0, 720.0)));
    }
}

#[test]
fn a_press_on_a_handle_without_a_drag_changes_nothing() {
    let mut s = three_layers();
    s.draw(Tool::Text, (300.0, 200.0), (300.0, 200.0));
    s.draw(Tool::Step, (300.0, 350.0), (300.0, 350.0));
    s.draw(Tool::Freehand, (420.0, 300.0), (470.0, 340.0));
    for id in s.ids() {
        s.select_layer(Some(id));
        let layer = s.layer(id).unwrap().clone();
        for (handle, at) in crate::geometry::annotation_handles(&layer.annotation, s.tool_scale()) {
            for (dx, dy) in [
                (0.0, 0.0),
                (6.0, 5.0),
                (-8.0, 0.0),
                (0.0, 8.5),
                (-6.0, -6.0),
            ] {
                let (start, steps) = (s.state(), s.history.steps());
                let from = (at.x + dx, at.y + dy);
                s.down(from);
                s.go((from.0 + 0.6, from.1 - 0.6));
                s.up((from.0 + 0.6, from.1 - 0.6));
                assert_eq!(
                    (s.state(), s.history.steps()),
                    (start, steps),
                    "{handle:?} of {id}"
                );
                s.select_layer(Some(id));
            }
        }
    }
}

#[test]
fn a_handle_follows_the_pointer_from_where_it_was_taken() {
    let mut s = three_layers();
    let rect = rect_of(&s.layer(2).unwrap().annotation);
    // 5 points beside the corner.
    let from = (rect.right() + 3.0, rect.bottom() + 4.0);
    s.down(from);
    s.go((from.0 + 20.0, from.1 + 30.0));
    assert_eq!(
        s.phase,
        SelectionPhase::ResizingAnnotation {
            id: 2,
            handle: AnnotationHandle::Box(Handle::SouthEast)
        }
    );
    s.up((from.0 + 20.0, from.1 + 30.0));
    assert_eq!(
        rect_of(&s.layer(2).unwrap().annotation),
        RectF::new(rect.x, rect.y, rect.w + 20.0, rect.h + 30.0)
    );
}

#[test]
fn what_is_outside_the_region_is_not_there() {
    let mut s = three_layers();
    // The redaction is outside now.
    s.select_physical_region(PhysicalRect::new(560, 200, 440, 600));
    s.select_layer(None);
    s.on_pointer_move(Pt::new(230.0, 250.0));
    assert_eq!(s.hovered(), Some(Target::Screen));
    let layers = s.layers.clone();
    s.select_tool(Tool::Eraser);
    s.on_pointer_move(Pt::new(230.0, 250.0));
    assert_eq!(s.hovered(), Some(Target::Canvas));
    s.drag((215.0, 235.0), (240.0, 270.0));
    assert_eq!(s.layers, layers);
    s.select_tool(Tool::Select);
    // The handles of a selected one can still be reached.
    s.select_layer(Some(2));
    s.on_pointer_move(Pt::new(250.0, 280.0));
    assert!(matches!(s.hovered(), Some(Target::LayerHandle(2, _))));
    s.select_layer(None);
    s.drag((230.0, 250.0), (100.0, 100.0));
    assert_eq!(s.crop, Some(RectF::new(100.0, 100.0, 130.0, 150.0)));
}

#[test]
fn the_pointer_means_ink_before_what_is_around_it() {
    let mut s = with_region();
    let arrow = s.draw(Tool::Arrow, (200.0, 200.0), (300.0, 260.0));
    let spot = s.draw(Tool::Spotlight, (150.0, 150.0), (400.0, 350.0));
    s.set_redact_inverse(true);
    let kept = s.draw(Tool::Redact, (140.0, 140.0), (410.0, 360.0));
    let over = |s: &mut SelectionSession, x: f32, y: f32| {
        s.on_pointer_move(Pt::new(x, y));
        s.hovered().unwrap()
    };
    assert_eq!(over(&mut s, 250.0, 230.0), Target::Layer(arrow));
    // Their middle is there to move them, the topmost first.
    assert_eq!(over(&mut s, 350.0, 200.0), Target::Layer(kept));
    s.delete_layer(kept);
    assert_eq!(over(&mut s, 350.0, 200.0), Target::Layer(spot));

    // The eraser takes a spotlight by its edge, and only what is under it by the way.
    s.select_tool(Tool::Eraser);
    assert_eq!(over(&mut s, 250.0, 230.0), Target::Layer(arrow));
    assert_eq!(over(&mut s, 350.0, 200.0), Target::Canvas);
    s.drag((180.0, 300.0), (350.0, 180.0));
    assert_eq!(s.ids(), [spot]);
    s.undo();
    s.click((151.0, 250.0));
    assert_eq!(s.ids(), [arrow]);
}

#[test]
fn a_swipe_of_the_eraser_takes_every_layer_on_its_way_at_once() {
    let mut s = with_region();
    let ids: Vec<u64> = (0..5)
        .map(|i| {
            s.draw(
                Tool::Redact,
                (120.0 + 70.0 * i as f32, 200.0),
                (150.0 + 70.0 * i as f32, 230.0),
            )
        })
        .collect();
    // Two at the same place, and a locked one.
    let same = s.draw(Tool::Rect, (190.0, 200.0), (220.0, 230.0));
    s.toggle_layer_locked(ids[4]);
    let start = s.state();
    s.select_tool(Tool::Eraser);
    s.down((110.0, 215.0));
    // One long move, as when the machine is busy.
    s.go((480.0, 216.0));
    let SelectionPhase::Erasing { pending, .. } = &s.phase else {
        panic!("{:?}", s.phase);
    };
    assert_eq!(pending.len(), 5);
    assert_eq!(
        s.layers.len(),
        6,
        "nothing is gone before the button is let go"
    );
    s.up((480.0, 216.0));
    assert_eq!(s.ids(), [ids[4]]);
    assert!(s.undo());
    assert_eq!(s.state(), start);
    assert!(s.layer(same).is_some());
}

#[test]
fn shift_in_the_middle_of_a_stroke_draws_a_straight_end() {
    for tool in [Tool::Freehand, Tool::Highlighter] {
        let mut s = with_region();
        s.select_tool(tool);
        s.down((110.0, 200.0));
        for i in 0..200 {
            let x = i as f32;
            s.go((110.0 + x, 200.0 + (x * 0.3).sin() * 20.0));
        }
        let drawn = s.draft.as_ref().unwrap().points().unwrap().len();
        s.shift_held = true;
        s.go((400.0, 230.0));
        let points = s.draft.as_ref().unwrap().points().unwrap();
        assert!(points.len() >= drawn, "{} of {drawn}", points.len());
        let [.., from, to] = points.as_slice() else {
            panic!()
        };
        assert!(
            (from.y - to.y).abs() < 0.01 && to.x > 380.0,
            "{from:?} {to:?}"
        );
        s.shift_held = false;
        s.go((420.0, 300.0));
        assert!(s.draft.as_ref().unwrap().points().unwrap().len() > drawn);
        s.up((420.0, 300.0));
        let bounds = s.layer_bounds(1).unwrap();
        assert!(
            bounds.x < 111.0 && bounds.right() > 419.0 && bounds.bottom() > 299.0,
            "{bounds:?}"
        );
    }
}

#[test]
fn a_straight_end_stays_straight_when_shift_is_let_go_before_the_button() {
    for tool in [Tool::Freehand, Tool::Highlighter] {
        let mut s = with_region();
        let points = |s: &SelectionSession| s.draft.as_ref().unwrap().points().unwrap().to_vec();
        s.select_tool(tool);
        s.down((110.0, 200.0));
        s.go((150.0, 220.0));
        s.go((200.0, 210.0));
        assert!(s.hold_modifiers(true, false));
        s.go((400.0, 214.0));
        let straight = points(&s);
        assert!(s.hold_modifiers(false, false));
        assert_eq!(points(&s), straight);
        s.go((401.0, 216.0));
        s.up((402.0, 215.0));
        let Some([.., from, to]) = s.layers[0].annotation.points().map(Vec::as_slice) else {
            panic!("no line");
        };
        assert!(
            (from.y - to.y).abs() < 0.05 && to.x > 390.0,
            "{from:?} {to:?}"
        );
    }
}

#[test]
fn shift_counts_at_once_and_not_with_the_next_move() {
    let plain = RectF::new(120.0, 120.0, 300.0, 100.0);
    let mut s = with_region();
    s.select_tool(Tool::Rect);
    s.down((120.0, 120.0));
    s.go((420.0, 220.0));
    let made = |s: &SelectionSession| rect_of(s.draft.as_ref().unwrap());
    assert_eq!(made(&s), plain);
    assert!(s.hold_modifiers(true, false));
    let square = made(&s);
    assert!((square.w - square.h).abs() < 0.01 && square != plain);
    assert!(!s.hold_modifiers(true, false), "it is held already");
    assert!(s.hold_modifiers(false, false));
    assert_eq!(made(&s), plain);
    s.up((420.0, 220.0));
    assert_eq!(rect_of(&s.layers[0].annotation), plain);

    // The same while a layer is made larger.
    s.select_tool(Tool::Select);
    s.select_layer(Some(1));
    s.down((420.0, 220.0));
    s.go((440.0, 320.0));
    let free = rect_of(&s.layers[0].annotation);
    assert!(s.hold_modifiers(true, false));
    let kept = rect_of(&s.layers[0].annotation);
    assert!((kept.w / kept.h - 3.0).abs() < 0.05 && kept != free);
    assert!(s.hold_modifiers(false, false));
    assert_eq!(rect_of(&s.layers[0].annotation), free);
    s.up((440.0, 320.0));

    // Nothing to see of it when nothing is being made.
    assert!(!s.hold_modifiers(true, false) && !s.hold_modifiers(false, false));
}

#[test]
fn shapes_drawn_with_shift_stay_in_the_region() {
    let crop = RectF::new(100.0, 100.0, 400.0, 300.0);
    for from in [
        (120.0, 120.0),
        (480.0, 120.0),
        (120.0, 380.0),
        (480.0, 380.0),
        (300.0, 250.0),
    ] {
        for to in [
            (0.0, 0.0),
            (1280.0, 0.0),
            (0.0, 720.0),
            (1280.0, 720.0),
            (1280.0, 250.0),
        ] {
            let mut s = with_region();
            s.shift_held = true;
            s.select_tool(Tool::Rect);
            s.drag(from, to);
            let rect = rect_of(&s.layers[0].annotation);
            assert!(
                crop.grown(0.01).contains_rect(rect) && (rect.w - rect.h).abs() < 0.02,
                "{rect:?}"
            );
            s.select_tool(Tool::Arrow);
            s.drag(from, to);
            let Some(Layer {
                annotation: Annotation::Arrow { from, to, .. },
                ..
            }) = s.layers.last()
            else {
                panic!("no arrow");
            };
            assert!(crop.grown(0.01).contains(*to), "{to:?}");
            let (dx, dy) = ((to.x - from.x).abs(), (to.y - from.y).abs());
            assert!(dx.min(dy) < 0.02 || (dx - dy).abs() < 0.02, "{dx} {dy}");
        }
    }
}

#[test]
fn space_moves_what_is_being_dragged_out() {
    let mut s = session();
    s.down((200.0, 200.0));
    s.go((400.0, 300.0));
    assert!(s.hold(true));
    s.go((450.0, 340.0));
    assert_eq!(s.crop, Some(RectF::new(250.0, 240.0, 200.0, 100.0)));
    // Against the edge of the screen it stops, and comes back at once.
    s.go((1279.0, 340.0));
    s.go((1280.0, 340.0));
    assert_eq!(s.crop, Some(RectF::new(1080.0, 240.0, 200.0, 100.0)));
    s.go((1270.0, 340.0));
    assert_eq!(s.crop, Some(RectF::new(1070.0, 240.0, 200.0, 100.0)));
    s.go((470.0, 340.0));
    assert_eq!(s.crop, Some(RectF::new(270.0, 240.0, 200.0, 100.0)));
    assert!(s.hold(false));
    // And from there it is dragged on, with the other corner where it is now.
    s.go((500.0, 400.0));
    assert_eq!(s.crop, Some(RectF::new(270.0, 240.0, 230.0, 160.0)));
    s.up((500.0, 400.0));
    assert_eq!(s.crop, Some(RectF::new(270.0, 240.0, 230.0, 160.0)));
    assert!(s.undo());
    assert_eq!(s.crop, None);

    // Before the drag has gone anywhere it only moves where that begins.
    s.down((200.0, 200.0));
    s.hold(true);
    s.go((300.0, 260.0));
    assert!(!s.has_region() && s.crop.is_none());
    s.hold(false);
    s.go((350.0, 300.0));
    assert_eq!(s.crop, Some(RectF::new(300.0, 260.0, 50.0, 40.0)));
    s.up((350.0, 300.0));

    // Shapes stay in the region.
    s.select_fullscreen();
    s.drag((0.0, 0.0), (100.0, 100.0));
    s.select_tool(Tool::Rect);
    s.down((120.0, 120.0));
    s.go((160.0, 150.0));
    s.hold(true);
    s.go((20.0, 20.0));
    let crop = s.crop.unwrap();
    let rect = rect_of(s.draft.as_ref().unwrap());
    assert_eq!(
        (rect.x, rect.y, rect.w, rect.h),
        (crop.x, crop.y, 40.0, 30.0)
    );
    s.up((20.0, 20.0));
    assert_eq!(s.layers.len(), 1);

    // Otherwise the space bar is free for something else.
    assert!(!s.hold(true));
    s.down((130.0, 140.0));
    s.go((170.0, 160.0));
    s.up((170.0, 160.0));
    assert_eq!(
        rect_of(&s.layers[1].annotation),
        RectF::new(130.0, 140.0, 40.0, 20.0)
    );
}

#[test]
fn a_new_region_can_be_copied_as_soon_as_it_is_let_go() {
    let with = |then: OnRelease| {
        session_with(monitor(2560, 1440, 2.0), |config| {
            config.capture.on_release = then
        })
    };
    let copied = |action: Option<SessionAction>| matches!(action, Some(SessionAction::CopyPng(_)));

    let mut s = with(OnRelease::Copy);
    let Some(SessionAction::CopyPng(doc)) = s.drag((100.0, 100.0), (300.0, 200.0)) else {
        panic!("not copied");
    };
    assert_eq!(doc.crop, PhysicalRect::new(200, 200, 400, 200));
    assert!(matches!(
        with(OnRelease::Save).drag((100.0, 100.0), (300.0, 200.0)),
        Some(SessionAction::SavePng(_))
    ));
    assert!(
        with(OnRelease::Edit)
            .drag((100.0, 100.0), (300.0, 200.0))
            .is_none()
    );
    // A click that takes the screen is a region as well.
    assert!(copied(with(OnRelease::Copy).click((300.0, 300.0))));

    // Nothing that is not a new region.
    assert!(s.drag((150.0, 150.0), (200.0, 180.0)).is_none(), "moved");
    assert!(
        s.drag((500.0, 500.0), (501.0, 501.0)).is_none(),
        "too small"
    );
    let mut s = with(OnRelease::Copy);
    s.down((100.0, 100.0));
    s.go((300.0, 300.0));
    s.lose((300.0, 300.0));
    assert_eq!(s.crop, None);
    // Nor when it is the beginning of something else.
    for prepare in [
        (|s| s.shift_held = true) as fn(&mut SelectionSession),
        |s| s.alt_held = true,
        |s| s.toggle_multi_region(),
    ] {
        let mut s = with(OnRelease::Copy);
        prepare(&mut s);
        assert!(s.drag((100.0, 100.0), (300.0, 300.0)).is_none());
        assert!(s.has_region());
    }
    let mut s = with(OnRelease::Copy);
    s.open_with(PhysicalRect::new(200, 200, 800, 600));
    s.draw(Tool::Arrow, (150.0, 150.0), (200.0, 200.0));
    assert!(
        s.drag((700.0, 300.0), (900.0, 400.0)).is_none(),
        "with a layer"
    );
    assert!(copied(
        with(OnRelease::Copy).drag((700.0, 300.0), (900.0, 400.0))
    ));
}

#[test]
fn the_next_press_ends_a_drag_whose_end_was_never_heard_of() {
    let mut s = with_region();
    s.select_tool(Tool::Rect);
    s.down((150.0, 150.0));
    s.go((200.0, 200.0));
    s.down((300.0, 300.0));
    s.go((340.0, 330.0));
    s.up((340.0, 330.0));
    let rects: Vec<RectF> = s
        .layers
        .iter()
        .map(|layer| rect_of(&layer.annotation))
        .collect();
    assert_eq!(
        rects,
        [
            RectF::new(150.0, 150.0, 50.0, 50.0),
            RectF::new(300.0, 300.0, 40.0, 30.0)
        ]
    );
}

#[test]
fn a_layer_cannot_be_lost_off_the_picture() {
    let mut s = three_layers();
    for id in [1, 2] {
        for (dx, dy) in [(-9000, 0), (0, -9000), (9000, 9000), (-9000, 9000)] {
            s.select_layer(Some(id));
            s.nudge(dx, dy);
            let seen = s
                .layer_bounds(id)
                .unwrap()
                .intersection(RectF::new(0.0, 0.0, 1280.0, 720.0));
            assert!(seen.w >= 7.0 && seen.h >= 7.0, "{seen:?}");
        }
    }
}

#[test]
fn another_region_is_taken_by_pressing_on_it() {
    let mut s = with_region();
    s.toggle_multi_region();
    s.drag((700.0, 100.0), (900.0, 300.0));
    s.toggle_multi_region();
    let (first, second) = (
        RectF::new(100.0, 100.0, 400.0, 300.0),
        RectF::new(700.0, 100.0, 200.0, 200.0),
    );
    assert_eq!((s.extra_crops.clone(), s.crop), (vec![first], Some(second)));
    s.on_pointer_move(Pt::new(300.0, 200.0));
    assert_eq!(s.hovered(), Some(Target::OtherRegion(0)));
    s.click((300.0, 200.0));
    assert_eq!((s.extra_crops.clone(), s.crop), (vec![second], Some(first)));
    s.drag((800.0, 200.0), (810.0, 220.0));
    assert_eq!(
        (s.extra_crops.clone(), s.crop),
        (vec![first], Some(RectF::new(710.0, 120.0, 200.0, 200.0)))
    );
    assert!(s.undo() && s.undo());
    assert_eq!((s.extra_crops.clone(), s.crop), (vec![first], Some(second)));
    // Delete takes the active one away.
    assert!(s.delete_selected_annotation());
    assert_eq!((s.region_count(), s.crop), (1, Some(first)));
    assert!(!s.delete_selected_annotation());
    assert!(s.undo());
    assert_eq!(s.region_count(), 2);
}

#[test]
fn a_drag_makes_a_new_region_in_one_that_is_all_of_the_picture() {
    for screen in [
        monitor(2560, 1440, 2.0),
        opened(4000, 3000, monitor(2560, 1440, 2.0)),
    ] {
        let mut s = session_on(screen);
        s.set_windows(vec![window(RectF::new(600.0, 300.0, 300.0, 200.0))]);
        s.open_with(s.whole());
        let all = s.crop;
        s.on_pointer_move(Pt::new(640.0, 360.0));
        assert_eq!(s.hovered(), Some(Target::Screen));
        // It cannot be moved, and a click does not mean the window that is below it.
        s.click((640.0, 360.0));
        assert_eq!((s.crop, s.can_undo()), (all, false));

        let id = s.draw(Tool::Redact, (520.0, 320.0), (560.0, 350.0));
        s.drag((500.0, 300.0), (700.0, 450.0));
        let crop = s.crop.unwrap();
        assert!(crop.x > 499.0 && crop.right() < 701.0, "{crop:?}");
        assert_eq!((s.ids(), s.selected), (vec![id], None));
        s.undo();
        assert_eq!((s.crop, s.ids()), (all, vec![id]));
    }
}

/// An edge is pressed a little beside of where it is, and still gets to the edge of the screen.
#[test]
fn an_edge_gets_as_far_as_the_pointer() {
    let right = RectF::new(100.0, 100.0, 1180.0, 300.0);
    for (from, to, region) in [
        ((506.0, 250.0), (1279.9, 250.0), right),
        ((496.0, 250.0), (1279.9, 250.0), right),
        (
            (94.0, 250.0),
            (0.0, 250.0),
            RectF::new(0.0, 100.0, 500.0, 300.0),
        ),
        (
            (505.0, 405.0),
            (1279.9, 719.9),
            RectF::new(100.0, 100.0, 1180.0, 620.0),
        ),
        (
            (506.0, 250.0),
            (606.0, 250.0),
            RectF::new(100.0, 100.0, 500.0, 300.0),
        ),
    ] {
        let mut s = with_region();
        s.drag(from, to);
        assert_eq!(s.crop, Some(region), "{from:?} to {to:?}");
    }
}

#[test]
fn a_region_can_go_to_the_last_pixel_whatever_the_scale() {
    for (scale, width) in [(1.0, 2560), (1.5, 1706), (1.5, 1707), (2.0, 1280)] {
        let mut on = monitor(2560, 1440, scale);
        on.logical.width = width;
        let (w, h) = on.logical_size();
        let mut s = session_on(on);
        s.drag((100.0, 100.0), (w - 0.01, h - 0.01));
        let region = s.physical_crop().unwrap();
        let end = (region.x + region.width, region.y + region.height);
        assert_eq!(end, (2560, 1440), "{scale} {width}");
    }
}
