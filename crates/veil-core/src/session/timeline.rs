//! One history for the sessions of several screens: what was done is undone in the order in which it
//! was done, on whatever screen that was.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::SelectionSession;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Travel {
    Undo,
    Redo,
}

/// The steps on all screens together. A step has the numbers of the screens it changed: mostly one,
/// and more when what was on the others was put away because of it.
#[derive(Clone, Debug, Default)]
pub struct Timeline(Arc<Mutex<Steps>>);

#[derive(Debug, Default)]
struct Steps {
    done: Vec<Vec<usize>>,
    undone: Vec<Vec<usize>>,
}

impl Timeline {
    /// Goes a step back, or forward again. Returns the screens whose sessions have to do the same.
    pub fn travel(&self, way: Travel) -> Option<Vec<usize>> {
        let steps = &mut *self.steps();
        let (from, to) = match way {
            Travel::Undo => (&mut steps.done, &mut steps.undone),
            Travel::Redo => (&mut steps.undone, &mut steps.done),
        };
        let step = from.pop()?;
        to.push(step.clone());
        Some(step)
    }

    /// Adds a step, and returns what could be redone before it.
    fn add(&self, screen: usize) -> Vec<Vec<usize>> {
        let mut steps = self.steps();
        steps.done.push(vec![screen]);
        std::mem::take(&mut steps.undone)
    }

    /// The last step on `screen` never happened, and `undone` is what could be redone before it.
    fn forget(&self, screen: usize, undone: Vec<Vec<usize>>) {
        let steps = &mut *self.steps();
        let done = &mut steps.done;
        let Some(at) = done.iter().rposition(|step| step.contains(&screen)) else {
            return;
        };
        if at + 1 == done.len() {
            steps.undone = undone;
        }
        done[at].retain(|other| *other != screen);
        if done[at].is_empty() {
            done.remove(at);
        }
    }

    /// The last step, on `screen`, is a part of the first one that was done elsewhere since the one
    /// before it there: more can have followed by the time that `screen` hears of it. What was still
    /// being typed there, and is taken only now, comes before both.
    fn join(&self, screen: usize) {
        let done = &mut self.steps().done;
        let Some(away) = done.pop() else {
            return;
        };
        let typed = done.iter().rev().take_while(|step| **step == away).count();
        let elsewhere = done.len() - typed;
        let before = done[..elsewhere]
            .iter()
            .rposition(|step| step.contains(&screen));
        let cause = before.map_or(0, |before| before + 1);
        if cause < elsewhere {
            done[cause].extend(away);
            done[cause..].rotate_right(typed);
        } else {
            done.push(away);
        }
    }

    fn steps(&self) -> MutexGuard<'_, Steps> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl SelectionSession {
    /// Puts what is done here among what is done on other screens. This one has the number `screen`,
    /// and only goes back or forward when the timeline says so.
    pub fn share_history(&mut self, timeline: Timeline, screen: usize) {
        self.shared = Some((timeline, screen));
    }

    /// Goes a step back, or forward again.
    pub fn travel(&mut self, way: Travel) -> bool {
        match way {
            Travel::Undo => self.undo(),
            Travel::Redo => self.redo(),
        }
    }

    /// Puts everything away because of what was just done on another screen. It is undone together
    /// with that.
    pub fn give_way(&mut self) -> bool {
        let had = self.put_away();
        if had && let Some((timeline, screen)) = &self.shared {
            timeline.join(*screen);
        }
        had
    }

    /// Returns what could be redone on all screens before the step.
    pub(super) fn step_added(&self) -> Vec<Vec<usize>> {
        let shared = self.shared.as_ref();
        shared.map_or_else(Vec::new, |(timeline, screen)| timeline.add(*screen))
    }

    pub(super) fn step_forgotten(&self, undone: Vec<Vec<usize>>) {
        if let Some((timeline, screen)) = &self.shared {
            timeline.forget(*screen, undone);
        }
    }
}
