use std::sync::Mutex;

use rune::{Env, Mods, PhysicalKeyCode, Runtime};

use super::*;

/// The windows that a pin asked for.
#[derive(Clone, Default)]
struct Asked(Arc<Mutex<Vec<RectF>>>);

impl Asked {
    fn links(&self) -> PinLinks {
        let asked = self.clone();
        PinLinks {
            place: Some(Arc::new(move |window| asked.0.lock().unwrap().push(window))),
            ..PinLinks::default()
        }
    }

    fn all(&self) -> Vec<RectF> {
        self.0.lock().unwrap().clone()
    }

    /// Where the card is in each of them.
    fn cards(&self) -> Vec<(f32, f32)> {
        let card = |window: &RectF| (window.x + AROUND, window.y + AROUND);
        self.all().iter().map(card).collect()
    }
}

/// A pin of 300 × 200 `at` that place of a screen.
fn pinned(at: (f32, f32), screen: (f32, f32), links: PinLinks) -> PinState {
    let mut pin = PinState::default();
    let image = Arc::new(CaptureFrame::blank(300, 200));
    pin.load(image, Pixels::new(), (300.0, 200.0), at, links);
    pin.screen = screen;
    pin
}

/// A pin that tells nobody.
fn on_screen() -> Runtime<PinState> {
    let image = Arc::new(CaptureFrame::blank(320, 200));
    let mut pin = PinState::default();
    pin.load(
        image,
        Pixels::new(),
        (320.0, 200.0),
        (100.0, 100.0),
        PinLinks::default(),
    );
    let env = Env {
        system_dark: true,
        scale: 1.0,
    };
    let mut rt = Runtime::new(pin, view, (320.0, 200.0), env);
    rt.on_key = Some(on_key);
    rt.frame(0.0);
    rt
}

fn typed(character: &str) -> KeyEvent {
    KeyEvent {
        key: Key::Text(character.into()),
        mods: Mods::default(),
    }
}

/// Press a key, and hold it until it has come this many times more.
fn hold(rt: &mut Runtime<PinState>, key: &KeyEvent, more: u32) {
    rt.key(key.clone());
    rt.frame(0.0);
    for _ in 0..more {
        rt.repeat_key(key.clone());
        rt.frame(0.0);
    }
}

#[test]
fn a_key_that_is_held_makes_it_larger_and_does_nothing_else_twice() {
    let mut rt = on_screen();
    let copy = KeyEvent {
        key: Key::Command('c'),
        mods: Mods::CTRL,
    };
    hold(&mut rt, &copy, 4);
    assert_eq!(rt.state.copied_count, 1);

    hold(&mut rt, &typed("r"), 1);
    assert_eq!((rt.state.base_w, rt.state.base_h), (200.0, 320.0));

    hold(&mut rt, &typed("+"), 1);
    assert!((rt.state.zoom - KEY_STEP * KEY_STEP).abs() < 1e-3);
    hold(&mut rt, &typed("0"), 0);
    assert_eq!(rt.state.zoom, 1.0);
}

#[test]
fn its_keys_are_where_they_are_on_every_keyboard() {
    use PhysicalKeyCode::{Digit0, KeyA, KeyR};
    let is_turned = |rt: &Runtime<PinState>| rt.state.base_w < rt.state.base_h;
    let mut rt = on_screen();
    let press = |rt: &mut Runtime<PinState>, typed: KeyEvent, at| {
        rt.key_with(typed, at, None);
        rt.frame(0.0);
    };
    press(&mut rt, typed("к"), KeyR);
    assert!(is_turned(&rt));
    // A Latin letter is that letter, wherever it is.
    press(&mut rt, typed("r"), KeyA);
    assert!(!is_turned(&rt));
    press(&mut rt, typed("q"), KeyR);
    assert!(!is_turned(&rt));

    rt.state.zoom_by(2.0);
    press(&mut rt, typed("à"), Digit0);
    assert_eq!(rt.state.zoom, 1.0);

    // With the Super key it is for the desktop.
    let mut for_the_desktop = typed("r");
    for_the_desktop.mods = Mods::LOGO;
    press(&mut rt, for_the_desktop, KeyR);
    assert!(!is_turned(&rt));
}

