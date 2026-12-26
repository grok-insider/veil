//! Everything on the overlay pressed, typed and dragged in any order. Nothing is connected to it: no
//! browser, no clipboard and no other program.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use rune::{Modifier, WheelEvent};

use super::controls::{crowded, screen};
use super::*;
use crate::overlay::commands::{entries, keycaps};

/// Numbers that look like chance, and are the same every time.
struct Dice(u64);

impl Dice {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let z = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) % n as u64) as usize
    }

    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }

    fn of<T: Clone>(&mut self, some: &[T]) -> T {
        some[self.below(some.len())].clone()
    }
}

type At = (f32, f32);
/// What a pointer does at a place.
type Does = fn(&mut Runtime<OverlayState>, f32, f32);

#[derive(Clone, Debug)]
enum Act {
    Key(KeyEvent),
    KeyUp(KeyEvent),
    Click(String),
    Down(At),
    Up(At),
    Move(At),
    RightClick(At),
    /// So many notches up.
    Wheel(f32, At),
    /// The compositor takes the pointer away.
    Cancel,
    /// An image so wide is pasted.
    Paste(u32),
    /// So many seconds go by.
    Wait(f64),
}

struct Walk {
    rt: Runtime<OverlayState>,
    size: (u32, u32),
    acts: Vec<Act>,
}

impl Walk {
    fn new((width, height): (u32, u32)) -> Self {
        let rt = screen(width, height, |state| {
            crowded(state);
            // Without this it would open the browser.
            state.on_open_url = Some(Arc::new(|_| {}));
            let session = state.session.as_mut().unwrap();
            session.set_windows(fixture::mock_windows());
        });
        Self {
            rt,
            size: (width, height),
            acts: Vec::new(),
        }
    }

    /// One of the combinations in the list, which has no key for the wheel.
    fn keys(&self, dice: &mut Dice) -> Option<KeyEvent> {
        let all: Vec<_> = entries().flat_map(|entry| entry.keys).copied().collect();
        let caps: Vec<&str> = keycaps(dice.of(&all)).collect();
        let (last, held) = caps.split_last()?;
        let ctrl = held.contains(&"Ctrl");
        let mods = Mods {
            shift: held.contains(&"Shift") || dice.one_in(8),
            alt: held.contains(&"Alt"),
            cmd: ctrl,
            ctrl,
            ..Mods::NONE
        };
        let key = match *last {
            "Wheel" => return None,
            "Arrows" => dice.of(&[Key::Left, Key::Right, Key::Up, Key::Down]),
            "Space" => Key::Text(" ".into()),
            "Esc" => Key::Escape,
            "Enter" => Key::Enter,
            "Tab" => Key::Tab,
            "Delete" => Key::Delete,
            "Backspace" => Key::Backspace,
            "PageUp" => Key::PageUp,
            "PageDown" => Key::PageDown,
            "F1" => Key::Function(1),
            // A field would wait for the clipboard.
            "V" if ctrl && self.rt.state.is_typing() => return None,
            typed if ctrl => Key::Command(typed.to_lowercase().chars().next()?),
            typed => Key::Text(typed.to_lowercase()),
        };
        Some(KeyEvent { key, mods })
    }

    /// On something that is drawn or anywhere, sometimes beside the screen.
    fn place(&self, dice: &mut Dice) -> At {
        let session = session(&self.rt);
        let layers = session.layers.iter();
        let drawn: Vec<RectF> = layers
            .filter_map(|layer| session.layer_bounds(layer.id))
            .collect();
        if !drawn.is_empty() && dice.one_in(3) {
            let bounds = dice.of(&drawn);
            let mut along = |from: f32, size: f32| from + size * dice.below(5) as f32 / 4.0;
            return (along(bounds.x, bounds.w), along(bounds.y, bounds.h));
        }
        let mut along = |side: u32| dice.below(side as usize + 40) as f32 - 20.0;
        (along(self.size.0), along(self.size.1))
    }

