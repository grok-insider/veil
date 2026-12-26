//! The panels, the drawers of the toolbar and the fields in them: what they are for, and who gets
//! the keys.

use veil_core::{AspectPreset, ExportScale, PALETTE_6, RedactMode, ToolChoices};

use super::controls::{crowded, element, screen, select};
use super::*;
use crate::theme;

const REGION: RectF = RectF {
    x: 100.0,
    y: 100.0,
    w: 600.0,
    h: 400.0,
};

/// High enough for every card to be beside the region.
fn chosen(change: impl FnOnce(&mut OverlayState)) -> Runtime<OverlayState> {
    let mut rt = screen(1280, 1000, |state| {
        crowded(state);
        change(state);
    });
    select(&mut rt, REGION);
    rt
}

/// The same, and what was copied without closing it.
fn copying() -> (Runtime<OverlayState>, Arc<Mutex<Vec<String>>>) {
    let copied: Arc<Mutex<Vec<String>>> = Arc::default();
    let to = copied.clone();
    let rt = chosen(|state| {
        state.on_copy_text_keep_open = Some(Arc::new(move |text| to.lock().unwrap().push(text)));
    });
    (rt, copied)
}

fn lit(rt: &Runtime<OverlayState>, key: &str) -> bool {
    element(rt, key).border_color == Some(theme::palette(true).stormlight)
}

fn type_in(rt: &mut Runtime<OverlayState>, text: &str) {
    for letter in text.chars() {
        press(rt, &letter.to_string());
    }
}

/// Puts `text` in place of what is in a field.
fn fill(rt: &mut Runtime<OverlayState>, field: &str, text: &str) {
    click(rt, field);
    command(rt, 'a');
    type_in(rt, text);
}

fn escape(rt: &mut Runtime<OverlayState>) {
    held(rt, Key::Escape, Mods::NONE);
}

/// How large the picture will be that was copied last.
fn copied_size(rt: &Runtime<OverlayState>) -> (u32, u32) {
    let Some(SessionAction::CopyPng(doc)) = &rt.state.last_action else {
        panic!("{:?}", rt.state.last_action);
    };
    let PhysicalRect { width, height, .. } = doc.crop;
    doc.resize
        .resolve_dimensions(width, height, doc.export_scale, doc.source_scale)
}

#[test]
fn a_selected_layer_shows_what_can_be_chosen_for_it() {
    let mut rt = chosen(|_| {});
    press(&mut rt, "1");
    drag(&mut rt, (200.0, 200.0), (400.0, 300.0));
    press(&mut rt, "v");
    assert!(rt.find("drawer-tool-options").is_none());
    drag(&mut rt, (300.0, 250.0), (300.0, 250.0));
    click(&mut rt, "opt-arrow-double");
    assert!(matches!(
        session(&rt).layers[0].annotation,
        Annotation::Arrow {
            double_headed: true,
            ..
        }
    ));
    escape(&mut rt);
    assert!(rt.find("drawer-tool-options").is_none());
}

#[test]
fn a_tool_of_the_last_capture_shows_what_can_be_chosen_right_away() {
    let rt = chosen(|state| {
        let choices = ToolChoices {
            active: Tool::Redact,
            redact_mode: RedactMode::Blur,
            ..ToolChoices::default()
        };
        state.session.as_mut().unwrap().use_tools(choices);
    });
    assert!(lit(&rt, "opt-redact-Blur") && !lit(&rt, "opt-redact-Pix"));
}

#[test]
fn escape_closes_a_card_before_it_gives_up_a_text() {
    let mut rt = chosen(|_| {});
    press(&mut rt, "6");
    drag(&mut rt, (200.0, 200.0), (200.0, 200.0));
    type_in(&mut rt, "ab");
    click(&mut rt, "color-custom");
    held(&mut rt, Key::Function(1), Mods::NONE);
    for open in ["keys-card", "color-picker-popover"] {
        assert!(rt.find(open).is_some());
        escape(&mut rt);
        assert!(rt.find(open).is_none());
    }
    type_in(&mut rt, "c");
    assert_eq!(rt.state.text_edit.text, "abc");
    assert!(session(&rt).editing.is_some());
    escape(&mut rt);
    assert!(session(&rt).editing.is_none() && session(&rt).layers.is_empty());
    assert_eq!(session(&rt).tools.active, Tool::Text);
}

