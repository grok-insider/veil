//! What a finished capture is made of: the picture, the regions of it, how it is turned and
//! resized, the layers on top, and the frame around it.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::config::{ExportScale, FramePreset, ImageFormat};
use crate::frame::CaptureFrame;
use crate::geometry::{PhysicalRect, Pt, RectF};
use crate::pixel::Rgba8;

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

    /// How large `regions` are when they are put together, with `gap` between two of them in a row
    /// or a column.
    pub fn size_of(self, regions: &[PhysicalRect], gap: u32) -> (u32, u32) {
        let gaps = gap * (regions.len() as u32).saturating_sub(1);
        let wide = regions.iter().map(|region| region.width);
        let high = regions.iter().map(|region| region.height);
        match self {
            Self::Spatial => {
                let left = regions.iter().map(|region| region.x).min();
                let top = regions.iter().map(|region| region.y).min();
                let right = regions.iter().map(|region| region.x + region.width).max();
                let bottom = regions.iter().map(|region| region.y + region.height).max();
                let span = |from: Option<u32>, to: Option<u32>| {
                    to.unwrap_or_default() - from.unwrap_or_default()
                };
                (span(left, right), span(top, bottom))
            }
            Self::StackHorizontal => (wide.sum::<u32>() + gaps, high.max().unwrap_or(0)),
            Self::StackVertical => (wide.max().unwrap_or(0), high.sum::<u32>() + gaps),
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
    pub(crate) const fn transform(self) -> ImageTransform {
        let (quarter_turns, flip_h) = match self {
            Self::RotateCw => (1, false),
            Self::RotateCcw => (3, false),
            Self::FlipH => (0, true),
            Self::FlipV => (2, true),
        };
        ImageTransform {
            quarter_turns,
            flip_h,
        }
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

    /// This one and then `op`.
    pub const fn compose(self, op: TransformOp) -> Self {
        self.then(op.transform())
    }

    /// This one and then `next`.
    pub const fn then(self, next: Self) -> Self {
        // To turn and then mirror is to mirror and then turn the other way.
        let turns = if next.flip_h {
            4 - self.quarter_turns % 4
        } else {
            self.quarter_turns
        };
        Self {
            quarter_turns: (turns + next.quarter_turns) % 4,
            flip_h: self.flip_h != next.flip_h,
        }
    }

    /// What undoes this one.
    pub const fn inverse(self) -> Self {
        if self.flip_h {
            return self;
        }
        Self {
            quarter_turns: (4 - self.quarter_turns % 4) % 4,
            flip_h: false,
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
    /// A size of the shape of `w` by `h`, and `factor` times as large.
    pub fn in_shape(w: u32, h: u32, factor: f64) -> Self {
        let (width, height) = enlarged(w, h, factor);
        Self::Custom { width, height }
    }

    /// The same, but not more than a picture of `w` by `h` can be resized.
    pub fn limited(self, w: u32, h: u32) -> Self {
        match self {
            Self::Original | Self::ScalePercent(100) => Self::Original,
            Self::ScalePercent(percent) => Self::ScalePercent(percent.clamp(25, 400)),
            Self::Custom { width, height } => {
                let most = MAX_SIDE.max(w).max(h);
                Self::Custom {
                    width: width.clamp(1, most),
                    height: height.clamp(1, most),
                }
            }
        }
    }

    pub fn label(self) -> String {
        match self {
            Self::Original => "100%".into(),
            Self::ScalePercent(pct) => format!("{pct}%"),
            Self::Custom { width, height } => format!("{width}×{height}"),
        }
    }

    /// The size of the file for a picture of `src_w` by `src_h`. `export_scale` is only for a
    /// picture that nobody resized.
    pub fn resolve_dimensions(
        self,
        src_w: u32,
        src_h: u32,
        export_scale: ExportScale,
        source_scale: f32,
    ) -> (u32, u32) {
        let (w, h) = (src_w.max(1), src_h.max(1));
        let factor = match self.limited(w, h) {
            Self::Custom { width, height } => return (width, height),
            Self::ScalePercent(percent) => f64::from(percent) / 100.0,
            Self::Original => match export_scale {
                ExportScale::Native => return (w, h),
                ExportScale::Logical1x => 1.0 / f64::from(source_scale.max(1.0)),
                ExportScale::Half => 0.5,
            },
        };
        enlarged(w, h, factor)
    }
}

/// How large resizing can make a side of the picture.
const MAX_SIDE: u32 = 8192;

/// `factor` times as large. Both sides by the same factor, or the picture is stretched: the limit
/// stops it on its way, and does not change a picture that was beyond it already.
fn enlarged(w: u32, h: u32, factor: f64) -> (u32, u32) {
    let most = (f64::from(MAX_SIDE) / f64::from(w.max(h))).max(1.0);
    let side = |side: u32| ((f64::from(side) * factor.min(most)).round() as u32).max(1);
    (side(w), side(h))
}

/// Full styling configuration for Clean Frame presentation wrapper.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CleanFrameStyle {
    pub preset: FramePreset,
    pub custom_color: Rgba8,
    /// The colour that the custom one runs into. Without it, a little darker than it started.
    pub custom_color_to: Option<Rgba8>,
    pub padding: u32,
    pub corner_radius: u32,
    pub shadow: bool,
}

impl CleanFrameStyle {
    /// How many pixels a point of the style is around a picture that had the size `own` and is made
    /// as large as `size`. The frame gets as much larger, but around a few pixels that fill a
    /// screen it would then be larger than any screen, so it stops growing at some point.
    pub fn unit(px_per_pt: f32, own: (u32, u32), size: (u32, u32)) -> f32 {
        const MOST: f32 = 8.0;
        let factor = (size.0 + size.1) as f32 / (own.0 + own.1) as f32;
        (px_per_pt * factor).min(MOST)
    }

    /// How far the card goes beyond the picture on each side, in pixels, when a point of the style
    /// is `unit` of them.
    pub fn margin(&self, unit: f32) -> f32 {
        (self.padding.clamp(8, 128) as f32 * unit).round()
    }

    /// What the custom colour runs into.
    pub fn custom_end(&self) -> Rgba8 {
        let from = self.custom_color;
        let darker = |channel: u8| channel.saturating_sub(14);
        let darker = Rgba8::rgb(darker(from.r), darker(from.g), darker(from.b));
        self.custom_color_to.unwrap_or(darker)
    }

    /// Whether it has the custom colour, or could have one that somebody has chosen.
    pub fn has_own_ground(&self) -> bool {
        let usual = Self::default();
        self.preset == FramePreset::Custom
            || (self.custom_color, self.custom_color_to)
                != (usual.custom_color, usual.custom_color_to)
    }

    /// The colours of the ground in the top left and in the bottom right corner, if it has one.
    pub fn ground(&self) -> Option<[Rgba8; 2]> {
        match self.preset {
            FramePreset::None => None,
            FramePreset::Custom => Some([self.custom_color, self.custom_end()]),
            preset => {
                let (from, to) = preset.swatch_rgb();
                Some([from, to].map(|[r, g, b]| Rgba8::rgb(r, g, b)))
            }
        }
    }
}

impl Default for CleanFrameStyle {
    fn default() -> Self {
        Self {
            preset: FramePreset::Carbon,
            custom_color: Rgba8::rgb(24, 27, 34),
            custom_color_to: None,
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
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShapeKind {
    #[default]
    Rect,
    Ellipse,
}

impl ShapeKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Rect => "Rect",
            Self::Ellipse => "Ellipse",
        }
    }
}

/// Fill treatment for shape annotations.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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
        /// Hide everything but `rect`. With several of these, whatever is in one of them stays.
        inverse: bool,
    },
    Text {
        pos: Pt,
        text: String,
        color: Rgba8,
        size: f32,
        bg: TextBg,
        mono: bool,
        /// How wide its lines may get before they go on below. Without it they are as long as they
        /// were typed.
        wrap: Option<f32>,
        /// Its width and height as drawn, once somebody with the fonts has measured it.
        extent: Option<(f32, f32)>,
    },
    Step {
        pos: Pt,
        number: u32,
        color: Rgba8,
        radius: f32,
    },
    /// Highlights `rect` by dimming everything outside all Spotlight rects in the crop.
    Spotlight { rect: RectF, dim_opacity: f32 },
    /// Content-aware border-diffusion fill that seamlessly erases UI text/clutter.
    SmartErase { rect: RectF },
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

    /// Whether what is below can be seen through it. What is there to hide something is never like that.
    pub const fn can_fade(&self) -> bool {
        !matches!(self, Self::Redact { .. } | Self::SmartErase { .. })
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
                format!(
                    "Image · {}×{}",
                    rect.w.round() as u32,
                    rect.h.round() as u32
                )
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

/// Canonical capture document shared by live overlay preview and 1:1 CPU export.
#[derive(Clone, Debug, PartialEq)]
pub struct Document {
    /// Original full-monitor RGBA pixels (never mutated).
    pub source: Arc<CaptureFrame>,
    /// Primary selected crop rectangle in physical pixels of `source`.
    pub crop: PhysicalRect,
    /// Additional selected regions (when multi-region capture is used).
    pub extra_crops: Vec<PhysicalRect>,
    /// Compositing layout used when `extra_crops` is non-empty.
    pub multi_layout: MultiLayout,
    /// The room between two regions in a row or a column, in points of the tools.
    pub multi_gap: u32,
    /// Ordered layer stack (bottom → top Z-order) in physical coordinates of cropped output.
    pub layers: Vec<Layer>,
    /// Whole-image rotation & flip applied before drawing layers.
    pub transform: ImageTransform,
    /// Optional high-quality resize (enlarge/shrink) applied on export.
    pub resize: ImageResize,
    /// Optional Clean Frame wrapper (padding + gradient backdrop + soft shadow).
    pub clean_frame: bool,
    pub clean_frame_style: CleanFrameStyle,
    /// Optional output scale reduction (`Native`, `@1x` for HiDPI, or `50%`).
    pub export_scale: ExportScale,
    /// How much larger the picture is than what it shows (`>= 1.0`), for `ExportScale::Logical1x`.
    pub source_scale: f32,
    /// How many pixels a point of the tools is. Whatever is drawn with a fixed size, such as the
    /// head of a thin arrow or the room around a text, is that many times as large.
    pub px_per_pt: f32,
    /// Optional per-document output format override.
    pub export_format: Option<ImageFormat>,
    pub jpeg_quality: Option<u8>,
}

impl Document {
    const GAP: u32 = 12;

    /// The room between two regions of a document that nobody has set up otherwise, in pixels.
    pub fn usual_gap(px_per_pt: f32) -> u32 {
        (Self::GAP as f32 * px_per_pt).round() as u32
    }

    /// The room between two regions in a row or a column, in pixels.
    pub fn gap(&self) -> u32 {
        (self.multi_gap.min(64) as f32 * self.px_per_pt).round() as u32
    }

    pub fn new(source: Arc<CaptureFrame>, crop: PhysicalRect) -> Self {
        let clamped = crop.clamped_to(source.width, source.height);
        Self {
            source,
            crop: clamped,
            extra_crops: Vec::new(),
            multi_layout: MultiLayout::Spatial,
            multi_gap: Self::GAP,
            layers: Vec::new(),
            transform: ImageTransform::IDENTITY,
            resize: ImageResize::Original,
            clean_frame: false,
            clean_frame_style: CleanFrameStyle::default(),
            export_scale: ExportScale::Native,
            source_scale: 1.0,
            px_per_pt: 1.0,
            export_format: None,
            jpeg_quality: None,
        }
    }

    pub fn native_pixels(&self) -> u64 {
        let (width, height) = self.multi_layout.size_of(&self.all_crops(), self.gap());
        u64::from(width) * u64::from(height)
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
        let last = self.layers.iter().map(|layer| layer.id).max();
        let id = last.unwrap_or(0) + 1;
        self.layers.push(Layer::new(id, annotation));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(
            id.compose(TransformOp::FlipH)
                .compose(TransformOp::FlipH)
                .is_identity()
        );
        assert!(
            id.compose(TransformOp::FlipV)
                .compose(TransformOp::FlipV)
                .is_identity()
        );

        // RotateCw then FlipH == FlipV then RotateCw? Let's test RotateCw + FlipH = (3, true),
        // FlipH + RotateCcw = (3, true): exact D4 relation!
        assert_eq!(
            id.compose(TransformOp::RotateCw)
                .compose(TransformOp::FlipH),
            id.compose(TransformOp::FlipH)
                .compose(TransformOp::RotateCcw)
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
    fn a_turn_is_undone_by_its_inverse_whatever_came_before() {
        let all: Vec<ImageTransform> = (0..8)
            .map(|n| ImageTransform {
                quarter_turns: n % 4,
                flip_h: n >= 4,
            })
            .collect();
        for &a in &all {
            assert!(
                a.then(a.inverse()).is_identity() && a.inverse().then(a).is_identity(),
                "{a:?}"
            );
            for &b in &all {
                assert_eq!(a.then(b).then(b.inverse()), a, "{a:?} {b:?}");
                for &c in &all {
                    assert_eq!(a.then(b).then(c), a.then(b.then(c)));
                }
            }
        }
    }

    #[test]
    fn a_percentage_keeps_the_shape_of_the_picture() {
        let sizes = [
            (4000, 40),
            (40, 4000),
            (7680, 4320),
            (1200, 12000),
            (300, 9),
            (1, 1),
            (16, 16),
            (20000, 700),
        ];
        for (w, h) in sizes {
            for percent in [25u16, 50, 75, 150, 200, 400] {
                let (tw, th) = ImageResize::ScalePercent(percent).resolve_dimensions(
                    w,
                    h,
                    ExportScale::Native,
                    1.0,
                );
                let factor = f64::from(tw.max(th)) / f64::from(w.max(h));
                let off = |side: u32, from: u32| {
                    (f64::from(side) - (f64::from(from) * factor).max(1.0)).abs()
                };
                assert!(
                    off(tw, w) <= 1.0 && off(th, h) <= 1.0,
                    "{w}x{h} at {percent} %: {tw}x{th}"
                );
                // It goes the way it was asked to go, as far as a side can be enlarged.
                assert!(
                    (factor >= 1.0) == (percent > 100) || factor == 1.0,
                    "{w}x{h} at {percent} %: {tw}x{th}"
                );
                assert!(tw.max(th) <= w.max(h).max(8192) && tw.min(th) >= 1);
            }
        }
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
