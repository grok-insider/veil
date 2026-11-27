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
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::Local;
use rune::tray::{Tray, TrayEvent, TrayItem, TraySpec};
use rune::{
    Align, App, AppHandle, AppSpec, DisplayTarget, KeyPolicy, NativeDisplayId, OverlayHandle,
    OverlayInput, OverlayLevel, OverlayOptions, OverlayPlacement, OverlaySpec, ScreenEdge,
};
use veil_core::{
    CaptureFrame, Config, Document, PhysicalRect, SessionAction,
};
use veil_export::{encode_image, render_document_arc, save_atomic};
use veil_ipc::{CaptureRequest, CaptureTarget, Request, Response};
use veil_platform::ocr::{CommandOcr, OcrPort};
use veil_platform::upload::{CurlUpload, UploadPort};
use veil_platform::{MonitorCapture, clipboard, hyprland};

use crate::overlay::{self, OVERLAY_NAMESPACE, OverlayState};
use crate::pin::{self, PIN_NAMESPACE, PinState};
use crate::settings::{self, SETTINGS_SIZE, SettingsState};
use crate::theme;
use crate::toast::{self, TOAST_NAMESPACE, TOAST_SIZE, ToastState};

const MAX_OVERLAY_SLOTS: usize = 4;
const MAX_PIN_SLOTS: usize = 4;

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
    let img = image::load_from_memory(&bytes)
        .map_err(|e| format!("failed decoding image: {e}"))?
        .to_rgba8();
    let (w, h) = img.dimensions();
    CaptureFrame::new(w, h, img.into_raw())
        .map(Arc::new)
        .map_err(|e| e.to_string())
}

pub fn save_config_file(cfg: &Config) -> Result<(), String> {
    let path = veil_core::config::config_path();
    let rendered = cfg.render().map_err(|e| e.to_string())?;
    save_atomic(&path, rendered.as_bytes()).map_err(|e| e.to_string())
}

#[derive(Clone)]
struct DaemonContext {
    overlays: Vec<OverlayHandle<OverlayState>>,
    pins: Vec<OverlayHandle<PinState>>,
    pin_cursor: Arc<AtomicUsize>,
    toast: OverlayHandle<ToastState>,
    app: AppHandle<SettingsState>,
    config: Arc<Mutex<Config>>,
    busy: Arc<AtomicBool>,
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