#[test]
fn escape_in_the_field_of_a_size_only_leaves_that() {
    let mut rt = chosen(|_| {});
    press(&mut rt, "6");
    drag(&mut rt, (200.0, 200.0), (200.0, 200.0));
    type_in(&mut rt, "ab");
    click(&mut rt, "btn-transform");
    fill(&mut rt, "xform-w-input", "80");
    escape(&mut rt);
    assert!(rt.find("drawer-transform").is_some());
    assert_eq!(rt.state.resize_w_edit.text, "600");
    type_in(&mut rt, "c");
    assert_eq!(rt.state.text_edit.text, "abc");
    // What was given up is not taken later either.
    held(&mut rt, Key::Enter, Mods::NONE);
    assert_eq!(session(&rt).output_pixel_dims(), (600, 400));
}

#[test]
fn a_size_that_is_being_typed_is_left_alone_by_what_comes_in() {
    let mut rt = chosen(|_| {});
    click(&mut rt, "btn-transform");
    fill(&mut rt, "xform-w-input", "30");
    let image = Arc::new(CaptureFrame::blank(20, 20));
    rt.update(|state, _| state.receive_paste(&Stop::default(), vec![Ok(image)]));
    rt.frame(0.0);
    type_in(&mut rt, "0");
    assert_eq!(rt.state.resize_w_edit.text, "300");
    assert_eq!(session(&rt).tools.active, Tool::Select);
    held(&mut rt, Key::Enter, Mods::NONE);
    assert_eq!(session(&rt).output_pixel_dims(), (300, 200));
    assert_eq!(session(&rt).layers.len(), 1);
}

#[test]
fn a_link_does_not_lose_the_text_that_is_being_typed() {
    let mut rt = chosen(|state| {
        state.ditox_installed = false;
        state.on_open_url = Some(Arc::new(|_| {}));
    });
    press(&mut rt, "6");
    drag(&mut rt, (200.0, 200.0), (200.0, 200.0));
    type_in(&mut rt, "ab");
    rt.update(|state, _| state.open_external_url("https://example.com"));
    assert!(rt.state.last_action.is_none(), "the capture stays");
    let text = &session(&rt).layers[0].annotation;
    assert!(matches!(text, Annotation::Text { text, .. } if text == "ab"));
}

#[test]
fn the_keyboard_goes_back_to_the_text_from_a_field() {
    let mut rt = chosen(|_| {});
    press(&mut rt, "6");
    drag(&mut rt, (200.0, 200.0), (200.0, 200.0));
    type_in(&mut rt, "a");
    click(&mut rt, "color-custom");
    fill(&mut rt, "picker-hex-input", "83f");
    assert_eq!(rt.state.text_edit.text, "a");
    held(&mut rt, Key::Enter, Mods::NONE);
    assert_eq!(session(&rt).tools.color.to_hex(), "#8833FF");
    type_in(&mut rt, "b");
    click(&mut rt, "btn-transform");
    fill(&mut rt, "xform-w-input", "800");
    click(&mut rt, "xform-apply-size");
    type_in(&mut rt, "c");
    assert_eq!(rt.state.text_edit.text, "abc");
    assert_eq!(session(&rt).output_pixel_dims(), (800, 533));
    held(&mut rt, Key::Enter, Mods::NONE);
    let text = &session(&rt).layers[0].annotation;
    assert!(matches!(text, Annotation::Text { text, .. } if text == "abc"));
}

#[test]
fn tab_changes_the_look_of_a_text_and_leaves_the_keyboard_there() {
    let mut rt = chosen(|_| {});
    command(&mut rt, 'o');
    rt.update(|state, _| state.receive_ocr_result(&Stop::default(), Ok(reading("read"))));
    press(&mut rt, "6");
    drag(&mut rt, (200.0, 200.0), (200.0, 200.0));
    type_in(&mut rt, "a");
    let look = session(&rt).tools.text_bg;
    held(&mut rt, Key::Tab, Mods::NONE);
    assert_ne!(session(&rt).tools.text_bg, look);
    type_in(&mut rt, "b");
    assert_eq!(rt.state.text_edit.text, "ab");
    assert_eq!(rt.state.ocr_text_edit.text, "read");
}

