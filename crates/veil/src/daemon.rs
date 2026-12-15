//! Resident daemon (`veil daemon`), standalone `--oneshot`, `veil pin`, and
//! `veil settings` runners.
//!
//! The daemon runs a single windowless Rune event loop (`App::windowless().keep_running()`)
//! hosting:
//! - StatusNotifierItem system tray (`rune::tray::Tray`).
//! - Pre-registered fullscreen `veil-overlay` slots (`release_gpu_when_hidden()`).
//! - Pre-registered floating `veil-pin` slots (`release_gpu_when_hidden()`).
//! - One `veil-toast` post-capture notification overlay (`release_gpu_when_hidden()`).
//! - On-demand Settings window (`app.open()` / `release_gpu_when_closed()`).
//! - Lightweight Unix socket IPC thread (`$XDG_RUNTIME_DIR/veil/ipc.sock`).

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::Local;
use rune::tray::{Tray, TrayEvent, TrayItem, TraySpec};
use rune::{
    Align, App, AppHandle, AppSpec, DisplayTarget, KeyPolicy, NativeDisplayId, OverlayHandle,
    OverlayInput, OverlayLevel, OverlayOptions, OverlayPlacement, OverlaySpec, ScreenEdge,
    WindowHandle, WindowSpec,
};
use veil_core::{
    AudioMode, CaptureFrame, Config, Document, LogicalRect, MonitorGeometry, MonitorTransform,
    PhysicalRect, PinTarget, RecordKind, RectF, ScrollingStitcher, SessionAction,
};
use veil_export::{encode_image, render_document_arc, save_atomic};
use veil_ipc::{CaptureRequest, CaptureTarget, Request, Response};
use veil_platform::last_region::{self, LastRegion};
use veil_platform::ocr::{OcrPort, is_ocr_available, ocr_from_config};
use veil_platform::record::{ActiveRecording, RecordSpec};
use veil_platform::upload::uploader_from_config;
use veil_platform::{MonitorCapture, clipboard, ditox_bridge, syl};

use crate::overlay::{self, OVERLAY_NAMESPACE, OverlayState};
use crate::pin::{self, PIN_NAMESPACE, PinState};
use crate::record_hud::{
    self, FRAME_NAMESPACE, FrameKind, FrameState, HUD_NAMESPACE, HUD_SIZE, HudMode, HudState,
};
use crate::settings::{self, SETTINGS_SIZE, SettingsState};
use crate::theme;
use crate::toast::{self, TOAST_NAMESPACE, TOAST_SIZE, ToastState};
use crate::trim::{self, TRIM_NAMESPACE, TRIM_SIZE, TrimState};

const MAX_OVERLAY_SLOTS: usize = 4;
const MAX_PIN_SLOTS: usize = 8;

/// Decode raw PNG/JPEG/WebP bytes into a `CaptureFrame`.
pub fn decode_image_bytes(bytes: &[u8]) -> Result<Arc<CaptureFrame>, String> {
    let img = image::load_from_memory(bytes)
        .map_err(|e| format!("failed decoding image: {e}"))?
        .to_rgba8();
    let (w, h) = img.dimensions();
    CaptureFrame::new(w, h, img.into_raw())
        .map(Arc::new)
        .map_err(|e| e.to_string())
}

/// Load an image file (or stdin when `path == "-"`) into a `CaptureFrame`.
pub fn load_image_frame(path: &Path) -> Result<Arc<CaptureFrame>, String> {
    let bytes = if path.as_os_str() == "-" {
        let mut buf = Vec::new();
        std::io::stdin()
            .read_to_end(&mut buf)
            .map_err(|e| format!("failed reading image from stdin: {e}"))?;
        buf
    } else {
        std::fs::read(path).map_err(|e| format!("failed reading {}: {e}", path.display()))?
    };
    decode_image_bytes(&bytes)
}

pub fn load_clipboard_frame() -> Result<Arc<CaptureFrame>, String> {
    let bytes = clipboard::read_png().map_err(|e| e.to_string())?;
    decode_image_bytes(&bytes)
}

pub fn save_config_file(cfg: &Config) -> Result<(), String> {
    let path = veil_core::config::config_path();
    let rendered = cfg.render().map_err(|e| e.to_string())?;
    save_atomic(&path, rendered.as_bytes()).map_err(|e| e.to_string())
}

struct ScrollingSession {
    stitcher: Mutex<Option<ScrollingStitcher>>,
    stop: Arc<AtomicBool>,
    output_path: Option<PathBuf>,
}

