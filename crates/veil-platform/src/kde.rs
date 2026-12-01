//! High-performance KDE Plasma 6 (KWin) capture backend.
//!
//! Two-tier strategy for maximum speed and zero dialogs:
//! 1. **Direct KWin D-Bus (`org.kde.KWin.ScreenShot2`)** over a Unix `pipe()`:
//!    Streams raw uncompressed `QImage` pixels straight from KWin into memory
//!    (~15-25 ms full capture, 30-60 FPS `CaptureArea` scrolling, exact
//!    `include-cursor` & `native-resolution` support, zero subprocesses, zero
//!    temp files). Authorized automatically when Veil is installed with
//!    `X-KDE-DBUS-Restricted-Interfaces=org.kde.KWin.ScreenShot2` in its `.desktop` file.
//! 2. **Fast raw-PPM `spectacle -b -n` fallback**:
//!    Used automatically if Veil is launched uninstalled (e.g. `cargo run`) where
//!    KWin rejects restricted D-Bus access. Writes uncompressed P6 `.ppm` to
//!    `/dev/shm` (RAM tmpfs) to completely avoid PNG DEFLATE compression/decompression.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use rustix::pipe::{PipeFlags, pipe_with};
use veil_core::pixel::{PixelFormat, unpack_shm_to_rgba};
use veil_core::{CaptureFrame, LogicalRect, MonitorGeometry, MonitorTransform, PhysicalRect};
use zbus::blocking::Connection as DbusConnection;
use zbus::zvariant::{Fd, OwnedValue, Value};

use crate::{MonitorCapture, PlatformError};

const KWIN_DEST: &str = "org.kde.KWin";
const KWIN_PATH: &str = "/org/kde/KWin/ScreenShot2";
const KWIN_IFACE: &str = "org.kde.KWin.ScreenShot2";

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempFileGuard(PathBuf);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Detect whether we are running inside a KDE Plasma desktop session.
pub fn is_kde_session() -> bool {
    if std::env::var("KDE_FULL_SESSION")
        .ok()
        .is_some_and(|v| v.eq_ignore_ascii_case("true") || v == "1")
    {
        return true;
    }
    std::env::var("XDG_CURRENT_DESKTOP")
        .ok()
        .is_some_and(|v| v.to_ascii_uppercase().contains("KDE"))
}

/// Map Qt `QImage::Format` numeric enum returned by `org.kde.KWin.ScreenShot2`
/// to `veil_core::PixelFormat` (little-endian x86_64/arm64 memory layout).
pub fn qimage_format_to_pixel(qt_fmt: u32) -> Option<PixelFormat> {
    match qt_fmt {
        // Format_RGB32 (4), Format_ARGB32 (5), Format_ARGB32_Premultiplied (6) -> LE [B,G,R,A/X]
        4 => Some(PixelFormat::Xrgb8888),
        5 | 6 => Some(PixelFormat::Argb8888),
        // Format_RGBX8888 (16), Format_RGBA8888 (17), Format_RGBA8888_Premultiplied (18) -> [R,G,B,A/X]
        16 => Some(PixelFormat::Xbgr8888),
        17 | 18 => Some(PixelFormat::Abgr8888),
        // Format_BGR30 (19), Format_A2BGR30_Premultiplied (20) -> XBGR2101010 / ABGR2101010
        19 => Some(PixelFormat::Xbgr2101010),
        20 => Some(PixelFormat::Abgr2101010),
        // Format_RGB30 (21), Format_A2RGB30_Premultiplied (22) -> XRGB2101010 / ARGB2101010
        21 => Some(PixelFormat::Xrgb2101010),
        22 => Some(PixelFormat::Argb2101010),
        _ => None,
    }
}

fn meta_u32(map: &HashMap<String, OwnedValue>, key: &str) -> Option<u32> {
    let val = map.get(key)?;
    if let Ok(v) = u32::try_from(val) {
        return Some(v);
    }
    if let Ok(v) = i32::try_from(val) {
        return u32::try_from(v).ok();
    }
    None
}

fn meta_f64(map: &HashMap<String, OwnedValue>, key: &str) -> Option<f64> {
    let val = map.get(key)?;
    f64::try_from(val).ok()
}