#[test]
fn pin_zoom_opacity_copy_and_close_work_headless() {
    let mut st = PinState::default();
    let frame = Arc::new(CaptureFrame::new(320, 200, vec![40u8; 320 * 200 * 4]).unwrap());
    st.load(
        frame,
        Pixels::new(),
        (320.0, 200.0),
        (100.0, 100.0),
        PinLinks::default(),
    );
    let mut rt = Runtime::new(
        st,
        view,
        (320.0, 200.0),
        Env {
            system_dark: true,
            scale: 1.0,
        },
    );
    rt.on_key = Some(on_key);
    rt.frame(0.0);

    rt.state.zoom_by(1.25);
    assert!((rt.state.zoom - 1.25).abs() < 1e-3);

    rt.state.adjust_opacity(-0.3);
    assert!((rt.state.opacity() - 0.7).abs() < 1e-3);

    rt.key(KeyEvent {
        key: Key::Command('c'),
        mods: Mods {
            cmd: true,
            ctrl: true,
            ..Mods::default()
        },
    });
    rt.frame(0.0);
    assert_eq!(rt.state.copied_count, 1);

    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    rt.frame(0.0);
    assert!(rt.state.closed);
}

/// Whoever tells where the pointer is on the screen is believed, whatever the window says.
#[test]
fn its_window_goes_along_where_the_pointer_is_told() {
    let asked = Asked::default();
    let (moved, requests) = std::sync::mpsc::sync_channel(1);
    let links = PinLinks {
        cursor: Some(Arc::new(move || {
            Some(PinCursor {
                moved: moved.clone(),
                released: Arc::default(),
            })
        })),
        ..asked.links()
    };
    let mut pin = pinned((140.0, 120.0), (2560.0, 1440.0), links);
    let token =
        |pin: &PinState| Arc::clone(&pin.drag.as_ref().unwrap().cursor.as_ref().unwrap().released);
    pin.begin_drag(Pt::new(50.0, 40.0), (316.0, 216.0));
    pin.end_drag(false);
    assert!(pin.drag.is_none());
    assert!(requests.try_recv().is_err());
    pin.begin_drag(Pt::new(50.0, 40.0), (316.0, 216.0));
    for at in [Pt::new(150.0, 80.0), Pt::new(50.0, 40.0)] {
        pin.move_drag(at);
        requests.try_recv().unwrap();
        assert!(pin.cursor_at(&token(&pin), Some(Pt::new(282.0, 192.0)), false));
        assert_eq!((pin.x, pin.y), (240.0, 160.0));
    }
    let first = token(&pin);
    assert_eq!(asked.cards(), [(240.0, 160.0)]);
    pin.move_drag(Pt::new(80.0, 40.0));
    requests.try_recv().unwrap();
    assert!(pin.cursor_at(&first, Some(Pt::new(312.0, 192.0)), false));
    for _ in 0..1000 {
        pin.move_drag(Pt::new(81.0, 41.0));
    }
    pin.end_drag(false);
    requests.try_recv().unwrap();
    assert!(requests.try_recv().is_err());
    assert!(!pin.cursor_at(&first, Some(Pt::new(280.0, 180.0)), false));
    assert!(pin.cursor_at(&first, Some(Pt::new(315.0, 193.0)), true));
    assert_eq!(
        asked.cards(),
        [(240.0, 160.0), (270.0, 160.0), (273.0, 161.0)]
    );
    let repeated = if cfg!(target_os = "linux") {
        Pt::new(81.0, 41.0)
    } else {
        Pt::new(50.0, 40.0)
    };
    pin.begin_drag(repeated, (316.0, 216.0));
    assert_eq!(pin.drag.as_ref().unwrap().hold(), Pt::new(42.0, 32.0));
    pin.move_drag(Pt::new(56.0, 40.0));
    let second = token(&pin);
    assert!(!pin.cursor_at(&first, Some(Pt::new(500.0, 300.0)), true));
    pin.end_drag(true);
    assert!(!pin.cursor_at(&second, Some(Pt::new(500.0, 300.0)), false));
    assert_eq!((pin.x, pin.y), (273.0, 161.0));
}