fn display_target(display_id: i64) -> DisplayTarget {
    #[cfg(target_os = "linux")]
    {
        if display_id > 0 {
            DisplayTarget::Native(NativeDisplayId::Wayland(display_id as u32))
        } else {
            DisplayTarget::Primary
        }
    }
    #[cfg(target_os = "windows")]
    {
        if display_id != 0 {
            DisplayTarget::Native(NativeDisplayId::Windows(display_id as isize))
        } else {
            DisplayTarget::Primary
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = display_id;
        DisplayTarget::Primary
    }
}

fn capture_with_windows(
    config: &Config,
) -> (
    Result<Vec<MonitorCapture>, veil_platform::PlatformError>,
    std::collections::HashMap<String, Vec<veil_core::WindowCandidate>>,
) {
    veil_platform::capture_with_windows(config.capture.include_cursor, config.capture.window_snap)
}

#[derive(Clone)]
struct DaemonContext {
    overlays: Vec<OverlayHandle<OverlayState>>,
    pins: Vec<OverlayHandle<PinState>>,
    pin_cursor: Arc<AtomicUsize>,
    toast: OverlayHandle<ToastState>,
    hud: OverlayHandle<HudState>,
    frame: OverlayHandle<FrameState>,
    app: AppHandle<SettingsState>,
    trim_app: AppHandle<TrimState>,
    trim_window: WindowHandle,
    config: Arc<Mutex<Config>>,
    busy: Arc<AtomicBool>,
    recording: Arc<Mutex<Option<ActiveRecording>>>,
    last_recording: Arc<Mutex<Option<PathBuf>>>,
    scrolling: Arc<Mutex<Option<Arc<ScrollingSession>>>>,
}

impl DaemonContext {
    fn show_toast(
        &self,
        title: impl Into<String>,
        subtitle: impl Into<String>,
        frame: Option<Arc<CaptureFrame>>,
        is_error: bool,
    ) {
        let show = self.config.lock().unwrap().general.show_toast;
        if !show && !is_error {
            return;
        }
        let toast_hide = self.toast.clone();
        let on_hide: toast::ToastHideCallback = Arc::new(move || {
            toast_hide.hide();
            toast_hide.update(|s, _| s.clear());
        });
        let ctx_pin = self.clone();
        let on_pin: toast::ToastPinCallback = Arc::new(move |f| {
            ctx_pin.spawn_pin(f);
        });
        let title = title.into();
        let subtitle = subtitle.into();
        self.toast.update(move |st, tx| {
            tx.instant();
            st.show_capture(title, subtitle, frame, is_error, Some(on_pin), Some(on_hide));
            tx.wake_after(Duration::from_secs(4));
        });
        self.toast.show();
    }

    fn show_recording_toast(
        &self,
        title: impl Into<String>,
        subtitle: impl Into<String>,
        trim_path: PathBuf,
        is_error: bool,
    ) {
        let show = self.config.lock().unwrap().general.show_toast;
        if !show && !is_error {
            return;
        }
        let toast_hide = self.toast.clone();
        let on_hide: toast::ToastHideCallback = Arc::new(move || {
            toast_hide.hide();
            toast_hide.update(|s, _| s.clear());
        });
        let ctx_trim = self.clone();
        let on_trim: toast::ToastTrimCallback = Arc::new(move |p| {
            ctx_trim.open_trim(Some(p));
        });
        let title = title.into();
        let subtitle = subtitle.into();
        self.toast.update(move |st, tx| {
            tx.instant();
            st.show_capture(title, subtitle, None, is_error, None, Some(on_hide));
            st.set_trim(trim_path, on_trim);
            tx.wake_after(Duration::from_secs(7));
        });
        self.toast.show();
    }

    fn open_trim(&self, path: Option<PathBuf>) {
        let target = path.or_else(|| self.last_recording.lock().unwrap().clone());
        let ctx_export = self.clone();
        let on_exported: trim::TrimExportedCallback = Arc::new(move |out_path, kind| {
            *ctx_export.last_recording.lock().unwrap() = Some(out_path.clone());
            let name = out_path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| out_path.display().to_string());
            let label = match kind {
                veil_core::TrimMediaKind::Gif => "GIF",
                veil_core::TrimMediaKind::Video => "MP4",
            };
            ctx_export.show_recording_toast(format!("Trimmed {label}"), name, out_path, false);
        });
        let dark = match self.config.lock().unwrap().appearance.theme {
            veil_core::ThemeMode::System => None,
            veil_core::ThemeMode::Dark => Some(true),
            veil_core::ThemeMode::Light => Some(false),
        };
        self.trim_app.update(move |st, tx| {
            tx.instant();
            st.dark = dark;
            st.on_exported = Some(on_exported);
            if let Some(p) = target {
                st.open_file(p);
            }
        });
        self.trim_window.open();
    }

    fn spawn_pin(&self, frame: Arc<CaptureFrame>) {
        let slot = self.pin_cursor.load(Ordering::Relaxed) % self.pins.len().max(1);
        let x = 140.0 + (slot as f32) * 36.0;
        let y = 120.0 + (slot as f32) * 36.0;
        self.spawn_pin_at(frame, DisplayTarget::Primary, (x, y), 1.0);
    }

    fn spawn_pin_at(
        &self,
        frame: Arc<CaptureFrame>,
        display: DisplayTarget,
        pos: (f32, f32),
        scale: f32,
    ) {
        if self.pins.is_empty() {
            return;
        }
        let slot = self.pin_cursor.fetch_add(1, Ordering::Relaxed) % self.pins.len();
        let handle = self.pins[slot].clone();
        let s = scale.max(1.0);
        let x = pos.0.max(0.0);
        let y = pos.1.max(0.0);
        let w = (frame.width as f32 / s).clamp(48.0, 1400.0);
        let h = (frame.height as f32 / s).clamp(48.0, 900.0);

        let h_place = handle.clone();
        let on_place: pin::PinPlaceCallback = Arc::new(move |px, py, pw, ph| {
            h_place.set_placement(Some(OverlayPlacement::Rect {
                x: px,
                y: py,
                width: pw,
                height: ph,
            }));
        });
        let h_input = handle.clone();
        let ctx_ghost = self.clone();
        let on_click_through: pin::PinClickThroughCallback = Arc::new(move |ghost| {
            h_input.set_input(if ghost {
                OverlayInput::None
            } else {
                OverlayInput::All
            });
            if ghost {
                ctx_ghost.show_toast(
                    "Ghost mode active",
                    "Click-through on · Tray or 'veil pin --restore' unlocks",
                    None,
                    false,
                );
            }
        });
        let ctx_copy = self.clone();
        let on_copy: pin::PinCopyCallback = Arc::new(move |f| {
            let ctx_thread = ctx_copy.clone();
            std::thread::spawn(move || {
                match encode_image(&f, veil_core::ImageFormat::Png, 92)
                    .map_err(|e| e.to_string())
                    .and_then(|bytes| {
                        clipboard::copy_png_with_rgba(&bytes, f.width, f.height, &f.rgba)
                            .map_err(|e| e.to_string())
                    }) {
                    Ok(()) => ctx_thread.show_toast(
                        "Copied pinned image",
                        format!("{} × {}", f.width, f.height),
                        Some(f),
                        false,
                    ),
                    Err(err) => ctx_thread.show_toast("Copy failed", err, None, true),
                }
            });
        });
        let h_close = handle.clone();
        let on_close: pin::PinCloseCallback = Arc::new(move || {
            h_close.set_input(OverlayInput::All);
            h_close.hide();
            h_close.update(|st, _| st.clear());
        });
        let on_cursor: pin::PinCursorCallback = Arc::new(veil_platform::cursor_pos);

        handle.set_input(OverlayInput::All);
        handle.set_display(display);
        handle.set_placement(Some(OverlayPlacement::Rect {
            x,
            y,
            width: w,
            height: h,
        }));
        handle.update(move |st, tx| {
            tx.instant();
            st.load(
                frame,
                (x, y),
                s,
                Some(on_place),
                Some(on_copy),
                Some(on_close),
                Some(on_cursor),
            );
            st.set_click_through_callback(on_click_through);
        });
        handle.show();
        handle.request_keys();
    }

    fn close_all_pins(&self) {
        for h in &self.pins {
            h.set_input(OverlayInput::All);
            h.hide();
            h.update(|st, tx| {
                tx.instant();
                st.clear();
            });
        }
        crate::startup::trim_heap();
    }

    fn restore_all_pins(&self) {
        for h in &self.pins {
            h.set_input(OverlayInput::All);
            h.update(|st, tx| {
                if st.click_through {
                    tx.instant();
                    st.set_click_through(false);
                }
            });
        }
    }

    fn show_capture_frame(&self, display: DisplayTarget, rect: RectF, kind: FrameKind) {
        self.frame.set_display(display);
        self.frame.set_placement(Some(OverlayPlacement::FullScreen));
        self.frame.set_input(OverlayInput::None);
        self.frame.update(move |st, tx| {
            tx.instant();
            st.show(rect, kind);
        });
        self.frame.show();
    }

    fn hide_capture_frame(&self) {
        self.frame.hide();
        self.frame.update(|st, tx| {
            tx.instant();
            st.clear();
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn start_recording(
        &self,
        rect: PhysicalRect,
        logical_rect: RectF,
        monitor_name: String,
        monitor_display_id: i64,
        monitor_logical: LogicalRect,
        monitor_scale: f32,
        kind: RecordKind,
        audio: AudioMode,
        fps_override: Option<u32>,
        output_override: Option<PathBuf>,
    ) -> Result<(), String> {
        if self.recording.lock().unwrap().is_some() {
            return Err("recording already active".into());
        }
        let cfg = self.config.lock().unwrap().clone();
        let output_path = output_override.unwrap_or_else(|| {
            let home = veil_core::config::user_home_dir();
            cfg.next_record_path(home.as_deref(), Local::now(), kind.extension())
        });
        let spec = RecordSpec {
            rect,
            monitor_logical,
            monitor_scale,
            monitor_name,
            kind,
            audio,
            fps: fps_override.unwrap_or(cfg.record.fps),
            gif_fps: fps_override.unwrap_or(cfg.record.gif_fps),
            output_path,
        };
        let active = ActiveRecording::start(spec).map_err(|e| e.to_string())?;
        *self.recording.lock().unwrap() = Some(active);

        let display = display_target(monitor_display_id);
        self.show_capture_frame(display.clone(), logical_rect, FrameKind::Recording);

        let ctx_stop = self.clone();
        let on_stop: record_hud::HudCallback = Arc::new(move || {
            ctx_stop.stop_recording();
        });
        let rec_arc = self.recording.clone();
        let on_tick = Arc::new(move || {
            let guard = rec_arc.lock().unwrap();
            guard.as_ref().map(|r| HudMode::Recording {
                kind: r.kind(),
                audio: r.audio(),
                elapsed_secs: r.elapsed().as_secs(),
            })
        });
        self.hud.set_display(display);
        self.hud.update(move |st, tx| {
            tx.instant();
            st.show_recording(kind, audio, on_stop, on_tick);
            tx.wake_after(Duration::from_millis(250));
        });
        self.hud.show();
        Ok(())
    }

    fn stop_recording(&self) {
        let active = self.recording.lock().unwrap().take();
        self.hide_capture_frame();
        self.hud.hide();
        self.hud.update(|st, tx| {
            tx.instant();
            st.clear();
        });
        let Some(rec) = active else {
            return;
        };
        let kind = rec.kind();
        let ctx = self.clone();
        std::thread::spawn(move || match rec.stop() {
            Ok(path) => {
                *ctx.last_recording.lock().unwrap() = Some(path.clone());
                let uri = format!("file://{}\n", path.display());
                let _ = clipboard::copy_bytes("text/uri-list", uri.as_bytes());
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string());
                let auto_trim = ctx.config.lock().unwrap().record.open_trim_after_record;
                if auto_trim {
                    ctx.open_trim(Some(path));
                } else {
                    ctx.show_recording_toast(format!("Saved {}", kind.label()), name, path, false);
                }
            }
            Err(err) => {
                ctx.show_toast("Recording failed", err.to_string(), None, true);
            }
        });
    }

    fn start_scrolling(
        &self,
        rect: PhysicalRect,
        logical_rect: RectF,
        monitor_name: String,
        monitor_display_id: i64,
        output_path: Option<PathBuf>,
    ) -> Result<(), String> {
        if self.scrolling.lock().unwrap().is_some() {
            return Err("scrolling capture already active".into());
        }
        // Exclude the hardware mouse cursor during scrolling capture so the wheel pointer
        // is never stamped repeatedly into the stitched output.
        let mut capturer = veil_platform::OutputCapturer::new(&monitor_name, false)
            .map_err(|e| e.to_string())?;
        let display_id = if monitor_display_id != 0 {
            monitor_display_id
        } else {
            capturer.display_id()
        };
        let first_crop = capturer.capture_rect(rect).map_err(|e| e.to_string())?;
        let w = first_crop.width;
        let h = first_crop.height;

        let session = Arc::new(ScrollingSession {
            stitcher: Mutex::new(Some(ScrollingStitcher::new(first_crop))),
            stop: Arc::new(AtomicBool::new(false)),
            output_path,
        });
        *self.scrolling.lock().unwrap() = Some(session.clone());

        let display = display_target(display_id);
        self.show_capture_frame(display.clone(), logical_rect, FrameKind::Scrolling);

        let ctx_done = self.clone();
        let on_done: record_hud::HudCallback = Arc::new(move || {
            ctx_done.finish_scrolling(false);
        });
        let ctx_cancel = self.clone();
        let on_cancel: record_hud::HudCallback = Arc::new(move || {
            ctx_cancel.finish_scrolling(true);
        });
        let sess_tick = session.clone();
        let on_tick = Arc::new(move || {
            if sess_tick.stop.load(Ordering::Relaxed) {
                return Some(HudMode::Hidden);
            }
            let guard = sess_tick.stitcher.lock().unwrap();
            let st = guard.as_ref()?;
            Some(HudMode::Scrolling {
                width: st.width(),
                height: st.height(),
                frames: st.frame_count(),
            })
        });
        self.hud.set_display(display);
        self.hud.update(move |st, tx| {
            tx.instant();
            st.show_scrolling(w, h, on_done, on_cancel, on_tick);
            tx.wake_after(Duration::from_millis(200));
        });
        self.hud.show();

        // Pace captures at ~22 FPS (45 ms) reusing the single Wayland connection & shm buffer
        // so brisk mouse-wheel/trackpad scrolls always preserve ample vertical overlap.
        std::thread::spawn(move || {
            const FRAME_INTERVAL: Duration = Duration::from_millis(45);
            while !session.stop.load(Ordering::Relaxed) {
                let tick_start = std::time::Instant::now();
                if let Ok(cropped) = capturer.capture_rect(rect) {
                    let mut guard = session.stitcher.lock().unwrap();
                    if let Some(st) = guard.as_mut() {
                        let _ = st.push_frame(cropped);
                    } else {
                        break;
                    }
                }
                if session.stop.load(Ordering::Relaxed) {
                    break;
                }
                if let Some(rem) = FRAME_INTERVAL.checked_sub(tick_start.elapsed()) {
                    std::thread::sleep(rem);
                }
            }
        });
        Ok(())
    }

    fn finish_scrolling(&self, cancelled: bool) {
        let Some(session) = self.scrolling.lock().unwrap().take() else {
            return;
        };
        session.stop.store(true, Ordering::SeqCst);
        self.hide_capture_frame();
        self.hud.hide();
        self.hud.update(|st, tx| {
            tx.instant();
            st.clear();
        });
        if cancelled {
            let _ = session.stitcher.lock().unwrap().take();
            crate::startup::trim_heap();
            return;
        }
        let ctx = self.clone();
        std::thread::spawn(move || {
            let Some(stitcher) = session.stitcher.lock().unwrap().take() else {
                return;
            };
            let final_frame = stitcher.finish();
            let cfg = ctx.config.lock().unwrap().clone();
            let doc = Document::new(
                Arc::new(final_frame),
                PhysicalRect::new(0, 0, u32::MAX, u32::MAX),
            );
            let req = CaptureRequest {
                output_path: session.output_path.clone(),
                ..Default::default()
            };
            let action = if req.output_path.is_some() {
                SessionAction::SavePng(doc)
            } else {
                SessionAction::CopyPng(doc)
            };
            match execute_action(action, &cfg, &req) {
                Ok(Some(rep)) => ctx.show_toast(rep.title, rep.subtitle, rep.frame, false),
                Ok(None) => {}
                Err(err) => ctx.show_toast("Scrolling export failed", err, None, true),
            }
            crate::startup::trim_heap();
        });
    }

    fn shutdown_active_sessions(&self) {
        self.finish_scrolling(true);
        if let Some(rec) = self.recording.lock().unwrap().take() {
            let _ = rec.stop();
        }
    }

    fn spawn_immediate_capture(&self, req: CaptureRequest) {
        let ctx = self.clone();
        std::thread::spawn(move || {
            let cfg = ctx.config.lock().unwrap().clone();
            match capture_immediate(&cfg, &req) {
                Ok(Some(rep)) => {
                    ctx.show_toast(rep.title, rep.subtitle, rep.frame, false);
                }
                Ok(None) => {}
                Err(err) => ctx.show_toast("Capture failed", err, None, true),
            }
            crate::startup::trim_heap();
        });
    }

    fn trigger_edit_frame(&self, frame: Arc<CaptureFrame>) -> Result<(), String> {
        if self.busy.swap(true, Ordering::SeqCst) {
            return Err("capture already active".into());
        }
        let cfg = self.config.lock().unwrap().clone();
        let mons = veil_platform::monitors();
        let focused = mons.iter().find(|m| m.focused).or_else(|| mons.first());

        let (mon, canvas_frame, preselect_phys) = if let Some(m) = focused {
            let cw = m.physical_width.max(frame.width).max(1);
            let ch = m.physical_height.max(frame.height).max(1);
            let mon = MonitorGeometry {
                display_id: m.display_id,
                name: m.name.clone(),
                logical: if m.physical_width >= frame.width && m.physical_height >= frame.height {
                    m.logical
                } else {
                    LogicalRect {
                        x: m.logical.x,
                        y: m.logical.y,
                        width: ((cw as f32 / m.scale.max(1.0) as f32).round() as u32).max(1),
                        height: ((ch as f32 / m.scale.max(1.0) as f32).round() as u32).max(1),
                    }
                },
                physical_width: cw,
                physical_height: ch,
                scale: m.scale,
                transform: MonitorTransform::Normal,
                focused: true,
            };
            let (canvas, rect) = center_frame_on_canvas(&frame, cw, ch);
            (mon, canvas, rect)
        } else {
            let cw = frame.width.max(800);
            let ch = frame.height.max(600);
            let mon = MonitorGeometry {
                display_id: 0,
                name: "edit".into(),
                logical: LogicalRect {
                    x: 0,
                    y: 0,
                    width: cw,
                    height: ch,
                },
                physical_width: cw,
                physical_height: ch,
                scale: 1.0,
                transform: MonitorTransform::Normal,
                focused: true,
            };
            let (canvas, rect) = center_frame_on_canvas(&frame, cw, ch);
            (mon, canvas, rect)
        };

        let cap = MonitorCapture {
            monitor: mon,
            frame: canvas_frame,
        };
        present_captures(
            &self.overlays,
            vec![cap],
            Default::default(),
            cfg,
            CaptureRequest::default(),
            self.busy.clone(),
            Some(self.clone()),
            None,
        );
        if let Some(h) = self.overlays.first() {
            h.update(move |st, tx| {
                tx.instant();
                if let Some(sess) = &mut st.session {
                    sess.select_physical_region(preselect_phys);
                }
                st.sync_resize_edits();
            });
        }
        Ok(())
    }

    fn trigger_region_capture(&self, cap_req: CaptureRequest) -> Result<(), String> {
        if self.busy.swap(true, Ordering::SeqCst) {
            return Err("capture already active".into());
        }
        let ctx = self.clone();
        std::thread::spawn(move || {
            if cap_req.delay_ms > 0 {
                std::thread::sleep(Duration::from_millis(cap_req.delay_ms));
            }
            let cfg = ctx.config.lock().unwrap().clone();
            let (captures_res, windows_map) = capture_with_windows(&cfg);
            match captures_res {
                Ok(captures) => {
                    present_captures(
                        &ctx.overlays,
                        captures,
                        windows_map,
                        cfg,
                        cap_req,
                        ctx.busy.clone(),
                        Some(ctx.clone()),
                        None,
                    );
                }
                Err(err) => {
                    eprintln!("veil: capture failed: {err}");
                    ctx.show_toast("Capture failed", err.to_string(), None, true);
                    ctx.busy.store(false, Ordering::SeqCst);
                }
            }
        });
        Ok(())
    }
}

/// Rendered pin ready to spawn on a target monitor and position.
pub struct RenderedPin {
    pub frame: Arc<CaptureFrame>,
    pub monitor_display_id: Option<i64>,
    pub logical_pos: (f32, f32),
    pub scale: f32,
}

/// Summary returned after executing a terminal capture action.
pub struct ActionReport {
    pub title: String,
    pub subtitle: String,
    pub frame: Option<Arc<CaptureFrame>>,
    pub pins: Vec<RenderedPin>,
}

fn center_frame_on_canvas(
    frame: &Arc<CaptureFrame>,
    cw: u32,
    ch: u32,
) -> (Arc<CaptureFrame>, PhysicalRect) {
    if frame.width == cw && frame.height == ch {
        return (
            Arc::clone(frame),
            PhysicalRect::new(0, 0, frame.width, frame.height),
        );
    }
    let mut rgba = vec![0u8; (cw as usize) * (ch as usize) * 4];
    for px in rgba.as_chunks_mut::<4>().0 {
        *px = [11, 13, 17, 255];
    }
    let ox = (cw.saturating_sub(frame.width)) / 2;
    let oy = (ch.saturating_sub(frame.height)) / 2;
    let copy_w = frame.width.min(cw - ox);
    let copy_h = frame.height.min(ch - oy);
    let row_bytes = (copy_w as usize) * 4;
    let src_stride = (frame.width as usize) * 4;
    let dst_stride = (cw as usize) * 4;
    for row in 0..copy_h as usize {
        let src_off = row * src_stride;
        let dst_off = (oy as usize + row) * dst_stride + (ox as usize) * 4;
        rgba[dst_off..dst_off + row_bytes].copy_from_slice(&frame.rgba[src_off..src_off + row_bytes]);
    }
    let canvas = CaptureFrame::new(cw, ch, rgba).expect("obsidian canvas dims valid");
    (
        Arc::new(canvas),
        PhysicalRect::new(ox, oy, copy_w, copy_h),
    )
}

fn collect_ditox_siblings(
    rendered: &CaptureFrame,
    png_bytes: &[u8],
    config: &Config,
    ocr_port: Option<&dyn OcrPort>,
) -> Vec<String> {
    if !config.ditox.enabled {
        return Vec::new();
    }
    let qr = if config.ditox.ingest_qr_sibling {
        let full = PhysicalRect::new(0, 0, rendered.width, rendered.height);
        veil_export::detect_qr_in_crop(rendered, full)
    } else {
        None
    };
    let ocr = if config.ditox.ingest_ocr_sibling && config.ocr.enabled {
        ocr_port.and_then(|port| port.extract_text(png_bytes).ok())
    } else {
        None
    };
    ditox_bridge::build_sibling_texts(qr.as_deref(), ocr.as_deref())
}

fn spawn_ditox_siblings(rendered: Arc<CaptureFrame>, png_bytes: Vec<u8>, config: &Config) {
    if !config.ditox.enabled || !ditox_bridge::is_available() {
        return;
    }
    let run_ocr = config.ditox.ingest_ocr_sibling && is_ocr_available(&config.ocr);
    if !config.ditox.ingest_qr_sibling && !run_ocr {
        return;
    }
    let cfg = config.clone();
    std::thread::spawn(move || {
        let ocr = if run_ocr { ocr_from_config(&cfg.ocr) } else { None };
        let siblings = collect_ditox_siblings(&rendered, &png_bytes, &cfg, ocr.as_deref());
        for text in siblings {
            let _ = ditox_bridge::ingest_text(&text);
        }
    });
}

fn save_rendered_frame(
    rendered: Arc<CaptureFrame>,
    config: &Config,
    path: &Path,
) -> Result<ActionReport, String> {
    let dims = format!("{} × {}", rendered.width, rendered.height);
    let bytes = encode_image(&rendered, config.general.format, config.general.jpeg_quality)
        .map_err(|e| e.to_string())?;
    save_atomic(path, &bytes).map_err(|e| e.to_string())?;
    if config.general.copy_after_save {
        let png_bytes = if config.general.format == veil_core::ImageFormat::Png {
            bytes
        } else {
            encode_image(&rendered, veil_core::ImageFormat::Png, 92)
                .map_err(|e| e.to_string())?
        };
        clipboard::copy_png_with_rgba(&png_bytes, rendered.width, rendered.height, &rendered.rgba)
            .map_err(|e| e.to_string())?;
        spawn_ditox_siblings(rendered.clone(), png_bytes, config);
    }
    Ok(ActionReport {
        title: format!("Saved {dims}"),
        subtitle: path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string()),
        frame: Some(rendered),
        pins: Vec::new(),
    })
}

/// Export a captured `Document` according to `action` and optional CLI `CaptureRequest`.
pub fn execute_action(
    action: SessionAction,
    config: &Config,
    req: &CaptureRequest,
) -> Result<Option<ActionReport>, String> {
    match action {
        SessionAction::Cancel
        | SessionAction::StartRecording { .. }
        | SessionAction::StartScrolling { .. } => Ok(None),
        SessionAction::CopyHex(hex) => {
            clipboard::copy_text(&hex).map_err(|e| e.to_string())?;
            Ok(Some(ActionReport {
                title: format!("Copied {hex}"),
                subtitle: "Color copied to clipboard".into(),
                frame: None,
                pins: Vec::new(),
            }))
        }
        SessionAction::CopyQr(qr) => {
            clipboard::copy_text(&qr).map_err(|e| e.to_string())?;
            Ok(Some(ActionReport {
                title: "Copied QR code".into(),
                subtitle: qr.chars().take(48).collect(),
                frame: None,
                pins: Vec::new(),
            }))
        }
        SessionAction::CopyPng(doc) => {
            let rendered = render_document_arc(&doc).map_err(|e| e.to_string())?;
            if req.stdout {
                let bytes = encode_image(&rendered, config.general.format, config.general.jpeg_quality)
                    .map_err(|e| e.to_string())?;
                std::io::stdout()
                    .write_all(&bytes)
                    .map_err(|e| format!("stdout write failed: {e}"))?;
                return Ok(None);
            }
            if let Some(path) = &req.output_path {
                return save_rendered_frame(rendered, config, path).map(Some);
            }
            let dims = format!("{} × {}", rendered.width, rendered.height);
            let png_bytes = encode_image(&rendered, veil_core::ImageFormat::Png, 92)
                .map_err(|e| e.to_string())?;
            clipboard::copy_png_with_rgba(&png_bytes, rendered.width, rendered.height, &rendered.rgba)
                .map_err(|e| e.to_string())?;
            spawn_ditox_siblings(rendered.clone(), png_bytes, config);
            Ok(Some(ActionReport {
                title: format!("Copied {dims}"),
                subtitle: "PNG ready on clipboard".into(),
                frame: Some(rendered),
                pins: Vec::new(),
            }))
        }
        SessionAction::SavePng(doc) => {
            let rendered = render_document_arc(&doc).map_err(|e| e.to_string())?;
            let path = req.output_path.clone().unwrap_or_else(|| {
                let home = veil_core::config::user_home_dir();
                config.next_save_path(home.as_deref(), Local::now())
            });
            save_rendered_frame(rendered, config, &path).map(Some)
        }
        SessionAction::Pin(PinTarget {
            doc,
            monitor_display_id,
            logical_pos,
            scale,
        }) => {
            let rendered = render_document_arc(&doc).map_err(|e| e.to_string())?;
            let w = rendered.width;
            let h = rendered.height;
            let mon = (monitor_display_id != 0).then_some(monitor_display_id);
            Ok(Some(ActionReport {
                title: format!("Pinned {w} × {h}"),
                subtitle: "Scroll zooms · R rotates · Ctrl+T ghost · Esc closes".into(),
                frame: None,
                pins: vec![RenderedPin {
                    frame: rendered,
                    monitor_display_id: mon,
                    logical_pos,
                    scale,
                }],
            }))
        }
        SessionAction::PinMultiple(targets) => {
            let mut pins = Vec::with_capacity(targets.len());
            for t in targets {
                let rendered = render_document_arc(&t.doc).map_err(|e| e.to_string())?;
                let mon = (t.monitor_display_id != 0).then_some(t.monitor_display_id);
                pins.push(RenderedPin {
                    frame: rendered,
                    monitor_display_id: mon,
                    logical_pos: t.logical_pos,
                    scale: t.scale,
                });
            }
            let count = pins.len();
            Ok(Some(ActionReport {
                title: format!("Pinned {count} regions"),
                subtitle: "Right-click or Esc closes each pin".into(),
                frame: None,
                pins,
            }))
        }
        SessionAction::Ocr(doc) => {
            let rendered = render_document_arc(&doc).map_err(|e| e.to_string())?;
            let png_bytes = encode_image(&rendered, veil_core::ImageFormat::Png, 92)
                .map_err(|e| e.to_string())?;
            let port = ocr_from_config(&config.ocr)
                .ok_or_else(|| veil_platform::ocr::ocr_unavailable_hint(&config.ocr))?;
            let text = port.extract_text(&png_bytes).map_err(|e| e.to_string())?;
            clipboard::copy_text(&text).map_err(|e| e.to_string())?;
            if config.ditox.enabled {
                ditox_bridge::spawn_ingest_image(png_bytes);
            }
            let chars = text.chars().count();
            Ok(Some(ActionReport {
                title: format!("OCR copied ({chars} chars)"),
                subtitle: text.lines().next().unwrap_or("").chars().take(42).collect(),
                frame: Some(rendered),
                pins: Vec::new(),
            }))
        }
        SessionAction::Upload(doc) => {
            let rendered = render_document_arc(&doc).map_err(|e| e.to_string())?;
            let bytes = encode_image(&rendered, config.general.format, config.general.jpeg_quality)
                .map_err(|e| e.to_string())?;
            let filename = format!(
                "{}.{}",
                Local::now().format(&config.general.filename_template),
                config.general.format.extension()
            );
            let uploader = uploader_from_config(&config.upload);
            let url = uploader
                .upload(&filename, config.general.format.mime(), &bytes)
                .map_err(|e| e.to_string())?;
            clipboard::copy_text(&url).map_err(|e| e.to_string())?;
            Ok(Some(ActionReport {
                title: "Uploaded & copied URL".into(),
                subtitle: url,
                frame: Some(rendered),
                pins: Vec::new(),
            }))
        }
        SessionAction::AskSyl(doc) => {
            let rendered = render_document_arc(&doc).map_err(|e| e.to_string())?;
            let png_bytes = encode_image(&rendered, veil_core::ImageFormat::Png, 92)
                .map_err(|e| e.to_string())?;
            let _ = clipboard::copy_png_with_rgba(
                &png_bytes,
                rendered.width,
                rendered.height,
                &rendered.rgba,
            );
            let path = syl::send_to_syl(&png_bytes, &config.syl.prompt).map_err(|e| e.to_string())?;
            Ok(Some(ActionReport {
                title: "Sent to Syl".into(),
                subtitle: path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string()),
                frame: Some(rendered),
                pins: Vec::new(),
            }))
        }
    }
}