    fn spawn_pin(&self, frame: Arc<CaptureFrame>) {
        if self.pins.is_empty() {
            return;
        }
        let slot = self.pin_cursor.fetch_add(1, Ordering::Relaxed) % self.pins.len();
        let handle = self.pins[slot].clone();
        let x = 140.0 + (slot as f32) * 36.0;
        let y = 120.0 + (slot as f32) * 36.0;
        let w = (frame.width as f32).clamp(64.0, 1100.0);
        let h = (frame.height as f32).clamp(64.0, 760.0);

        let h_place = handle.clone();
        let on_place: pin::PinPlaceCallback = Arc::new(move |px, py, pw, ph| {
            h_place.set_placement(Some(OverlayPlacement::Rect {
                x: px,
                y: py,
                width: pw,
                height: ph,
            }));
        });
        let ctx_copy = self.clone();
        let on_copy: pin::PinCopyCallback = Arc::new(move |f| {
            let ctx_thread = ctx_copy.clone();
            std::thread::spawn(move || {
                match encode_image(&f, veil_core::ImageFormat::Png, 92)
                    .map_err(|e| e.to_string())
                    .and_then(|bytes| {
                        clipboard::copy_bytes("image/png", &bytes).map_err(|e| e.to_string())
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
            h_close.hide();
            h_close.update(|st, _| st.clear());
        });

        let on_cursor: pin::PinCursorCallback = Arc::new(hyprland::cursor_pos);

        handle.set_display(DisplayTarget::Primary);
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
                1.0,
                Some(on_place),
                Some(on_copy),
                Some(on_close),
                Some(on_cursor),
            );
        });
        handle.show();
        handle.request_keys();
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
            let hypr_mons = hyprland::monitors();
            let (captures_res, windows_map) = std::thread::scope(|scope| {
                let win_handle = scope.spawn(|| {
                    if cfg.capture.window_snap {
                        match &hypr_mons {
                            Some(mons) => hyprland::visible_windows_for_monitors(mons),
                            None => hyprland::visible_windows_by_monitor(),
                        }
                    } else {
                        Default::default()
                    }
                });
                let cap_res = veil_platform::capture_outputs(
                    cfg.capture.include_cursor,
                    None,
                    hypr_mons.as_deref(),
                );
                (cap_res, win_handle.join().unwrap_or_default())
            });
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

/// Summary returned after executing a terminal capture action.
pub struct ActionReport {
    pub title: String,
    pub subtitle: String,
    pub frame: Option<Arc<CaptureFrame>>,
    pub pin_frame: Option<Arc<CaptureFrame>>,
}

/// Export a captured `Document` according to `action` and optional CLI `CaptureRequest`.
pub fn execute_action(
    action: SessionAction,
    config: &Config,
    req: &CaptureRequest,
) -> Result<Option<ActionReport>, String> {
    match action {
        SessionAction::Cancel => Ok(None),
        SessionAction::CopyHex(hex) => {
            clipboard::copy_text(&hex).map_err(|e| e.to_string())?;
            Ok(Some(ActionReport {
                title: format!("Copied {hex}"),
                subtitle: "Color copied to clipboard".into(),
                frame: None,
                pin_frame: None,
            }))
        }
        SessionAction::CopyPng(doc) => {
            let rendered = render_document_arc(&doc).map_err(|e| e.to_string())?;
            let dims = format!("{} × {}", rendered.width, rendered.height);
            if req.stdout {
                let bytes = encode_image(&rendered, config.general.format, config.general.jpeg_quality)
                    .map_err(|e| e.to_string())?;
                std::io::stdout()
                    .write_all(&bytes)
                    .map_err(|e| format!("stdout write failed: {e}"))?;
                return Ok(None);
            }
            if let Some(path) = &req.output_path {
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
                    clipboard::copy_bytes("image/png", &png_bytes).map_err(|e| e.to_string())?;
                }
                return Ok(Some(ActionReport {
                    title: format!("Saved {dims}"),
                    subtitle: path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| path.display().to_string()),
                    frame: Some(rendered),
                    pin_frame: None,
                }));
            }
            let png_bytes = encode_image(&rendered, veil_core::ImageFormat::Png, 92)
                .map_err(|e| e.to_string())?;
            clipboard::copy_bytes("image/png", &png_bytes).map_err(|e| e.to_string())?;
            Ok(Some(ActionReport {
                title: format!("Copied {dims}"),
                subtitle: "PNG ready on clipboard".into(),
                frame: Some(rendered),
                pin_frame: None,
            }))
        }
        SessionAction::SavePng(doc) => {
            let rendered = render_document_arc(&doc).map_err(|e| e.to_string())?;
            let dims = format!("{} × {}", rendered.width, rendered.height);
            let bytes = encode_image(&rendered, config.general.format, config.general.jpeg_quality)
                .map_err(|e| e.to_string())?;
            let path = req.output_path.clone().unwrap_or_else(|| {
                let home = std::env::var_os("HOME").map(PathBuf::from);
                config.next_save_path(home.as_deref(), Local::now())
            });
            save_atomic(&path, &bytes).map_err(|e| e.to_string())?;
            if config.general.copy_after_save {
                let png_bytes = if config.general.format == veil_core::ImageFormat::Png {
                    bytes
                } else {
                    encode_image(&rendered, veil_core::ImageFormat::Png, 92)
                        .map_err(|e| e.to_string())?
                };
                clipboard::copy_bytes("image/png", &png_bytes).map_err(|e| e.to_string())?;
            }
            Ok(Some(ActionReport {
                title: format!("Saved {dims}"),
                subtitle: path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string()),
                frame: Some(rendered),
                pin_frame: None,
            }))
        }
        SessionAction::Pin(doc) => {
            let rendered = render_document_arc(&doc).map_err(|e| e.to_string())?;
            Ok(Some(ActionReport {
                title: format!("Pinned {} × {}", rendered.width, rendered.height),
                subtitle: "Scroll zooms · Alt+Scroll opacity · Esc closes".into(),
                frame: None,
                pin_frame: Some(rendered),
            }))
        }
        SessionAction::Ocr(doc) => {
            let rendered = render_document_arc(&doc).map_err(|e| e.to_string())?;
            let png_bytes = encode_image(&rendered, veil_core::ImageFormat::Png, 92)
                .map_err(|e| e.to_string())?;
            let ocr = CommandOcr::from_config(&config.ocr);
            let text = ocr.extract_text(&png_bytes).map_err(|e| e.to_string())?;
            clipboard::copy_text(&text).map_err(|e| e.to_string())?;
            let chars = text.chars().count();
            Ok(Some(ActionReport {
                title: format!("OCR copied ({chars} chars)"),
                subtitle: text.lines().next().unwrap_or("").chars().take(42).collect(),
                frame: Some(rendered),
                pin_frame: None,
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
            let uploader = CurlUpload::from_config(&config.upload);
            let url = uploader
                .upload(&filename, config.general.format.mime(), &bytes)
                .map_err(|e| e.to_string())?;
            clipboard::copy_text(&url).map_err(|e| e.to_string())?;
            Ok(Some(ActionReport {
                title: "Uploaded & copied URL".into(),
                subtitle: url,
                frame: Some(rendered),
                pin_frame: None,
            }))
        }
    }
}

/// Immediate non-interactive capture (`--screen` or `--window`).
/// Captures only the single target Wayland output when Hyprland reports it,
/// avoiding redundant multi-monitor reads.
pub fn capture_immediate(config: &Config, req: &CaptureRequest) -> Result<Option<ActionReport>, String> {
    if req.delay_ms > 0 {
        std::thread::sleep(Duration::from_millis(req.delay_ms));
    }
    let hypr_mons = hyprland::monitors();
    let active_win = if req.target == CaptureTarget::Window {
        Some(
            hyprland::active_window()
                .ok_or_else(|| "no active Hyprland window found".to_string())?,
        )
    } else {
        None
    };

    let only_output: Option<&str> = match (&req.target, &active_win, hypr_mons.as_deref()) {
        (CaptureTarget::Window, Some(win), Some(mons)) => mons
            .iter()
            .find(|m| m.id == win.monitor)
            .or_else(|| mons.iter().find(|m| m.focused))
            .map(|m| m.name.as_str()),
        (CaptureTarget::Screen | CaptureTarget::Region, _, Some(mons)) => mons
            .iter()
            .find(|m| m.focused)
            .or_else(|| mons.first())
            .map(|m| m.name.as_str()),
        _ => None,
    };

    let captures = veil_platform::capture_outputs(
        config.capture.include_cursor,
        only_output,
        hypr_mons.as_deref(),
    )
    .map_err(|e| e.to_string())?;

    let (cap, rect) = match req.target {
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
            let win = active_win.as_ref().expect("window checked above");
            let wrect = win.logical_rect();
            let cap = captures
                .iter()
                .find(|c| {
                    wrect.x >= c.monitor.logical.x
                        && wrect.y >= c.monitor.logical.y
                        && wrect.x < c.monitor.logical.x + c.monitor.logical.width as i32
                        && wrect.y < c.monitor.logical.y + c.monitor.logical.height as i32
                })
                .or_else(|| captures.iter().find(|c| c.monitor.focused))
                .or_else(|| captures.first())
                .ok_or_else(|| "no active monitor found".to_string())?;
            let local = veil_core::RectF::new(
                (wrect.x - cap.monitor.logical.x) as f32,
                (wrect.y - cap.monitor.logical.y) as f32,
                wrect.width as f32,
                wrect.height as f32,
            );
            let phys = cap.monitor.logical_to_physical(local);
            (cap, phys)
        }
    };

    let mut doc = Document::new(cap.frame.clone(), rect);
    doc.clean_frame = config.appearance.clean_frame;
    doc.clean_frame_padding = config.appearance.clean_frame_padding;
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
            keys: KeyPolicy::OnDemand,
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
    let handles_for_close = handles.to_vec();
    let done_once = Arc::new(AtomicBool::new(false));
    let on_action: overlay::ActionCallback = Arc::new(move |action| {
        if done_once.swap(true, Ordering::SeqCst) {
            return;
        }
        for h in &handles_for_close {
            h.hide();
            h.update(|st, _| st.clear());
        }
        let cfg = config.clone();
        let req_clone = req.clone();
        let busy_flag = busy.clone();
        let ctx_clone = daemon_ctx.clone();
        let quit_handle = quit_on_done.clone();
        std::thread::spawn(move || {
            match execute_action(action, &cfg, &req_clone) {
                Ok(Some(report)) => {
                    if let Some(ctx) = &ctx_clone {
                        if let Some(pin_frame) = report.pin_frame {
                            ctx.spawn_pin(pin_frame);
                        } else {
                            ctx.show_toast(report.title, report.subtitle, report.frame, false);
                        }
                    } else if let Some(pin_frame) = report.pin_frame {
                        // Oneshot pin fallback: copy PNG if no daemon is hosting pins.
                        if let Ok(png) = encode_image(&pin_frame, veil_core::ImageFormat::Png, 92) {
                            let _ = clipboard::copy_bytes("image/png", &png);
                        }
                    }
                }
                Ok(None) => {}
                Err(err) => {
                    eprintln!("veil: export failed: {err}");
                    if let Some(ctx) = &ctx_clone {
                        ctx.show_toast("Export failed", err, None, true);
                    }
                }
            }
            busy_flag.store(false, Ordering::SeqCst);
            if let Some(app_handle) = quit_handle {
                app_handle.quit();
            }
        });
    });

    let active_count = captures.len().min(handles.len());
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

    for ((cap, gpu_rgba), handle) in captures
        .into_iter()
        .take(active_count)
        .zip(gpu_buffers)
        .zip(handles.iter())
    {
        let display = DisplayTarget::Native(NativeDisplayId::Wayland(cap.monitor.wayland_name));
        let focused = cap.monitor.focused;
        let wins = windows_by_monitor.remove(&cap.monitor.name).unwrap_or_default();
        let mon = cap.monitor;
        let frame = cap.frame;
        let cfg = config_for_overlay.clone();
        let cb = on_action.clone();
        handle.set_display(display);
        handle.set_placement(Some(OverlayPlacement::FullScreen));
        handle.update(move |st, tx| {
            tx.instant();
            st.load_capture_with_buffer(mon, frame, gpu_rgba, wins, &cfg, Some(cb));
        });
        handle.show();
        if focused {
            handle.request_keys();
        }
    }
}

/// Run the resident `veil daemon` process (windowless Rune loop + tray + IPC socket).
pub fn run_daemon(config: Config) -> Result<(), String> {
    let sock_path = veil_ipc::socket_path();
    let listener = veil_ipc::bind(&sock_path).map_err(|e| e.to_string())?;
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("failed setting nonblocking IPC socket: {e}"))?;

    let config_arc = Arc::new(Mutex::new(config.clone()));
    let cfg_for_save = config_arc.clone();
    let on_save: settings::SaveCallback = Arc::new(move |new_cfg| {
        save_config_file(new_cfg)?;
        *cfg_for_save.lock().unwrap() = new_cfg.clone();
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

    let overlays = attach_overlay_slots(&mut app, MAX_OVERLAY_SLOTS);
    let pins = attach_pin_slots(&mut app, MAX_PIN_SLOTS);
    let toast = attach_toast_slot(&mut app);
    let app_handle = app.handle();
    let busy = Arc::new(AtomicBool::new(false));
    let shutdown = Arc::new(AtomicBool::new(false));
    let wake_fd = create_eventfd();

    let ctx = DaemonContext {
        overlays,
        pins,
        pin_cursor: Arc::new(AtomicUsize::new(0)),
        toast,
        app: app_handle.clone(),
        config: config_arc.clone(),
        busy,
    };

    // System tray (StatusNotifierItem over D-Bus on Linux). Kept alive for daemon lifetime.
    let tray_ctx = ctx.clone();
    let tray_shutdown = shutdown.clone();
    let tray_wake_fd = wake_fd;
    let tray_spec = TraySpec::new("dev.fabrials.veil", "Veil", theme::tray_icon())
        .tooltip("Veil — Freeze-first screenshots")
        .menu(vec![
            TrayItem::action("capture-region", "Capture Region"),
            TrayItem::action("capture-screen", "Capture Screen"),
            TrayItem::action("capture-window", "Capture Window"),
            TrayItem::Separator,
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
            "capture-screen" => {
                let ctx_s = tray_ctx.clone();
                std::thread::spawn(move || {
                    let cfg = ctx_s.config.lock().unwrap().clone();
                    let req = CaptureRequest {
                        target: CaptureTarget::Screen,
                        ..Default::default()
                    };
                    match capture_immediate(&cfg, &req) {
                        Ok(Some(rep)) => {
                            ctx_s.show_toast(rep.title, rep.subtitle, rep.frame, false);
                        }
                        Ok(None) => {}
                        Err(err) => ctx_s.show_toast("Capture failed", err, None, true),
                    }
                });
            }
            "capture-window" => {
                let ctx_w = tray_ctx.clone();
                std::thread::spawn(move || {
                    let cfg = ctx_w.config.lock().unwrap().clone();
                    let req = CaptureRequest {
                        target: CaptureTarget::Window,
                        ..Default::default()
                    };
                    match capture_immediate(&cfg, &req) {
                        Ok(Some(rep)) => {
                            ctx_w.show_toast(rep.title, rep.subtitle, rep.frame, false);
                        }
                        Ok(None) => {}
                        Err(err) => ctx_w.show_toast("Capture failed", err, None, true),
                    }
                });
            }
            "settings" => {
                let cfg = tray_ctx.config.lock().unwrap().clone();
                let save_cb = on_save.clone();
                tray_ctx.app.update(move |st, _| {
                    *st = SettingsState::from_config(cfg, Some(save_cb));
                });
                tray_ctx.app.open();
            }
            "quit" => {
                tray_shutdown.store(true, Ordering::SeqCst);
                signal_eventfd(tray_wake_fd);
                tray_ctx.app.quit();
            }
            _ => {}
        },
        _ => {}
    })
    .ok();

    let ipc_ctx = ctx.clone();
    let ipc_shutdown = shutdown.clone();
    let ipc_save_cb = Arc::new({
        let cfg_arc = config_arc.clone();
        move |new_cfg: &Config| {
            save_config_file(new_cfg)?;
            *cfg_arc.lock().unwrap() = new_cfg.clone();
            Ok(())
        }
    });

    let ipc_thread = std::thread::Builder::new()
        .name("veil-ipc".into())
        .spawn(move || {
            let listener_fd = listener.as_raw_fd();
            while !ipc_shutdown.load(Ordering::Relaxed) {
                if !wait_for_ipc_or_wake(listener_fd, wake_fd) {
                    continue;
                }
                if ipc_shutdown.load(Ordering::Relaxed) {
                    break;
                }
                loop {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let ctx = ipc_ctx.clone();
                            let shutdown = ipc_shutdown.clone();
                            let save_cb = ipc_save_cb.clone();
                            let _ = veil_ipc::handle_connection(stream, move |req| match req {
                                Request::Ping => Response::Pong,
                                Request::Status => Response::Status {
                                    overlays: ctx.overlays.len(),
                                    busy: ctx.busy.load(Ordering::Relaxed),
                                },
                                Request::Shutdown => {
                                    shutdown.store(true, Ordering::SeqCst);
                                    signal_eventfd(wake_fd);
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
                                Request::Capture(cap_req) => {
                                    if cap_req.target != CaptureTarget::Region {
                                        let ctx_imm = ctx.clone();
                                        std::thread::spawn(move || {
                                            let cfg = ctx_imm.config.lock().unwrap().clone();
                                            match capture_immediate(&cfg, &cap_req) {
                                                Ok(Some(rep)) => {
                                                    ctx_imm.show_toast(
                                                        rep.title,
                                                        rep.subtitle,
                                                        rep.frame,
                                                        false,
                                                    );
                                                }
                                                Ok(None) => {}
                                                Err(err) => ctx_imm.show_toast(
                                                    "Capture failed",
                                                    err,
                                                    None,
                                                    true,
                                                ),
                                            }
                                        });
                                        return Response::Accepted;
                                    }
                                    match ctx.trigger_region_capture(cap_req) {
                                        Ok(()) => Response::Accepted,
                                        Err(message) => Response::Error { message },
                                    }
                                }
                            });
                        }
                        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => break,
                        Err(_) => {
                            ipc_shutdown.store(true, Ordering::SeqCst);
                            break;
                        }
                    }
                }
            }
            let _ = std::fs::remove_file(&sock_path);
        })
        .map_err(|e| format!("failed spawning IPC thread: {e}"))?;

    let result = app.try_run();
    shutdown.store(true, Ordering::SeqCst);
    signal_eventfd(wake_fd);
    let _ = ipc_thread.join();
    close_eventfd(wake_fd);
    result
}

/// Create a Linux `eventfd` to wake the blocking `poll(2)` IPC loop on shutdown.
fn create_eventfd() -> libc::c_int {
    // SAFETY: valid flags, returns a new file descriptor or -1 on error.
    #[allow(unsafe_code)]
    unsafe {
        libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC)
    }
}