fn screenshot2_options(include_cursor: bool, include_decoration: bool) -> HashMap<&'static str, Value<'static>> {
    let mut opts = HashMap::with_capacity(3);
    opts.insert("include-cursor", Value::Bool(include_cursor));
    opts.insert("native-resolution", Value::Bool(true));
    if include_decoration {
        opts.insert("include-decoration", Value::Bool(true));
    }
    opts
}

/// Invoke any `org.kde.KWin.ScreenShot2` pipe-based method without risking pipe deadlock:
/// drains `read_fd` on a scoped worker thread while KWin streams raw pixels into `write_fd`.
fn call_screenshot2_pipe<F>(
    label: &str,
    invoke: F,
) -> Result<(CaptureFrame, Option<f64>), PlatformError>
where
    F: FnOnce(Fd<'_>) -> Result<HashMap<String, OwnedValue>, zbus::Error>,
{
    let (read_fd, write_fd) = pipe_with(PipeFlags::CLOEXEC).map_err(|e| {
        PlatformError::CaptureFailed {
            output: label.into(),
            reason: format!("pipe2 failed: {e}"),
        }
    })?;

    let (meta_res, raw_res) = std::thread::scope(|scope| {
        let reader = scope.spawn(move || {
            let mut file = File::from(read_fd);
            let mut buf = Vec::with_capacity(8 * 1024 * 1024);
            file.read_to_end(&mut buf)?;
            Ok::<Vec<u8>, std::io::Error>(buf)
        });

        let res = invoke(Fd::from(&write_fd));
        // Closing our copy of the write end immediately ensures the reader sees EOF
        // as soon as KWin finishes streaming (or immediately if the D-Bus call failed).
        drop(write_fd);

        let raw = reader.join().unwrap_or_else(|_| {
            Err(std::io::Error::other("KWin pipe reader panicked"))
        });
        (res, raw)
    });

    let meta = meta_res.map_err(|e| PlatformError::CaptureFailed {
        output: label.into(),
        reason: format!("KWin ScreenShot2 D-Bus error: {e}"),
    })?;
    let raw = raw_res.map_err(|e| PlatformError::CaptureFailed {
        output: label.into(),
        reason: format!("KWin pipe read failed: {e}"),
    })?;

    let width = meta_u32(&meta, "width").ok_or_else(|| PlatformError::CaptureFailed {
        output: label.into(),
        reason: "KWin ScreenShot2 reply missing width".into(),
    })?;
    let height = meta_u32(&meta, "height").ok_or_else(|| PlatformError::CaptureFailed {
        output: label.into(),
        reason: "KWin ScreenShot2 reply missing height".into(),
    })?;
    let stride = meta_u32(&meta, "stride").unwrap_or(width * 4);
    let qt_fmt = meta_u32(&meta, "format").unwrap_or(6);
    let pixel_fmt = qimage_format_to_pixel(qt_fmt).ok_or_else(|| PlatformError::CaptureFailed {
        output: label.into(),
        reason: format!("unsupported KWin QImage format code: {qt_fmt}"),
    })?;
    let scale = meta_f64(&meta, "scale");

    let frame = unpack_shm_to_rgba(
        &raw,
        width,
        height,
        stride,
        pixel_fmt,
        false,
        MonitorTransform::Normal,
    )?;
    Ok((frame, scale))
}

fn capture_screen_dbus(
    conn: &DbusConnection,
    output_name: &str,
    include_cursor: bool,
) -> Result<(CaptureFrame, Option<f64>), PlatformError> {
    let opts = screenshot2_options(include_cursor, false);
    call_screenshot2_pipe(output_name, |fd| {
        let msg = conn.call_method(
            Some(KWIN_DEST),
            KWIN_PATH,
            Some(KWIN_IFACE),
            "CaptureScreen",
            &(output_name, &opts, fd),
        )?;
        msg.body().deserialize()
    })
}

fn capture_area_dbus(
    conn: &DbusConnection,
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    include_cursor: bool,
) -> Result<(CaptureFrame, Option<f64>), PlatformError> {
    let opts = screenshot2_options(include_cursor, false);
    call_screenshot2_pipe("kde-area", |fd| {
        let msg = conn.call_method(
            Some(KWIN_DEST),
            KWIN_PATH,
            Some(KWIN_IFACE),
            "CaptureArea",
            &(x, y, width, height, &opts, fd),
        )?;
        msg.body().deserialize()
    })
}

fn capture_active_window_dbus(
    conn: &DbusConnection,
    include_cursor: bool,
) -> Result<(CaptureFrame, Option<f64>), PlatformError> {
    let opts = screenshot2_options(include_cursor, true);
    call_screenshot2_pipe("kde-active-window", |fd| {
        let msg = conn.call_method(
            Some(KWIN_DEST),
            KWIN_PATH,
            Some(KWIN_IFACE),
            "CaptureActiveWindow",
            &(&opts, fd),
        )?;
        msg.body().deserialize()
    })
}

fn capture_outputs_dbus(
    include_cursor: bool,
    only_output: Option<&str>,
    monitors: &[MonitorGeometry],
) -> Result<Vec<MonitorCapture>, PlatformError> {
    let conn = DbusConnection::session().map_err(|e| PlatformError::CaptureFailed {
        output: "kde-dbus".into(),
        reason: format!("D-Bus session connect failed: {e}"),
    })?;

    let targets: Vec<&MonitorGeometry> = match only_output {
        Some(name) => {
            let matched: Vec<&MonitorGeometry> =
                monitors.iter().filter(|m| m.name == name).collect();
            if matched.is_empty() {
                monitors.iter().collect()
            } else {
                matched
            }
        }
        None => monitors.iter().collect(),
    };

    if targets.is_empty() {
        return Err(PlatformError::NoOutputs);
    }

    // Single target: direct CaptureScreen without thread overhead.
    if targets.len() == 1 {
        let mon = targets[0];
        let (frame, scale_hint) = capture_screen_dbus(&conn, &mon.name, include_cursor)?;
        let mut m = mon.clone();
        m.physical_width = frame.width;
        m.physical_height = frame.height;
        if let Some(s) = scale_hint.filter(|s| *s > 0.0) {
            m.scale = s;
        } else if m.logical.width > 0 {
            m.scale = (f64::from(frame.width) / f64::from(m.logical.width)).max(1.0);
        }
        return Ok(vec![MonitorCapture {
            monitor: m,
            frame: Arc::new(frame),
        }]);
    }

    // Multi-monitor: capture all outputs in parallel over the shared zbus connection.
    std::thread::scope(|scope| {
        let handles: Vec<_> = targets
            .into_iter()
            .map(|mon| {
                let conn_ref = &conn;
                scope.spawn(move || {
                    let (frame, scale_hint) =
                        capture_screen_dbus(conn_ref, &mon.name, include_cursor)?;
                    let mut m = mon.clone();
                    m.physical_width = frame.width;
                    m.physical_height = frame.height;
                    if let Some(s) = scale_hint.filter(|s| *s > 0.0) {
                        m.scale = s;
                    } else if m.logical.width > 0 {
                        m.scale = (f64::from(frame.width) / f64::from(m.logical.width)).max(1.0);
                    }
                    Ok::<MonitorCapture, PlatformError>(MonitorCapture {
                        monitor: m,
                        frame: Arc::new(frame),
                    })
                })
            })
            .collect();

        let mut out = Vec::with_capacity(handles.len());
        for h in handles {
            let cap = h.join().map_err(|_| PlatformError::CaptureFailed {
                output: "kde-dbus".into(),
                reason: "capture worker panicked".into(),
            })??;
            out.push(cap);
        }
        Ok(out)
    })
}

// ---------------------------------------------------------------------------
// Fast raw-PPM Spectacle fallback (used when ScreenShot2 is unauthorized)
// ---------------------------------------------------------------------------

fn fast_temp_dir() -> PathBuf {
    let shm = Path::new("/dev/shm");
    if shm.is_dir() {
        return shm.to_path_buf();
    }
    std::env::temp_dir()
}

fn next_temp_ppm(tag: &str) -> TempFileGuard {
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    TempFileGuard(fast_temp_dir().join(format!(
        "veil-{tag}-{}-{seq}.ppm",
        std::process::id()
    )))
}

/// Zero-dependency fast binary PPM (`P6`) -> upright opaque RGBA8 parser.
pub fn parse_ppm_p6(bytes: &[u8]) -> Result<CaptureFrame, PlatformError> {
    let mut pos = 0usize;
    let mut next_token = || -> Option<&[u8]> {
        while pos < bytes.len() {
            let b = bytes[pos];
            if b.is_ascii_whitespace() {
                pos += 1;
            } else if b == b'#' {
                while pos < bytes.len() && bytes[pos] != b'\n' {
                    pos += 1;
                }
            } else {
                break;
            }
        }
        let start = pos;
        while pos < bytes.len() && !bytes[pos].is_ascii_whitespace() && bytes[pos] != b'#' {
            pos += 1;
        }
        (pos > start).then(|| &bytes[start..pos])
    };

    let magic = next_token().ok_or_else(|| PlatformError::CaptureFailed {
        output: "kde-ppm".into(),
        reason: "empty PPM output".into(),
    })?;
    if magic != b"P6" {
        return Err(PlatformError::CaptureFailed {
            output: "kde-ppm".into(),
            reason: format!("expected P6 PPM, got {:?}", String::from_utf8_lossy(magic)),
        });
    }
    let w: u32 = next_token()
        .and_then(|t| std::str::from_utf8(t).ok())
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| PlatformError::CaptureFailed {
            output: "kde-ppm".into(),
            reason: "invalid PPM width".into(),
        })?;
    let h: u32 = next_token()
        .and_then(|t| std::str::from_utf8(t).ok())
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| PlatformError::CaptureFailed {
            output: "kde-ppm".into(),
            reason: "invalid PPM height".into(),
        })?;
    let maxval: u32 = next_token()
        .and_then(|t| std::str::from_utf8(t).ok())
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| PlatformError::CaptureFailed {
            output: "kde-ppm".into(),
            reason: "invalid PPM maxval".into(),
        })?;
    if maxval != 255 || w == 0 || h == 0 {
        return Err(PlatformError::CaptureFailed {
            output: "kde-ppm".into(),
            reason: format!("unsupported PPM geometry {w}x{h} maxval={maxval}"),
        });
    }
    // Exactly one whitespace byte separates maxval from binary RGB24 payload.
    if pos >= bytes.len() || !bytes[pos].is_ascii_whitespace() {
        return Err(PlatformError::CaptureFailed {
            output: "kde-ppm".into(),
            reason: "missing whitespace before PPM payload".into(),
        });
    }
    pos += 1;

    let px_count = (w as usize)
        .checked_mul(h as usize)
        .ok_or_else(|| PlatformError::CaptureFailed {
            output: "kde-ppm".into(),
            reason: "PPM dimensions overflow".into(),
        })?;
    let rgb_len = px_count * 3;
    let rgba_len = px_count * 4;
    if bytes.len() - pos < rgb_len {
        return Err(PlatformError::CaptureFailed {
            output: "kde-ppm".into(),
            reason: "truncated PPM RGB payload".into(),
        });
    }

    let rgb = &bytes[pos..pos + rgb_len];
    let mut rgba: Vec<u8> = Vec::with_capacity(rgba_len);
    let src_chunks = rgb.as_chunks::<3>().0;
    let dst_chunks = rgba.spare_capacity_mut()[..rgba_len].as_chunks_mut::<4>().0;
    for (s, d) in src_chunks.iter().zip(dst_chunks.iter_mut()) {
        d[0].write(s[0]);
        d[1].write(s[1]);
        d[2].write(s[2]);
        d[3].write(255);
    }
    // SAFETY: every byte in `0..rgba_len` was initialized above.
    #[allow(unsafe_code)]
    unsafe {
        rgba.set_len(rgba_len);
    }
    CaptureFrame::new(w, h, rgba).map_err(|e| PlatformError::CaptureFailed {
        output: "kde-ppm".into(),
        reason: e.to_string(),
    })
}

