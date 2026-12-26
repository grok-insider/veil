//! What is told to be finished while a person goes on.

use super::*;

/// The layers of the finished document.
fn finished(s: &SelectionSession) -> Vec<u64> {
    s.finished().layers.iter().map(|layer| layer.id).collect()
}

/// A box, a text and two spotlights in a region.
fn four_layers() -> SelectionSession {
    let mut s = with_region();
    s.draw(Tool::Rect, (150.0, 150.0), (200.0, 200.0));
    s.draw(Tool::Text, (150.0, 300.0), (150.0, 300.0));
    s.draw(Tool::Spotlight, (250.0, 150.0), (300.0, 200.0));
    s.draw(Tool::Spotlight, (350.0, 150.0), (400.0, 200.0));
    s
}

#[test]
fn a_layer_is_not_finished_while_it_is_dragged() {
    let mut s = four_layers();
    let before = s.finished_state();
    s.down((150.0, 175.0));
    assert_eq!(s.finished_state(), before);
    s.go((160.0, 185.0));
    let during = s.finished_state();
    assert_ne!(during, before);
    assert_eq!(finished(&s), [2, 3, 4]);
    s.go((170.0, 195.0));
    assert_eq!(s.finished_state(), during);
    s.up((170.0, 195.0));
    assert_eq!(finished(&s), [1, 2, 3, 4]);
    assert!(s.finished_state() != during && s.finished_state() != before);
}

#[test]
fn spotlights_are_finished_together() {
    let mut s = four_layers();
    s.down((275.0, 175.0));
    s.go((280.0, 175.0));
    assert_eq!(finished(&s), [1, 2]);
    s.cancel_drag();
    assert_eq!(finished(&s), [1, 2, 3, 4]);
    s.select_tool(Tool::Spotlight);
    s.down((200.0, 250.0));
    s.go((240.0, 280.0));
    assert_eq!(finished(&s), [1, 2]);
    s.up((240.0, 280.0));
    assert_eq!(finished(&s), [1, 2, 3, 4, 5]);
}

#[test]
fn a_text_is_not_finished_while_it_is_typed() {
    let mut s = four_layers();
    s.set_text_extent(2, 90.0, 20.0);
    assert!(s.try_begin_edit_text_at(Pt::new(155.0, 305.0)).is_some());
    assert_eq!(finished(&s), [1, 3, 4]);
    s.commit_text("Other words");
    assert_eq!(finished(&s), [1, 2, 3, 4]);
}

#[test]
fn what_the_eraser_has_touched_is_gone_at_once() {
    let mut s = four_layers();
    s.select_tool(Tool::Eraser);
    s.down((120.0, 175.0));
    assert_eq!(finished(&s), [1, 2, 3, 4]);
    s.go((160.0, 175.0));
    assert_eq!((finished(&s), s.layers.len()), (vec![2, 3, 4], 4));
    s.cancel_drag();
    assert_eq!(finished(&s), [1, 2, 3, 4]);
}

/// Whoever shows it draws it only once.
#[test]
fn nothing_is_finished_anew_while_something_else_happens() {
    let mut s = four_layers();
    s.set_text_extent(2, 90.0, 20.0);
    let (state, looks) = (s.finished_state(), format!("{:?}", s.finished().layers));
    s.on_pointer_move(Pt::new(300.0, 300.0));
    s.select_layer(Some(1));
    s.toggle_clean_frame();
    s.select_tool(Tool::Freehand);
    s.down((300.0, 300.0));
    s.go((320.0, 330.0));
    s.go((330.0, 310.0));
    assert_eq!(s.finished_state(), state);
    s.cancel_drag();
    // It is not the size of a text that makes it look different.
    s.set_text_extent(2, 95.0, 20.0);
    assert_eq!(format!("{:?}", s.finished().layers), looks);

    s.cycle_multi_layout();
    assert_ne!(s.finished_state(), state);
}
