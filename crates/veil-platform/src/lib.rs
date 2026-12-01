//! Cross-platform OS adapters for Veil (Linux/Wayland + Hyprland, Windows 10/11,
//! plus optional OCR, Upload, Syl, and MP4/GIF recording).

pub mod clipboard;
#[cfg(target_os = "linux")]
pub mod hyprland;
pub mod last_region;
pub mod ocr;
pub mod record;
pub mod syl;
pub mod upload;
#[cfg(target_os = "linux")]
pub mod wayland;
#[cfg(target_os = "windows")]
pub mod windows;

use std::collections::HashMap;
use std::process::Command;
use std::sync::Arc;

use thiserror::Error;
use veil_core::{CaptureFrame, MonitorGeometry, PhysicalRect, WindowCandidate};

/// Suppress flashing black console windows when spawning background CLI tools
/// (`ffmpeg`, `tesseract`, `curl`, `syl`) on Windows.
pub(crate) fn hide_console(cmd: &mut Command) {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = cmd;
    }
}

/// Early OS-specific process initialization (e.g. Per-Monitor-V2 DPI awareness on Windows).
pub fn prepare_process() {
    #[cfg(target_os = "windows")]
    windows::prepare_process();
}

/// Ask the OS allocator/memory manager to return freed multi-MB capture pages when idle.
pub fn trim_heap() {
    #[cfg(target_os = "windows")]
    windows::trim_heap();
}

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

#[cfg(target_os = "linux")]
pub use wayland::{OutputCapturer, output_display_id};
#[cfg(target_os = "windows")]
pub use windows::{OutputCapturer, output_display_id};

/// Enumerate active monitors with logical/physical geometry and focus state.
pub fn monitors() -> Vec<MonitorGeometry> {
    #[cfg(target_os = "linux")]
    {
        use veil_core::{LogicalRect, MonitorTransform};
        hyprland::monitors()
            .unwrap_or_default()
            .into_iter()
            .map(|m| {
                let scale = m.scale.max(1.0);
                let transform = MonitorTransform::from_wl_value(m.transform);
                let (phys_w, phys_h) = if transform.swaps_axes() {
                    (m.height, m.width)
                } else {
                    (m.width, m.height)
                };
                let log_w = (f64::from(phys_w) / scale).round().max(1.0) as u32;
                let log_h = (f64::from(phys_h) / scale).round().max(1.0) as u32;
                let display_id = wayland::output_display_id(&m.name).unwrap_or(0);
                MonitorGeometry {
                    display_id,
                    name: m.name,
                    logical: LogicalRect {
                        x: m.x,
                        y: m.y,
                        width: log_w,
                        height: log_h,
                    },
                    physical_width: phys_w,
                    physical_height: phys_h,
                    scale,
                    transform,
                    focused: m.focused,
                }
            })
            .collect()
    }
    #[cfg(target_os = "windows")]
    {
        windows::monitors()
    }
}

/// Global pointer coordinates in monitor-local logical points (for smooth pin dragging).
pub fn cursor_pos() -> Option<(f32, f32)> {
    #[cfg(target_os = "linux")]
    {
        hyprland::cursor_pos()
    }
    #[cfg(target_os = "windows")]
    {
        windows::cursor_pos()
    }
}

/// Visible top-level window snap candidates grouped by monitor name.
pub fn visible_windows_by_monitor() -> HashMap<String, Vec<WindowCandidate>> {
    #[cfg(target_os = "linux")]
    {
        hyprland::visible_windows_by_monitor()
    }
    #[cfg(target_os = "windows")]
    {
        windows::visible_windows_by_monitor()
    }
}

/// Active window monitor name and monitor-local physical crop rectangle (for `--window`).
pub fn active_window_physical() -> Option<(String, PhysicalRect)> {
    #[cfg(target_os = "windows")]
    {
        windows::active_window_physical()
    }
    #[cfg(target_os = "linux")]
    {
        let mons = hyprland::monitors()?;
        let win = hyprland::active_window()?;
        let mon = mons
            .iter()
            .find(|m| m.id == win.monitor)
            .or_else(|| mons.iter().find(|m| m.focused))?;
        let scale = mon.scale.max(1.0);
        let lx = (win.at[0] - mon.x).max(0) as f64;
        let ly = (win.at[1] - mon.y).max(0) as f64;
        let lw = win.size[0].max(1) as f64;
        let lh = win.size[1].max(1) as f64;
        Some((
            mon.name.clone(),
            PhysicalRect::new(
                (lx * scale).round() as u32,
                (ly * scale).round() as u32,
                (lw * scale).round() as u32,
                (lh * scale).round() as u32,
            ),
        ))
    }
}

/// Capture all active outputs into memory in parallel.
pub fn capture_all_outputs(include_cursor: bool) -> Result<Vec<MonitorCapture>, PlatformError> {
    #[cfg(target_os = "linux")]
    {
        wayland::capture_all_outputs(include_cursor)
    }
    #[cfg(target_os = "windows")]
    {
        windows::capture_all_outputs(include_cursor)
    }
}

/// Capture either all outputs or one named output.
#[cfg(target_os = "linux")]
pub fn capture_outputs(
    include_cursor: bool,
    only_output: Option<&str>,
    hypr_monitors: Option<&[hyprland::HyprMonitor]>,
) -> Result<Vec<MonitorCapture>, PlatformError> {
    wayland::capture_outputs(include_cursor, only_output, hypr_monitors)
}

/// Capture either all outputs or one named output.
#[cfg(target_os = "windows")]
pub fn capture_outputs(
    include_cursor: bool,
    only_output: Option<&str>,
) -> Result<Vec<MonitorCapture>, PlatformError> {
    windows::capture_outputs(include_cursor, only_output)
}

/// Capture all outputs and (optionally) visible window snap candidates in parallel,
/// sharing a single monitor enumeration pass on both Linux and Windows.
pub fn capture_with_windows(
    include_cursor: bool,
    window_snap: bool,
) -> (
    Result<Vec<MonitorCapture>, PlatformError>,
    HashMap<String, Vec<WindowCandidate>>,
) {
    #[cfg(target_os = "linux")]
    {
        let hypr_mons = hyprland::monitors();
        std::thread::scope(|scope| {
            let win_handle = scope.spawn(|| {
                if window_snap {
                    match &hypr_mons {
                        Some(mons) => hyprland::visible_windows_for_monitors(mons),
                        None => hyprland::visible_windows_by_monitor(),
                    }
                } else {
                    Default::default()
                }
            });
            let cap_res = capture_outputs(include_cursor, None, hypr_mons.as_deref());
            (cap_res, win_handle.join().unwrap_or_default())
        })
    }
    #[cfg(target_os = "windows")]
    {
        let win_mons = windows::enumerate_win_monitors();
        std::thread::scope(|scope| {
            let win_handle = scope.spawn(|| {
                if window_snap {
                    windows::visible_windows_for_monitors(&win_mons)
                } else {
                    Default::default()
                }
            });
            let cap_res = windows::capture_outputs_for_monitors(&win_mons, include_cursor, None);
            (cap_res, win_handle.join().unwrap_or_default())
        })
    }
}