fn run_spectacle_raw(mode_flag: &str, out_path: &Path) -> Result<CaptureFrame, PlatformError> {
    let output = Command::new("spectacle")
        .args(["-b", "-n", mode_flag, "-o"])
        .arg(out_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| PlatformError::CaptureFailed {
            output: "kde-spectacle".into(),
            reason: format!(
                "failed to launch spectacle (ensure KDE Spectacle is installed): {e}"
            ),
        })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(PlatformError::CaptureFailed {
            output: "kde-spectacle".into(),
            reason: format!("spectacle exited with {}: {}", output.status, stderr.trim()),
        });
    }

    let bytes = fs::read(out_path).map_err(|e| PlatformError::CaptureFailed {
        output: "kde-spectacle".into(),
        reason: format!("failed reading spectacle output: {e}"),
    })?;
    if bytes.starts_with(b"P6") {
        return parse_ppm_p6(&bytes);
    }
    let img = image::load_from_memory(&bytes)
        .map_err(|e| PlatformError::CaptureFailed {
            output: "kde-spectacle".into(),
            reason: format!("failed decoding spectacle image: {e}"),
        })?
        .to_rgba8();
    let (w, h) = img.dimensions();
    CaptureFrame::new(w, h, img.into_raw()).map_err(|e| PlatformError::CaptureFailed {
        output: "kde-spectacle".into(),
        reason: e.to_string(),
    })
}