/// After Enter the keys are for the capture again.
#[test]
fn a_size_that_was_confirmed_is_not_typed_into_any_more() {
    let mut rt = chosen(|_| {});
    click(&mut rt, "btn-transform");
    fill(&mut rt, "xform-w-input", "800");
    held(&mut rt, Key::Enter, Mods::NONE);
    press(&mut rt, "2");
    assert_eq!(session(&rt).tools.active, Tool::Rect);
    drag(&mut rt, (200.0, 200.0), (300.0, 300.0));
    assert_eq!(session(&rt).output_pixel_dims(), (800, 533));
    held(&mut rt, Key::Enter, Mods::NONE);
    assert_eq!(copied_size(&rt), (800, 533));
}

#[test]
fn ctrl_c_copies_the_picture_from_a_field_with_nothing_marked() {
    let mut rt = chosen(|_| {});
    click(&mut rt, "btn-transform");
    fill(&mut rt, "xform-w-input", "300");
    command(&mut rt, 'c');
    assert_eq!(copied_size(&rt), (300, 200));

    // What is marked is copied by the field itself.
    let mut rt = chosen(|_| {});
    click(&mut rt, "color-custom");
    click(&mut rt, "picker-hex-input");
    command(&mut rt, 'a');
    command(&mut rt, 'c');
    assert!(rt.state.last_action.is_none());
    held(&mut rt, Key::Right, Mods::NONE);
    command(&mut rt, 'c');
    assert_eq!(copied_size(&rt), (600, 400));
}

#[test]
fn a_text_that_was_read_is_copied_only_while_it_is_there() {
    let (mut rt, copied) = copying();
    command(&mut rt, 'o');
    rt.update(|state, _| state.receive_ocr_result(&Stop::default(), Ok(reading("words"))));
    rt.frame(0.0);
    click(&mut rt, "ocr-text-input");
    command(&mut rt, 'c');
    assert_eq!(*copied.lock().unwrap(), ["words", "words"]);
    escape(&mut rt);
    assert!(rt.find("ocr-drawer").is_none());
    command(&mut rt, 'c');
    assert_eq!(copied.lock().unwrap().len(), 2);
    assert_eq!(copied_size(&rt), (600, 400));
}

#[test]
fn copied_is_said_of_the_text_only_when_the_text_was_copied() {
    let (mut rt, _) = copying();
    command(&mut rt, 'o');
    rt.update(|state, _| {
        state.receive_ocr_result(&Stop::default(), Ok(reading("words")));
        state.receive_copied(Ok(()));
    });
    rt.frame(0.0);
    assert!(rt.state.ocr_copied_flash);
    rt.pointer_move(300.0, 300.0);
    press(&mut rt, "c");
    rt.update(|state, _| state.receive_copied(Ok(())));
    assert!(!rt.state.ocr_copied_flash, "that was a colour");

    click(&mut rt, "ocr-copy-btn");
    rt.update(|state, _| state.receive_copied(Ok(())));
    assert!(rt.state.ocr_copied_flash);
    click(&mut rt, "ocr-text-input");
    type_in(&mut rt, "x");
    assert!(!rt.state.ocr_copied_flash, "the other text was copied");
}