    fn think_of_something(&self, dice: &mut Dice) -> Option<Act> {
        let key = |key, shift, alt| KeyEvent {
            key,
            mods: Mods {
                shift,
                alt,
                ..Mods::NONE
            },
        };
        Some(match dice.below(100) {
            0..30 => Act::Key(self.keys(dice)?),
            30..50 => {
                let there = self.rt.elements().into_iter().filter(|el| !el.exiting);
                let keys: Vec<String> = there.filter_map(|el| el.key).collect();
                Act::Click(dice.of(&keys))
            }
            50..58 => Act::Down(self.place(dice)),
            58..66 => Act::Up(self.place(dice)),
            66..78 => Act::Move(self.place(dice)),
            78..82 => Act::Wheel(dice.of(&[-3.0, -1.0, 1.0, 1.0, 3.0]), self.place(dice)),
            82..85 => Act::RightClick(self.place(dice)),
            85..90 => {
                let typed = dice.of(&["a", "é", "9", "0", " ", "W", "字"]);
                Act::Key(key(Key::Text(typed.into()), false, false))
            }
            90..93 => {
                let modifier = dice.of(&[Modifier::ShiftLeft, Modifier::AltLeft]);
                let shift = modifier == Modifier::ShiftLeft;
                let pressed = dice.one_in(2);
                let event = |shift, alt| key(Key::Modifier { modifier, pressed }, shift, alt);
                if pressed {
                    Act::Key(event(shift, !shift))
                } else {
                    Act::KeyUp(event(false, false))
                }
            }
            93 => Act::Cancel,
            94 => Act::KeyUp(key(Key::Text(" ".into()), false, false)),
            95 => Act::Paste(8 + dice.below(300) as u32),
            _ => Act::Wait(dice.of(&[0.02, 0.1, 0.5])),
        })
    }

    fn act(&mut self, act: &Act) {
        self.acts.push(act.clone());
        let rt = &mut self.rt;
        match act.clone() {
            Act::Key(event) => {
                rt.key(event);
            }
            Act::KeyUp(event) => {
                rt.key_up(event);
            }
            Act::Click(key) => {
                if let Some(at) = rt.find(&key) {
                    self.point(at, &[Runtime::pointer_down, Runtime::pointer_up]);
                }
            }
            Act::Down(at) => self.point(at, &[Runtime::pointer_down]),
            Act::Up(at) => self.point(at, &[Runtime::pointer_up]),
            Act::Move(at) => self.point(at, &[]),
            Act::RightClick(at) => {
                self.point(at, &[Runtime::secondary_down, Runtime::secondary_up]);
            }
            Act::Wheel(up, (x, y)) => {
                let wheel = WheelEvent::new(0.0, 120.0 * up).ticks(Some(up));
                rt.wheel_event(wheel.at(x, y));
            }
            Act::Cancel => rt.cancel_pointer(),
            Act::Paste(width) => {
                let picture = Arc::new(fixture::synthetic_desktop(width, 90));
                self.on_session(|session| session.paste_image_layer(picture, None));
            }
            Act::Wait(seconds) => {
                rt.frame(seconds);
            }
        }
        self.rt.frame(0.0);
        self.check();
    }

    /// Every step has a frame of its own. When something moves in the frame in which the pointer
    /// comes to it, a runtime without a screen keeps the wrong painting of it.
    fn point(&mut self, (x, y): At, does: &[Does]) {
        self.rt.pointer_move(x, y);
        for one in does {
            self.rt.frame(0.0);
            one(&mut self.rt, x, y);
        }
    }

    fn on_session(&mut self, what: impl FnOnce(&mut SelectionSession) -> bool) {
        self.rt.update(|state, tx| {
            tx.instant();
            state.change(what);
        });
        self.rt.frame(0.0);
    }