fn crop_rgba(frame: &CaptureFrame, rect: PhysicalRect) -> Option<CaptureFrame> {
    let c = rect.clamped_to(frame.width, frame.height);
    if c.is_empty() {
        return None;
    }
    let src_stride = (frame.width as usize) * 4;
    let dst_stride = (c.width as usize) * 4;
    let mut rgba = vec![0u8; dst_stride * (c.height as usize)];
    for row in 0..c.height as usize {
        let s = (c.y as usize + row) * src_stride + (c.x as usize) * 4;
        let d = row * dst_stride;
        rgba[d..d + dst_stride].copy_from_slice(&frame.rgba[s..s + dst_stride]);
    }
    CaptureFrame::new(c.width, c.height, rgba).ok()
}

/// Slice a full-desktop composite screenshot into per-monitor `MonitorCapture` frames
/// using the compositor's `wl_output` / `xdg-output` layout geometry.
pub fn slice_composite_frame(
    composite: CaptureFrame,
    monitors: &[MonitorGeometry],
    only_output: Option<&str>,
) -> Vec<MonitorCapture> {
    if monitors.is_empty() {
        let w = composite.width;
        let h = composite.height;
        return vec![MonitorCapture {
            monitor: MonitorGeometry {
                display_id: 0,
                name: "KDE-1".into(),
                logical: LogicalRect {
                    x: 0,
                    y: 0,
                    width: w,
                    height: h,
                },
                physical_width: w,
                physical_height: h,
                scale: 1.0,
                transform: MonitorTransform::Normal,
                focused: true,
            },
            frame: Arc::new(composite),
        }];
    }

    if monitors.len() == 1 {
        let mut mon = monitors[0].clone();
        mon.physical_width = composite.width;
        mon.physical_height = composite.height;
        if mon.logical.width > 0 {
            mon.scale = (f64::from(composite.width) / f64::from(mon.logical.width)).max(1.0);
        }
        return vec![MonitorCapture {
            monitor: mon,
            frame: Arc::new(composite),
        }];
    }

    let min_lx = monitors.iter().map(|m| m.logical.x).min().unwrap_or(0);
    let min_ly = monitors.iter().map(|m| m.logical.y).min().unwrap_or(0);
    let max_lx = monitors
        .iter()
        .map(|m| m.logical.x + m.logical.width as i32)
        .max()
        .unwrap_or(1);
    let max_ly = monitors
        .iter()
        .map(|m| m.logical.y + m.logical.height as i32)
        .max()
        .unwrap_or(1);
    let total_lw = (max_lx - min_lx).max(1) as f64;
    let total_lh = (max_ly - min_ly).max(1) as f64;
    let sx = f64::from(composite.width) / total_lw;
    let sy = f64::from(composite.height) / total_lh;

    let targets: Vec<&MonitorGeometry> = match only_output {
        Some(name) => {
            let matched: Vec<&MonitorGeometry> =
                monitors.iter().filter(|m| m.name == name).collect();
            if matched.is_empty() {
                monitors.iter().collect()
            } else {
                matched
            }
        }
        None => monitors.iter().collect(),
    };

    let mut out = Vec::with_capacity(targets.len());
    for mon in targets {
        let px = ((f64::from(mon.logical.x - min_lx)) * sx).round().max(0.0) as u32;
        let py = ((f64::from(mon.logical.y - min_ly)) * sy).round().max(0.0) as u32;
        let pw = (f64::from(mon.logical.width) * sx).round().max(1.0) as u32;
        let ph = (f64::from(mon.logical.height) * sy).round().max(1.0) as u32;
        if let Some(cropped) = crop_rgba(&composite, PhysicalRect::new(px, py, pw, ph)) {
            let mut m = mon.clone();
            m.physical_width = cropped.width;
            m.physical_height = cropped.height;
            if m.logical.width > 0 {
                m.scale = (f64::from(cropped.width) / f64::from(m.logical.width)).max(1.0);
            }
            out.push(MonitorCapture {
                monitor: m,
                frame: Arc::new(cropped),
            });
        }
    }
    out
}