#[test]
fn a_press_at_the_last_motion_can_be_outside_the_moved_window() {
    use rune::WindowPointerKind::{Down, Move, Up};
    let mut pin = pinned((240.0, 180.0), (2560.0, 1440.0), PinLinks::default());
    let stale = Pt::new(328.0, 218.0);
    let grip = Pt::new(228.0, 158.0);
    pin.regrab = Some((stale, grip));
    assert!(!pin.missed_press(Down, Pt::new(329.0, 218.0)));
    assert!(pin.missed_press(Down, stale));
    assert_eq!(pin.drag.as_ref().unwrap().hold(), Pt::new(220.0, 150.0));
    assert!(pin.missed_press(Move, Pt::new(238.0, 178.0)));
    assert!(pin.missed_press(Up, grip));
    assert_eq!((pin.x, pin.y), (250.0, 200.0));
    pin.begin_drag(grip, (316.0, 216.0));
    assert!(!pin.missed_press(Move, stale));
    assert!(!pin.missed_press(Up, stale));
    assert!(pin.drag.is_some());
}

/// Drag a pin with a compositor that tells where the pointer is in the window, and has each window
/// that is asked for `late` motions after that. It counts from where the window was at the press, or
/// from where it is. Returns the pin, and whether it was drawn where it belongs all the way.
fn dragged(
    from: (f32, f32),
    way: (f32, f32),
    late: usize,
    from_the_press: bool,
) -> (PinState, bool) {
    const MOTIONS: usize = 12;
    let asked = Asked::default();
    let mut pin = pinned(from, (1280.0, 720.0), asked.links());
    let small = pin.small_window();
    let (mut windows, mut right) = (vec![small], true);
    let mut has = small;
    let start = Pt::new(from.0 + 40.0, from.1 + 30.0);
    pin.begin_drag(
        Pt::new(start.x - small.x, start.y - small.y),
        (small.w, small.h),
    );
    for motion in 1..=MOTIONS + late {
        let part = motion.min(MOTIONS) as f32 / MOTIONS as f32;
        let pointer = Pt::new(start.x + way.0 * part, start.y + way.1 * part);
        windows.push(asked.all().last().copied().unwrap_or(small));
        has = windows[motion.saturating_sub(late)];
        let counted = if from_the_press { small } else { has };
        pin.move_drag(Pt::new(pointer.x - counted.x, pointer.y - counted.y));
        let corner = pin.corner_of((has.w, has.h));
        let drawn = (has.x + pin.x - corner.x, has.y + pin.y - corner.y);
        let belongs = (pointer.x - 40.0, pointer.y - 30.0);
        let is_near = |one: (f32, f32), other: (f32, f32)| {
            (one.0 - other.0).abs() < 0.01 && (one.1 - other.1).abs() < 0.01
        };
        // It cannot be drawn outside of the small window.
        right &= is_near((pin.x, pin.y), belongs);
        right &= has == small || is_near(drawn, belongs);
    }
    assert!(has != small, "it had no room");
    pin.end_drag(false);
    let windows = asked.all();
    assert_eq!(windows.len(), 2, "{windows:?}");
    assert_eq!(windows[1], pin.small_window());
    (pin, right)
}

#[test]
fn a_dragged_pin_goes_as_far_as_the_pointer_whoever_counts() {
    for from_the_press in [true, false] {
        for late in 1..12 {
            for (from, way) in [
                ((400.0, 300.0), (100.0, 60.0)),
                ((400.0, 300.0), (-390.0, -290.0)),
                ((0.0, 0.0), (600.0, 400.0)),
                ((900.0, 500.0), (-880.0, 20.0)),
                ((-200.0, 10.0), (300.0, -100.0)),
            ] {
                let what = format!("{from:?} by {way:?}, {late} late, {from_the_press}");
                let (pin, is_right) = dragged(from, way, late, from_the_press);
                assert!(is_right, "{what}");
                let end = (from.0 + way.0, from.1 + way.1);
                assert!(
                    (pin.x - end.0).abs() < 0.01 && (pin.y - end.1).abs() < 0.01,
                    "{what}: it is at {}, {}",
                    pin.x,
                    pin.y
                );
            }
        }
    }
}