fn signal_eventfd(fd: libc::c_int) {
    if fd < 0 {
        return;
    }
    let val: u64 = 1;
    // SAFETY: `val` is a valid 8-byte buffer and `fd` is an open eventfd.
    #[allow(unsafe_code)]
    unsafe {
        let _ = libc::write(fd, (&val as *const u64).cast(), std::mem::size_of::<u64>());
    }
}

fn close_eventfd(fd: libc::c_int) {
    if fd >= 0 {
        // SAFETY: `fd` is uniquely owned by `run_daemon` and closed once after joining IPC thread.
        #[allow(unsafe_code)]
        unsafe {
            let _ = libc::close(fd);
        }
    }
}

/// Block with 0 CPU wakeups until `listener_fd` accepts a connection or `wake_fd` fires.
fn wait_for_ipc_or_wake(listener_fd: libc::c_int, wake_fd: libc::c_int) -> bool {
    let mut fds = [
        libc::pollfd {
            fd: listener_fd,
            events: libc::POLLIN,
            revents: 0,
        },
        libc::pollfd {
            fd: wake_fd,
            events: libc::POLLIN,
            revents: 0,
        },
    ];
    let nfds = if wake_fd >= 0 { 2 } else { 1 };
    let timeout = if wake_fd >= 0 { -1 } else { 250 };
    // SAFETY: `fds` holds `nfds` initialized `pollfd` structs.
    #[allow(unsafe_code)]
    let rc = unsafe { libc::poll(fds.as_mut_ptr(), nfds, timeout) };
    rc > 0
}

