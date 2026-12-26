//! Pure domain model for Veil: geometry, shared vector/arrow/smoothing math,
//! pixel format unpacking, document, annotation & selection state machine, and config.
//! Zero I/O and zero UI toolkit.

pub mod command_line;
pub mod config;
pub mod config_file;
pub mod document;
pub mod filename;
pub mod folders;
pub mod frame;
pub mod geometry;
pub mod pixel;
pub mod session;
pub mod shortcut;
pub mod stitch;
pub mod trim;
pub mod variables;

pub use command_line::CommandLine;
pub use config::{
    AfterCaptureConfig, AppearanceConfig, AudioMode, CaptureConfig, CaptureEvent, Config,
    DitoxConfig, ExportScale, FramePreset, GeneralConfig, HotkeyAction, HotkeysConfig, ImageFormat,
    OcrConfig, OcrEngine, OnRelease, RecordConfig, RecordEncoder, RedactMode, ShareExpiry,
    ShareMode, ThemeMode, UploadConfig, UploadMethod, UploadProvider,
};
pub use config_file::{ConfigFile, ConfigProblem};
pub use document::{
    Annotation, AspectPreset, CleanFrameStyle, Document, FillStyle, ImageResize, ImageTransform,
    Layer, MultiLayout, PALETTE_6, RecordKind, RedactKind, STROKE_PRESETS, ShapeKind, TextBg, Tool,
    TransformOp,
};
pub use folders::Folders;
pub use frame::{
    CaptureFrame, PixelError, PixelFormat, RawImage, RgbaBuf, apply_image_transform,
    flip_horizontal, flip_vertical, rotate_90_ccw, rotate_90_cw, rotate_180,
};
pub use geometry::{
    Handle, LogicalRect, MonitorGeometry, MonitorTransform, PhysicalRect, Pt, RectF, ToolbarAnchor,
    ToolbarPlacement, WindowCandidate, compute_veil_quads, dash_polyline, double_arrow_geometry,
    ellipse_polygon, pixels_per_point, rounded_rect_polygon,
};
pub use pixel::{
    PixelRuler, Rgba8, build_hue_bar_rgba, build_sv_square_rgba, detect_visual_boxes, hsv_to_rgba8,
    measure_pixel_ruler, rgba8_to_hsv,
};
pub use session::{
    Changing, Choices, Editing, Finished, PinTarget, SelectionPhase, SelectionSession,
    SessionAction, Target, Timeline, ToolChoices, Travel, Turned, ViewState, Zoom,
};
pub use shortcut::{Key, Modifiers, Shortcut, ShortcutError};
pub use stitch::{Scrolled, ScrollingStitcher};
