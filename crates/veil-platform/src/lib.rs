//! Cross-platform OS adapters for Veil:
//! - Linux/Wayland: Hyprland, Sway, Niri, River, Wayfire, LabWC, COSMIC (`ext-image-copy-capture-v1` /
//!   `zwlr-screencopy-v1` + compositor IPC + `wl_output`/`xdg-output`), and KDE Plasma 6
//!   (KWin `wlr-layer-shell` + authorized `spectacle -b -n` + `gpu-screen-recorder`).
//! - Windows 10/11: Per-Monitor-V2 GDI capture, DWM window snap, native Win32 clipboard, `ffmpeg` `gdigrab`.
//! - Cross-platform optional OCR, Upload, Syl, and MP4/GIF recording.

pub mod clipboard;
pub mod ditox_bridge;
#[cfg(target_os = "linux")]
pub mod hyprland;
#[cfg(target_os = "linux")]
pub mod kde;
pub mod last_region;
#[cfg(target_os = "linux")]
pub mod niri;
pub mod ocr;
pub mod record;
#[cfg(target_os = "linux")]
pub mod sway;
pub mod syl;
pub mod trim;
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
    #[error(
        "compositor supports neither ext-image-copy-capture-v1 nor zwlr-screencopy-v1 (supported: Hyprland, Sway, Niri, River, Wayfire, COSMIC, KDE Plasma 6)"
    )]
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
    #[error("command failed: {0}")]
    CommandFailed(String),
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