#[test]
fn the_picker_shows_the_colour_of_the_layer_that_is_selected() {
    let mut rt = chosen(|_| {});
    press(&mut rt, "2");
    click(&mut rt, "color-0");
    drag(&mut rt, (200.0, 200.0), (300.0, 300.0));
    click(&mut rt, "color-2");
    drag(&mut rt, (400.0, 200.0), (500.0, 300.0));
    press(&mut rt, "v");
    let pick = |rt: &mut Runtime<OverlayState>, x: f32| drag(rt, (x, 250.0), (x, 250.0));
    let shown = |rt: &Runtime<OverlayState>| rt.state.picker_hex_edit.text.clone();
    let color = |rt: &Runtime<OverlayState>, at: usize| {
        let layer = &session(rt).layers[at];
        layer.annotation.color().unwrap().to_hex()
    };
    pick(&mut rt, 200.0);
    fill_in_picker(&mut rt, "0af");
    assert_eq!(color(&rt, 0), "#00AAFF");
    pick(&mut rt, 400.0);
    assert_eq!(shown(&rt), PALETTE_6[2].to_hex());
    click(&mut rt, "color-3");
    assert_eq!(shown(&rt), PALETTE_6[3].to_hex());
    pick(&mut rt, 200.0);
    assert_eq!(shown(&rt), "#00AAFF");

    // A locked one keeps its colour, and what was chosen stays in the picker.
    rt.update(|state, _| {
        state.change(|session| session.toggle_layer_locked(1));
    });
    fill(&mut rt, "picker-hex-input", "f0f");
    held(&mut rt, Key::Enter, Mods::NONE);
    press(&mut rt, "z");
    assert_eq!(shown(&rt), "#FF00FF");
    assert_eq!(color(&rt, 0), "#00AAFF");
    assert_eq!(color(&rt, 1), PALETTE_6[3].to_hex());
}

fn fill_in_picker(rt: &mut Runtime<OverlayState>, color: &str) {
    click(rt, "color-custom");
    fill(rt, "picker-hex-input", color);
    held(rt, Key::Enter, Mods::NONE);
}

#[test]
fn a_custom_colour_is_there_to_be_taken_again() {
    let mut rt = chosen(|_| {});
    press(&mut rt, "2");
    fill_in_picker(&mut rt, "83f");
    escape(&mut rt);
    click(&mut rt, "color-0");
    assert_eq!(session(&rt).tools.color, PALETTE_6[0]);
    click(&mut rt, "color-custom");
    assert_eq!(session(&rt).tools.color.to_hex(), "#8833FF");
    assert_eq!(rt.state.picker_hex_edit.text, "#8833FF");
}

#[test]
fn a_frame_goes_from_one_colour_to_another() {
    let mut rt = chosen(|_| {});
    click(&mut rt, "btn-clean-frame");
    click(&mut rt, "frame-preset-custom");
    let ends = |rt: &Runtime<OverlayState>| {
        let style = session(rt).clean_frame_style;
        [style.custom_color, style.custom_end()].map(Rgba8::to_hex)
    };
    // The second one goes along with the first, a little darker.
    assert!(lit(&rt, "picker-from") && lit(&rt, "picker-to-auto"));
    fill(&mut rt, "picker-hex-input", "ff8800");
    held(&mut rt, Key::Enter, Mods::NONE);
    assert_eq!(ends(&rt), ["#FF8800", "#F17A00"]);
    assert!(session(&rt).clean_frame && lit(&rt, "frame-preset-custom"));

    click(&mut rt, "picker-to");
    assert_eq!(rt.state.picker_hex_edit.text, "#F17A00");
    fill(&mut rt, "picker-hex-input", "3300ff");
    held(&mut rt, Key::Enter, Mods::NONE);
    assert_eq!(ends(&rt), ["#FF8800", "#3300FF"]);
    assert!(lit(&rt, "picker-to") && !lit(&rt, "picker-to-auto"));

    // What is drawn has a colour of its own.
    let drawn = session(&rt).tools.color;
    click(&mut rt, "picker-to-auto");
    assert_eq!(ends(&rt), ["#FF8800", "#F17A00"]);
    assert_eq!(rt.state.picker_hex_edit.text, "#F17A00");
    assert_eq!(session(&rt).tools.color, drawn);
    click(&mut rt, "color-custom");
    assert!(rt.find("picker-ends").is_none());
}

#[test]
fn a_drag_in_the_picker_that_is_given_up_changes_nothing() {
    let mut rt = chosen(|_| {});
    press(&mut rt, "2");
    fill_in_picker(&mut rt, "83f");
    let hex = rt.state.picker_hex_edit.text.clone();
    let (x, y) = rt.find("picker-hue-bar").unwrap();
    rt.pointer_down(x, y - 30.0);
    rt.pointer_move(x, y + 30.0);
    rt.frame(0.0);
    assert_ne!(rt.state.custom_color.to_hex(), hex);
    escape(&mut rt);
    rt.pointer_up(x, y + 30.0);
    rt.frame(0.0);
    assert_eq!(rt.state.custom_color.to_hex(), hex);
    assert_eq!(rt.state.picker_hex_edit.text, hex);
    assert_eq!(session(&rt).tools.color.to_hex(), hex);
}

