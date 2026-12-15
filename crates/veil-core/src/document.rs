//! Immutable capture source + editable crop, image transform/resize,
//! ordered annotation & pasted image layers (`Layer`) with unlimited undo/redo,
//! 6-color palette, and Clean Frame metadata.

use std::sync::Arc;

use crate::config::{ExportScale, FramePreset, ImageFormat};
use crate::geometry::{PhysicalRect, Pt, RectF};
use crate::pixel::{CaptureFrame, Rgba8};

/// How multiple selected regions are composited into one output image.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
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
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AspectPreset {
    #[default]
    Free,
    Ratio1x1,
    Ratio4x3,
    Ratio16x9,
    Ratio9x16,
}

impl AspectPreset {
    pub const ALL: [AspectPreset; 5] = [
        AspectPreset::Free,
        AspectPreset::Ratio1x1,
        AspectPreset::Ratio4x3,
        AspectPreset::Ratio16x9,
        AspectPreset::Ratio9x16,
    ];

    pub const fn ratio(self) -> Option<f32> {
        match self {
            Self::Free => None,
            Self::Ratio1x1 => Some(1.0),
            Self::Ratio4x3 => Some(4.0 / 3.0),
            Self::Ratio16x9 => Some(16.0 / 9.0),
            Self::Ratio9x16 => Some(9.0 / 16.0),
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Free => "Free",
            Self::Ratio1x1 => "1:1",
            Self::Ratio4x3 => "4:3",
            Self::Ratio16x9 => "16:9",
            Self::Ratio9x16 => "9:16",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Free => Self::Ratio16x9,
            Self::Ratio16x9 => Self::Ratio4x3,
            Self::Ratio4x3 => Self::Ratio1x1,
            Self::Ratio1x1 => Self::Ratio9x16,
            Self::Ratio9x16 => Self::Free,
        }
    }
}

/// Recording output kind (MP4 video or animated GIF).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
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

/// Discrete D4 transform operation applied to the captured image + layers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransformOp {
    RotateCw,
    RotateCcw,
    FlipH,
    FlipV,
}

impl TransformOp {
    pub const fn inverse(self) -> Self {
        match self {
            Self::RotateCw => Self::RotateCcw,
            Self::RotateCcw => Self::RotateCw,
            Self::FlipH => Self::FlipH,
            Self::FlipV => Self::FlipV,
        }
    }

    pub const fn swaps_axes(self) -> bool {
        matches!(self, Self::RotateCw | Self::RotateCcw)
    }
}

/// Canonical dihedral D4 transform state (`flip_h` applied first, then `quarter_turns * 90°` CW).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImageTransform {
    /// Clockwise 90-degree turns (`0..4`).
    pub quarter_turns: u8,
    /// Horizontal mirror applied before rotation.
    pub flip_h: bool,
}

impl ImageTransform {
    pub const IDENTITY: Self = Self {
        quarter_turns: 0,
        flip_h: false,
    };

    pub const fn is_identity(self) -> bool {
        self.quarter_turns.is_multiple_of(4) && !self.flip_h
    }

    pub const fn swaps_axes(self) -> bool {
        (self.quarter_turns % 2) == 1
    }

    /// Compose `op` AFTER `self` (`op ∘ self`) in exact D4 group algebra.
    pub const fn compose(self, op: TransformOp) -> Self {
        let k = self.quarter_turns % 4;
        let f = self.flip_h;
        match op {
            TransformOp::RotateCw => Self {
                quarter_turns: (k + 1) % 4,
                flip_h: f,
            },
            TransformOp::RotateCcw => Self {
                quarter_turns: (k + 3) % 4,
                flip_h: f,
            },
            TransformOp::FlipH => Self {
                quarter_turns: (4 - k) % 4,
                flip_h: !f,
            },
            TransformOp::FlipV => Self {
                quarter_turns: (6 - k) % 4,
                flip_h: !f,
            },
        }
    }

    pub const fn transformed_dims(self, w: u32, h: u32) -> (u32, u32) {
        if self.swaps_axes() { (h, w) } else { (w, h) }
    }
}

/// High-quality output resize target (supports both enlarging and shrinking).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ImageResize {
    #[default]
    Original,
    ScalePercent(u16),
    Custom {
        width: u32,
        height: u32,
    },
}