/// Immediate non-interactive capture (`--screen`, `--window`, or `--last`).
/// Captures only the single target output when known, avoiding redundant multi-monitor reads.
pub fn capture_immediate(config: &Config, req: &CaptureRequest) -> Result<Option<ActionReport>, String> {
    if req.delay_ms > 0 {
        std::thread::sleep(Duration::from_millis(req.delay_ms));
    }
    let last_saved = if req.target == CaptureTarget::Last {
        Some(
            last_region::load()
                .ok_or_else(|| "no previous region recorded yet (capture a region first)".to_string())?,
        )
    } else {
        None
    };

    let active_win = if req.target == CaptureTarget::Window {
        veil_platform::active_window_physical()
    } else {
        None
    };

    // KDE Plasma 6 (and other compositors without global window-tree IPC) can capture
    // the active window directly without pre-fetching monitor coordinates.
    let direct_window_cap = if req.target == CaptureTarget::Window && active_win.is_none() {
        match veil_platform::capture_active_window_direct(config.capture.include_cursor) {
            Some(Ok(cap)) => Some(cap),
            Some(Err(err)) => return Err(err.to_string()),
            None => return Err("no active window found".to_string()),
        }
    } else {
        None
    };

    let captures = if let Some(cap) = direct_window_cap {
        vec![cap]
    } else {
        match (&req.target, &last_saved, &active_win) {
            (CaptureTarget::Last, Some(last), _) => veil_platform::capture_outputs(
                config.capture.include_cursor,
                Some(last.monitor_name.as_str()),
            )
            .map_err(|e| e.to_string())?,
            (CaptureTarget::Window, _, Some((mon_name, _))) => veil_platform::capture_outputs(
                config.capture.include_cursor,
                Some(mon_name.as_str()),
            )
            .map_err(|e| e.to_string())?,
            _ => veil_platform::capture_focused_output(config.capture.include_cursor)
                .map_err(|e| e.to_string())?,
        }
    };

    let (cap, rect) = match req.target {
        CaptureTarget::Last => {
            let last = last_saved.as_ref().expect("last checked above");
            let cap = captures
                .iter()
                .find(|c| c.monitor.name == last.monitor_name)
                .or_else(|| captures.first())
                .ok_or_else(|| "no active monitor found".to_string())?;
            (cap, last.rect.clamped_to(cap.frame.width, cap.frame.height))
        }
        CaptureTarget::Screen | CaptureTarget::Region => {
            let cap = captures
                .iter()
                .find(|c| c.monitor.focused)
                .or_else(|| captures.first())
                .ok_or_else(|| "no active monitor found".to_string())?;
            let rect = PhysicalRect::new(0, 0, cap.frame.width, cap.frame.height);
            (cap, rect)
        }
        CaptureTarget::Window => {
            if let Some((mon_name, phys)) = active_win.as_ref() {
                let cap = captures
                    .iter()
                    .find(|c| c.monitor.name == *mon_name)
                    .or_else(|| captures.iter().find(|c| c.monitor.focused))
                    .or_else(|| captures.first())
                    .ok_or_else(|| "no active monitor found".to_string())?;
                (cap, phys.clamped_to(cap.frame.width, cap.frame.height))
            } else {
                let cap = captures
                    .first()
                    .ok_or_else(|| "no active window captured".to_string())?;
                (cap, PhysicalRect::new(0, 0, cap.frame.width, cap.frame.height))
            }
        }
    };

    let mut doc = Document::new(cap.frame.clone(), rect);
    doc.clean_frame = config.appearance.clean_frame;
    doc.clean_frame_padding = config.appearance.clean_frame_padding;
    doc.export_scale = config.general.export_scale;
    doc.source_scale = cap.monitor.scale.max(1.0) as f32;
    let action = if req.output_path.is_some() && !req.stdout {
        SessionAction::SavePng(doc)
    } else {
        SessionAction::CopyPng(doc)
    };
    execute_action(action, config, req)
}