#[test]
fn a_region_that_goes_takes_its_cards_along() {
    let asked = Asked::default();
    let ask = asked.clone();
    let mut rt = chosen(|state| {
        state.on_ocr_inline = Some(Arc::new(move |_, stop| ask.note(stop)));
    });
    command(&mut rt, 'o');
    held(&mut rt, Key::Text("d".into()), Mods::ALT);
    click(&mut rt, "color-custom");
    command(&mut rt, 'z');
    assert!(!session(&rt).has_region());
    assert!(asked.nth(0).is_called_off());
    command(&mut rt, 'y');
    assert!(session(&rt).has_region());
    for card in ["ocr-drawer", "ditox-picker", "color-picker-popover"] {
        assert!(rt.find(card).is_none(), "{card}");
    }
    // So the next Escape is not lost on something that nobody sees.
    command(&mut rt, 'z');
    escape(&mut rt);
    assert!(matches!(rt.state.last_action, Some(SessionAction::Cancel)));
}

fn image(id: i64) -> DitoxImage {
    DitoxImage {
        id,
        width: 32,
        height: 20,
        source_app: None,
        thumbnail: pixels_of(&CaptureFrame::blank(16, 10)),
    }
}

#[test]
fn the_history_can_be_used_with_the_keys_alone() {
    let picked: Arc<Mutex<Vec<i64>>> = Arc::default();
    let to = picked.clone();
    let mut rt = chosen(|state| {
        state.on_ditox_pick = Some(Arc::new(move |id, _| to.lock().unwrap().push(id)));
    });
    held(&mut rt, Key::Text("d".into()), Mods::ALT);
    // Nothing is copied by an Enter that comes too early.
    held(&mut rt, Key::Enter, Mods::NONE);
    assert!(rt.state.last_action.is_none() && picked.lock().unwrap().is_empty());
    let images = [5, 6, 7].map(image).to_vec();
    rt.update(|state, _| state.receive_ditox_list(&Stop::default(), Ok(images)));
    rt.frame(0.0);
    assert!(lit(&rt, "ditox-item-5"));
    for (key, marked) in [
        (Key::Right, 6),
        (Key::Down, 7),
        (Key::Down, 7),
        (Key::Right, 7),
        (Key::Up, 5),
        (Key::Left, 5),
        (Key::Right, 6),
    ] {
        held(&mut rt, key, Mods::NONE);
        for id in [5, 6, 7] {
            assert_eq!(lit(&rt, &format!("ditox-item-{id}")), id == marked);
        }
    }
    held(&mut rt, Key::Enter, Mods::NONE);
    held(&mut rt, Key::Enter, Mods::NONE);
    assert_eq!(*picked.lock().unwrap(), [6], "one after the other");
    assert_eq!(session(&rt).crop, Some(REGION));

    // From now on the arrows move what was put on the capture, and Enter copies it.
    let frame = Arc::new(CaptureFrame::blank(32, 20));
    rt.update(|state, _| state.receive_ditox_image(&Stop::default(), Ok(frame)));
    let left = |rt: &Runtime<OverlayState>| session(rt).layer_bounds(1).unwrap().x;
    let before = left(&rt);
    held(&mut rt, Key::Right, Mods::NONE);
    assert_eq!(left(&rt), before + 1.0);
    held(&mut rt, Key::Enter, Mods::NONE);
    assert_eq!(copied_size(&rt), (600, 400));
}

#[test]
fn the_history_leaves_the_keys_alone_when_it_was_opened_with_the_pointer() {
    let mut rt = chosen(|_| {});
    held(&mut rt, Key::Text("l".into()), Mods::ALT);
    click(&mut rt, "layers-ditox-btn");
    let images = [5, 6].map(image).to_vec();
    rt.update(|state, _| state.receive_ditox_list(&Stop::default(), Ok(images)));
    rt.frame(0.0);
    held(&mut rt, Key::Right, Mods::NONE);
    assert_eq!(session(&rt).crop.unwrap().x, REGION.x + 1.0);
    assert!(!lit(&rt, "ditox-item-5") && !lit(&rt, "ditox-item-6"));
}

