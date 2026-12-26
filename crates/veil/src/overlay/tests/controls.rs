//! The toolbar, the cards and the keys, as large as they are on the screen.

use rune::{ElementInfo, WheelEvent};
use veil_core::{ImageFormat, PALETTE_6, TransformOp};

use super::*;
use crate::theme;

/// A frozen screen of this size, in which every text is as wide as it will be.
pub(super) fn screen(
    width: u32,
    height: u32,
    change: impl FnOnce(&mut OverlayState),
) -> Runtime<OverlayState> {
    let frame = Arc::new(fixture::synthetic_desktop(width, height));
    let monitor = MonitorGeometry {
        display_id: 1,
        name: "DP-1".into(),
        logical: LogicalRect {
            x: 0,
            y: 0,
            width,
            height,
        },
        physical_width: width,
        physical_height: height,
        scale: 1.0,
        transform: MonitorTransform::Normal,
        focused: true,
        picture: None,
    };
    let pixels = pixels_of(&frame);
    let mut state = OverlayState::default();
    state.load_capture(monitor, frame, pixels, Vec::new(), &Config::default(), None);
    change(&mut state);
    let env = Env {
        system_dark: true,
        scale: 1.0,
    };
    let mut rt = theme::runtime(state, view, (width as f32, height as f32), env);
    rt.on_key = Some(on_key);
    rt.set_modifier_keys(true);
    rt.frame(0.0);
    rt
}

/// With all that can be on the toolbar at once.
pub(super) fn crowded(state: &mut OverlayState) {
    state.upload_enabled = true;
    state.ditox_installed = true;
    state.on_ocr_inline = Some(Arc::new(|_, _| {}));
    state.on_ditox_list = Some(Arc::new(|_| {}));
}

pub(super) fn select(rt: &mut Runtime<OverlayState>, region: RectF) {
    let corner = (region.x + region.w, region.y + region.h);
    drag(rt, (region.x, region.y), corner);
    assert!(rt.find("action-bar").is_some());
}

fn find_code(rt: &mut Runtime<OverlayState>) {
    rt.update(|state, tx| {
        tx.instant();
        let session = state.session.as_mut().unwrap();
        session.detected_qr = Some("https://example.com".into());
    });
    rt.frame(0.0);
}

pub(super) fn element(rt: &Runtime<OverlayState>, key: &str) -> ElementInfo {
    let all = rt.elements();
    let found = all.into_iter().find(|el| el.key.as_deref() == Some(key));
    found.unwrap_or_else(|| panic!("no {key}"))
}

fn rect(rt: &Runtime<OverlayState>, key: &str) -> RectF {
    let [x, y, w, h] = element(rt, key).rect;
    RectF::new(x, y, w, h)
}

fn meet(a: RectF, b: RectF) -> bool {
    let apart = 0.5;
    a.x + apart < b.x + b.w
        && b.x + apart < a.x + a.w
        && a.y + apart < b.y + b.h
        && b.y + apart < a.y + a.h
}

/// Everything in the element with this key.
fn inside(rt: &Runtime<OverlayState>, key: &str) -> Vec<ElementInfo> {
    let all = rt.elements();
    let top = all.iter().position(|el| el.key.as_deref() == Some(key));
    let top = top.unwrap_or_else(|| panic!("no {key}"));
    let belongs = |mut at: usize| {
        while let Some(parent) = all[at].parent {
            if parent == top {
                return true;
            }
            at = parent;
        }
        false
    };
    let those: Vec<usize> = (0..all.len()).filter(|at| belongs(*at)).collect();
    let mut all: Vec<Option<ElementInfo>> = all.into_iter().map(Some).collect();
    those.into_iter().filter_map(|at| all[at].take()).collect()
}

