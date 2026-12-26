//! What is done on several screens, and undone in the same order.

use super::walk::Dice;
use super::*;

/// The screens of one capture, with what a daemon does for them: there is a region on one at most,
/// and undo goes to where the last step was.
struct Desk {
    timeline: Timeline,
    screens: [SelectionSession; 2],
}

impl Desk {
    fn new() -> Self {
        let timeline = Timeline::default();
        let screens = [0, 1].map(|screen| {
            let mut session = session();
            session.share_history(timeline.clone(), screen);
            session
        });
        Self { timeline, screens }
    }

    fn region(&mut self, on: usize, from: (f32, f32), to: (f32, f32)) {
        self.screens[on].drag(from, to);
        if self.screens[on].has_region() {
            self.screens[1 - on].give_way();
        }
    }

    fn travel(&mut self, way: Travel) -> bool {
        let Some(step) = self.timeline.travel(way) else {
            return false;
        };
        for screen in step {
            assert!(
                self.screens[screen].travel(way),
                "nothing to do on {screen}"
            );
        }
        true
    }

    fn undo(&mut self) -> bool {
        self.travel(Travel::Undo)
    }

    fn redo(&mut self) -> bool {
        self.travel(Travel::Redo)
    }

    /// How wide the region on each of them is, and how many layers there are.
    fn seen(&self) -> [(u32, usize); 2] {
        [0, 1].map(|at| {
            let session = &self.screens[at];
            let width = session.crop.map_or(0, |crop| crop.w as u32);
            (width, session.layers.len())
        })
    }
}

#[test]
fn undo_brings_back_at_once_what_was_put_away_on_another_screen() {
    let mut desk = Desk::new();
    desk.region(0, (100.0, 100.0), (500.0, 400.0));
    desk.screens[0].draw(Tool::Rect, (150.0, 150.0), (250.0, 250.0));
    desk.region(1, (100.0, 100.0), (400.0, 400.0));
    let (first, second) = ([(400, 1), (0, 0)], [(0, 0), (300, 0)]);
    assert_eq!(desk.seen(), second);
    assert!(desk.undo());
    assert_eq!(desk.seen(), first);
    assert!(desk.redo());
    assert_eq!(desk.seen(), second);
    assert!(desk.undo() && desk.undo());
    assert_eq!(desk.seen(), [(400, 0), (0, 0)]);
    assert!(desk.undo());
    assert_eq!(desk.seen(), [(0, 0), (0, 0)]);
    assert!(!desk.undo());
    while desk.redo() {}
    assert_eq!(desk.seen(), second);
}

/// A picture that was asked for may come to another screen than the one that is typed on.
#[test]
fn what_was_being_typed_comes_back_with_its_screen() {
    let mut desk = Desk::new();
    desk.region(0, (100.0, 100.0), (500.0, 400.0));
    desk.screens[0].draw(Tool::Rect, (150.0, 150.0), (250.0, 250.0));
    desk.screens[0].select_tool(Tool::Text);
    desk.screens[0].click((300.0, 300.0));
    let picture = Arc::new(CaptureFrame::blank(20, 20));
    assert!(desk.screens[1].paste_image_layer(picture, None));
    desk.screens[0].commit_text("Some words");
    desk.screens[0].give_way();
    let second = [(0, 0), (1280, 1)];
    assert_eq!(desk.seen(), second);
    assert!(desk.undo());
    assert_eq!(desk.seen(), [(400, 2), (0, 0)]);
    assert!(desk.redo());
    assert_eq!(desk.seen(), second);
    assert!(desk.undo() && desk.undo());
    assert_eq!(desk.seen(), [(400, 1), (0, 0)]);
}

#[test]
fn what_was_left_with_escape_comes_back_from_another_screen_too() {
    let mut desk = Desk::new();
    desk.region(0, (100.0, 100.0), (500.0, 400.0));
    desk.region(1, (100.0, 100.0), (400.0, 400.0));
    desk.screens[1].on_escape();
    assert_eq!(desk.seen(), [(0, 0), (0, 0)]);
    assert!(desk.undo());
    assert_eq!(desk.seen(), [(0, 0), (300, 0)]);
    assert!(desk.undo());
    assert_eq!(desk.seen(), [(400, 0), (0, 0)]);
}