#[test]
fn layers_can_be_selected_with_the_keys_alone() {
    let mut rt = chosen(|_| {});
    held(&mut rt, Key::Up, Mods::ALT);
    assert_eq!(session(&rt).selected, None);
    press(&mut rt, "2");
    for at in 0..12 {
        let x = 120.0 + 40.0 * at as f32;
        drag(&mut rt, (x, 200.0), (x + 30.0, 260.0));
    }
    held(&mut rt, Key::Text("l".into()), Mods::ALT);
    for (key, selected) in [
        (Key::Up, 12),
        (Key::Down, 11),
        (Key::Left, 10),
        (Key::Right, 11),
    ] {
        held(&mut rt, key, Mods::ALT);
        assert_eq!(session(&rt).selected, Some(selected));
    }
    assert_eq!(session(&rt).tools.active, Tool::Select);
    for _ in 0..12 {
        held(&mut rt, Key::Down, Mods::ALT);
    }
    rt.frame(1.0);
    assert_eq!(session(&rt).selected, Some(1));
    let row = element(&rt, "layer-row-0");
    assert_eq!(row.visible, row.rect, "it is scrolled to");
    held(&mut rt, Key::Delete, Mods::NONE);
    assert_eq!(session(&rt).layers.len(), 11);
}

/// They would change it with the next colour that is meant for something new.
#[test]
fn the_arrows_of_the_panel_move_a_layer_without_selecting_it() {
    let mut rt = chosen(|_| {});
    press(&mut rt, "2");
    drag(&mut rt, (200.0, 200.0), (300.0, 300.0));
    drag(&mut rt, (400.0, 200.0), (500.0, 300.0));
    held(&mut rt, Key::Text("l".into()), Mods::ALT);
    let ids = |rt: &Runtime<OverlayState>| -> Vec<u64> {
        session(rt).layers.iter().map(|layer| layer.id).collect()
    };
    let before = session(&rt).layers.clone();
    click(&mut rt, "layer-up-0");
    assert_eq!(ids(&rt), [2, 1]);
    click(&mut rt, "layer-dn-0");
    click(&mut rt, "layer-up-1");
    assert_eq!(ids(&rt), [2, 1], "there is nowhere to go");
    click(&mut rt, "layer-dn-1");
    assert_eq!(ids(&rt), [1, 2]);
    click(&mut rt, "color-3");
    assert_eq!(session(&rt).layers, before);
    assert_eq!(
        (session(&rt).tools.active, session(&rt).selected),
        (Tool::Rect, None)
    );
    assert_eq!(session(&rt).tools.color, PALETTE_6[3]);
}

#[test]
fn a_locked_layer_says_so_and_has_no_buttons_that_do_nothing() {
    let mut rt = chosen(|_| {});
    press(&mut rt, "2");
    drag(&mut rt, (200.0, 200.0), (300.0, 300.0));
    held(&mut rt, Key::Text("l".into()), Mods::ALT);
    held(&mut rt, Key::Up, Mods::ALT);
    let refused = ["layer-up-0", "layer-dn-0", "layer-op-0", "layer-del-0"];
    let refuses = |rt: &Runtime<OverlayState>| refused.map(|key| element(rt, key).disabled);
    let says_so = |rt: &Runtime<OverlayState>| {
        let mut all = rt.elements().into_iter();
        all.any(|el| el.text.as_deref() == Some("Rectangle · Locked"))
    };
    assert!(refuses(&rt) == [false; 4] && !says_so(&rt));
    click(&mut rt, "layer-lock-0");
    assert!(refuses(&rt) == [true; 4] && says_so(&rt));
    let locked = session(&rt).layers.clone();
    for key in refused {
        click(&mut rt, key);
    }
    held(&mut rt, Key::Right, Mods::NONE);
    held(&mut rt, Key::Delete, Mods::NONE);
    assert_eq!(session(&rt).layers, locked);
    assert_eq!(session(&rt).crop, Some(REGION));
    click(&mut rt, "layer-lock-0");
    click(&mut rt, "layer-op-0");
    assert_eq!(session(&rt).layers[0].opacity, 0.75);
}

