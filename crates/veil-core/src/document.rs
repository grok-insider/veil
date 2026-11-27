//! Immutable capture source + editable crop & annotation scene (`Document`)
//! with unlimited undo/redo, 6-color palette, and Clean Frame metadata.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::geometry::{PhysicalRect, Pt, RectF};
use crate::pixel::{CaptureFrame, Rgba8};

/// Compact high-contrast 6-color annotation palette (Fabrials UI 0.12).
pub const PALETTE_6: [Rgba8; 6] = [
    Rgba8::rgb(229, 72, 77),   // Garnet
    Rgba8::rgb(245, 166, 35),  // Amber
    Rgba8::rgb(247, 209, 84),  // Yellow
    Rgba8::rgb(61, 188, 128),  // Verdigris
    Rgba8::rgb(156, 196, 255), // Stormlight
    Rgba8::rgb(242, 242, 242), // Ink White
];

/// Quick stroke width presets (S / M / L).
pub const STROKE_PRESETS: [f32; 3] = [2.0, 3.5, 6.5];

/// The 7 annotation tools + `Select` mode.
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

impl Tool {
    pub const ALL_DRAW: [Tool; 7] = [
        Tool::Arrow,
        Tool::Rect,
        Tool::Freehand,
        Tool::Highlighter,
        Tool::Redact,
        Tool::Text,
        Tool::Step,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Select => "Select",
            Self::Arrow => "Arrow",
            Self::Rect => "Rect",
            Self::Freehand => "Pen",
            Self::Highlighter => "Highlight",
            Self::Redact => "Redact",
            Self::Text => "Text",
            Self::Step => "Step",
        }
    }

    pub const fn key_hint(self) -> &'static str {
        match self {
            Self::Select => "V",
            Self::Arrow => "1",
            Self::Rect => "2",
            Self::Freehand => "3",
            Self::Highlighter => "4",
            Self::Redact => "5",
            Self::Text => "6",
            Self::Step => "7",
        }
    }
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

impl Annotation {
    pub fn set_color(&mut self, new_color: Rgba8) -> bool {
        match self {
            Self::Arrow { color, .. }
            | Self::Rect { color, .. }
            | Self::Freehand { color, .. }
            | Self::Highlighter { color, .. }
            | Self::Text { color, .. }
            | Self::Step { color, .. } => {
                *color = new_color;
                true
            }
            Self::Redact { .. } => false,
        }
    }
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
    /// Ordered annotation stack (z-order) in physical coordinates of `source`.
    pub annotations: Vec<Annotation>,
    pub undo_stack: Vec<Command>,
    pub redo_stack: Vec<Command>,
    /// Optional Clean Frame wrapper (padding + subtle backdrop + soft shadow).
    pub clean_frame: bool,
    pub clean_frame_padding: u32,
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
            clean_frame: false,
            clean_frame_padding: 32,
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

    pub fn replace(&mut self, index: usize, new: Annotation) -> bool {
        let Some(slot) = self.annotations.get_mut(index) else {
            return false;
        };
        let old = std::mem::replace(slot, new.clone());
        if old == new {
            return false;
        }
        self.undo_stack.push(Command::Replace { index, old, new });
        self.redo_stack.clear();
        true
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
    fn undo_redo_replace_and_step_numbering() {
        let mut doc = blank_doc();
        assert_eq!(doc.next_step_number(), 1);
        doc.push(Annotation::Step {
            pos: Pt::new(10.0, 10.0),
            number: 1,
            color: PALETTE_6[0],
            radius: 14.0,
        });
        assert_eq!(doc.next_step_number(), 2);
        doc.push(Annotation::Step {
            pos: Pt::new(40.0, 40.0),
            number: 2,
            color: PALETTE_6[0],
            radius: 14.0,
        });
        assert!(doc.replace(
            0,
            Annotation::Step {
                pos: Pt::new(25.0, 25.0),
                number: 1,
                color: PALETTE_6[4],
                radius: 14.0,
            }
        ));
        assert!(doc.undo());
        assert_eq!(
            doc.annotations[0],
            Annotation::Step {
                pos: Pt::new(10.0, 10.0),
                number: 1,
                color: PALETTE_6[0],
                radius: 14.0,
            }
        );
        assert!(doc.redo());
        assert_eq!(doc.next_step_number(), 3);
    }
}