/// That what is in a card is in it, can be seen and does not lie on something else.
fn is_in_order(rt: &Runtime<OverlayState>, card: &str) {
    let (width, height) = session(rt).view_size();
    let screen = RectF::new(0.0, 0.0, width, height);
    let place = rect(rt, card);
    let within = |a: RectF, b: RectF| {
        a.x >= b.x - 0.5
            && a.y >= b.y - 0.5
            && a.x + a.w <= b.x + b.w + 0.5
            && a.y + a.h <= b.y + b.h + 0.5
    };
    assert!(within(place, screen), "{card} at {place:?} of {screen:?}");
    let mut buttons: Vec<(String, RectF)> = Vec::new();
    let all = inside(rt, card);
    for el in all.clone() {
        let [x, y, w, h] = el.rect;
        let it = RectF::new(x, y, w, h);
        let name = el.key.clone().or(el.text.clone()).unwrap_or(el.path);
        assert!(!el.text_cut || el.truncate, "{name} is cut off");
        if el.visible != el.rect {
            // It can be scrolled to.
            continue;
        }
        assert!(within(it, place), "{name} at {it:?} is not in {place:?}");
        if el.role == "button" {
            let words = all.iter().any(|other| {
                let [x, y, w, h] = other.rect;
                other.text.is_some() && within(RectF::new(x, y, w, h), it)
            });
            let told = words || el.label.or(el.help).is_some_and(|told| !told.is_empty());
            assert!(told, "{name} has no name");
            for (other, there) in &buttons {
                let one_in_the_other = within(it, *there) || within(*there, it);
                assert!(
                    one_in_the_other || !meet(it, *there),
                    "{name} at {it:?} lies on {other} at {there:?}"
                );
            }
            buttons.push((name, it));
        }
    }
    assert!(!buttons.is_empty(), "{card} is empty");
}

const DRAWERS: [(&str, Option<&str>); 4] = [
    ("drawer-tool-options", None),
    ("drawer-transform", Some("btn-transform")),
    ("drawer-clean-frame", Some("btn-clean-frame")),
    ("drawer-file", Some("btn-format")),
];

#[test]
fn whatever_is_on_the_toolbar_is_on_the_screen() {
    for width in [540, 720, 800, 1024, 1366, 1920, 3440] {
        for right in [false, true] {
            let mut rt = screen(width, 700, crowded);
            let wide = width as f32;
            let x = if right { wide - 260.0 } else { 20.0 };
            select(&mut rt, RectF::new(x, 120.0, 240.0, 200.0));
            press(&mut rt, "2");
            find_code(&mut rt);
            is_in_order(&rt, "action-bar");
            let alone = rect(&rt, "action-bar");
            for (drawer, opener) in DRAWERS {
                if let Some(opener) = opener {
                    click(&mut rt, opener);
                }
                assert!(rt.find(drawer).is_some(), "{drawer} at {width}");
                is_in_order(&rt, "action-bar");
                let bar = rect(&rt, "action-bar");
                assert!(
                    (bar.w - alone.w).abs() < 1.0,
                    "{drawer} at {width}: {} is not {}",
                    bar.w,
                    alone.w
                );
            }
        }
    }
}

#[test]
fn the_toolbar_ends_where_the_region_does() {
    let mut rt = screen(1920, 1080, crowded);
    select(&mut rt, RectF::new(300.0, 200.0, 1100.0, 500.0));
    let bar = rect(&rt, "action-bar");
    assert!((bar.x + bar.w - 1400.0).abs() < 2.0, "{bar:?}");
    assert!(bar.y > 700.0 && bar.y < 720.0, "{bar:?}");
    // Below there is no room.
    let mut rt = screen(1920, 1080, crowded);
    select(&mut rt, RectF::new(300.0, 200.0, 1100.0, 870.0));
    let bar = rect(&rt, "action-bar");
    assert!(bar.y + bar.h < 200.0, "{bar:?}");
}