impl ImageResize {
    pub fn clamped(self) -> Self {
        match self {
            Self::Original => Self::Original,
            Self::ScalePercent(pct) => {
                let p = pct.clamp(25, 400);
                if p == 100 {
                    Self::Original
                } else {
                    Self::ScalePercent(p)
                }
            }
            Self::Custom { width, height } => Self::Custom {
                width: width.clamp(16, 8192),
                height: height.clamp(16, 8192),
            },
        }
    }

    pub fn label(self) -> String {
        match self {
            Self::Original => "100%".into(),
            Self::ScalePercent(pct) => format!("{pct}%"),
            Self::Custom { width, height } => format!("{width}×{height}"),
        }
    }

    /// Resolve the final pixel dimensions after applying `ImageResize` and `ExportScale`.
    pub fn resolve_dimensions(
        self,
        src_w: u32,
        src_h: u32,
        export_scale: ExportScale,
        source_scale: f32,
    ) -> (u32, u32) {
        let w0 = src_w.max(1);
        let h0 = src_h.max(1);
        let (rw, rh) = match self.clamped() {
            Self::Original => (w0, h0),
            Self::ScalePercent(pct) => (
                ((w0 as f64 * f64::from(pct)) / 100.0).round().clamp(16.0, 8192.0) as u32,
                ((h0 as f64 * f64::from(pct)) / 100.0).round().clamp(16.0, 8192.0) as u32,
            ),
            Self::Custom { width, height } => (width, height),
        };
        if !matches!(self.clamped(), Self::Original) {
            return (rw, rh);
        }
        let scale_div = match export_scale {
            ExportScale::Native => 1.0f32,
            ExportScale::Logical1x => source_scale.max(1.0),
            ExportScale::Half => 2.0,
        };
        if scale_div > 1.05 {
            let tw = ((rw as f32) / scale_div).round().max(1.0) as u32;
            let th = ((rh as f32) / scale_div).round().max(1.0) as u32;
            (tw.min(rw), th.min(rh))
        } else {
            (rw, rh)
        }
    }
}

/// Full styling configuration for Clean Frame presentation wrapper.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CleanFrameStyle {
    pub preset: FramePreset,
    pub custom_color: Rgba8,
    pub padding: u32,
    pub corner_radius: u32,
    pub shadow: bool,
}

impl Default for CleanFrameStyle {
    fn default() -> Self {
        Self {
            preset: FramePreset::Carbon,
            custom_color: Rgba8::rgb(24, 27, 34),
            padding: 32,
            corner_radius: 8,
            shadow: true,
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

/// Shape kind for `Tool::Rect` (rectangle or ellipse/circle).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShapeKind {
    #[default]
    Rect,
    Ellipse,
}

impl ShapeKind {
    pub const fn toggled(self) -> Self {
        match self {
            Self::Rect => Self::Ellipse,
            Self::Ellipse => Self::Rect,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Rect => "Rect",
            Self::Ellipse => "Ellipse",
        }
    }
}

/// Fill treatment for shape annotations.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FillStyle {
    #[default]
    Outline,
    Tinted,
    Solid,
}

impl FillStyle {
    pub const fn next(self) -> Self {
        match self {
            Self::Outline => Self::Tinted,
            Self::Tinted => Self::Solid,
            Self::Solid => Self::Outline,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Outline => "Outline",
            Self::Tinted => "Tint",
            Self::Solid => "Solid",
        }
    }
}

/// Background badge mode for text annotations.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextBg {
    None,
    #[default]
    DarkPill,
    TintedPill,
}

impl TextBg {
    pub const fn next(self) -> Self {
        match self {
            Self::None => Self::DarkPill,
            Self::DarkPill => Self::TintedPill,
            Self::TintedPill => Self::None,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::DarkPill => "Dark",
            Self::TintedPill => "Tint",
        }
    }
}

/// The 11 annotation/edit tools + `Select` mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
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
    Eyedropper,
}