/// Run an interactive `--oneshot` capture without a running daemon.
pub fn run_oneshot_region(config: Config, req: CaptureRequest) -> Result<(), String> {
    if req.delay_ms > 0 {
        std::thread::sleep(Duration::from_millis(req.delay_ms));
    }
    let hypr_mons = hyprland::monitors();
    let (captures_res, windows_map) = std::thread::scope(|scope| {
        let win_handle = scope.spawn(|| {
            if config.capture.window_snap {
                match &hypr_mons {
                    Some(mons) => hyprland::visible_windows_for_monitors(mons),
                    None => hyprland::visible_windows_by_monitor(),
                }
            } else {
                Default::default()
            }
        });
        let cap_res = veil_platform::capture_outputs(
            config.capture.include_cursor,
            None,
            hypr_mons.as_deref(),
        );
        (cap_res, win_handle.join().unwrap_or_default())
    });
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

/// Run a standalone floating pin overlay (`veil pin <file>` when no daemon is active).
pub fn run_standalone_pin(path: &Path) -> Result<(), String> {
    let frame = load_image_frame(path)?;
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
            let _ = clipboard::copy_bytes("image/png", &bytes);
        }
    });
    let on_close: pin::PinCloseCallback = Arc::new(move || {
        app_handle.quit();
    });

    let on_cursor: pin::PinCursorCallback = Arc::new(hyprland::cursor_pos);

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
