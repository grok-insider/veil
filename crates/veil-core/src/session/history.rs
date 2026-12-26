//! Undo and redo: one history for everything a person does.

use super::SelectionSession;
use super::view::ViewState;
use crate::document::{Annotation, Layer};
use crate::geometry::Affine;

/// Something that was done. It holds the other state and changes places with it, so that undo and
/// redo are the same and nothing is held twice. Layers are in pixels of the picture, turned as it
/// was then: whoever undoes a step has undone the turns after it.
#[derive(Clone, Debug)]
pub(super) enum Change {
    /// A layer came or went. While it is away it is here.
    Presence {
        index: usize,
        away: Option<Box<Layer>>,
    },
    /// A layer looks different.
    Look { other: Box<Layer> },
    /// A layer moved. Only by how much: a long stroke is not held again for it.
    Place { id: u64, dx: f32, dy: f32 },
    /// The layer at `to` was at `from`.
    Order { from: usize, to: usize },
    /// `upright` are the texts as they were: they do not simply turn with the picture.
    View {
        other: ViewState,
        upright: Vec<(u64, Annotation)>,
    },
}

/// What can go on for a while and still be one step: a held arrow key, a turn of the wheel, a drag
/// in the colour picker.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Run {
    MoveLayer(u64),
    LayerSize(u64),
    MoveRegion,
    ResizeRegion,
    OutputSize,
    Options,
}

#[derive(Clone, Debug, Default)]
pub(super) struct History {
    pub(super) done: Vec<Vec<Change>>,
    undone: Vec<Vec<Change>>,
    /// What the last step was, if more of the same belongs to it.
    pub(super) run: Option<Run>,
    /// What could be redone before the last step, here and on all screens together. Such a step can
    /// turn out to be none: a colour that was only tried, or an arrow key there and back.
    before: (Vec<Vec<Change>>, Vec<Vec<usize>>),
}

impl History {
    pub(super) fn end_run(&mut self) {
        self.run = None;
    }

    pub(super) fn steps(&self) -> usize {
        self.done.len()
    }
}

impl SelectionSession {
    pub fn can_undo(&self) -> bool {
        !self.history.done.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.history.undone.is_empty()
    }

    /// Undoes the last step, or gives up the drag that is going on.
    pub fn undo(&mut self) -> bool {
        if self.cancel_drag() {
            return true;
        }
        let Some(step) = self.take_back() else {
            return false;
        };
        self.history.undone.push(step);
        true
    }

    pub fn redo(&mut self) -> bool {
        if self.cancel_drag() {
            return true;
        }
        let Some(mut step) = self.history.undone.pop() else {
            return false;
        };
        for change in &mut step {
            self.toggle(change);
        }
        self.history.done.push(step);
        self.after_travel();
        true
    }

    /// Undoes the last step and returns it.
    fn take_back(&mut self) -> Option<Vec<Change>> {
        let mut step = self.history.done.pop()?;
        for change in step.iter_mut().rev() {
            self.toggle(change);
        }
        self.after_travel();
        Some(step)
    }

    /// The last step never happened: what could be redone before it can be again.
    pub(super) fn forget_step(&mut self) {
        self.take_back();
        let (here, everywhere) = std::mem::take(&mut self.history.before);
        self.history.undone = here;
        self.step_forgotten(everywhere);
    }

    /// Whether everything that can be seen is as it was before the last step.
    fn came_back(&self) -> bool {
        let is_undone = |change: &Change| match change {
            Change::Place { dx, dy, .. } => (*dx, *dy) == (0.0, 0.0),
            Change::Look { other } => self
                .index_of(other.id)
                .is_some_and(|index| self.kept[index] == **other),
            Change::View { other, .. } => {
                let now = &self.view;
                (&other.regions, other.turned, other.size) == (&now.regions, now.turned, now.size)
            }
            Change::Presence { .. } | Change::Order { .. } => false,
        };
        let step = self.history.done.last();
        step.is_some_and(|step| step.iter().all(is_undone))
    }

    fn after_travel(&mut self) {
        self.history.end_run();
        self.shown.last_crop_from_snap = false;
        if self.selected.is_some_and(|id| self.layer(id).is_none()) {
            self.shown.selected = None;
        }
        // Without a region there is no place for a text.
        self.shown.editing = self.editing.filter(|_| self.crop.is_some());
    }

    /// Keeps what was just done as one step, or as more of the last one, unless that leaves everything
    /// as it was.
    pub(super) fn record(&mut self, changes: Vec<Change>, run: Option<Run>) {
        let here = std::mem::take(&mut self.history.undone);
        let same = run.is_some() && self.history.run == run;
        self.history.run = run;
        if let Some(step) = self.history.done.last_mut().filter(|_| same) {
            for change in changes {
                add_to(step, change);
            }
        } else {
            self.history.done.push(changes);
            let everywhere = self.step_added();
            self.history.before = (here, everywhere);
        }
        if self.came_back() {
            self.forget_step();
        }
    }

    /// Goes to the other side of a change.
    pub(super) fn toggle(&mut self, change: &mut Change) {
        match change {
            Change::Presence { index, away } => match away.take() {
                Some(layer) => self.put(*index, *layer),
                None => *away = Some(Box::new(self.take(*index))),
            },
            Change::Look { other } => {
                if let Some(index) = self.index_of(other.id) {
                    std::mem::swap(&mut self.kept[index], other);
                    self.look_at(index);
                }
            }
            Change::Place { id, dx, dy } => {
                (*dx, *dy) = (-*dx, -*dy);
                if let Some(index) = self.index_of(*id) {
                    self.kept[index]
                        .annotation
                        .go(&Affine::moving(f64::from(*dx), f64::from(*dy)));
                    self.look_at(index);
                }
            }
            Change::Order { from, to } => {
                self.move_to(*to, *from);
                std::mem::swap(from, to);
            }
            Change::View { other, upright } => {
                let mut view = std::mem::take(other);
                view.zoom = self.view.zoom;
                *change = self.go_to(view, std::mem::take(upright));
            }
        }
    }
}

/// More of the same belongs to a step.
fn add_to(step: &mut Vec<Change>, change: Change) {
    match (step.last_mut(), change) {
        (
            Some(Change::Place { id, dx, dy }),
            Change::Place {
                id: same,
                dx: more_x,
                dy: more_y,
            },
        ) if *id == same => {
            *dx += more_x;
            *dy += more_y;
        }
        // The step knows already how it was before.
        (Some(Change::Look { other }), Change::Look { other: same }) if other.id == same.id => {}
        (Some(Change::View { .. }), Change::View { .. }) => {}
        (_, change) => step.push(change),
    }
}