fn attach_overlay_slots<S: 'static>(
    app: &mut App<S>,
    count: usize,
) -> Vec<OverlayHandle<OverlayState>> {
    let mut handles = Vec::with_capacity(count);
    for _ in 0..count {
        let options = OverlayOptions {
            placement: Some(OverlayPlacement::FullScreen),
            display: DisplayTarget::Primary,
            level: OverlayLevel::AboveOverlays,
            keys: KeyPolicy::Exclusive,
            input: OverlayInput::All,
            ..Default::default()
        };
        let configured = OverlaySpec::new(OVERLAY_NAMESPACE, (1280.0, 720.0), overlay::view)
            .options(options)
            .on_key(overlay::on_key)
            .modifier_keys()
            .release_gpu_when_hidden();
        handles.push(app.overlay(configured, OverlayState::default()));
    }
    handles
}

fn attach_pin_slots<S: 'static>(app: &mut App<S>, count: usize) -> Vec<OverlayHandle<PinState>> {
    let mut handles = Vec::with_capacity(count);
    for _ in 0..count {
        let options = OverlayOptions {
            placement: Some(OverlayPlacement::Rect {
                x: 120.0,
                y: 120.0,
                width: 320.0,
                height: 200.0,
            }),
            display: DisplayTarget::Primary,
            level: OverlayLevel::AboveStatus,
            keys: KeyPolicy::OnDemand,
            input: OverlayInput::All,
            ..Default::default()
        };
        let configured = OverlaySpec::new(PIN_NAMESPACE, (320.0, 200.0), pin::view)
            .options(options)
            .on_key(pin::on_key)
            .release_gpu_when_hidden();
        handles.push(app.overlay(configured, PinState::default()));
    }
    handles
}

fn attach_toast_slot<S: 'static>(app: &mut App<S>) -> OverlayHandle<ToastState> {
    let options = OverlayOptions {
        placement: Some(OverlayPlacement::Edge {
            edge: ScreenEdge::Bottom,
            margin: 18.0,
            align: Align::End,
            inset: 18.0,
        }),
        display: DisplayTarget::Primary,
        level: OverlayLevel::AboveStatus,
        keys: KeyPolicy::None,
        input: OverlayInput::All,
        ..Default::default()
    };
    let configured = OverlaySpec::new(TOAST_NAMESPACE, TOAST_SIZE, toast::view)
        .options(options)
        .poll(toast::poll)
        .release_gpu_when_hidden();
    app.overlay(configured, ToastState::default())
}

fn attach_hud_slot<S: 'static>(app: &mut App<S>) -> OverlayHandle<HudState> {
    let options = OverlayOptions {
        placement: Some(OverlayPlacement::Edge {
            edge: ScreenEdge::Top,
            margin: 14.0,
            align: Align::Center,
            inset: 0.0,
        }),
        display: DisplayTarget::Primary,
        level: OverlayLevel::AboveOverlays,
        keys: KeyPolicy::None,
        input: OverlayInput::All,
        ..Default::default()
    };
    let configured = OverlaySpec::new(HUD_NAMESPACE, HUD_SIZE, record_hud::view)
        .options(options)
        .on_key(record_hud::on_key)
        .poll(record_hud::poll)
        .release_gpu_when_hidden();
    app.overlay(configured, HudState::default())
}