#[test]
fn what_is_said_about_a_layer_is_on_the_screen() {
    let mut rt = screen(1280, 720, |_| {});
    select(&mut rt, RectF::new(700.0, 60.0, 570.0, 400.0));
    press(&mut rt, "2");
    for (from, to) in [
        ((1160.0, 100.0), (1250.0, 200.0)),
        ((760.0, 62.0), (860.0, 100.0)),
        ((900.0, 400.0), (1000.0, 455.0)),
    ] {
        drag(&mut rt, from, to);
        press(&mut rt, "v");
        rt.pointer_move(from.0 + 20.0, from.1 + 10.0);
        rt.frame(0.0);
        let (tag, bar) = (rect(&rt, "ann-hover-tag"), rect(&rt, "action-bar"));
        assert!(
            tag.x >= 8.0 && tag.x + tag.w <= 1272.0 && tag.y >= 8.0,
            "{tag:?}"
        );
        assert!(
            !meet(tag, bar) && !meet(tag, rect(&rt, "dim-badge")),
            "{tag:?}"
        );
        press(&mut rt, "2");
    }
}

/// What is said beside the region.
fn measures(rt: &Runtime<OverlayState>) -> String {
    let said = inside(rt, "dim-badge").into_iter();
    said.filter_map(|el| el.text).collect()
}

#[test]
fn the_size_is_that_of_the_file_with_its_frame() {
    let mut rt = screen(1280, 1000, |_| {});
    select(&mut rt, RectF::new(300.0, 200.0, 620.0, 360.0));
    assert!(measures(&rt).starts_with("620 × 360"));
    for size in ["100", "50", "150"] {
        press(&mut rt, "k");
        click(&mut rt, "btn-transform");
        click(&mut rt, &format!("xform-scale-{size}"));
        let image = veil_export::render_document(&session(&rt).build_document()).unwrap();
        assert!(image.width > 620 * size.parse::<u32>().unwrap() / 100);
        let told = measures(&rt);
        let size = format!("{} × {}", image.width, image.height);
        assert!(told.starts_with(&size), "{told} is not {size}");
        press(&mut rt, "k");
        click(&mut rt, "btn-transform");
    }
}

#[test]
fn a_region_is_only_said_to_have_a_shape_that_it_has() {
    let mut rt = screen(1280, 1000, |_| {});
    select(&mut rt, RectF::new(300.0, 200.0, 401.0, 360.0));
    press(&mut rt, "g");
    assert!(measures(&rt).contains("16:9"), "{}", measures(&rt));
    press(&mut rt, "f");
    assert!(!measures(&rt).contains("16:9"), "{}", measures(&rt));
    // It is still what a new region is going to be.
    assert_eq!(session(&rt).aspect_preset.label(), "16:9");
}

#[test]
fn nothing_covers_the_toolbar() {
    let regions = [
        RectF::new(100.0, 100.0, 500.0, 300.0),
        RectF::new(700.0, 60.0, 540.0, 200.0),
        RectF::new(400.0, 400.0, 500.0, 250.0),
        RectF::new(10.0, 600.0, 300.0, 100.0),
        RectF::new(1.0, 1.0, 1270.0, 700.0),
    ];
    for region in regions {
        let mut rt = screen(1280, 720, crowded);
        select(&mut rt, region);
        press(&mut rt, "2");
        let cards = [
            "dim-badge",
            "layers-panel",
            "ditox-picker",
            "ocr-drawer",
            "color-picker-popover",
        ];
        held(&mut rt, Key::Text("l".into()), Mods::ALT);
        held(&mut rt, Key::Text("d".into()), Mods::ALT);
        command(&mut rt, 'o');
        click(&mut rt, "color-custom");
        let bar = rect(&rt, "action-bar");
        for (at, key) in cards.iter().enumerate() {
            let card = rect(&rt, key);
            assert!(!meet(card, bar), "{key} at {card:?}, {bar:?}, {region:?}");
            if *key != "dim-badge" {
                is_in_order(&rt, key);
            }
            for other in &cards[at + 1..] {
                let there = rect(&rt, other);
                assert!(!meet(card, there), "{key} on {other} with {region:?}");
            }
        }
    }
}

