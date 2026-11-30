//! Immutable capture source + editable crop & annotation scene (`Document`)
//! with unlimited undo/redo, 6-color palette, and Clean Frame metadata.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::config::ExportScale;
use crate::geometry::{PhysicalRect, Pt, RectF};
use crate::pixel::{CaptureFrame, Rgba8};

/// How multiple selected regions are composited into one output image.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MultiLayout {
    #[default]
    Spatial,
    StackHorizontal,
    StackVertical,
}

impl MultiLayout {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Spatial => "Map",
            Self::StackHorizontal => "Row",
            Self::StackVertical => "Col",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Spatial => Self::StackHorizontal,
            Self::StackHorizontal => Self::StackVertical,
            Self::StackVertical => Self::Spatial,
        }
    }
}

/// Optional locked aspect ratio preset while dragging or resizing a region.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AspectPreset {
    #[default]
    Free,
    Ratio16x9,
    Ratio4x3,
    Ratio1x1,
}

impl AspectPreset {
    pub const fn ratio(self) -> Option<f32> {
        match self {
            Self::Free => None,
            Self::Ratio16x9 => Some(16.0 / 9.0),
            Self::Ratio4x3 => Some(4.0 / 3.0),
            Self::Ratio1x1 => Some(1.0),
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Free => "Free",
            Self::Ratio16x9 => "16:9",
            Self::Ratio4x3 => "4:3",
            Self::Ratio1x1 => "1:1",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Free => Self::Ratio16x9,
            Self::Ratio16x9 => Self::Ratio4x3,
            Self::Ratio4x3 => Self::Ratio1x1,
            Self::Ratio1x1 => Self::Free,
        }
    }
}

/// Recording output kind (MP4 video or animated GIF).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RecordKind {
    #[default]
    Video,
    Gif,
}

impl RecordKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Video => "MP4",
            Self::Gif => "GIF",
        }
    }

    pub const fn extension(self) -> &'static str {
        match self {
            Self::Video => "mp4",
            Self::Gif => "gif",
        }
    }
}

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

/// The 10 annotation/edit tools + `Select` mode.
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
    Spotlight,
    SmartErase,
    Eraser,
}

impl Tool {
    pub const ALL_DRAW: [Tool; 10] = [
        Tool::Arrow,
        Tool::Rect,
        Tool::Freehand,
        Tool::Highlighter,
        Tool::Redact,
        Tool::Text,
        Tool::Step,
        Tool::Spotlight,
        Tool::SmartErase,
        Tool::Eraser,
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
            Self::Spotlight => "Spot",
            Self::SmartErase => "Heal",
            Self::Eraser => "Eraser",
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
            Self::Spotlight => "8",
            Self::SmartErase => "9",
            Self::Eraser => "E",
        }
    }

    pub const fn tooltip(self) -> &'static str {
        match self {
            Self::Select => "Select & move region or annotations",
            Self::Arrow => "Arrow (hold Shift for 45° snap)",
            Self::Rect => "Rectangle (Shift: square · Tab: fill)",
            Self::Freehand => "Freehand pen (hold Shift for straight line)",
            Self::Highlighter => "Highlighter marker (hold Shift for straight line)",
            Self::Redact => "Redact area (Tab: Pixelate / Blur)",
            Self::Text => "Inline text (Tab: background pill)",
            Self::Step => "Numbered step badge",
            Self::Spotlight => "Spotlight highlight (dims outside)",
            Self::SmartErase => "Smart heal background (seamless pixel fill)",
            Self::Eraser => "Erase canvas annotations (click or drag across)",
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
    /// Highlights `rect` by dimming everything outside all Spotlight rects in the crop.
    Spotlight {
        rect: RectF,
    },
    /// Content-aware border-diffusion fill that seamlessly erases UI text/clutter.
    SmartErase {
        rect: RectF,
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
            Self::Redact { .. } | Self::Spotlight { .. } | Self::SmartErase { .. } => false,
        }
    }

    /// Whether this annotation modifies the underlying frozen pixels directly in CPU preview.
    pub const fn affects_pixels(&self) -> bool {
        matches!(
            self,
            Self::Redact { .. } | Self::Spotlight { .. } | Self::SmartErase { .. }
        )
    }

    /// Concise English label for Select-mode hover/selection preview badges.
    pub const fn kind_label(&self) -> &'static str {
        match self {
            Self::Arrow { .. } => "Arrow",
            Self::Rect { .. } => "Rectangle",
            Self::Freehand { .. } => "Pen",
            Self::Highlighter { .. } => "Highlight",
            Self::Redact { kind, .. } => match kind {
                RedactKind::Pixelate { .. } => "Pixelate",
                RedactKind::Blur { .. } => "Blur",
            },
            Self::Text { .. } => "Text",
            Self::Step { .. } => "Step",
            Self::Spotlight { .. } => "Spotlight",
            Self::SmartErase { .. } => "Heal",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Push(Annotation),
    Remove { index: usize, annotation: Annotation },
    /// Atomic batch deletion (entries sorted ascending by original `index`).
    RemoveBatch(Vec<(usize, Annotation)>),
    Replace { index: usize, old: Annotation, new: Annotation },
}