#[test]
fn what_needs_a_region_takes_all_of_the_screen_without_one() {
    for (key, mods, card) in [
        (Key::Command('o'), Mods::CTRL, "ocr-drawer"),
        (Key::Text("d".into()), Mods::ALT, "ditox-picker"),
    ] {
        let mut rt = screen(1280, 1000, crowded);
        held(&mut rt, key, mods);
        assert!(rt.find(card).is_some(), "{card}");
        assert_eq!(
            session(&rt).crop,
            Some(RectF::new(0.0, 0.0, 1280.0, 1000.0))
        );
    }
    // There is nothing yet to be listed.
    let mut rt = screen(1280, 1000, crowded);
    held(&mut rt, Key::Text("l".into()), Mods::ALT);
    select(&mut rt, REGION);
    assert!(rt.find("layers-panel").is_none());
}

#[test]
fn shift_counts_while_the_pointer_rests() {
    let mut rt = chosen(|_| {});
    press(&mut rt, "2");
    rt.pointer_down(200.0, 200.0);
    rt.pointer_move(300.0, 250.0);
    rt.frame(0.0);
    let size = |rt: &Runtime<OverlayState>| {
        let Some(Annotation::Rect { rect, .. }) = &session(rt).draft else {
            panic!("{:?}", session(rt).draft);
        };
        (rect.w, rect.h)
    };
    assert_eq!(size(&rt), (100.0, 50.0));
    let shift = |pressed| KeyEvent {
        key: Key::Modifier {
            modifier: rune::Modifier::ShiftLeft,
            pressed,
        },
        mods: if pressed { Mods::SHIFT } else { Mods::NONE },
    };
    rt.key(shift(true));
    rt.frame(0.0);
    let (w, h) = size(&rt);
    assert_eq!(w, h);
    rt.key_up(shift(false));
    rt.frame(0.0);
    assert_eq!(size(&rt), (100.0, 50.0));
}

#[test]
fn a_picture_that_is_turned_says_why_it_keeps_its_shape() {
    let mut rt = chosen(|_| {});
    press(&mut rt, "]");
    click(&mut rt, "btn-transform");
    let key = "xform-aspect-16:9";
    let button = element(&rt, key);
    assert!(button.disabled && button.help.is_some_and(|why| !why.is_empty()));
    click(&mut rt, key);
    assert_eq!(session(&rt).aspect_preset, AspectPreset::Free);
    assert!(rt.find("overlay-note").is_none());
    press(&mut rt, "g");
    assert!(rt.find("overlay-note").is_some());
    assert_eq!(session(&rt).aspect_preset, AspectPreset::Free);
    held(&mut rt, Key::Text("0".into()), Mods::ALT);
    assert!(rt.find("overlay-note").is_none());
    click(&mut rt, key);
    assert_eq!(session(&rt).aspect_preset, AspectPreset::Ratio16x9);
    assert!(lit(&rt, key));
}

#[test]
fn several_regions_say_why_they_cannot_be_turned() {
    let mut rt = chosen(|_| {});
    press(&mut rt, "m");
    drag(&mut rt, (800.0, 100.0), (900.0, 200.0));
    assert_eq!(session(&rt).region_count(), 2);
    press(&mut rt, "]");
    assert!(session(&rt).transform.is_identity());
    assert!(rt.find("overlay-note").is_some());
    click(&mut rt, "btn-transform");
    assert!(rt.find("overlay-note").is_none());
    assert!(element(&rt, "xform-cw").disabled);
}

#[test]
fn the_widths_light_up_for_what_has_one() {
    let mut rt = chosen(|_| {});
    let which = |rt: &Runtime<OverlayState>| -> Vec<usize> {
        let keys = 0..3;
        keys.filter(|at| lit(rt, &format!("stroke-{at}"))).collect()
    };
    for tool in ["1", "2", "3", "4", "6", "7"] {
        press(&mut rt, tool);
        for at in 0..3 {
            click(&mut rt, &format!("stroke-{at}"));
            assert_eq!(which(&rt), [at], "tool {tool}");
        }
    }
    // Also those of what is drawn.
    press(&mut rt, "4");
    click(&mut rt, "stroke-0");
    drag(&mut rt, (200.0, 200.0), (400.0, 200.0));
    press(&mut rt, "v");
    drag(&mut rt, (300.0, 200.0), (300.0, 200.0));
    assert_eq!(session(&rt).selected, Some(1));
    assert_eq!(which(&rt), [0]);
    press(&mut rt, "5");
    assert!(which(&rt).is_empty());
    assert!((0..3).all(|at| element(&rt, &format!("stroke-{at}")).disabled));
}