/// All that a press where there is nothing to press could change.
fn work(rt: &Runtime<OverlayState>) -> String {
    let session = session(rt);
    format!(
        "{:?} {:?} {:?} {:?} {:?} {:?}",
        session.crop,
        session.phase,
        session.layers,
        session.selected,
        session.tools,
        rt.state.last_action.is_some()
    )
}

#[test]
fn a_press_next_to_the_buttons_of_a_card_changes_nothing() {
    let mut rt = screen(1280, 900, crowded);
    select(&mut rt, RectF::new(100.0, 100.0, 1000.0, 500.0));
    press(&mut rt, "2");
    drag(&mut rt, (200.0, 200.0), (400.0, 300.0));
    held(&mut rt, Key::Text("l".into()), Mods::ALT);
    held(&mut rt, Key::Text("d".into()), Mods::ALT);
    command(&mut rt, 'o');
    click(&mut rt, "color-custom");
    let before = work(&rt);
    for card in [
        "action-bar",
        "layers-panel",
        "ditox-picker",
        "ocr-drawer",
        "color-picker-popover",
    ] {
        let place = rect(&rt, card);
        let mut free = Vec::new();
        for (across, down) in [(0.02, 0.5), (0.5, 0.02), (0.98, 0.98), (0.5, 0.98)] {
            free.push((place.x + place.w * across, place.y + place.h * down));
        }
        free.push((place.x + 3.0, place.y + 3.0));
        let buttons: Vec<[f32; 4]> = inside(&rt, card)
            .into_iter()
            .filter(|el| el.role != "text" && el.key.is_some())
            .map(|el| el.rect)
            .collect();
        free.retain(|(x, y)| {
            !buttons
                .iter()
                .any(|[bx, by, w, h]| x >= bx && y >= by && *x <= bx + w && *y <= by + h)
        });
        assert!(!free.is_empty(), "{card}");
        for (x, y) in free {
            rt.pointer_move(x, y);
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.0);
            rt.secondary_down(x, y);
            rt.secondary_up(x, y);
            rt.frame(0.0);
            assert_eq!(work(&rt), before, "{card} at {x}, {y}");
            assert!(rt.find(card).is_some());
        }
    }
}

fn right_click(rt: &mut Runtime<OverlayState>, (x, y): (f32, f32)) {
    rt.pointer_move(x, y);
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    rt.frame(0.0);
}

#[test]
fn the_right_button_goes_a_step_back_on_the_picture_only() {
    let mut rt = screen(1280, 720, crowded);
    select(&mut rt, RectF::new(100.0, 100.0, 600.0, 400.0));
    press(&mut rt, "2");
    held(&mut rt, Key::Text("l".into()), Mods::ALT);
    let copy = rt.find("btn-copy").unwrap();
    for _ in 0..4 {
        right_click(&mut rt, copy);
    }
    assert!(rt.find("layers-panel").is_some() && rt.state.last_action.is_none());
    assert_eq!(session(&rt).tools.active, Tool::Rect);

    let at = (300.0, 300.0);
    right_click(&mut rt, at);
    assert!(rt.find("layers-panel").is_none());
    assert_eq!(session(&rt).tools.active, Tool::Rect);
    right_click(&mut rt, at);
    assert_eq!(session(&rt).tools.active, Tool::Select);
    assert!(session(&rt).has_region());
    right_click(&mut rt, at);
    assert!(!session(&rt).has_region() && rt.state.last_action.is_none());
    right_click(&mut rt, at);
    assert!(matches!(rt.state.last_action, Some(SessionAction::Cancel)));
}