#[test]
fn it_is_drawn_where_it_belongs_in_its_large_window() {
    let asked = Asked::default();
    let mut pin = pinned((600.0, 400.0), (1280.0, 720.0), asked.links());
    pin.begin_drag(Pt::new(58.0, 38.0), (316.0, 216.0));
    pin.move_drag(Pt::new(158.0, 88.0));
    let [large] = asked.all()[..] else {
        panic!("it asked for {:?}", asked.all());
    };
    assert_eq!(large, RectF::new(0.0, 0.0, 1280.0, 720.0));
    let env = Env {
        system_dark: true,
        scale: 1.0,
    };
    let card = |pin: PinState, size: (f32, f32)| {
        let mut rt = Runtime::new(pin, view, size, env);
        rt.frame(0.0);
        let elements = rt.elements();
        let card = elements
            .iter()
            .find(|one| one.key.as_deref() == Some("pin-card"));
        let [x, y, ..] = card.expect("there is a card").rect;
        (rt, (x, y))
    };
    // Until that one is there, it stays where it is in the small one.
    let (mut small, at) = card(pin, (316.0, 216.0));
    assert_eq!(at, (AROUND, AROUND));
    let (mut rt, at) = card(std::mem::take(&mut small.state), (1280.0, 720.0));
    assert_eq!(at, (700.0, 450.0));

    // Let go, it is in the same place of the screen in both of them.
    rt.state.end_drag(false);
    let (mut rt, at) = card(std::mem::take(&mut rt.state), (1280.0, 720.0));
    assert_eq!(at, (700.0, 450.0));
    let (_, at) = card(std::mem::take(&mut rt.state), (316.0, 216.0));
    assert_eq!(at, (AROUND, AROUND));
    assert_eq!(asked.cards()[1..], [(700.0, 450.0)]);
}

/// The two windows can be as large as each other, and then nothing tells which of them is there.
#[test]
fn a_pin_as_large_as_its_screen_can_be_dragged_too() {
    let asked = Asked::default();
    let mut pin = PinState::default();
    let image = Arc::new(CaptureFrame::blank(1264, 704));
    pin.load(
        image,
        Pixels::new(),
        (1264.0, 704.0),
        (700.0, 0.0),
        asked.links(),
    );
    pin.screen = (1280.0, 720.0);
    pin.begin_drag(Pt::new(100.0, 100.0), (1280.0, 720.0));
    pin.move_drag(Pt::new(0.0, 50.0));
    let windows = asked.all();
    assert_eq!(windows[0].y, 0.0);
    assert!(
        !drag::is_of_size(windows[0], (1280.0, 720.0)),
        "{windows:?}"
    );
    pin.end_drag(false);
    assert_eq!((pin.x, pin.y), (600.0, -50.0));
    assert_eq!(asked.cards()[1..], [(600.0, -50.0)]);
}

#[test]
fn a_click_that_shakes_does_not_move_it() {
    let asked = Asked::default();
    let mut pin = pinned((600.0, 400.0), (1280.0, 720.0), asked.links());
    pin.begin_drag(Pt::new(50.0, 40.0), (316.0, 216.0));
    pin.move_drag(Pt::new(52.0, 41.0));
    pin.move_drag(Pt::new(49.0, 42.0));
    pin.end_drag(false);
    assert_eq!((pin.x, pin.y), (600.0, 400.0));
    assert!(asked.all().is_empty());
}