/// Capture all monitors (or `only_output`) on KDE Plasma 6:
/// tries direct `org.kde.KWin.ScreenShot2` D-Bus pipe first (~15-25 ms), and falls
/// back transparently to uncompressed `.ppm` `spectacle -b -n -f` if unauthorized.
pub fn capture_outputs(
    include_cursor: bool,
    only_output: Option<&str>,
    monitors: &[MonitorGeometry],
) -> Result<Vec<MonitorCapture>, PlatformError> {
    if !monitors.is_empty()
        && let Ok(caps) = capture_outputs_dbus(include_cursor, only_output, monitors)
    {
        return Ok(caps);
    }

    let tmp = next_temp_ppm("kde-screen");
    let full = run_spectacle_raw("-f", &tmp.0)?;
    let sliced = slice_composite_frame(full, monitors, only_output);
    if sliced.is_empty() {
        return Err(PlatformError::NoOutputs);
    }
    Ok(sliced)
}

/// Capture the active window on KDE Plasma 6:
/// tries `org.kde.KWin.ScreenShot2.CaptureActiveWindow` first, then `spectacle -b -n -a`.
pub fn capture_active_window(include_cursor: bool) -> Result<MonitorCapture, PlatformError> {
    let frame = if let Ok(conn) = DbusConnection::session()
        && let Ok((f, _)) = capture_active_window_dbus(&conn, include_cursor)
    {
        f
    } else {
        let tmp = next_temp_ppm("kde-window");
        run_spectacle_raw("-a", &tmp.0)?
    };
    let w = frame.width;
    let h = frame.height;
    Ok(MonitorCapture {
        monitor: MonitorGeometry {
            display_id: 0,
            name: "KDE-ActiveWindow".into(),
            logical: LogicalRect {
                x: 0,
                y: 0,
                width: w,
                height: h,
            },
            physical_width: w,
            physical_height: h,
            scale: 1.0,
            transform: MonitorTransform::Normal,
            focused: true,
        },
        frame: Arc::new(frame),
    })
}