fn attach_frame_slot<S: 'static>(app: &mut App<S>) -> OverlayHandle<FrameState> {
    let options = OverlayOptions {
        placement: Some(OverlayPlacement::FullScreen),
        display: DisplayTarget::Primary,
        level: OverlayLevel::AboveOverlays,
        keys: KeyPolicy::None,
        input: OverlayInput::None,
        ..Default::default()
    };
    let configured = OverlaySpec::new(FRAME_NAMESPACE, (1280.0, 720.0), record_hud::frame_view)
        .options(options)
        .release_gpu_when_hidden();
    app.overlay(configured, FrameState::default())
}

#[allow(clippy::too_many_arguments)]
fn present_captures(
    handles: &[OverlayHandle<OverlayState>],
    captures: Vec<MonitorCapture>,
    mut windows_by_monitor: std::collections::HashMap<String, Vec<veil_core::WindowCandidate>>,
    config: Config,
    req: CaptureRequest,
    busy: Arc<AtomicBool>,
    daemon_ctx: Option<DaemonContext>,
    quit_on_done: Option<AppHandle<SettingsState>>,
) {
    let config_for_overlay = config.clone();
    let last_saved = last_region::load();
    let handles_for_close = handles.to_vec();
    let done_once = Arc::new(AtomicBool::new(false));
    let active_count = captures.len().min(handles.len());
    let focused_slot = captures
        .iter()
        .take(active_count)
        .position(|c| c.monitor.focused)
        .unwrap_or(0);
    let active_handles: Vec<OverlayHandle<OverlayState>> =
        handles.iter().take(active_count).cloned().collect();
    let active_slot = Arc::new(AtomicUsize::new(focused_slot));
    let selected_slot = Arc::new(AtomicIsize::new(-1));
    // Prepare GPU RGBA upload buffers in parallel off the UI thread so `handle.update`
    // never blocks the Rune event loop copying multi-megabyte frames.
    let gpu_buffers: Vec<Vec<u8>> = if active_count > 1 {
        std::thread::scope(|scope| {
            let tasks: Vec<_> = captures
                .iter()
                .take(active_count)
                .map(|cap| scope.spawn(move || cap.frame.rgba.clone()))
                .collect();
            tasks
                .into_iter()
                .map(|t| t.join().expect("gpu buffer clone panicked"))
                .collect()
        })
    } else {
        captures
            .iter()
            .take(active_count)
            .map(|cap| cap.frame.rgba.clone())
            .collect()
    };

    for (slot, ((cap, gpu_rgba), handle)) in captures
        .into_iter()
        .take(active_count)
        .zip(gpu_buffers)
        .zip(handles.iter())
        .enumerate()
    {
        let display = display_target(cap.monitor.display_id);
        let mon_name = cap.monitor.name.clone();
        let last_hint = last_saved
            .as_ref()
            .filter(|l| l.monitor_name == mon_name)
            .map(|l| l.rect);
        let wins = windows_by_monitor.remove(&cap.monitor.name).unwrap_or_default();
        let mon = cap.monitor;
        let frame = cap.frame;
        let cfg_overlay = config_for_overlay.clone();

        let done_flag = done_once.clone();
        let close_handles = handles_for_close.clone();
        let cfg_act = config.clone();
        let req_act = req.clone();
        let busy_act = busy.clone();
        let ctx_act = daemon_ctx.clone();
        let quit_act = quit_on_done.clone();
        let mon_name_act = mon_name.clone();

        let on_action: overlay::ActionCallback = Arc::new(move |action| {
            if done_flag.swap(true, Ordering::SeqCst) {
                return;
            }
            for h in &close_handles {
                h.release_keys();
                h.hide();
                h.update(|st, _| st.clear());
            }
            // Persist last captured region for `veil capture --last` / `L` shortcut.
            let save_rect = match &action {
                SessionAction::CopyPng(d)
                | SessionAction::SavePng(d)
                | SessionAction::Ocr(d)
                | SessionAction::Upload(d)
                | SessionAction::AskSyl(d) => Some(d.crop),
                SessionAction::Pin(t) => Some(t.doc.crop),
                SessionAction::StartRecording { rect, .. }
                | SessionAction::StartScrolling { rect, .. } => Some(*rect),
                _ => None,
            };
            if let Some(rect) = save_rect
                && mon_name_act != "edit"
            {
                last_region::save(&LastRegion {
                    monitor_name: mon_name_act.clone(),
                    rect,
                });
            }

            let cfg = cfg_act.clone();
            let req_clone = req_act.clone();
            let busy_flag = busy_act.clone();
            let ctx_clone = ctx_act.clone();
            let quit_handle = quit_act.clone();
            std::thread::spawn(move || {
                match action {
                    SessionAction::StartRecording {
                        rect,
                        logical_rect,
                        monitor_name,
                        monitor_display_id,
                        monitor_logical,
                        monitor_scale,
                        kind,
                        audio,
                    } => {
                        if let Some(ctx) = &ctx_clone
                            && let Err(err) = ctx.start_recording(
                                rect,
                                logical_rect,
                                monitor_name,
                                monitor_display_id,
                                monitor_logical,
                                monitor_scale,
                                kind,
                                audio,
                                None,
                                req_clone.output_path.clone(),
                            )
                        {
                            ctx.show_toast("Record failed", err, None, true);
                        }
                    }
                    SessionAction::StartScrolling {
                        rect,
                        logical_rect,
                        monitor_name,
                        monitor_display_id,
                    } => {
                        if let Some(ctx) = &ctx_clone
                            && let Err(err) = ctx.start_scrolling(
                                rect,
                                logical_rect,
                                monitor_name,
                                monitor_display_id,
                                req_clone.output_path.clone(),
                            )
                        {
                            ctx.show_toast("Scrolling failed", err, None, true);
                        }
                    }
                    other => match execute_action(other, &cfg, &req_clone) {
                        Ok(Some(report)) => {
                            if let Some(ctx) = &ctx_clone {
                                if !report.pins.is_empty() {
                                    for p in report.pins {
                                        let dt = p
                                            .monitor_display_id
                                            .map(display_target)
                                            .unwrap_or(DisplayTarget::Primary);
                                        ctx.spawn_pin_at(p.frame, dt, p.logical_pos, p.scale);
                                    }
                                } else {
                                    ctx.show_toast(
                                        report.title,
                                        report.subtitle,
                                        report.frame,
                                        false,
                                    );
                                }
                            } else if let Some(p) = report.pins.first()
                                && let Ok(png) =
                                    encode_image(&p.frame, veil_core::ImageFormat::Png, 92)
                            {
                                let _ = clipboard::copy_png_with_rgba(
                                    &png,
                                    p.frame.width,
                                    p.frame.height,
                                    &p.frame.rgba,
                                );
                            }
                        }
                        Ok(None) => {}
                        Err(err) => {
                            eprintln!("veil: export failed: {err}");
                            if let Some(ctx) = &ctx_clone {
                                ctx.show_toast("Export failed", err, None, true);
                            }
                        }
                    },
                }
                busy_flag.store(false, Ordering::SeqCst);
                crate::startup::trim_heap();
                if let Some(app_handle) = quit_handle {
                    app_handle.quit();
                }
            });
        });

        let active_focus = active_slot.clone();
        let selected_focus = selected_slot.clone();
        let handles_focus = active_handles.clone();
        let on_focus: overlay::FocusCallback = Arc::new(move || {
            let prev = active_focus.swap(slot, Ordering::SeqCst);
            if prev != slot {
                let sel = selected_focus.load(Ordering::SeqCst);
                let steal_keys = sel < 0 || sel == slot as isize;
                for (j, h) in handles_focus.iter().enumerate() {
                    if j != slot {
                        if steal_keys {
                            h.release_keys();
                        }
                        h.update(|st, tx| {
                            if let Some(sess) = &mut st.session
                                && sess.crop.is_none()
                            {
                                tx.instant();
                                sess.cursor = None;
                            }
                        });
                    }
                }
                if steal_keys && let Some(target) = handles_focus.get(slot) {
                    target.request_keys();
                }
            }
        });

        let selected_cb = selected_slot.clone();
        let active_sel = active_slot.clone();
        let handles_sel = active_handles.clone();
        let on_selection_change: overlay::SelectionChangeCallback = Arc::new(move |has_crop| {
            if has_crop {
                selected_cb.store(slot as isize, Ordering::SeqCst);
                active_sel.store(slot, Ordering::SeqCst);
                for (j, h) in handles_sel.iter().enumerate() {
                    if j != slot {
                        h.release_keys();
                        h.update(|st, tx| {
                            if let Some(sess) = &mut st.session
                                && sess.crop.is_some()
                            {
                                tx.instant();
                                sess.crop = None;
                                sess.extra_crops.clear();
                                sess.detected_qr = None;
                                sess.last_crop_from_snap = false;
                                sess.snap_level = 0;
                                sess.phase = veil_core::SelectionPhase::Idle;
                                sess.layers.clear();
                                sess.undo_stack.clear();
                                sess.redo_stack.clear();
                                sess.annotations_rev += 1;
                                sess.redact_revision += 1;
                                st.sync_image_layers();
                                st.sync_redacts();
                            }
                        });
                    }
                }
                if let Some(target) = handles_sel.get(slot) {
                    target.request_keys();
                }
            } else {
                let _ = selected_cb.compare_exchange(
                    slot as isize,
                    -1,
                    Ordering::SeqCst,
                    Ordering::Relaxed,
                );
            }
        });

        let selected_key = selected_slot.clone();
        let active_key = active_slot.clone();
        let handles_key = active_handles.clone();
        let on_key_redirect: overlay::KeyRedirectCallback = Arc::new(move |ev| {
            let sel = selected_key.load(Ordering::SeqCst);
            let target = if sel >= 0 {
                sel as usize
            } else {
                active_key.load(Ordering::SeqCst)
            };
            if target != slot
                && let Some(h) = handles_key.get(target)
            {
                let ev_owned = ev.clone();
                h.update(move |st, tx| {
                    let _ = overlay::on_key_direct(st, &ev_owned, tx);
                });
                return true;
            }
            false
        });

        let h_qr = handle.clone();
        let qr_seq = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let on_qr_scan: overlay::QrScanCallback = Arc::new(move |frame, phys| {
            let seq = qr_seq.fetch_add(1, Ordering::SeqCst) + 1;
            let qr_seq_bg = qr_seq.clone();
            let h_bg = h_qr.clone();
            std::thread::spawn(move || {
                let detected = veil_export::detect_qr_in_crop(&frame, phys);
                if qr_seq_bg.load(Ordering::SeqCst) != seq {
                    return;
                }
                if let Some(payload) = detected {
                    h_bg.update(move |st, tx| {
                        if let Some(sess) = &mut st.session
                            && sess.physical_crop() == Some(phys)
                        {
                            tx.instant();
                            sess.detected_qr = Some(payload);
                        }
                    });
                }
            });
        });

        let h_ocr = handle.clone();
        let ocr_cfg_inline = cfg_overlay.ocr.clone();
        let on_ocr_inline: overlay::OcrInlineCallback = Arc::new(move |doc| {
            let h_bg = h_ocr.clone();
            let ocr_cfg = ocr_cfg_inline.clone();
            std::thread::spawn(move || {
                let res = overlay::run_inline_ocr_sync(&doc, &ocr_cfg);
                h_bg.update(move |st, tx| {
                    tx.instant();
                    st.receive_ocr_result(res);
                });
            });
        });

        let on_paste_image: overlay::PasteImageCallback = Arc::new(|| {
            clipboard::read_image_png()
                .ok()
                .and_then(|bytes| overlay::decode_image_bytes(&bytes))
        });

        let on_copy_text_keep_open: overlay::CopyTextCallback = Arc::new(|text| {
            let _ = clipboard::copy_text(&text);
        });

        let h_dlist = handle.clone();
        let on_ditox_list: overlay::DitoxListCallback = Arc::new(move || {
            let h_bg = h_dlist.clone();
            std::thread::spawn(move || {
                let res = overlay::load_ditox_thumbs_sync(20);
                h_bg.update(move |st, tx| {
                    tx.instant();
                    st.receive_ditox_list(res);
                });
            });
        });

        let h_dpick = handle.clone();
        let on_ditox_pick: overlay::DitoxPickCallback = Arc::new(move |id| {
            let h_bg = h_dpick.clone();
            std::thread::spawn(move || {
                let res = overlay::fetch_ditox_image_sync(id);
                h_bg.update(move |st, tx| {
                    tx.instant();
                    st.ditox_loading = false;
                    match res {
                        Ok(frame) => {
                            st.ditox_error = None;
                            let _ = st.insert_image_layer(frame);
                        }
                        Err(err) => {
                            st.ditox_error = Some(err);
                        }
                    }
                });
            });
        });

        let on_open_url: overlay::OpenUrlCallback = Arc::new(|url| {
            std::thread::spawn(move || {
                let _ = veil_platform::open_url(&url);
            });
        });

        let ditox_installed = ditox_bridge::is_installed();
        let ditox_ready = cfg_overlay.ditox.enabled && ditox_bridge::is_available();

        handle.set_display(display);
        handle.set_placement(Some(OverlayPlacement::FullScreen));
        handle.update(move |st, tx| {
            tx.instant();
            st.load_capture_with_buffer(mon, frame, gpu_rgba, wins, &cfg_overlay, Some(on_action));
            st.last_region_hint = last_hint;
            st.on_focus = Some(on_focus);
            st.on_selection_change = Some(on_selection_change);
            st.on_key_redirect = Some(on_key_redirect);
            st.on_qr_scan = Some(on_qr_scan);
            st.on_ocr_inline = Some(on_ocr_inline);
            st.on_paste_image = Some(on_paste_image);
            st.on_copy_text_keep_open = Some(on_copy_text_keep_open);
            st.ditox_installed = ditox_installed;
            st.ditox_available = ditox_ready;
            st.on_ditox_list = Some(on_ditox_list);
            st.on_ditox_pick = Some(on_ditox_pick);
            st.on_open_url = Some(on_open_url);
        });
        handle.show();
        if slot == focused_slot {
            handle.request_keys();
        } else {
            handle.release_keys();
        }
    }
}