#[test]
fn a_drag_that_is_called_off_leaves_it_where_it_was() {
    let asked = Asked::default();
    let mut pin = pinned((600.0, 400.0), (1280.0, 720.0), asked.links());
    pin.begin_drag(Pt::new(50.0, 40.0), (316.0, 216.0));
    pin.move_drag(Pt::new(90.0, 80.0));
    pin.end_drag(true);
    assert_eq!((pin.x, pin.y), (600.0, 400.0));
    assert_eq!(asked.cards()[1..], [(600.0, 400.0)]);
}

/// With nobody to tell how large the screen is.
#[test]
fn on_an_unknown_screen_it_moves_when_it_is_let_go() {
    let asked = Asked::default();
    let mut pin = pinned((600.0, 400.0), (f32::MAX, f32::MAX), asked.links());
    pin.begin_drag(Pt::new(50.0, 40.0), (316.0, 216.0));
    for step in 1..=10 {
        pin.move_drag(Pt::new(50.0 + step as f32 * 10.0, 40.0));
    }
    assert!(asked.all().is_empty());
    pin.end_drag(false);
    assert_eq!(asked.cards(), [(700.0, 400.0)]);
}

#[test]
fn a_held_pin_grows_under_the_pointer() {
    let asked = Asked::default();
    let mut pin = pinned((600.0, 400.0), (1280.0, 720.0), asked.links());
    pin.begin_drag(Pt::new(AROUND + 150.0, AROUND + 50.0), (316.0, 216.0));
    // The pointer is in the middle of its width and a quarter down.
    pin.zoom_by(2.0);
    assert_eq!((pin.x, pin.y), (450.0, 350.0));
    pin.move_drag(Pt::new(AROUND + 250.0, AROUND + 50.0));
    assert_eq!((pin.x, pin.y), (550.0, 350.0));
    assert_eq!(asked.all().len(), 1, "its window moved");
    pin.end_drag(false);
    let window = window_around((550.0, 350.0), (600.0, 400.0));
    assert_eq!(asked.all()[1..], [window]);
}

/// Only where the pointer has gone to another screen does the pin have to go there too.
#[test]
fn a_pin_that_is_let_go_beside_its_screen_says_so() {
    let dropped = Arc::new(Mutex::new(Vec::new()));
    let links = PinLinks {
        dropped: Some(Arc::new({
            let dropped = Arc::clone(&dropped);
            move |pointer, hold| dropped.lock().unwrap().push((pointer, hold))
        })),
        ..Asked::default().links()
    };
    let mut pin = pinned((900.0, 400.0), (1280.0, 720.0), links);
    let mut drag = |x, is_cancelled| {
        let small = pin.small_window();
        pin.begin_drag(Pt::new(910.0 - small.x, 420.0 - small.y), (316.0, 216.0));
        pin.move_drag(Pt::new(x - small.x, 420.0 - small.y));
        pin.end_drag(is_cancelled);
        let at = (pin.x, pin.y);
        pin.arrive((1280.0, 720.0), (900.0, 400.0));
        at
    };
    assert_eq!(drag(1279.0, false), (1232.0, 400.0));
    drag(1300.0, true);
    assert_eq!(dropped.lock().unwrap().len(), 0);
    drag(1300.0, false);
    assert_eq!(
        dropped.lock().unwrap()[..],
        [(Pt::new(1300.0, 420.0), Pt::new(10.0, 20.0))]
    );
}

#[test]
fn a_ghost_is_as_see_through_as_it_was_when_it_is_none_any_more() {
    let mut pin = PinState::default();
    pin.adjust_opacity(-0.4);
    pin.set_click_through(true);
    pin.set_click_through(true);
    assert_eq!(pin.opacity(), GHOST_OPACITY);
    pin.set_click_through(false);
    assert!((pin.opacity() - 0.6).abs() < 1e-3);
    pin.adjust_opacity(-0.3);
    pin.set_click_through(true);
    assert!((pin.opacity() - 0.3).abs() < 1e-3);
}