impl Tool {
    pub const ALL_DRAW: [Tool; 11] = [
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
        Tool::Eyedropper,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Select => "Select",
            Self::Arrow => "Arrow",
            Self::Rect => "Shape",
            Self::Freehand => "Pen",
            Self::Highlighter => "Highlight",
            Self::Redact => "Redact",
            Self::Text => "Text",
            Self::Step => "Step",
            Self::Spotlight => "Spot",
            Self::SmartErase => "Heal",
            Self::Eraser => "Eraser",
            Self::Eyedropper => "Pick",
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
            Self::Eyedropper => "I",
        }
    }

    pub const fn tooltip(self) -> &'static str {
        match self {
            Self::Select => "Select & move region or layers",
            Self::Arrow => "Arrow (Shift: 45° · options: double / dashed)",
            Self::Rect => "Shape (Shift: square/circle · Tab: fill style)",
            Self::Freehand => "Freehand pen (Shift: straight line)",
            Self::Highlighter => "Highlighter marker (Shift: straight line)",
            Self::Redact => "Redact area (Tab: Pixelate / Blur / Black)",
            Self::Text => "Inline text (Tab: background pill)",
            Self::Step => "Numbered step badge",
            Self::Spotlight => "Spotlight highlight (dims outside)",
            Self::SmartErase => "Smart heal background (seamless pixel fill)",
            Self::Eraser => "Erase canvas layers (click or drag across)",
            Self::Eyedropper => "Color picker — sample pixel color & copy hex",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RedactKind {
    Pixelate { block_px: u32 },
    Blur { radius: u32 },
    Solid { color: Rgba8 },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Annotation {
    Arrow {
        from: Pt,
        to: Pt,
        color: Rgba8,
        width: f32,
        double_headed: bool,
        dashed: bool,
    },
    Rect {
        rect: RectF,
        color: Rgba8,
        width: f32,
        fill: FillStyle,
        corner_radius: f32,
        dashed: bool,
        shape: ShapeKind,
    },
    Freehand {
        points: Vec<Pt>,
        color: Rgba8,
        width: f32,
        opacity: f32,
    },
    Highlighter {
        points: Vec<Pt>,
        color: Rgba8,
        width: f32,
        opacity: f32,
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
        bg: TextBg,
        mono: bool,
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
        dim_opacity: f32,
    },
    /// Content-aware border-diffusion fill that seamlessly erases UI text/clutter.
    SmartErase {
        rect: RectF,
    },
    /// Movable, resizable pasted/dropped image layer.
    Image {
        rect: RectF,
        frame: Arc<CaptureFrame>,
        opacity: f32,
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
            Self::Redact {
                kind: RedactKind::Solid { color },
                ..
            } => {
                *color = new_color;
                true
            }
            Self::Redact { .. }
            | Self::Spotlight { .. }
            | Self::SmartErase { .. }
            | Self::Image { .. } => false,
        }
    }

    pub fn color(&self) -> Option<Rgba8> {
        match self {
            Self::Arrow { color, .. }
            | Self::Rect { color, .. }
            | Self::Freehand { color, .. }
            | Self::Highlighter { color, .. }
            | Self::Text { color, .. }
            | Self::Step { color, .. } => Some(*color),
            Self::Redact {
                kind: RedactKind::Solid { color },
                ..
            } => Some(*color),
            _ => None,
        }
    }

    /// Whether this annotation modifies the underlying frozen pixels directly in CPU preview.
    pub const fn affects_pixels(&self) -> bool {
        matches!(
            self,
            Self::Redact {
                kind: RedactKind::Pixelate { .. } | RedactKind::Blur { .. },
                ..
            } | Self::Spotlight { .. }
                | Self::SmartErase { .. }
        )
    }

    /// Concise English label for Select-mode hover/selection preview badges.
    pub const fn kind_label(&self) -> &'static str {
        match self {
            Self::Arrow { .. } => "Arrow",
            Self::Rect { shape, .. } => match shape {
                ShapeKind::Rect => "Rectangle",
                ShapeKind::Ellipse => "Ellipse",
            },
            Self::Freehand { .. } => "Pen",
            Self::Highlighter { .. } => "Highlight",
            Self::Redact { kind, .. } => match kind {
                RedactKind::Pixelate { .. } => "Pixelate",
                RedactKind::Blur { .. } => "Blur",
                RedactKind::Solid { .. } => "Blackout",
            },
            Self::Text { .. } => "Text",
            Self::Step { .. } => "Step",
            Self::Spotlight { .. } => "Spotlight",
            Self::SmartErase { .. } => "Heal",
            Self::Image { .. } => "Image",
        }
    }

    /// Concise descriptive summary for the Layers panel.
    pub fn display_summary(&self) -> String {
        match self {
            Self::Text { text, .. } => {
                let preview: String = text.chars().take(16).collect();
                if text.chars().count() > 16 {
                    format!("Text · \"{preview}…\"")
                } else {
                    format!("Text · \"{preview}\"")
                }
            }
            Self::Step { number, .. } => format!("Step #{number}"),
            Self::Image { rect, .. } => {
                format!("Image · {}×{}", rect.w.round() as u32, rect.h.round() as u32)
            }
            Self::Arrow { double_headed, .. } => {
                if *double_headed {
                    "Double Arrow".into()
                } else {
                    "Arrow".into()
                }
            }
            _ => self.kind_label().into(),
        }
    }
}