/// Run the resident `veil daemon` process (windowless Rune loop + tray + IPC socket).
pub fn run_daemon(config: Config) -> Result<(), String> {
    let sock_path = veil_ipc::socket_path();
    let listener = veil_ipc::bind(&sock_path).map_err(|e| e.to_string())?;
    #[cfg(target_os = "linux")]
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("failed setting nonblocking IPC socket: {e}"))?;

    let config_arc = Arc::new(Mutex::new(config.clone()));
    #[cfg(target_os = "windows")]
    let win_hotkeys: Arc<Mutex<Option<veil_platform::windows::GlobalHotkeyListener>>> =
        Arc::new(Mutex::new(None));
    #[cfg(target_os = "windows")]
    let win_hotkeys_ctx: Arc<Mutex<Option<DaemonContext>>> = Arc::new(Mutex::new(None));

    let cfg_for_save = config_arc.clone();
    #[cfg(target_os = "windows")]
    let hk_slot_for_save = win_hotkeys.clone();
    #[cfg(target_os = "windows")]
    let hk_ctx_for_save = win_hotkeys_ctx.clone();
    let on_save: settings::SaveCallback = Arc::new(move |new_cfg| {
        save_config_file(new_cfg)?;
        *cfg_for_save.lock().unwrap() = new_cfg.clone();
        #[cfg(target_os = "linux")]
        {
            if let Some(Err(err)) = crate::setup::sync_if_installed(&new_cfg.hotkeys) {
                eprintln!("veil: compositor shortcut sync warning: {err}");
            }
        }
        #[cfg(target_os = "windows")]
        {
            if let Some(ctx) = hk_ctx_for_save.lock().unwrap().as_ref().cloned() {
                let mut slot = hk_slot_for_save.lock().unwrap();
                *slot = None; // Drop old listener first so Win32 unregisters old chords cleanly.
                *slot = spawn_windows_hotkeys(&ctx, &new_cfg.hotkeys);
            }
        }
        Ok(())
    });

    let initial_settings = SettingsState::from_config(config, Some(on_save.clone()));
    let spec = AppSpec {
        fonts: theme::FONTS,
        families: theme::FAMILIES,
        on_key: Some(settings::on_key),
        ..AppSpec::new("Veil Settings", SETTINGS_SIZE, SettingsState::default, settings::view)
    };
    let mut app = App::new(spec)
        .init(move || initial_settings)
        .windowless()
        .keep_running()
        .float_on_open()
        .release_gpu_when_closed();

    let trim_spec = AppSpec {
        fonts: theme::FONTS,
        families: theme::FAMILIES,
        on_key: Some(trim::on_key),
        poll: Some(trim::poll),
        setup: Some(trim::setup),
        ..AppSpec::new("Veil Trimmer", TRIM_SIZE, TrimState::default, trim::view)
    };
    let trim_app_cfg = App::new(trim_spec)
        .windowless()
        .keep_running()
        .float_on_open()
        .release_gpu_when_closed();
    let (trim_app, trim_window) = app.window(WindowSpec::from_app(TRIM_NAMESPACE, trim_app_cfg));

    let overlays = attach_overlay_slots(&mut app, MAX_OVERLAY_SLOTS);
    let pins = attach_pin_slots(&mut app, MAX_PIN_SLOTS);
    let toast = attach_toast_slot(&mut app);
    let hud = attach_hud_slot(&mut app);
    let frame = attach_frame_slot(&mut app);
    let app_handle = app.handle();
    let busy = Arc::new(AtomicBool::new(false));
    let shutdown = Arc::new(AtomicBool::new(false));
    let wake = IpcWake::new(&listener);

    let ctx = DaemonContext {
        overlays,
        pins,
        pin_cursor: Arc::new(AtomicUsize::new(0)),
        toast,
        hud,
        frame,
        app: app_handle.clone(),
        trim_app,
        trim_window,
        config: config_arc.clone(),
        busy,
        recording: Arc::new(Mutex::new(None)),
        last_recording: Arc::new(Mutex::new(None)),
        scrolling: Arc::new(Mutex::new(None)),
    };

    #[cfg(target_os = "windows")]
    {
        *win_hotkeys_ctx.lock().unwrap() = Some(ctx.clone());
        let initial_hk = ctx.config.lock().unwrap().hotkeys.clone();
        *win_hotkeys.lock().unwrap() = spawn_windows_hotkeys(&ctx, &initial_hk);
    }

    // System tray (StatusNotifierItem on Linux, Win32 Shell_NotifyIcon on Windows).
    let tray_ctx = ctx.clone();
    let tray_shutdown = shutdown.clone();
    let tray_wake = wake.clone();
    let tray_save_cb = on_save.clone();
    let tray_spec = TraySpec::new("dev.fabrials.veil", "Veil", theme::tray_icon())
        .tooltip("Veil — Freeze-first screenshots & recording")
        .menu(vec![
            TrayItem::action("capture-region", "Capture Region"),
            TrayItem::action("capture-last", "Capture Last Region"),
            TrayItem::action("capture-screen", "Capture Screen"),
            TrayItem::action("capture-window", "Capture Window"),
            TrayItem::Separator,
            TrayItem::action("pin-clipboard", "Pin Clipboard"),
            TrayItem::action("edit-clipboard", "Edit Clipboard…"),
            TrayItem::action("restore-pins", "Restore Click-Through Pins"),
            TrayItem::action("close-pins", "Close All Pins"),
            TrayItem::Separator,
            TrayItem::action("stop-record", "Stop Recording"),
            TrayItem::action("trim-last", "Trim Video / GIF…"),
            TrayItem::action("settings", "Settings…"),
            TrayItem::Separator,
            TrayItem::action("quit", "Quit Veil"),
        ]);
    let _tray = Tray::new(tray_spec, move |ev| match ev {
        TrayEvent::Activate { .. } => {
            let _ = tray_ctx.trigger_region_capture(CaptureRequest::default());
        }
        TrayEvent::Menu(id) => match id.as_str() {
            "capture-region" => {
                let _ = tray_ctx.trigger_region_capture(CaptureRequest::default());
            }
            "capture-last" => tray_ctx.spawn_immediate_capture(CaptureRequest {
                target: CaptureTarget::Last,
                ..Default::default()
            }),
            "capture-screen" => tray_ctx.spawn_immediate_capture(CaptureRequest {
                target: CaptureTarget::Screen,
                ..Default::default()
            }),
            "capture-window" => tray_ctx.spawn_immediate_capture(CaptureRequest {
                target: CaptureTarget::Window,
                ..Default::default()
            }),
            "pin-clipboard" => {
                let ctx_p = tray_ctx.clone();
                std::thread::spawn(move || match load_clipboard_frame() {
                    Ok(frame) => ctx_p.spawn_pin(frame),
                    Err(err) => ctx_p.show_toast("Pin clipboard failed", err, None, true),
                });
            }
            "edit-clipboard" => {
                let ctx_e = tray_ctx.clone();
                std::thread::spawn(move || match load_clipboard_frame() {
                    Ok(frame) => {
                        if let Err(err) = ctx_e.trigger_edit_frame(frame) {
                            ctx_e.show_toast("Edit failed", err, None, true);
                        }
                    }
                    Err(err) => ctx_e.show_toast("Edit clipboard failed", err, None, true),
                });
            }
            "restore-pins" => tray_ctx.restore_all_pins(),
            "close-pins" => tray_ctx.close_all_pins(),
            "stop-record" => tray_ctx.stop_recording(),
            "trim-last" => tray_ctx.open_trim(None),
            "settings" => {
                let cfg = tray_ctx.config.lock().unwrap().clone();
                let save_cb = tray_save_cb.clone();
                tray_ctx.app.update(move |st, _| {
                    *st = SettingsState::from_config(cfg, Some(save_cb));
                });
                tray_ctx.app.open();
            }
            "quit" => {
                tray_ctx.shutdown_active_sessions();
                tray_shutdown.store(true, Ordering::SeqCst);
                tray_wake.signal();
                tray_ctx.app.quit();
            }
            _ => {}
        },
        _ => {}
    })
    .ok();

    let ipc_ctx = ctx.clone();
    let ipc_shutdown = shutdown.clone();
    let ipc_save_cb = on_save.clone();
    let ipc_wake = wake.clone();

    let ipc_thread = std::thread::Builder::new()
        .name("veil-ipc".into())
        .spawn(move || {
            let dispatch_stream = |stream: veil_ipc::IpcStream| {
                let ctx = ipc_ctx.clone();
                let shutdown = ipc_shutdown.clone();
                let save_cb = ipc_save_cb.clone();
                let wake_req = ipc_wake.clone();
                let _ = veil_ipc::handle_connection(stream, move |req| match req {
                    Request::Ping => Response::Pong,
                    Request::Status => Response::Status {
                        overlays: ctx.overlays.len(),
                        busy: ctx.busy.load(Ordering::Relaxed),
                    },
                    Request::Shutdown => {
                        ctx.shutdown_active_sessions();
                        shutdown.store(true, Ordering::SeqCst);
                        wake_req.signal();
                        ctx.app.quit();
                        Response::Accepted
                    }
                    Request::Settings => {
                        let cfg = ctx.config.lock().unwrap().clone();
                        ctx.app.update(move |st, _| {
                            *st = SettingsState::from_config(cfg, Some(save_cb));
                        });
                        ctx.app.open();
                        Response::Accepted
                    }
                    Request::Pin { path } => match load_image_frame(&path) {
                        Ok(frame) => {
                            ctx.spawn_pin(frame);
                            Response::Accepted
                        }
                        Err(message) => Response::Error { message },
                    },
                    Request::PinClipboard => match load_clipboard_frame() {
                        Ok(frame) => {
                            ctx.spawn_pin(frame);
                            Response::Accepted
                        }
                        Err(message) => Response::Error { message },
                    },
                    Request::CloseAllPins => {
                        ctx.close_all_pins();
                        Response::Accepted
                    }
                    Request::RestorePins => {
                        ctx.restore_all_pins();
                        Response::Accepted
                    }
                    Request::Edit { path } => {
                        let loaded = match path {
                            Some(p) => load_image_frame(&p),
                            None => load_clipboard_frame(),
                        };
                        match loaded.and_then(|f| ctx.trigger_edit_frame(f)) {
                            Ok(()) => Response::Accepted,
                            Err(message) => Response::Error { message },
                        }
                    }
                    Request::StopRecord => {
                        ctx.stop_recording();
                        Response::Accepted
                    }
                    Request::Trim { path } => {
                        ctx.open_trim(path);
                        Response::Accepted
                    }
                    Request::Record(rreq) => {
                        if ctx.recording.lock().unwrap().is_some() {
                            ctx.stop_recording();
                            return Response::Accepted;
                        }
                        let kind = if rreq.kind.eq_ignore_ascii_case("gif") {
                            RecordKind::Gif
                        } else {
                            RecordKind::Video
                        };
                        let cfg = ctx.config.lock().unwrap().clone();
                        let audio =
                            parse_audio_mode(rreq.audio.as_deref()).unwrap_or(cfg.record.audio);
                        let mons = veil_platform::monitors();
                        let Some(mon) =
                            mons.iter().find(|m| m.focused).or_else(|| mons.first())
                        else {
                            return Response::Error {
                                message: "no active monitor found".into(),
                            };
                        };
                        let rect = PhysicalRect::new(0, 0, mon.physical_width, mon.physical_height);
                        let logical_rect = RectF::new(
                            0.0,
                            0.0,
                            mon.logical.width as f32,
                            mon.logical.height as f32,
                        );
                        match ctx.start_recording(
                            rect,
                            logical_rect,
                            mon.name.clone(),
                            mon.display_id,
                            mon.logical,
                            mon.scale.max(1.0) as f32,
                            kind,
                            audio,
                            rreq.fps,
                            rreq.output_path,
                        ) {
                            Ok(()) => Response::Accepted,
                            Err(message) => Response::Error { message },
                        }
                    }
                    Request::ScrollCapture { output_path } => {
                        let mons = veil_platform::monitors();
                        let Some(mon) =
                            mons.iter().find(|m| m.focused).or_else(|| mons.first())
                        else {
                            return Response::Error {
                                message: "no active monitor found".into(),
                            };
                        };
                        let rect = PhysicalRect::new(0, 0, mon.physical_width, mon.physical_height);
                        let logical_rect = RectF::new(
                            0.0,
                            0.0,
                            mon.logical.width as f32,
                            mon.logical.height as f32,
                        );
                        match ctx.start_scrolling(
                            rect,
                            logical_rect,
                            mon.name.clone(),
                            mon.display_id,
                            output_path,
                        ) {
                            Ok(()) => Response::Accepted,
                            Err(message) => Response::Error { message },
                        }
                    }
                    Request::Capture(cap_req) => {
                        if cap_req.target != CaptureTarget::Region {
                            ctx.spawn_immediate_capture(cap_req);
                            return Response::Accepted;
                        }
                        match ctx.trigger_region_capture(cap_req) {
                            Ok(()) => Response::Accepted,
                            Err(message) => Response::Error { message },
                        }
                    }
                });
            };

            #[cfg(target_os = "linux")]
            {
                let listener_fd = listener.as_raw_fd();
                while !ipc_shutdown.load(Ordering::Relaxed) {
                    if !ipc_wake.wait_linux(listener_fd) {
                        continue;
                    }
                    if ipc_shutdown.load(Ordering::Relaxed) {
                        break;
                    }
                    loop {
                        match listener.accept() {
                            Ok(stream) => dispatch_stream(stream),
                            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => break,
                            Err(_) => {
                                ipc_shutdown.store(true, Ordering::SeqCst);
                                break;
                            }
                        }
                    }
                }
            }

            #[cfg(not(target_os = "linux"))]
            {
                while !ipc_shutdown.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok(stream) => {
                            if ipc_shutdown.load(Ordering::Relaxed) {
                                break;
                            }
                            dispatch_stream(stream);
                        }
                        Err(_) => {
                            if ipc_shutdown.load(Ordering::Relaxed) {
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(25));
                        }
                    }
                }
            }

            let _ = std::fs::remove_file(&sock_path);
        })
        .map_err(|e| format!("failed spawning IPC thread: {e}"))?;

    let result = app.try_run();
    #[cfg(target_os = "windows")]
    {
        *win_hotkeys.lock().unwrap() = None;
    }
    ctx.shutdown_active_sessions();
    shutdown.store(true, Ordering::SeqCst);
    wake.signal();
    let _ = ipc_thread.join();
    wake.close();
    result
}