    fn check(&self) {
        let session = session(&self.rt);
        let idle = session.phase == SelectionPhase::Idle;
        assert_eq!(idle, session.crop.is_none(), "{:?}", session.phase);
        let has_field = self.rt.find("inline-text-input").is_some();
        assert_eq!(session.editing.is_some(), has_field, "the field for a text");
        if let Some(id) = session.selected {
            assert!(session.layer(id).is_some());
        }
        assert_eq!(
            self.rt.paint_keep_mismatches(),
            0,
            "it would look as before"
        );
        // Without a name it would be taken for another one when something comes or goes before it.
        let all = self.rt.elements();
        let root = all
            .iter()
            .position(|el| el.key.as_deref() == Some("veil-root"));
        let nameless = all
            .iter()
            .filter(|el| el.parent == root && el.key.is_none());
        assert_eq!(nameless.count(), 0);
    }

    /// Undo goes back to the bare screen, and redo to the end again.
    fn there_and_back(&mut self) {
        self.on_session(|session| session.cancel_drag());
        let seen = |rt: &Runtime<OverlayState>| {
            let s = session(rt);
            let regions = (s.crop, s.extra_crops.clone());
            (regions, s.transform, s.resize, s.layers.clone())
        };
        let end = seen(&self.rt);
        let mut steps = 0;
        while session(&self.rt).can_undo() {
            steps += 1;
            self.on_session(|session| session.undo());
            self.check();
        }
        assert_eq!(session(&self.rt).crop, None);
        assert!(session(&self.rt).layers.is_empty());
        for _ in 0..steps {
            self.on_session(|session| session.redo());
            self.check();
        }
        assert!(seen(&self.rt) == end, "not as it was after {steps} steps");
    }

    /// Escape closes one thing after the other, and never gets stuck.
    fn close(&mut self) {
        let most = 30 + session(&self.rt).region_count();
        for _ in 0..most {
            self.rt.state.last_action = None;
            held(&mut self.rt, Key::Escape, Mods::NONE);
            if matches!(self.rt.state.last_action, Some(SessionAction::Cancel)) {
                return;
            }
        }
        panic!("Escape does not close it");
    }
}

const SIZES: [(u32, u32); 4] = [(1280, 720), (1920, 1080), (540, 400), (320, 240)];

/// Whether something goes wrong with these acts.
fn fails(size: (u32, u32), acts: &[Act]) -> bool {
    let all = || {
        let mut walk = Walk::new(size);
        acts.iter().for_each(|act| walk.act(act));
        walk.there_and_back();
        walk.close();
    };
    catch_unwind(AssertUnwindSafe(all)).is_err()
}

/// As few of these acts as it takes to go wrong.
fn shortest(size: (u32, u32), mut acts: Vec<Act>) -> Vec<Act> {
    let mut part = acts.len().div_ceil(2);
    while part > 0 {
        let mut at = 0;
        while at < acts.len() {
            let mut fewer = acts.clone();
            fewer.drain(at..(at + part).min(acts.len()));
            if fails(size, &fewer) {
                acts = fewer;
            } else {
                at += part;
            }
        }
        part /= 2;
    }
    acts
}

fn walk(seed: u64, steps: usize) {
    let mut dice = Dice(seed);
    let size = dice.of(&SIZES);
    let mut walk = Walk::new(size);
    let how = || {
        for _ in 0..steps {
            if let Some(act) = walk.think_of_something(&mut dice) {
                walk.act(&act);
            }
        }
        walk.there_and_back();
        walk.close();
    };
    if catch_unwind(AssertUnwindSafe(how)).is_err() {
        let all = std::mem::take(&mut walk.acts);
        println!("seed {seed}, {} acts", all.len());
        let acts = shortest(size, all);
        panic!("seed {seed} on {size:?}: {acts:#?}");
    }
}

#[test]
fn everything_in_any_order() {
    for seed in 0..3 {
        walk(seed, 40);
    }
}

#[test]
#[ignore = "takes three minutes"]
fn everything_in_any_order_for_long() {
    let start = Instant::now();
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let first = since.as_secs();
    let mut seed = first;
    while start.elapsed() < Duration::from_secs(180) {
        walk(seed, 500);
        seed += 1;
    }
    println!("seeds {first} to {}", seed - 1);
}
