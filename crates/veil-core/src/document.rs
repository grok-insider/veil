//! Immutable capture source + editable crop & annotation scene (`Document`)
//! with unlimited undo/redo.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::geometry::{PhysicalRect, Pt, RectF};
use crate::pixel::{CaptureFrame, Rgba8};

/// The 7 annotation tools (Phase 1), plus `Select` (Phase 0/1).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tool {
    #[default]
    Select,
    Arrow,
    Rect,
    Freehand,
    Highlighter,
    Redact,
    Text,
    Step,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RedactKind {
    Pixelate { block_px: u32 },
    Blur { radius: u32 },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Annotation {
    Arrow {
        from: Pt,
        to: Pt,
        color: Rgba8,
        width: f32,
    },
    Rect {
        rect: RectF,
        color: Rgba8,
        width: f32,
        filled: bool,
    },
    Freehand {
        points: Vec<Pt>,
        color: Rgba8,
        width: f32,
    },
    Highlighter {
        points: Vec<Pt>,
        color: Rgba8,
        width: f32,
    },
    Redact {
        rect: RectF,
        kind: RedactKind,
    },
    Text {
        pos: Pt,
        text: String,
        color: Rgba8,
        size: f32,
        bg: bool,
    },
    Step {
        pos: Pt,
        number: u32,
        color: Rgba8,
        radius: f32,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Push(Annotation),
    Remove { index: usize, annotation: Annotation },
    Replace { index: usize, old: Annotation, new: Annotation },
}

/// Canonical capture document shared by live overlay preview and 1:1 CPU export.
#[derive(Clone, Debug)]
pub struct Document {
    /// Original full-monitor RGBA pixels (never mutated).
    pub source: Arc<CaptureFrame>,
    /// Selected crop rectangle in physical pixels of `source`.
    pub crop: PhysicalRect,
    /// Ordered annotation stack (z-order).
    pub annotations: Vec<Annotation>,
    pub undo_stack: Vec<Command>,
    pub redo_stack: Vec<Command>,
}

impl Document {
    pub fn new(source: Arc<CaptureFrame>, crop: PhysicalRect) -> Self {
        let clamped = crop.clamped_to(source.width, source.height);
        Self {
            source,
            crop: clamped,
            annotations: Vec::new(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        }
    }

    pub fn push(&mut self, annotation: Annotation) {
        self.annotations.push(annotation.clone());
        self.undo_stack.push(Command::Push(annotation));
        self.redo_stack.clear();
    }

    pub fn remove(&mut self, index: usize) -> Option<Annotation> {
        if index >= self.annotations.len() {
            return None;
        }
        let annotation = self.annotations.remove(index);
        self.undo_stack.push(Command::Remove {
            index,
            annotation: annotation.clone(),
        });
        self.redo_stack.clear();
        Some(annotation)
    }

    pub fn undo(&mut self) -> bool {
        let Some(cmd) = self.undo_stack.pop() else {
            return false;
        };
        match &cmd {
            Command::Push(_) => {
                self.annotations.pop();
            }
            Command::Remove { index, annotation } => {
                let idx = (*index).min(self.annotations.len());
                self.annotations.insert(idx, annotation.clone());
            }
            Command::Replace { index, old, .. } => {
                if let Some(slot) = self.annotations.get_mut(*index) {
                    *slot = old.clone();
                }
            }
        }
        self.redo_stack.push(cmd);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(cmd) = self.redo_stack.pop() else {
            return false;
        };
        match &cmd {
            Command::Push(annotation) => {
                self.annotations.push(annotation.clone());
            }
            Command::Remove { index, .. } => {
                if *index < self.annotations.len() {
                    self.annotations.remove(*index);
                }
            }
            Command::Replace { index, new, .. } => {
                if let Some(slot) = self.annotations.get_mut(*index) {
                    *slot = new.clone();
                }
            }
        }
        self.undo_stack.push(cmd);
        true
    }

    /// Next sequential step number (`1, 2, 3...`).
    pub fn next_step_number(&self) -> u32 {
        self.annotations
            .iter()
            .filter_map(|a| match a {
                Annotation::Step { number, .. } => Some(*number),
                _ => None,
            })
            .max()
            .unwrap_or(0)
            + 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blank_doc() -> Document {
        let frame = Arc::new(CaptureFrame::new(100, 100, vec![0u8; 100 * 100 * 4]).unwrap());
        Document::new(frame, PhysicalRect::new(0, 0, 100, 100))
    }

    #[test]
    fn undo_redo_and_step_numbering() {
        let mut doc = blank_doc();
        assert_eq!(doc.next_step_number(), 1);
        doc.push(Annotation::Step {
            pos: Pt::new(10.0, 10.0),
            number: 1,
            color: Rgba8::rgb(229, 72, 77),
            radius: 14.0,
        });
        assert_eq!(doc.next_step_number(), 2);
        doc.push(Annotation::Step {
            pos: Pt::new(40.0, 40.0),
            number: 2,
            color: Rgba8::rgb(229, 72, 77),
            radius: 14.0,
        });
        assert_eq!(doc.annotations.len(), 2);
        assert!(doc.undo());
        assert_eq!(doc.annotations.len(), 1);
        assert_eq!(doc.next_step_number(), 2);
        assert!(doc.redo());
        assert_eq!(doc.annotations.len(), 2);
        assert_eq!(doc.next_step_number(), 3);
    }
}