#[test]
fn escape_closes_what_is_open_one_after_the_other() {
    let mut rt = screen(1280, 720, crowded);
    select(&mut rt, RectF::new(100.0, 100.0, 600.0, 400.0));
    press(&mut rt, "2");
    held(&mut rt, Key::Text("l".into()), Mods::ALT);
    click(&mut rt, "btn-transform");
    held(&mut rt, Key::Text("d".into()), Mods::ALT);
    command(&mut rt, 'o');
    click(&mut rt, "color-custom");
    press(&mut rt, "?");
    let open = |rt: &Runtime<OverlayState>| {
        let all = [
            "keys-card",
            "color-picker-popover",
            "ocr-drawer",
            "ditox-picker",
            "drawer-transform",
            "layers-panel",
        ];
        all.map(|key| rt.find(key).is_some())
    };
    for closed in 0..=6 {
        let expected: [bool; 6] = std::array::from_fn(|at| at >= closed);
        assert_eq!(open(&rt), expected);
        assert_eq!(session(&rt).tools.active, Tool::Rect);
        held(&mut rt, Key::Escape, Mods::NONE);
    }
    assert_eq!(session(&rt).tools.active, Tool::Select);
    assert!(session(&rt).has_region());
}

#[test]
fn escape_can_close_everything_at_once() {
    let mut rt = screen(1280, 720, |state| {
        crowded(state);
        state.session.as_mut().unwrap().escape_always_cancels = true;
    });
    select(&mut rt, RectF::new(100.0, 100.0, 600.0, 400.0));
    held(&mut rt, Key::Text("l".into()), Mods::ALT);
    held(&mut rt, Key::Escape, Mods::NONE);
    assert!(matches!(rt.state.last_action, Some(SessionAction::Cancel)));
}

#[test]
fn the_wheel_scrolls_a_card_and_leaves_the_tools_alone() {
    let mut rt = screen(1280, 720, crowded);
    select(&mut rt, RectF::new(100.0, 100.0, 600.0, 400.0));
    press(&mut rt, "2");
    for at in 0..24 {
        let x = 120.0 + 20.0 * at as f32;
        drag(&mut rt, (x, 200.0), (x + 15.0, 260.0));
    }
    held(&mut rt, Key::Text("l".into()), Mods::ALT);
    let width = session(&rt).tools.stroke_width;
    let first = rect(&rt, "layer-row-23");
    let (x, y) = rt.find("layers-list").unwrap();
    for _ in 0..5 {
        rt.wheel_event(WheelEvent::new(0.0, -60.0).at(x, y));
        rt.frame(0.2);
    }
    assert!(rect(&rt, "layer-row-23").y < first.y - 20.0);
    let (x, y) = rt.find("btn-copy").unwrap();
    rt.wheel_event(WheelEvent::new(0.0, 120.0).at(x, y));
    rt.frame(0.2);
    assert_eq!(session(&rt).tools.stroke_width, width);
}

#[test]
fn a_touchpad_does_no_more_than_a_wheel() {
    let mut rt = screen(1280, 720, crowded);
    select(&mut rt, RectF::new(100.0, 100.0, 600.0, 400.0));
    press(&mut rt, "2");
    let before = session(&rt).tools.stroke_width;
    for _ in 0..30 {
        rt.wheel_event(WheelEvent::new(0.0, 2.0).precise(true).at(300.0, 300.0));
        rt.frame(0.0);
    }
    assert_eq!(session(&rt).tools.stroke_width, before + 0.5);
    let notch = |up: f32| {
        WheelEvent::new(0.0, 120.0 * up)
            .ticks(Some(up))
            .at(300.0, 300.0)
    };
    rt.wheel_event(notch(1.0));
    rt.wheel_event(notch(-1.0));
    rt.wheel_event(notch(-1.0));
    rt.frame(0.0);
    assert_eq!(session(&rt).tools.stroke_width, before);
}

#[test]
fn a_text_that_is_typed_can_change_its_look_meanwhile() {
    let mut rt = screen(1280, 720, crowded);
    select(&mut rt, RectF::new(100.0, 100.0, 600.0, 400.0));
    press(&mut rt, "6");
    drag(&mut rt, (200.0, 200.0), (200.0, 200.0));
    press(&mut rt, "a");
    press(&mut rt, "b");
    assert_eq!(rt.state.text_edit.text, "ab");
    click(&mut rt, "color-2");
    click(&mut rt, "opt-text-mono");
    click(&mut rt, "opt-text-inc");
    press(&mut rt, "c");
    assert!(session(&rt).editing.is_some());
    held(&mut rt, Key::Enter, Mods::NONE);
    let layers = &session(&rt).layers;
    let [layer] = layers.as_slice() else {
        panic!("{layers:?}");
    };
    let Annotation::Text {
        text, color, mono, ..
    } = &layer.annotation
    else {
        panic!("{layer:?}");
    };
    assert_eq!((text.as_str(), *color, *mono), ("abc", PALETTE_6[2], true));
}

