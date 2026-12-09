//! Pure domain model for Veil: geometry, shared vector/arrow/smoothing math,
//! pixel format unpacking, document, annotation & selection state machine, and config.
//! Zero I/O and zero UI toolkit.

pub mod config;
pub mod document;
pub mod geometry;
pub mod pixel;
pub mod session;

pub use config::{
    AppearanceConfig, AudioMode, CaptureConfig, Config, DitoxConfig, ExportScale, GeneralConfig,
    ImageFormat, OcrConfig, RecordConfig, RedactMode, ShareExpiry, ShareMode, SylConfig, ThemeMode,
    UploadConfig, UploadProvider,
};
pub use document::{
    Annotation, AspectPreset, Command, Document, MultiLayout, PALETTE_6, RecordKind, RedactKind,
    STROKE_PRESETS, Tool,
};
pub use geometry::{
    Handle, LogicalRect, LoupeAnchor, MonitorGeometry, MonitorTransform, PhysicalRect, Pt, RectF,
    ToolbarAnchor, ToolbarPlacement, WindowCandidate, compute_veil_quads, constrain_aspect,
};
pub use pixel::{
    CaptureFrame, PixelFormat, PixelRuler, Rgba8, ScrollingStitcher, detect_visual_boxes,
    flip_horizontal, flip_vertical, measure_pixel_ruler, rotate_90_cw,
};
pub use session::{PinTarget, SelectionPhase, SelectionSession, SessionAction};