/// Persistent KDE Plasma 6 scrolling capturer: keeps one D-Bus session connection open
/// and calls `CaptureArea` directly (~30-60 FPS) when authorized, or caches fallback to
/// fast raw-PPM `spectacle -b -n -f` without retrying unauthorized D-Bus calls every frame.
pub struct KdeCapturer {
    monitor: MonitorGeometry,
    all_monitors: Vec<MonitorGeometry>,
    include_cursor: bool,
    dbus: Option<DbusConnection>,
}

impl KdeCapturer {
    pub fn new(
        monitor: MonitorGeometry,
        all_monitors: Vec<MonitorGeometry>,
        include_cursor: bool,
    ) -> Self {
        let dbus = DbusConnection::session().ok();
        Self {
            monitor,
            all_monitors,
            include_cursor,
            dbus,
        }
    }

    pub fn capture_rect(&mut self, rect: PhysicalRect) -> Result<CaptureFrame, PlatformError> {
        let clamped = rect.clamped_to(self.monitor.physical_width, self.monitor.physical_height);
        if clamped.is_empty() {
            return Err(PlatformError::CaptureFailed {
                output: self.monitor.name.clone(),
                reason: "scroll crop is empty".into(),
            });
        }

        if let Some(conn) = &self.dbus {
            let scale = self.monitor.scale.max(1.0);
            let lx = self.monitor.logical.x + (f64::from(clamped.x) / scale).floor() as i32;
            let ly = self.monitor.logical.y + (f64::from(clamped.y) / scale).floor() as i32;
            let lw = (f64::from(clamped.width) / scale).ceil().max(1.0) as u32;
            let lh = (f64::from(clamped.height) / scale).ceil().max(1.0) as u32;
            match capture_area_dbus(conn, lx, ly, lw, lh, self.include_cursor) {
                Ok((frame, _)) => return Ok(frame),
                Err(_) => {
                    // Disable D-Bus path for the rest of this scrolling session so we don't
                    // waste a failing roundtrip on every frame when running uninstalled.
                    self.dbus = None;
                }
            }
        }

        let tmp = next_temp_ppm("kde-scroll");
        let full = run_spectacle_raw("-f", &tmp.0)?;
        let caps = slice_composite_frame(full, &self.all_monitors, Some(&self.monitor.name));
        let cap = caps
            .into_iter()
            .find(|c| c.monitor.name == self.monitor.name)
            .ok_or(PlatformError::NoOutputs)?;
        crop_rgba(&cap.frame, clamped).ok_or_else(|| PlatformError::CaptureFailed {
            output: self.monitor.name.clone(),
            reason: "scroll crop is empty".into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_p6_ppm_with_comments_into_opaque_rgba() {
        let mut ppm = b"P6\n# generated by spectacle\n2 1\n255\n".to_vec();
        ppm.extend_from_slice(&[229, 72, 77, 156, 196, 255]);
        let frame = parse_ppm_p6(&ppm).unwrap();
        assert_eq!((frame.width, frame.height), (2, 1));
        assert_eq!(frame.rgba, vec![229, 72, 77, 255, 156, 196, 255, 255]);
    }

    #[test]
    fn maps_qt_image_formats_accurately() {
        assert_eq!(qimage_format_to_pixel(4), Some(PixelFormat::Xrgb8888));
        assert_eq!(qimage_format_to_pixel(6), Some(PixelFormat::Argb8888));
        assert_eq!(qimage_format_to_pixel(17), Some(PixelFormat::Abgr8888));
        assert_eq!(qimage_format_to_pixel(22), Some(PixelFormat::Argb2101010));
        assert_eq!(qimage_format_to_pixel(999), None);
    }

    #[test]
    fn slices_dual_monitor_kde_composite_with_negative_origin_and_hidpi() {
        // Two 100x50 logical monitors side-by-side at 2x scale -> 400x100 physical composite.
        let mut rgba = vec![0u8; 400 * 100 * 4];
        for y in 0..100usize {
            for x in 0..400usize {
                let off = (y * 400 + x) * 4;
                if x < 200 {
                    rgba[off..off + 4].copy_from_slice(&[229, 72, 77, 255]);
                } else {
                    rgba[off..off + 4].copy_from_slice(&[156, 196, 255, 255]);
                }
            }
        }
        let composite = CaptureFrame::new(400, 100, rgba).unwrap();
        let mons = vec![
            MonitorGeometry {
                display_id: 1,
                name: "DP-1".into(),
                logical: LogicalRect {
                    x: -100,
                    y: 0,
                    width: 100,
                    height: 50,
                },
                physical_width: 200,
                physical_height: 100,
                scale: 2.0,
                transform: MonitorTransform::Normal,
                focused: false,
            },
            MonitorGeometry {
                display_id: 2,
                name: "DP-2".into(),
                logical: LogicalRect {
                    x: 0,
                    y: 0,
                    width: 100,
                    height: 50,
                },
                physical_width: 200,
                physical_height: 100,
                scale: 2.0,
                transform: MonitorTransform::Normal,
                focused: true,
            },
        ];

        let sliced = slice_composite_frame(composite, &mons, None);
        assert_eq!(sliced.len(), 2);
        assert_eq!((sliced[0].frame.width, sliced[0].frame.height), (200, 100));
        assert_eq!(
            sliced[0].frame.sample(10, 10),
            veil_core::Rgba8::new(229, 72, 77, 255)
        );
        assert_eq!((sliced[1].frame.width, sliced[1].frame.height), (200, 100));
        assert_eq!(
            sliced[1].frame.sample(10, 10),
            veil_core::Rgba8::new(156, 196, 255, 255)
        );
        assert!((sliced[1].monitor.scale - 2.0).abs() < 0.01);
    }
}