#[test]
fn a_button_that_was_pressed_does_not_take_the_keys() {
    let mut rt = screen(1280, 720, crowded);
    select(&mut rt, RectF::new(100.0, 100.0, 600.0, 400.0));
    click(&mut rt, "tool-Shape");
    assert_eq!(session(&rt).tools.active, Tool::Rect);
    drag(&mut rt, (200.0, 200.0), (300.0, 300.0));
    click(&mut rt, "color-1");
    let filled = session(&rt).tools.rect_fill;
    held(&mut rt, Key::Tab, Mods::NONE);
    assert_ne!(session(&rt).options().1.rect_fill, filled);
    held(&mut rt, Key::Text(" ".into()), Mods::NONE);
    assert_eq!(session(&rt).options().1.color, PALETTE_6[1]);
    held(&mut rt, Key::Enter, Mods::NONE);
    assert!(matches!(
        rt.state.last_action,
        Some(SessionAction::CopyPng(_))
    ));
}

#[test]
fn the_ruler_comes_with_alt_also_when_the_pointer_rests() {
    let mut rt = screen(1280, 720, crowded);
    rt.pointer_move(400.0, 300.0);
    rt.frame(0.0);
    assert!(rt.find("ruler-badge").is_none());
    let held_alt = |pressed| KeyEvent {
        key: Key::Modifier {
            modifier: rune::Modifier::AltLeft,
            pressed,
        },
        mods: if pressed { Mods::ALT } else { Mods::NONE },
    };
    rt.key(held_alt(true));
    rt.frame(0.0);
    assert!(rt.find("ruler-badge").is_some());
    rt.key_up(held_alt(false));
    rt.frame(0.0);
    assert!(rt.find("ruler-badge").is_none());
}

#[test]
fn a_card_can_be_put_somewhere_else_and_goes_back() {
    let mut rt = screen(1280, 720, crowded);
    select(&mut rt, RectF::new(100.0, 100.0, 600.0, 400.0));
    let place = rect(&rt, "action-bar");
    let (x, y) = rt.find("action-bar-grip").unwrap();
    rt.pointer_down(x, y);
    rt.frame(0.0);
    rt.pointer_move(x + 40.0, y + 60.0);
    rt.frame(0.0);
    rt.pointer_up(x + 40.0, y + 60.0);
    rt.frame(1.0);
    let moved = rect(&rt, "action-bar");
    assert!((moved.x - place.x - 40.0).abs() < 1.0 && (moved.y - place.y - 60.0).abs() < 1.0);

    // It stays there while something is drawn, and never leaves the screen.
    press(&mut rt, "2");
    drag(&mut rt, (200.0, 200.0), (300.0, 300.0));
    let drawn = rect(&rt, "action-bar");
    assert_eq!((drawn.x, drawn.y), (moved.x, moved.y));
    let (x, y) = rt.find("action-bar-grip").unwrap();
    rt.pointer_down(x, y);
    rt.frame(0.0);
    rt.pointer_move(5000.0, 5000.0);
    rt.pointer_up(5000.0, 5000.0);
    rt.frame(1.0);
    is_in_order(&rt, "action-bar");

    // Pressed twice, it goes where it goes by itself.
    let at = rt.find("action-bar-grip").unwrap();
    for _ in 0..2 {
        rt.pointer_down(at.0, at.1);
        rt.pointer_up(at.0, at.1);
    }
    rt.frame(0.0);
    let back = rect(&rt, "action-bar");
    assert!((back.x - place.x).abs() < 1.0, "{back:?} {place:?}");
}