#[cfg(target_os = "linux")]
fn hypr_monitors_to_geometries(mons: &[hyprland::HyprMonitor]) -> Vec<MonitorGeometry> {
    use veil_core::{LogicalRect, MonitorTransform};
    let ids = wayland::output_display_ids();
    mons.iter()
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
            let display_id = ids.get(&m.name).copied().unwrap_or(0);
            MonitorGeometry {
                display_id,
                name: m.name.clone(),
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

#[cfg(target_os = "linux")]
fn linux_focus_hints() -> HashMap<String, (bool, f64)> {
    if let Some(mons) = hyprland::monitors() {
        return mons
            .into_iter()
            .map(|m| (m.name, (m.focused, m.scale)))
            .collect();
    }
    if let Some(outs) = sway::outputs() {
        return outs
            .into_iter()
            .map(|o| (o.name, (o.focused, o.scale.unwrap_or(1.0))))
            .collect();
    }
    if let Some(mons) = niri::monitors() {
        return mons
            .into_iter()
            .map(|m| (m.name, (m.focused, m.scale)))
            .collect();
    }
    HashMap::new()
}

/// Enumerate active monitors with logical/physical geometry and focus state.
/// On Linux: Hyprland IPC -> Sway IPC -> Niri IPC -> generic Wayland (`wl_output` + `xdg-output`).
pub fn monitors() -> Vec<MonitorGeometry> {
    #[cfg(target_os = "linux")]
    {
        if let Some(mons) = hyprland::monitors()
            && !mons.is_empty()
        {
            return hypr_monitors_to_geometries(&mons);
        }
        if let Some(mons) = sway::monitors()
            && !mons.is_empty()
        {
            return mons;
        }
        if let Some(mons) = niri::monitors()
            && !mons.is_empty()
        {
            return mons;
        }
        wayland::monitors()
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
/// On compositors without a window-tree IPC (River, Wayfire, COSMIC, KDE), returns empty
/// and Veil's built-in 2D visual panel detector handles hover snapping automatically.
pub fn visible_windows_by_monitor() -> HashMap<String, Vec<WindowCandidate>> {
    #[cfg(target_os = "linux")]
    {
        if hyprland::socket_path().is_some() {
            return hyprland::visible_windows_by_monitor();
        }
        if sway::is_available() {
            return sway::visible_windows_by_monitor();
        }
        HashMap::new()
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
        if let Some(mons) = hyprland::monitors()
            && let Some(win) = hyprland::active_window()
        {
            let mon = mons
                .iter()
                .find(|m| m.id == win.monitor)
                .or_else(|| mons.iter().find(|m| m.focused))?;
            let scale = mon.scale.max(1.0);
            let lx = (win.at[0] - mon.x).max(0) as f64;
            let ly = (win.at[1] - mon.y).max(0) as f64;
            let lw = win.size[0].max(1) as f64;
            let lh = win.size[1].max(1) as f64;
            return Some((
                mon.name.clone(),
                PhysicalRect::new(
                    (lx * scale).round() as u32,
                    (ly * scale).round() as u32,
                    (lw * scale).round() as u32,
                    (lh * scale).round() as u32,
                ),
            ));
        }
        if sway::is_available() {
            return sway::active_window_physical();
        }
        None
    }
}

/// Direct active-window capture fallback for compositors that do not expose global window
/// geometry over IPC (KDE Plasma 6 via `org.kde.KWin.ScreenShot2` or `spectacle -b -n -a`).
pub fn capture_active_window_direct(
    include_cursor: bool,
) -> Option<Result<MonitorCapture, PlatformError>> {
    #[cfg(target_os = "linux")]
    {
        if kde::is_kde_session() {
            return Some(kde::capture_active_window(include_cursor));
        }
        None
    }
    #[cfg(target_os = "windows")]
    {
        let _ = include_cursor;
        None
    }
}

/// Capture only the focused monitor in a single IPC/enumeration pass (avoids duplicate
/// monitor queries for `veil capture --screen`).
pub fn capture_focused_output(include_cursor: bool) -> Result<Vec<MonitorCapture>, PlatformError> {
    #[cfg(target_os = "linux")]
    {
        let hints = linux_focus_hints();
        let focused_name = hints
            .iter()
            .find(|(_, (focused, _))| *focused)
            .map(|(name, _)| name.clone());
        let hints_ref = (!hints.is_empty()).then_some(&hints);
        wayland::capture_outputs(include_cursor, focused_name.as_deref(), hints_ref)
    }
    #[cfg(target_os = "windows")]
    {
        let mons = windows::enumerate_win_monitors();
        let focused = mons
            .iter()
            .find(|m| m.focused)
            .or_else(|| mons.first())
            .map(|m| m.name.clone());
        windows::capture_outputs_for_monitors(&mons, include_cursor, focused.as_deref())
    }
}

/// Capture all active outputs into memory in parallel.
pub fn capture_all_outputs(include_cursor: bool) -> Result<Vec<MonitorCapture>, PlatformError> {
    capture_outputs(include_cursor, None)
}

/// Capture either all outputs or one named output.
pub fn capture_outputs(
    include_cursor: bool,
    only_output: Option<&str>,
) -> Result<Vec<MonitorCapture>, PlatformError> {
    #[cfg(target_os = "linux")]
    {
        let hints = linux_focus_hints();
        let hints_ref = (!hints.is_empty()).then_some(&hints);
        wayland::capture_outputs(include_cursor, only_output, hints_ref)
    }
    #[cfg(target_os = "windows")]
    {
        windows::capture_outputs(include_cursor, only_output)
    }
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
        if let Some(hypr_mons) = hyprland::monitors() {
            let hints: HashMap<String, (bool, f64)> = hypr_mons
                .iter()
                .map(|m| (m.name.clone(), (m.focused, m.scale)))
                .collect();
            return std::thread::scope(|scope| {
                let win_handle = scope.spawn(|| {
                    if window_snap {
                        hyprland::visible_windows_for_monitors(&hypr_mons)
                    } else {
                        HashMap::new()
                    }
                });
                let cap_res = wayland::capture_outputs(include_cursor, None, Some(&hints));
                (cap_res, win_handle.join().unwrap_or_default())
            });
        }
        if let Some(sway_outs) = sway::outputs() {
            let hints: HashMap<String, (bool, f64)> = sway_outs
                .iter()
                .map(|o| (o.name.clone(), (o.focused, o.scale.unwrap_or(1.0))))
                .collect();
            return std::thread::scope(|scope| {
                let win_handle = scope.spawn(|| {
                    if window_snap {
                        sway::visible_windows_for_outputs(&sway_outs)
                    } else {
                        HashMap::new()
                    }
                });
                let cap_res = wayland::capture_outputs(include_cursor, None, Some(&hints));
                (cap_res, win_handle.join().unwrap_or_default())
            });
        }
        let hints = linux_focus_hints();
        let hints_ref = (!hints.is_empty()).then_some(&hints);
        let cap_res = wayland::capture_outputs(include_cursor, None, hints_ref);
        (cap_res, HashMap::new())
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

/// Open an `http://` or `https://` URL in the desktop default browser (detached).
pub fn open_url(url: &str) -> Result<(), PlatformError> {
    let trimmed = url.trim();
    if !(trimmed.starts_with("https://") || trimmed.starts_with("http://")) {
        return Err(PlatformError::CommandFailed(format!(
            "refusing non-HTTP(S) URL: {trimmed}"
        )));
    }
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = Command::new("cmd");
        c.args(["/C", "start", "", trimmed]);
        hide_console(&mut c);
        c
    };
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = Command::new("open");
        c.arg(trimmed);
        c
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut cmd = {
        let mut c = Command::new("xdg-open");
        c.arg(trimmed);
        c
    };
    use std::process::Stdio;
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| PlatformError::CommandFailed(format!("failed opening URL `{trimmed}`: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_url_rejects_non_http_schemes() {
        assert!(open_url("file:///etc/passwd").is_err());
        assert!(open_url("javascript:alert(1)").is_err());
        assert!(open_url("").is_err());
    }
}