#[test]
fn something_new_ends_what_can_be_redone_on_every_screen() {
    let mut desk = Desk::new();
    desk.region(0, (100.0, 100.0), (500.0, 400.0));
    desk.region(1, (100.0, 100.0), (400.0, 400.0));
    desk.undo();
    desk.screens[0].draw(Tool::Rect, (150.0, 150.0), (250.0, 250.0));
    assert!(!desk.redo());
    assert_eq!(desk.seen(), [(400, 1), (0, 0)]);
}

/// A held arrow key is one step, and a colour that was tried and given up is none.
#[test]
fn steps_are_counted_as_on_a_screen_alone() {
    let mut desk = Desk::new();
    desk.region(1, (100.0, 100.0), (400.0, 400.0));
    let screen = &mut desk.screens[1];
    screen.draw(Tool::Rect, (150.0, 150.0), (250.0, 250.0));
    screen.select_layer(Some(1));
    (0..5).for_each(|_| assert!(screen.nudge(1, 0)));
    screen.begin_options_edit();
    screen.set_color(PALETTE_6[3]);
    screen.end_options_edit(true);
    let steps = std::iter::from_fn(|| desk.undo().then_some(())).count();
    assert_eq!((steps, desk.seen()), (3, [(0, 0), (0, 0)]));
}

#[test]
fn a_colour_that_is_given_up_leaves_what_can_be_redone_elsewhere() {
    let mut desk = Desk::new();
    desk.region(0, (100.0, 100.0), (500.0, 400.0));
    desk.screens[0].draw(Tool::Rect, (150.0, 150.0), (250.0, 250.0));
    desk.region(1, (100.0, 100.0), (400.0, 400.0));
    let second = desk.seen();
    desk.undo();
    let screen = &mut desk.screens[0];
    screen.select_layer(Some(1));
    screen.begin_options_edit();
    screen.set_color(PALETTE_6[3]);
    screen.end_options_edit(true);
    assert!(desk.redo());
    assert_eq!(desk.seen(), second);
}

/// Two images dropped at once: the other screen hears of it when both are there.
#[test]
fn a_screen_gives_way_to_the_first_thing_that_is_done_elsewhere() {
    let mut desk = Desk::new();
    desk.region(0, (100.0, 100.0), (500.0, 400.0));
    for _ in 0..2 {
        desk.screens[1].paste_image_layer(Arc::new(CaptureFrame::blank(40, 20)), None);
    }
    desk.screens[0].give_way();
    assert_eq!(desk.seen(), [(0, 0), (1280, 2)]);
    assert!(desk.undo());
    assert_eq!(desk.seen(), [(0, 0), (1280, 1)]);
    assert!(desk.undo());
    assert_eq!(desk.seen(), [(400, 0), (0, 0)]);
    while desk.redo() {}
    assert_eq!(desk.seen(), [(0, 0), (1280, 2)]);
}

/// Undo and redo go through everything that was to be seen on both screens, wherever it was done.
#[test]
fn every_state_of_both_screens_comes_back() {
    for seed in 0..12 {
        let (mut dice, mut desk) = (Dice(seed), Desk::new());
        let states = |desk: &Desk| [0, 1].map(|screen| desk.screens[screen].state());
        let mut times = vec![states(&desk)];
        let mut now = 0usize;
        for _ in 0..300 {
            let on = dice.below(2);
            let mut place = || (dice.below(1000) as f32, dice.below(600) as f32);
            let (from, to) = (place(), place());
            let what = dice.below(9);
            match what {
                0 | 1 => {
                    assert_eq!(desk.undo(), now > 0);
                    now = now.saturating_sub(1);
                }
                2 => {
                    assert_eq!(desk.redo(), now + 1 < times.len());
                    now = (now + 1).min(times.len() - 1);
                }
                3 => {
                    desk.screens[on].on_escape();
                }
                4 | 5 => desk.region(on, from, to),
                _ => {
                    desk.screens[on].select_tool(dice.of(&DRAWING));
                    desk.region(on, from, to);
                    desk.screens[on].commit_text("Some words");
                    desk.screens[on].select_tool(Tool::Select);
                }
            }
            let seen = states(&desk);
            if what > 2 && seen != times[now] {
                now += 1;
                times.truncate(now);
                times.push(seen.clone());
            }
            assert_eq!(seen, times[now], "seed {seed}");
            assert!(!desk.screens.iter().all(SelectionSession::has_region));
        }
    }
}