/// Its window ends a little beside the card, and cuts off what does not fit.
#[test]
fn all_buttons_of_a_small_pin_can_be_pressed() {
    let sides = [48.0, 64.0, 91.0, 92.0, 150.0, 170.0, 171.0, 300.0];
    for (width, height) in sides
        .iter()
        .flat_map(|side| [(*side, 48.0), (*side, 300.0)])
    {
        let mut pin = PinState::default();
        let image = Arc::new(CaptureFrame::blank(width as u32, height as u32));
        pin.load(
            image,
            Pixels::new(),
            (width, height),
            (0.0, 0.0),
            PinLinks::default(),
        );
        pin.hovered = true;
        let window = (width + 2.0 * AROUND, height + 2.0 * AROUND);
        let env = Env {
            system_dark: true,
            scale: 1.0,
        };
        let mut rt = theme::runtime(pin, view, window, env);
        rt.frame(0.0);
        let elements = rt.elements();
        let area = |key: &str| {
            let one = elements.iter().find(|one| one.key.as_deref() == Some(key));
            one.unwrap_or_else(|| panic!("there is no {key} on {width} × {height}"))
                .rect
        };
        let keys = [
            "pin-hud",
            "pin-rotate",
            "pin-ghost",
            "pin-copy",
            "pin-close",
        ];
        for (n, key) in keys.iter().enumerate() {
            let [x, y, w, h] = area(key);
            assert!(
                x >= 0.0 && y >= 0.0 && x + w <= window.0 && y + h <= window.1,
                "{key} of {width} × {height} is at {x}, {y}, {w} × {h}"
            );
            for other in keys[1..n.max(1)].iter() {
                let [left, top, across, down] = area(other);
                let is_beside = x >= left + across || left >= x + w;
                let is_below = y >= top + down || top >= y + h;
                assert!(is_beside || is_below, "{key} is over {other} on {width}");
            }
        }
        let is_said = elements
            .iter()
            .any(|one| one.text.as_deref() == Some("100% · 100%"));
        assert_eq!(is_said, width >= 171.0, "{width} × {height}");
    }
}

/// Another screen beside its own shows nothing of it.
#[cfg(target_os = "linux")]
#[test]
fn a_pin_can_always_be_taken_hold_of() {
    let mut pin = pinned((400.0, 100.0), (1280.0, 720.0), PinLinks::default());
    let mut drag = |dx: f32, dy: f32| {
        pin.begin_drag(Pt::new(10.0, 10.0), (316.0, 216.0));
        pin.move_drag(Pt::new(10.0 + dx, 10.0 + dy));
        pin.end_drag(false);
        (pin.x, pin.y)
    };
    assert_eq!(drag(3000.0, 0.0), (1232.0, 100.0));
    assert_eq!(drag(0.0, 3000.0), (1232.0, 672.0));
    assert_eq!(drag(-3000.0, -3000.0), (-252.0, -152.0));
    assert_eq!(drag(300.0, 200.0), (48.0, 48.0));

    // Made smaller where little of it is left, or turned.
    assert_eq!(drag(-3000.0, 0.0), (-252.0, 48.0));
    pin.zoom_by(0.5);
    assert_eq!((pin.x, pin.current_size().0), (-102.0, 150.0));
    pin.rotate_cw();
    assert!(pin.x + pin.current_size().0 >= SHORTEST_SIDE);
}

#[test]
fn a_pin_comes_along_when_its_screen_changes() {
    let mut pin = pinned((1800.0, 900.0), (2560.0, 1440.0), PinLinks::default());
    assert!(!pin.stay_in((2559.6, 1440.0)));
    assert_eq!((pin.x, pin.y), (1800.0, 900.0));
    assert!(pin.stay_in((1280.0, 720.0)));
    assert_eq!((pin.x, pin.y), (980.0, 520.0));
    assert!(!pin.stay_in((1280.0, 720.0)));
}

