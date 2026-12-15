//! Pure domain model for Veil: geometry, shared vector/arrow/smoothing math,
//! pixel format unpacking, document, annotation & selection state machine, and config.
//! Zero I/O and zero UI toolkit.

pub mod config;
pub mod document;
pub mod geometry;
pub mod pixel;
pub mod session;
pub mod trim;

pub use config::{
    AppearanceConfig, AudioMode, CaptureConfig, Config, DitoxConfig, ExportScale, FramePreset,
    GeneralConfig, ImageFormat, OcrConfig, OcrEngine, RecordConfig, RedactMode, ShareExpiry,
    ShareMode, SylConfig, ThemeMode, UploadConfig, UploadProvider,
};
pub use document::{
    Annotation, AspectPreset, CleanFrameStyle, Command, Document, FillStyle, ImageResize,
    ImageTransform, Layer, MultiLayout, PALETTE_6, RecordKind, RedactKind, STROKE_PRESETS,
    ShapeKind, TextBg, Tool, TransformOp,
};
pub use geometry::{
    Handle, LogicalRect, LoupeAnchor, MonitorGeometry, MonitorTransform, PhysicalRect, Pt, RectF,
    ToolbarAnchor, ToolbarPlacement, WindowCandidate, compute_veil_quads, constrain_aspect,
    dash_polyline, double_arrow_geometry, ellipse_polygon, map_annotation_rect_to_physical,
    rounded_rect_polygon, transform_annotation_in_rect,
};
pub use pixel::{
    CaptureFrame, PixelFormat, PixelRuler, Rgba8, ScrollingStitcher, apply_image_transform,
    build_hue_bar_rgba, build_sv_square_rgba, detect_visual_boxes, flip_horizontal, flip_vertical,
    hsv_to_rgba8, measure_pixel_ruler, rgba8_to_hsv, rotate_180, rotate_90_ccw, rotate_90_cw,
};
pub use session::{PinTarget, SelectionPhase, SelectionSession, SessionAction};
pub use trim::{
    CutSpan, MediaInfo, TrimExportFormat, TrimMediaKind, TrimQualityMode, TrimRange, TrimSession,
};
