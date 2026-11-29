//! Platform adapters for Veil (Linux/Wayland + Hyprland + optional OCR & Upload).

pub mod clipboard;
pub mod hyprland;
pub mod last_region;
pub mod ocr;
pub mod record;
pub mod syl;
pub mod upload;
pub mod wayland;

use std::sync::Arc;

use thiserror::Error;
use veil_core::{CaptureFrame, MonitorGeometry};

#[derive(Debug, Error)]
pub enum PlatformError {
    #[error("Wayland connection failed: {0}")]
    WaylandConnect(String),
    #[error("Wayland dispatch failed: {0}")]
    WaylandDispatch(String),
    #[error("compositor supports neither ext-image-copy-capture-v1 nor zwlr-screencopy-v1")]
    UnsupportedCompositor,
    #[error("no active outputs found")]
    NoOutputs,
    #[error("capture failed for output {output}: {reason}")]
    CaptureFailed { output: String, reason: String },
    #[error("shared memory allocation failed: {0}")]
    Shm(#[from] std::io::Error),
    #[error("pixel unpack failed: {0}")]
    Pixel(#[from] veil_core::pixel::PixelError),
    #[error("clipboard error: {0}")]
    Clipboard(String),
    #[error("OCR error: {0}")]
    Ocr(String),
    #[error("upload error: {0}")]
    Upload(String),
    #[error("recording error: {0}")]
    Record(String),
    #[error("Syl integration error: {0}")]
    Syl(String),
}

/// Captured RGBA frame paired with its monitor geometry.
#[derive(Clone, Debug)]
pub struct MonitorCapture {
    pub monitor: MonitorGeometry,
    pub frame: Arc<CaptureFrame>,
}

pub use wayland::{OutputCapturer, output_wayland_name};

/// Capture all active Wayland outputs into memory in parallel.
pub fn capture_all_outputs(include_cursor: bool) -> Result<Vec<MonitorCapture>, PlatformError> {
    wayland::capture_all_outputs(include_cursor)
}

/// Capture either all outputs or one named output, optionally reusing pre-fetched Hyprland monitors.
pub fn capture_outputs(
    include_cursor: bool,
    only_output: Option<&str>,
    hypr_monitors: Option<&[hyprland::HyprMonitor]>,
) -> Result<Vec<MonitorCapture>, PlatformError> {
    wayland::capture_outputs(include_cursor, only_output, hypr_monitors)
}
