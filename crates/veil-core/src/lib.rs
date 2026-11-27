//! Pure domain model for Veil: geometry, shared vector/arrow/smoothing math,
//! pixel format unpacking, document, annotation & selection state machine, and config.
//! Zero I/O and zero UI toolkit.

pub mod config;
pub mod document;
pub mod geometry;
pub mod pixel;
pub mod session;

pub use config::{
    AppearanceConfig, CaptureConfig, Config, GeneralConfig, ImageFormat, OcrConfig, RedactMode,
    ThemeMode, UploadConfig,
};
pub use document::{Annotation, Command, Document, PALETTE_6, RedactKind, STROKE_PRESETS, Tool};
pub use geometry::{
    Handle, LogicalRect, LoupeAnchor, MonitorGeometry, MonitorTransform, PhysicalRect, Pt, RectF,
    ToolbarAnchor, ToolbarPlacement, WindowCandidate,
};
pub use pixel::{CaptureFrame, PixelFormat, Rgba8};
pub use session::{SelectionPhase, SelectionSession, SessionAction};