#[test]
fn a_new_region_has_its_toolbar_next_to_it() {
    let mut rt = screen(1920, 1080, crowded);
    select(&mut rt, RectF::new(200.0, 100.0, 900.0, 300.0));
    let (x, y) = rt.find("action-bar-grip").unwrap();
    rt.pointer_down(x, y);
    rt.frame(0.0);
    rt.pointer_move(x + 200.0, y + 300.0);
    rt.pointer_up(x + 200.0, y + 300.0);
    rt.frame(1.0);
    select(&mut rt, RectF::new(900.0, 600.0, 950.0, 200.0));
    let bar = rect(&rt, "action-bar");
    assert!((bar.x + bar.w - 1850.0).abs() < 2.0, "{bar:?}");
}

#[test]
fn all_keys_are_shown_that_do_something_here() {
    for (width, height) in [(540, 400), (900, 700), (1920, 1080)] {
        let mut rt = screen(width, height, |state| state.ocr_enabled = false);
        press(&mut rt, "?");
        is_in_order(&rt, "keys-card");
        let texts = |rt: &Runtime<OverlayState>| -> Vec<String> {
            let all = inside(rt, "keys-card").into_iter();
            all.filter_map(|el| el.text).collect()
        };
        let shown = texts(&rt);
        let has = |name: &str| shown.iter().any(|text| text == name);
        assert!(has("Copy") && has("Highlight") && has("Ruler"));
        assert!(!has("OCR") && !has("Upload") && !has("Zoom in"));
        // As many, but other ones.
        rt.update(|state, _| {
            state.ocr_enabled = true;
            state.upload_enabled = true;
        });
        rt.frame(0.0);
        rt.update(|state, _| state.ocr_enabled = false);
        rt.frame(0.0);
        let shown = texts(&rt);
        assert!(shown.iter().any(|text| text == "Upload"));
        assert!(!shown.iter().any(|text| text == "OCR"));
        press(&mut rt, "?");
        assert!(rt.find("keys-card").is_none());
        held(&mut rt, Key::Function(1), Mods::NONE);
        assert!(rt.find("keys-card").is_some());
        click(&mut rt, "keys-close");
        assert!(rt.find("keys-card").is_none());
        assert!(rt.state.last_action.is_none());
    }
}

#[test]
fn a_layer_with_a_long_name_leaves_its_buttons_in_reach() {
    let mut rt = screen(1280, 720, crowded);
    select(&mut rt, RectF::new(100.0, 100.0, 600.0, 400.0));
    press(&mut rt, "6");
    drag(&mut rt, (200.0, 200.0), (200.0, 200.0));
    rt.state.text_edit = TextEdit::new("a very long text that goes on and on ".repeat(8));
    held(&mut rt, Key::Enter, Mods::NONE);
    held(&mut rt, Key::Text("l".into()), Mods::ALT);
    is_in_order(&rt, "layers-panel");
    let row = rect(&rt, "layer-row-0");
    let last = rect(&rt, "layer-del-0");
    assert!(last.x + last.w <= row.x + row.w && last.w >= 20.0);
    click(&mut rt, "layer-del-0");
    assert!(session(&rt).layers.is_empty());
}

#[test]
fn what_is_typed_as_a_colour_and_is_none_stays_to_be_corrected() {
    let mut rt = screen(1280, 720, crowded);
    select(&mut rt, RectF::new(100.0, 100.0, 600.0, 400.0));
    press(&mut rt, "2");
    click(&mut rt, "color-custom");
    let before = session(&rt).options().1.color;
    rt.state.picker_hex_edit = TextEdit::new("#zzz");
    click(&mut rt, "picker-apply-hex");
    is_in_order(&rt, "color-picker-popover");
    assert!(rt.state.color_picker_open);
    assert_eq!(rt.state.picker_hex_edit.text, "#zzz");
    assert_eq!(session(&rt).options().1.color, before);
    rt.state.picker_hex_edit = TextEdit::new("83f");
    click(&mut rt, "picker-apply-hex");
    assert!(!rt.state.color_picker_open);
    assert_eq!(session(&rt).options().1.color.to_hex(), "#8833FF");
}