#[test]
fn a_new_pin_keeps_the_proportions_of_its_image() {
    let large = (2560.0, 1440.0);
    for (width, height, scale, screen, size) in [
        (320, 200, 1.0, large, (320.0, 200.0)),
        (320, 200, 2.0, large, (160.0, 100.0)),
        (1000, 1000, 1.0, large, (900.0, 900.0)),
        (2560, 1440, 1.0, large, (1400.0, 787.5)),
        (4500, 300, 1.0, large, (1400.0, 93.333_336)),
        (600, 9000, 1.0, large, (60.0, 900.0)),
        (300, 6, 1.0, large, (300.0, 6.0)),
        (2560, 1440, 2.0, (1280.0, 720.0), (1280.0, 720.0)),
        (1000, 1000, 1.0, (1280.0, 720.0), (720.0, 720.0)),
        (1000, 250, 1.0, (600.0, 1000.0), (600.0, 150.0)),
    ] {
        let image = CaptureFrame::blank(width, height);
        let first = first_size(&image, scale, screen);
        assert_eq!(first, size, "{width} × {height} on {screen:?}");
    }
    // There is always room for the buttons.
    assert_eq!(card_size((300.0, 6.0), 1.0), (300.0, 48.0));
    assert_eq!(card_size((300.0, 200.0), 0.5), (150.0, 100.0));
}

#[test]
fn a_new_pin_is_as_sharp_as_the_screen() {
    for scale in [1.0, 1.25, 4.0 / 3.0, 1.5, 1.6, 2.0] {
        for (width, height) in [(501, 333), (640, 481), (37, 333), (20, 11)] {
            let image = Arc::new(CaptureFrame::blank(width, height));
            let size = first_size(&image, scale, (2000.0, 1400.0));
            let mut pin = PinState::default();
            pin.load(
                image,
                Pixels::new(),
                size,
                (10.0, 10.0),
                PinLinks::default(),
            );
            let env = Env {
                system_dark: true,
                scale,
            };
            let mut rt = Runtime::new(pin, view, (700.0, 600.0), env);
            rt.frame(0.0);
            let pixels = |key: &str| {
                let elements = rt.elements();
                let mut elements = elements.iter();
                let element = elements.find(|element| element.key.as_deref() == Some(key));
                element.expect("it is there").rect.map(|at| at * scale)
            };
            let is_whole = |at: f32| (at - at.round()).abs() < 0.01;
            let [x, y, w, h] = pixels("pin-image");
            assert!(
                (w - width as f32).abs() < 0.01 && (h - height as f32).abs() < 0.01,
                "{width} × {height} is {w} × {h} at {scale}"
            );
            // In the middle of a card that is larger, both of its sides are rounded alike.
            let [left, top, across, down] = pixels("pin-card");
            assert!(is_whole(left) && is_whole(top), "{left}, {top} at {scale}");
            assert!(is_whole(x) || across > w, "{x} at {scale}");
            assert!(is_whole(y) || down > h, "{y} at {scale}");
        }
    }
}

#[test]
fn a_pin_appears_where_all_of_it_can_be_seen() {
    let screen = (1280.0, 720.0);
    let place = |at| place_on(at, (400.0, 300.0), screen);
    assert_eq!(place((200.0, 100.0)), (200.0, 100.0));
    assert_eq!(place((1000.0, 700.0)), (880.0, 420.0));
    assert_eq!(place((-3000.0, 9000.0)), (0.0, 420.0));
    assert_eq!(place_on((50.0, 50.0), screen, screen), (0.0, 0.0));
    assert_eq!(place_on((50.0, 50.0), (1500.0, 48.0), screen), (0.0, 50.0));
}

#[test]
fn a_pin_moved_to_a_smaller_screen_is_whole_on_it() {
    let asked = Asked::default();
    let mut pin = pinned((2200.0, 40.0), (2560.0, 1440.0), asked.links());
    pin.fit_into((1920.0, 1080.0));
    pin.fit_into((200.0, 100.0));
    // There is nothing better than its top left corner for one that cannot be any smaller.
    pin.fit_into((100.0, 60.0));
    assert_eq!(
        asked.all(),
        [
            window_around((1620.0, 40.0), (300.0, 200.0)),
            window_around((50.0, 0.0), (150.0, 100.0)),
            window_around((0.0, 0.0), (150.0, 100.0)),
        ]
    );
}