#[test]
fn the_buttons_for_the_size_of_the_file_agree_with_each_other() {
    let mut rt = chosen(|_| {});
    let percents = |rt: &Runtime<OverlayState>| -> Vec<u32> {
        let all = [50, 100, 150, 200].into_iter();
        all.filter(|at| lit(rt, &format!("xform-scale-{at}")))
            .collect()
    };
    let sizes = |rt: &Runtime<OverlayState>| -> Vec<ExportScale> {
        let all = [
            ExportScale::Native,
            ExportScale::Logical1x,
            ExportScale::Half,
        ];
        let lights = |scale: &ExportScale| lit(rt, &format!("file-scale-{}", scale.label()));
        all.into_iter().filter(lights).collect()
    };
    click(&mut rt, "btn-transform");
    assert_eq!(percents(&rt), [100]);
    click(&mut rt, "xform-scale-150");
    assert_eq!(percents(&rt), [150]);
    assert_eq!(rt.state.resize_w_edit.text, "900");
    click(&mut rt, "btn-format");
    assert!(sizes(&rt).is_empty());
    let half = format!("file-scale-{}", ExportScale::Half.label());
    click(&mut rt, &half);
    assert_eq!(sizes(&rt), [ExportScale::Half]);
    assert_eq!(session(&rt).output_pixel_dims(), (300, 200));
    click(&mut rt, "btn-transform");
    assert_eq!(percents(&rt), [50]);
    assert_eq!(rt.state.resize_w_edit.text, "300");
    click(&mut rt, "xform-scale-100");
    assert_eq!(session(&rt).output_pixel_dims(), (600, 400));
    assert_eq!(percents(&rt), [100]);
    click(&mut rt, "btn-format");
    assert_eq!(sizes(&rt), [ExportScale::Native]);
}

/// A row that is closed with its own button was done with, one that is closed with Escape was not.
#[test]
fn a_size_that_was_typed_is_taken_when_the_row_is_closed() {
    let mut rt = chosen(|_| {});
    click(&mut rt, "btn-transform");
    fill(&mut rt, "xform-w-input", "300");
    click(&mut rt, "btn-transform");
    assert!(rt.find("drawer-transform").is_none());
    assert_eq!(session(&rt).output_pixel_dims(), (300, 200));
    click(&mut rt, "btn-transform");
    fill(&mut rt, "xform-w-input", "150");
    escape(&mut rt);
    assert!(rt.find("drawer-transform").is_none());
    assert_eq!(session(&rt).output_pixel_dims(), (300, 200));
}

/// What was chosen on one screen is there on the next one, and nothing else goes along.
#[test]
fn what_was_chosen_goes_along_to_another_screen() {
    let mut there = screen(1280, 1000, crowded);
    for key in ["5", "u", "z", "?"] {
        press(&mut there, key);
    }
    held(
        &mut there,
        Key::Modifier {
            modifier: rune::Modifier::AltLeft,
            pressed: true,
        },
        Mods::ALT,
    );
    assert!(there.find("keys-card").is_some() && session(&there).alt_held);
    let mut carried = None;
    there.update(|state, _| carried = state.leave());
    there.frame(0.0);
    assert!(there.find("keys-card").is_none() && !session(&there).alt_held);

    let mut here = screen(1280, 1000, crowded);
    here.update(|state, _| state.arrive(carried.take().unwrap()));
    here.frame(0.0);
    assert!(here.find("keys-card").is_some());
    let (here, there) = (&here.state, &there.state);
    assert_eq!(here.magnifier, there.magnifier);
    let (here, there) = (here.session.as_ref(), there.session.as_ref());
    assert_eq!(here.unwrap().choices(), there.unwrap().choices());
}
