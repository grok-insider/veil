//! Pure domain model for Veil: geometry, pixel format unpacking, document,
//! selection state machine, and configuration. Zero I/O and zero UI toolkit.

pub mod config;
pub mod document;
pub mod geometry;
pub mod pixel;
pub mod session;

pub use config::{AppearanceConfig, CaptureConfig, Config, GeneralConfig, ImageFormat, RedactMode, ThemeMode};
pub use document::{Annotation, Command, Document, RedactKind, Tool};
pub use geometry::{
    Handle, LogicalRect, LoupeAnchor, MonitorGeometry, MonitorTransform, PhysicalRect, Pt, RectF,
    ToolbarAnchor,
};
pub use pixel::{CaptureFrame, PixelFormat, Rgba8};
pub use session::{SelectionPhase, SelectionSession, SessionAction};