#[cfg(target_os = "windows")]
fn spawn_windows_hotkeys(
    ctx: &DaemonContext,
    hk: &veil_core::config::HotkeysConfig,
) -> Option<veil_platform::windows::GlobalHotkeyListener> {
    if !hk.enabled {
        return None;
    }
    const HK_CAPTURE: i32 = 1;
    const HK_SCREEN: i32 = 2;
    const HK_WINDOW: i32 = 3;
    const HK_PIN: i32 = 4;
    const HK_RESTORE_PINS: i32 = 5;
    let hk_ctx = ctx.clone();
    veil_platform::windows::GlobalHotkeyListener::start(
        vec![
            (HK_CAPTURE, hk.capture.clone()),
            (HK_SCREEN, hk.screen.clone()),
            (HK_WINDOW, hk.window.clone()),
            (HK_PIN, hk.pin.clone()),
            (HK_RESTORE_PINS, hk.restore_pins.clone()),
        ],
        move |id| match id {
            HK_CAPTURE => {
                let _ = hk_ctx.trigger_region_capture(CaptureRequest::default());
            }
            HK_SCREEN => {
                hk_ctx.spawn_immediate_capture(CaptureRequest {
                    target: CaptureTarget::Screen,
                    ..Default::default()
                });
            }
            HK_WINDOW => {
                hk_ctx.spawn_immediate_capture(CaptureRequest {
                    target: CaptureTarget::Window,
                    ..Default::default()
                });
            }
            HK_PIN => {
                if let Ok(frame) = load_clipboard_frame() {
                    hk_ctx.spawn_pin(frame);
                }
            }
            HK_RESTORE_PINS => {
                hk_ctx.restore_all_pins();
            }
            _ => {}
        },
    )
}

/// Cross-platform zero-CPU-wakeup signaler for the daemon IPC accept loop.
#[derive(Clone)]
struct IpcWake {
    #[cfg(target_os = "linux")]
    fd: libc::c_int,
    #[cfg(target_os = "windows")]
    addr: std::net::SocketAddr,
}

impl IpcWake {
    fn new(listener: &veil_ipc::IpcListener) -> Self {
        #[cfg(target_os = "linux")]
        {
            let _ = listener;
            // SAFETY: valid flags, returns a new file descriptor or -1 on error.
            #[allow(unsafe_code)]
            let fd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
            Self { fd }
        }
        #[cfg(target_os = "windows")]
        {
            Self {
                addr: listener.local_addr(),
            }
        }
    }

    fn signal(&self) {
        #[cfg(target_os = "linux")]
        {
            if self.fd < 0 {
                return;
            }
            let val: u64 = 1;
            // SAFETY: `val` is a valid 8-byte buffer and `self.fd` is an open eventfd.
            #[allow(unsafe_code)]
            unsafe {
                let _ = libc::write(
                    self.fd,
                    (&val as *const u64).cast(),
                    std::mem::size_of::<u64>(),
                );
            }
        }
        #[cfg(target_os = "windows")]
        {
            veil_ipc::wake_addr(self.addr);
        }
    }

    fn close(self) {
        #[cfg(target_os = "linux")]
        if self.fd >= 0 {
            // SAFETY: `self.fd` is uniquely owned by `run_daemon` and closed once after joining IPC thread.
            #[allow(unsafe_code)]
            unsafe {
                let _ = libc::close(self.fd);
            }
        }
    }