/// Canonical capture document shared by live overlay preview and 1:1 CPU export.
#[derive(Clone, Debug)]
pub struct Document {
    /// Original full-monitor RGBA pixels (never mutated).
    pub source: Arc<CaptureFrame>,
    /// Primary selected crop rectangle in physical pixels of `source`.
    pub crop: PhysicalRect,
    /// Additional selected regions (when multi-region capture is used).
    pub extra_crops: Vec<PhysicalRect>,
    /// Compositing layout used when `extra_crops` is non-empty.
    pub multi_layout: MultiLayout,
    /// Pixel gap between stacked multi-region snippets.
    pub multi_gap: u32,
    /// Ordered annotation stack (z-order) in physical coordinates of `source`.
    pub annotations: Vec<Annotation>,
    pub undo_stack: Vec<Command>,
    pub redo_stack: Vec<Command>,
    /// Optional Clean Frame wrapper (padding + subtle backdrop + soft shadow).
    pub clean_frame: bool,
    pub clean_frame_padding: u32,
    /// Optional output scale reduction (`Native`, `@1x` for HiDPI, or `50%`).
    pub export_scale: ExportScale,
    /// Capture monitor scale factor (`>= 1.0`), used by `ExportScale::Logical1x`.
    pub source_scale: f32,
}

impl Document {
    pub fn new(source: Arc<CaptureFrame>, crop: PhysicalRect) -> Self {
        let clamped = crop.clamped_to(source.width, source.height);
        Self {
            source,
            crop: clamped,
            extra_crops: Vec::new(),
            multi_layout: MultiLayout::Spatial,
            multi_gap: 12,
            annotations: Vec::new(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            clean_frame: false,
            clean_frame_padding: 32,
            export_scale: ExportScale::Native,
            source_scale: 1.0,
        }
    }

    /// Return all non-empty regions in selection order (`extra_crops` followed by primary `crop`,
    /// or just `[crop]` for standard single-region captures).
    pub fn all_crops(&self) -> Vec<PhysicalRect> {
        let mut out = Vec::with_capacity(self.extra_crops.len() + 1);
        for &r in &self.extra_crops {
            let c = r.clamped_to(self.source.width, self.source.height);
            if !c.is_empty() {
                out.push(c);
            }
        }
        let primary = self.crop.clamped_to(self.source.width, self.source.height);
        if !primary.is_empty() {
            out.push(primary);
        }
        out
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
            Command::RemoveBatch(items) => {
                for (index, annotation) in items {
                    let idx = (*index).min(self.annotations.len());
                    self.annotations.insert(idx, annotation.clone());
                }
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
            Command::RemoveBatch(items) => {
                for (index, _) in items.iter().rev() {
                    if *index < self.annotations.len() {
                        self.annotations.remove(*index);
                    }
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