/// Ordered layer entry in `Document` and `SelectionSession`.
#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    pub id: u64,
    pub visible: bool,
    pub locked: bool,
    pub opacity: f32,
    pub annotation: Annotation,
}

impl Layer {
    pub fn new(id: u64, annotation: Annotation) -> Self {
        Self {
            id,
            visible: true,
            locked: false,
            opacity: 1.0,
            annotation,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Push(Layer),
    Remove {
        index: usize,
        layer: Layer,
    },
    /// Atomic batch deletion (entries sorted ascending by original `index`).
    RemoveBatch(Vec<(usize, Layer)>),
    Replace {
        index: usize,
        old: Layer,
        new: Layer,
    },
    Reorder {
        from: usize,
        to: usize,
    },
    Transform {
        op: TransformOp,
        old_crop: RectF,
        new_crop: RectF,
        old_source_crop: Option<PhysicalRect>,
        new_source_crop: Option<PhysicalRect>,
    },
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
    /// Ordered layer stack (bottom → top Z-order) in physical coordinates of cropped output.
    pub layers: Vec<Layer>,
    pub next_layer_id: u64,
    pub undo_stack: Vec<Command>,
    pub redo_stack: Vec<Command>,
    /// Whole-image rotation & flip applied before drawing layers.
    pub transform: ImageTransform,
    /// Optional high-quality resize (enlarge/shrink) applied on export.
    pub resize: ImageResize,
    /// Optional Clean Frame wrapper (padding + gradient backdrop + soft shadow).
    pub clean_frame: bool,
    pub clean_frame_padding: u32,
    pub clean_frame_style: CleanFrameStyle,
    /// Optional output scale reduction (`Native`, `@1x` for HiDPI, or `50%`).
    pub export_scale: ExportScale,
    /// Capture monitor scale factor (`>= 1.0`), used by `ExportScale::Logical1x`.
    pub source_scale: f32,
    /// Optional per-document output format override.
    pub export_format: Option<ImageFormat>,
    pub jpeg_quality: Option<u8>,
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
            layers: Vec::new(),
            next_layer_id: 1,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            transform: ImageTransform::IDENTITY,
            resize: ImageResize::Original,
            clean_frame: false,
            clean_frame_padding: 32,
            clean_frame_style: CleanFrameStyle::default(),
            export_scale: ExportScale::Native,
            source_scale: 1.0,
            export_format: None,
            jpeg_quality: None,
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

    pub fn effective_clean_frame_style(&self) -> CleanFrameStyle {
        let mut s = self.clean_frame_style;
        if s.padding == 32 && self.clean_frame_padding != 32 {
            s.padding = self.clean_frame_padding;
        }
        s
    }

    pub fn push(&mut self, annotation: Annotation) {
        let id = self.next_layer_id;
        self.next_layer_id += 1;
        let layer = Layer::new(id, annotation);
        self.layers.push(layer.clone());
        self.undo_stack.push(Command::Push(layer));
        self.redo_stack.clear();
    }

    pub fn remove(&mut self, index: usize) -> Option<Layer> {
        if index >= self.layers.len() {
            return None;
        }
        let layer = self.layers.remove(index);
        self.undo_stack.push(Command::Remove {
            index,
            layer: layer.clone(),
        });
        self.redo_stack.clear();
        Some(layer)
    }

    pub fn replace(&mut self, index: usize, new_ann: Annotation) -> bool {
        let Some(slot) = self.layers.get_mut(index) else {
            return false;
        };
        let old = slot.clone();
        let mut new = old.clone();
        new.annotation = new_ann;
        if old == new {
            return false;
        }
        *slot = new.clone();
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
                self.layers.pop();
            }
            Command::Remove { index, layer } => {
                let idx = (*index).min(self.layers.len());
                self.layers.insert(idx, layer.clone());
            }
            Command::RemoveBatch(items) => {
                for (index, layer) in items {
                    let idx = (*index).min(self.layers.len());
                    self.layers.insert(idx, layer.clone());
                }
            }
            Command::Replace { index, old, .. } => {
                if let Some(slot) = self.layers.get_mut(*index) {
                    *slot = old.clone();
                }
            }
            Command::Reorder { from, to } => {
                if *to < self.layers.len() && *from < self.layers.len() {
                    let item = self.layers.remove(*to);
                    self.layers.insert(*from, item);
                }
            }
            Command::Transform { op, .. } => {
                self.transform = self.transform.compose(op.inverse());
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
            Command::Push(layer) => {
                self.layers.push(layer.clone());
            }
            Command::Remove { index, .. } => {
                if *index < self.layers.len() {
                    self.layers.remove(*index);
                }
            }
            Command::RemoveBatch(items) => {
                for (index, _) in items.iter().rev() {
                    if *index < self.layers.len() {
                        self.layers.remove(*index);
                    }
                }
            }
            Command::Replace { index, new, .. } => {
                if let Some(slot) = self.layers.get_mut(*index) {
                    *slot = new.clone();
                }
            }
            Command::Reorder { from, to } => {
                if *from < self.layers.len() && *to < self.layers.len() {
                    let item = self.layers.remove(*from);
                    self.layers.insert(*to, item);
                }
            }
            Command::Transform { op, .. } => {
                self.transform = self.transform.compose(*op);
            }
        }
        self.undo_stack.push(cmd);
        true
    }

    /// Next sequential step number (`1, 2, 3...`).
    pub fn next_step_number(&self) -> u32 {
        self.layers
            .iter()
            .filter_map(|l| match l.annotation {
                Annotation::Step { number, .. } => Some(number),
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
            doc.layers[0].annotation,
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

    #[test]
    fn d4_image_transform_identities_hold() {
        let id = ImageTransform::IDENTITY;
        // 4 CW rotations == identity
        let mut t = id;
        for _ in 0..4 {
            t = t.compose(TransformOp::RotateCw);
        }
        assert!(t.is_identity());

        // 4 CCW rotations == identity
        let mut t2 = id;
        for _ in 0..4 {
            t2 = t2.compose(TransformOp::RotateCcw);
        }
        assert!(t2.is_identity());

        // Double FlipH / FlipV == identity
        assert!(id.compose(TransformOp::FlipH).compose(TransformOp::FlipH).is_identity());
        assert!(id.compose(TransformOp::FlipV).compose(TransformOp::FlipV).is_identity());

        // RotateCw then FlipH == FlipV then RotateCw? Let's test RotateCw + FlipH = (3, true),
        // FlipH + RotateCcw = (3, true): exact D4 relation!
        assert_eq!(
            id.compose(TransformOp::RotateCw).compose(TransformOp::FlipH),
            id.compose(TransformOp::FlipH).compose(TransformOp::RotateCcw)
        );
        // FlipH + FlipV == Rotate180 (quarter_turns=2, flip_h=false)
        let fv_fh = id.compose(TransformOp::FlipH).compose(TransformOp::FlipV);
        assert_eq!(
            fv_fh,
            ImageTransform {
                quarter_turns: 2,
                flip_h: false
            }
        );
    }

    #[test]
    fn image_resize_resolves_upscale_downscale_and_custom() {
        assert_eq!(
            ImageResize::Original.resolve_dimensions(800, 600, ExportScale::Native, 2.0),
            (800, 600)
        );
        assert_eq!(
            ImageResize::Original.resolve_dimensions(800, 600, ExportScale::Logical1x, 2.0),
            (400, 300)
        );
        assert_eq!(
            ImageResize::ScalePercent(200).resolve_dimensions(800, 600, ExportScale::Native, 2.0),
            (1600, 1200)
        );
        assert_eq!(
            ImageResize::ScalePercent(50).resolve_dimensions(800, 600, ExportScale::Native, 1.0),
            (400, 300)
        );
        assert_eq!(
            ImageResize::Custom {
                width: 1920,
                height: 1080
            }
            .resolve_dimensions(800, 600, ExportScale::Half, 2.0),
            (1920, 1080)
        );
    }
}