    /// Block with 0 CPU wakeups until `listener_fd` accepts a connection or `self.fd` fires.
    #[cfg(target_os = "linux")]
    fn wait_linux(&self, listener_fd: libc::c_int) -> bool {
        let mut fds = [
            libc::pollfd {
                fd: listener_fd,
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: self.fd,
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        let nfds = if self.fd >= 0 { 2 } else { 1 };
        let timeout = if self.fd >= 0 { -1 } else { 250 };
        // SAFETY: `fds` holds `nfds` initialized `pollfd` structs.
        #[allow(unsafe_code)]
        let rc = unsafe { libc::poll(fds.as_mut_ptr(), nfds, timeout) };
        rc > 0
    }
}

/// Run an interactive `--oneshot` capture without a running daemon.
pub fn run_oneshot_region(config: Config, req: CaptureRequest) -> Result<(), String> {
    if req.delay_ms > 0 {
        std::thread::sleep(Duration::from_millis(req.delay_ms));
    }
    let (captures_res, windows_map) = capture_with_windows(&config);
    let captures = captures_res.map_err(|e| e.to_string())?;
    let slot_count = captures.len().clamp(1, MAX_OVERLAY_SLOTS);

    let spec = AppSpec {
        fonts: theme::FONTS,
        families: theme::FAMILIES,
        ..AppSpec::new("Veil", (1.0, 1.0), SettingsState::default, settings::view)
    };
    let mut app = App::new(spec)
        .windowless()
        .keep_running()
        .release_gpu_when_closed();
    let handles = attach_overlay_slots(&mut app, slot_count);
    let app_handle = app.handle();
    let busy = Arc::new(AtomicBool::new(true));

    present_captures(
        &handles,
        captures,
        windows_map,
        config,
        req,
        busy,
        None,
        Some(app_handle),
    );
    app.try_run()
}

fn parse_audio_mode(raw: Option<&str>) -> Option<AudioMode> {
    match raw?.trim().to_ascii_lowercase().as_str() {
        "none" | "mute" | "off" => Some(AudioMode::None),
        "system" | "sys" | "desktop" => Some(AudioMode::System),
        "mic" | "input" => Some(AudioMode::Mic),
        "both" | "all" => Some(AudioMode::Both),
        _ => None,
    }
}

/// Run a standalone floating pin overlay (`veil pin <file>` when no daemon is active).
pub fn run_standalone_pin(path: &Path) -> Result<(), String> {
    let frame = load_image_frame(path)?;
    run_standalone_pin_frame(frame)
}

pub fn run_standalone_pin_frame(frame: Arc<CaptureFrame>) -> Result<(), String> {
    let w = (frame.width as f32).clamp(64.0, 1100.0);
    let h = (frame.height as f32).clamp(64.0, 760.0);

    let spec = AppSpec {
        fonts: theme::FONTS,
        families: theme::FAMILIES,
        ..AppSpec::new("Veil Pin", (1.0, 1.0), SettingsState::default, settings::view)
    };
    let mut app = App::new(spec)
        .windowless()
        .keep_running()
        .release_gpu_when_closed();
    let pins = attach_pin_slots(&mut app, 1);
    let handle = pins[0].clone();
    let app_handle = app.handle();

    let h_place = handle.clone();
    let on_place: pin::PinPlaceCallback = Arc::new(move |px, py, pw, ph| {
        h_place.set_placement(Some(OverlayPlacement::Rect {
            x: px,
            y: py,
            width: pw,
            height: ph,
        }));
    });
    let on_copy: pin::PinCopyCallback = Arc::new(move |f| {
        if let Ok(bytes) = encode_image(&f, veil_core::ImageFormat::Png, 92) {
            let _ = clipboard::copy_png_with_rgba(&bytes, f.width, f.height, &f.rgba);
        }
    });
    let on_close: pin::PinCloseCallback = Arc::new(move || {
        app_handle.quit();
    });

    let on_cursor: pin::PinCursorCallback = Arc::new(veil_platform::cursor_pos);

    handle.set_display(DisplayTarget::Primary);
    handle.set_placement(Some(OverlayPlacement::Rect {
        x: 160.0,
        y: 120.0,
        width: w,
        height: h,
    }));
    handle.update(move |st, tx| {
        tx.instant();
        st.load(
            frame,
            (160.0, 120.0),
            1.0,
            Some(on_place),
            Some(on_copy),
            Some(on_close),
            Some(on_cursor),
        );
    });
    handle.show();
    handle.request_keys();
    app.try_run()
}

/// Run the standalone Settings window (`veil settings` when daemon is not active).
pub fn run_standalone_settings(config: Config) -> Result<(), String> {
    let on_save: settings::SaveCallback = Arc::new(save_config_file);
    let initial = SettingsState::from_config(config, Some(on_save));
    let spec = AppSpec {
        fonts: theme::FONTS,
        families: theme::FAMILIES,
        on_key: Some(settings::on_key),
        ..AppSpec::new("Veil Settings", SETTINGS_SIZE, SettingsState::default, settings::view)
    };
    App::new(spec)
        .init(move || initial)
        .float_on_open()
        .try_run()
}

/// Run the standalone Video & GIF Trimmer window (`veil trim [path]`).
pub fn run_standalone_trim(path: Option<PathBuf>) -> Result<(), String> {
    let config = std::fs::read_to_string(veil_core::config::config_path())
        .ok()
        .and_then(|raw| Config::parse(&raw).ok())
        .unwrap_or_default();
    let dark = match config.appearance.theme {
        veil_core::ThemeMode::System => None,
        veil_core::ThemeMode::Dark => Some(true),
        veil_core::ThemeMode::Light => Some(false),
    };
    let mut initial = TrimState::default();
    initial.dark = dark;
    if let Some(p) = path {
        initial.open_file(p);
    }
    let spec = AppSpec {
        fonts: theme::FONTS,
        families: theme::FAMILIES,
        on_key: Some(trim::on_key),
        poll: Some(trim::poll),
        setup: Some(trim::setup),
        ..AppSpec::new("Veil Trimmer", TRIM_SIZE, TrimState::default, trim::view)
    };
    App::new(spec)
        .init(move || initial)
        .float_on_open()
        .try_run()
}

#[cfg(test)]
mod tests {
    use super::*;
    use veil_platform::PlatformError;

    struct StaticOcr(Result<String, &'static str>);

    impl OcrPort for StaticOcr {
        fn extract_text(&self, _png_bytes: &[u8]) -> Result<String, PlatformError> {
            match &self.0 {
                Ok(text) => Ok(text.clone()),
                Err(msg) => Err(PlatformError::Ocr((*msg).into())),
            }
        }
    }

    #[test]
    fn collect_ditox_siblings_respects_ditox_and_ocr_config_gates() {
        let frame = CaptureFrame::new(32, 32, vec![255u8; 32 * 32 * 4]).unwrap();
        let ocr = StaticOcr(Ok("Captured error code E-42".into()));

        // Default config has ocr.enabled = true, so OCR sibling is collected by default.
        let mut cfg = Config::default();
        assert_eq!(
            collect_ditox_siblings(&frame, b"png", &cfg, Some(&ocr)),
            vec!["Captured error code E-42"]
        );

        // Disabling OCR skips the OCR sibling.
        cfg.ocr.enabled = false;
        assert!(collect_ditox_siblings(&frame, b"png", &cfg, Some(&ocr)).is_empty());

        // Re-enabling OCR produces the searchable text sibling.
        cfg.ocr.enabled = true;
        assert_eq!(
            collect_ditox_siblings(&frame, b"png", &cfg, Some(&ocr)),
            vec!["Captured error code E-42"]
        );

        // Disabling ditox integration silences all sibling collection.
        cfg.ditox.enabled = false;
        assert!(collect_ditox_siblings(&frame, b"png", &cfg, Some(&ocr)).is_empty());

        // Re-enabling ditox but disabling ingest_ocr_sibling skips OCR.
        cfg.ditox.enabled = true;
        cfg.ditox.ingest_ocr_sibling = false;
        assert!(collect_ditox_siblings(&frame, b"png", &cfg, Some(&ocr)).is_empty());
    }

    #[cfg(unix)]
    #[test]
    #[allow(unsafe_code)]
    fn copy_png_action_writes_mock_clipboard_and_notifies_mock_ditox_socket() {
        use std::os::unix::net::UnixListener;

        let pid = std::process::id();
        let mock_clip = std::env::temp_dir().join(format!("veil-daemon-clip-{pid}.png"));
        let mock_sock = std::env::temp_dir().join(format!("veil-daemon-ditox-{pid}.sock"));
        let _ = std::fs::remove_file(&mock_clip);
        let _ = std::fs::remove_file(&mock_sock);

        let listener = UnixListener::bind(&mock_sock).unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let req = ditox_bridge::read_frame(&mut stream).unwrap().unwrap();
            let reply = br#"{"jsonrpc":"2.0","id":1,"result":{"stored":true,"id":7,"reason":""}}"#;
            stream
                .write_all(&ditox_bridge::encode_frame(reply))
                .unwrap();
            String::from_utf8(req).unwrap()
        });

        let mut cfg = Config::default();
        cfg.ocr.enabled = true;
        cfg.ocr.engine = veil_core::OcrEngine::Command;
        cfg.ocr.command = "echo hello-from-veil-ocr".into();
        cfg.ditox.enabled = true;
        cfg.ditox.ingest_qr_sibling = false;
        cfg.ditox.ingest_ocr_sibling = true;

        // SAFETY: unique test env vars scoped to this single daemon test.
        unsafe {
            std::env::set_var("VEIL_CLIPBOARD_MOCK", &mock_clip);
            std::env::set_var("DITOX_SOCKET", &mock_sock);
        }

        let frame = Arc::new(CaptureFrame::new(8, 8, vec![128u8; 8 * 8 * 4]).unwrap());
        let doc = Document::new(frame, PhysicalRect::new(0, 0, 8, 8));
        let report = execute_action(SessionAction::CopyPng(doc), &cfg, &CaptureRequest::default())
            .unwrap()
            .unwrap();
        assert_eq!(report.title, "Copied 8 × 8");

        let clip_bytes = std::fs::read(&mock_clip).unwrap();
        assert!(clip_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));

        let rpc_body = server.join().unwrap();
        assert!(rpc_body.contains("\"method\":\"clipboard.ingest\""));
        assert!(rpc_body.contains("\"kind\":\"text\""));
        // "hello-from-veil-ocr" in standard base64 is "aGVsbG8tZnJvbS12ZWlsLW9jcg==".
        assert!(rpc_body.contains("aGVsbG8tZnJvbS12ZWlsLW9jcg=="));

        unsafe {
            std::env::remove_var("VEIL_CLIPBOARD_MOCK");
            std::env::remove_var("DITOX_SOCKET");
        }
        let _ = std::fs::remove_file(&mock_clip);
        let _ = std::fs::remove_file(&mock_sock);
    }
}
