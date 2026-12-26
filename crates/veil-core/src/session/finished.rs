//! What is finished and what is still changing, for whoever shows the first as it will be in the file.

use super::{SelectionPhase, SelectionSession};
use crate::document::{Annotation, Document, Layer, MultiLayout};
use crate::geometry::PhysicalRect;

/// The layers that are changing at the moment. They are not in [`SelectionSession::finished`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Changing {
    /// The one that is being moved or resized.
    pub held: Option<u64>,
    /// The text that is being typed.
    pub typed: Option<u64>,
    /// Those that the eraser has touched. They go when the button is let go.
    pub erased: Vec<u64>,
    /// All spotlights, while one of them is made or dragged: together they decide what is dark.
    pub lights: bool,
}

impl Changing {
    pub fn has(&self, layer: &Layer) -> bool {
        self.held == Some(layer.id)
            || self.typed == Some(layer.id)
            || self.erased.contains(&layer.id)
            || (self.lights && is_light(&layer.annotation))
    }
}

/// What [`SelectionSession::finished`] is made from. As long as it is the same, so is the document.
#[derive(Clone, Debug, PartialEq)]
pub struct Finished {
    layers: u64,
    regions: Vec<PhysicalRect>,
    turned: u64,
    layout: MultiLayout,
    pub changing: Changing,
}

impl Finished {
    /// Whether the picture is turned the same way in both, so that what is drawn for one of them is
    /// in the right places for the other.
    pub fn is_turned_like(&self, other: &Self) -> bool {
        self.turned == other.turned
    }
}

fn is_light(annotation: &Annotation) -> bool {
    matches!(annotation, Annotation::Spotlight { .. })
}

impl SelectionSession {
    /// The layers that are changing at the moment.
    fn changing(&self) -> Changing {
        let held = match self.phase {
            SelectionPhase::MovingAnnotation { id }
            | SelectionPhase::ResizingAnnotation { id, .. } => Some(id),
            _ => None,
        };
        let erased = match &self.phase {
            SelectionPhase::Erasing { pending, .. } => pending.clone(),
            _ => Vec::new(),
        };
        let held_light = || {
            held.and_then(|id| self.layer(id))
                .map(|layer| &layer.annotation)
        };
        Changing {
            held,
            typed: self.editing.and_then(|editing| editing.layer),
            erased,
            lights: self
                .draft
                .as_ref()
                .or_else(held_light)
                .is_some_and(is_light),
        }
    }

    /// Tells without much work whether [`SelectionSession::finished`] is still the same.
    pub fn finished_state(&self) -> Finished {
        Finished {
            layers: self.finished_rev,
            regions: self.view.regions.clone(),
            turned: self.transform_rev,
            layout: self.multi_layout,
            changing: self.changing(),
        }
    }

    /// The document without the layers that are changing. The sizes of its texts are left out: they
    /// are found out by drawing them, and nothing looks different for it.
    pub fn finished(&self) -> Document {
        let changing = self.changing();
        let mut doc = self.build_document();
        doc.layers.retain(|layer| !changing.has(layer));
        for layer in &mut doc.layers {
            if let Annotation::Text { extent, .. } = &mut layer.annotation {
                *extent = None;
            }
        }
        doc
    }
}