/// Each step with a button is one to undo, and the buttons show what is chosen.
#[test]
fn the_buttons_of_every_drawer_do_what_they_say() {
    let mut rt = screen(1600, 900, crowded);
    select(&mut rt, RectF::new(100.0, 100.0, 600.0, 400.0));
    click(&mut rt, "btn-format");
    click(&mut rt, "file-jpg");
    assert_eq!(session(&rt).export_format, ImageFormat::Jpeg);
    let quality = session(&rt).jpeg_quality;
    click(&mut rt, "file-quality-dec");
    assert_eq!(session(&rt).jpeg_quality, quality - 5);
    for _ in 0..30 {
        click(&mut rt, "file-quality-inc");
    }
    assert_eq!(session(&rt).jpeg_quality, 100);
    click(&mut rt, "file-png");
    assert!(rt.find("file-quality-inc").is_none());

    click(&mut rt, "btn-transform");
    click(&mut rt, "xform-cw");
    assert_eq!(session(&rt).picture_dims(), (400, 600));
    click(&mut rt, "xform-reset");
    assert!(session(&rt).transform.is_identity());
    assert!(rt.find("xform-reset").is_none());

    click(&mut rt, "btn-clean-frame");
    assert!(session(&rt).clean_frame);
    click(&mut rt, "frame-pad-48");
    assert_eq!(session(&rt).clean_frame_style.padding, 48);
    click(&mut rt, "btn-clean-frame");
    assert!(rt.find("drawer-clean-frame").is_none());
    assert!(session(&rt).clean_frame, "only the row is closed");

    press(&mut rt, "5");
    assert!(rt.find("drawer-tool-options").is_some());
    click(&mut rt, "opt-redact-Black");
    assert!(rt.find("opt-redact-inc").is_none());
    click(&mut rt, "opt-redact-Blur");
    let strength = session(&rt).tools.blur_radius;
    click(&mut rt, "opt-redact-inc");
    assert!(session(&rt).tools.blur_radius > strength);
}

#[test]
fn the_toolbar_is_in_order_after_a_lot_of_work() {
    let mut rt = screen(1280, 720, crowded);
    select(&mut rt, RectF::new(100.0, 100.0, 600.0, 400.0));
    let tools = ["v", "1", "2", "3", "4", "5", "6", "7", "8", "9", "0"];
    for tool in tools {
        press(&mut rt, tool);
        drag(&mut rt, (200.0, 200.0), (300.0, 280.0));
        rt.wheel_xy(300.0, 300.0, 0.0, 120.0);
        rt.frame(0.0);
        press(&mut rt, "x");
        held(&mut rt, Key::Tab, Mods::NONE);
        click(&mut rt, "btn-sound");
    }
    for _ in 0..12 {
        command(&mut rt, 'z');
    }
    for _ in 0..12 {
        command(&mut rt, 'y');
    }
    rt.update(|state, _| state.dark = Some(false));
    rt.frame(0.0);
    rt.update(|state, _| {
        state.run(Command::Turn(TransformOp::FlipH));
        state.run(Command::Frame);
        state.run(Command::Magnifier);
    });
    rt.frame(0.0);
    is_in_order(&rt, "action-bar");
}

#[test]
fn keys_with_super_are_for_the_desktop() {
    let mut rt = screen(1280, 720, crowded);
    select(&mut rt, RectF::new(100.0, 100.0, 600.0, 400.0));
    let before = work(&rt);
    let keys = [
        Key::Text("2".into()),
        Key::Text(" ".into()),
        Key::Enter,
        Key::Left,
        Key::Escape,
    ];
    for key in keys {
        held(&mut rt, key, Mods::LOGO);
        assert_eq!(work(&rt), before);
    }
}
