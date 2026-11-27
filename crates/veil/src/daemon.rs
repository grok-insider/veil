//! Resident daemon (`veil daemon`) and `--oneshot` capture execution.
//!
//! The daemon keeps a windowless Rune event loop (`App::windowless().keep_running()`)
//! with pre-registered fullscreen `ConfiguredOverlay` slots that call
//! `release_gpu_when_hidden()` so idle VRAM is 0 MB. A lightweight IPC socket
//! thread listens on `$XDG_RUNTIME_DIR/veil/ipc.sock`, captures all Wayland
//! monitors in parallel into RGBA memory, and wakes the overlays immediately.

use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::Local;
use rune::{
    App, AppSpec, DisplayTarget, KeyPolicy, NativeDisplayId, OverlayHandle, OverlayInput,
    OverlayLevel, OverlayOptions, OverlayPlacement, OverlaySpec, el,
};
use veil_core::{CaptureFrame, Config, Document, PhysicalRect, SessionAction};
use veil_export::{encode_image, render_document, save_atomic};
use veil_ipc::{CaptureRequest, CaptureTarget, Request, Response};
use veil_platform::{MonitorCapture, clipboard, hyprland};

use crate::overlay::{self, OVERLAY_NAMESPACE, OverlayState};
use crate::theme;

const MAX_OVERLAY_SLOTS: usize = 4;

fn empty_view(_: &(), _: &mut rune::Cx<()>) -> rune::El {
    el().key("veil-host")
}

/// Export a captured frame according to `action` and optional CLI `CaptureRequest`.
pub fn execute_action(
    frame: Arc<CaptureFrame>,
    action: SessionAction,
    config: &Config,
    req: &CaptureRequest,
) -> Result<(), String> {
    match action {
        SessionAction::Cancel => Ok(()),
        SessionAction::CopyHex(hex) => clipboard::copy_text(&hex).map_err(|e| e.to_string()),
        SessionAction::CopyPng(rect) => {
            let doc = Document::new(frame, rect);
            let rendered = render_document(&doc).map_err(|e| e.to_string())?;
            if req.stdout {
                let bytes = encode_image(&rendered, config.general.format, config.general.jpeg_quality)
                    .map_err(|e| e.to_string())?;
                std::io::stdout()
                    .write_all(&bytes)
                    .map_err(|e| format!("stdout write failed: {e}"))?;
                return Ok(());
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
                return Ok(());
            }
            let png_bytes =
                encode_image(&rendered, veil_core::ImageFormat::Png, 92).map_err(|e| e.to_string())?;
            clipboard::copy_bytes("image/png", &png_bytes).map_err(|e| e.to_string())
        }
        SessionAction::SavePng(rect) => {
            let doc = Document::new(frame, rect);
            let rendered = render_document(&doc).map_err(|e| e.to_string())?;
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
            Ok(())
        }
    }
}

/// Immediate non-interactive capture (`--screen` or `--window`).
pub fn capture_immediate(config: &Config, req: &CaptureRequest) -> Result<(), String> {
    if req.delay_ms > 0 {
        std::thread::sleep(Duration::from_millis(req.delay_ms));
    }
    let captures = veil_platform::capture_all_outputs(config.capture.include_cursor)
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
            let win = hyprland::active_window()
                .ok_or_else(|| "no active Hyprland window found".to_string())?;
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

    let action = if req.output_path.is_some() && !req.stdout {
        SessionAction::SavePng(rect)
    } else {
        SessionAction::CopyPng(rect)
    };
    execute_action(cap.frame.clone(), action, config, req)
}

fn attach_overlay_slots(app: &mut App<()>, count: usize) -> Vec<OverlayHandle<OverlayState>> {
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
            .release_gpu_when_hidden();
        handles.push(app.overlay(configured, OverlayState::default()));
    }
    handles
}

fn present_captures(
    handles: &[OverlayHandle<OverlayState>],
    captures: Vec<MonitorCapture>,
    config: Config,
    req: CaptureRequest,
    busy: Arc<AtomicBool>,
    quit_on_done: Option<rune::AppHandle<()>>,
) {
    let config_for_overlay = config.clone();
    let handles_for_close = handles.to_vec();
    let done_once = Arc::new(AtomicBool::new(false));
    let on_action: overlay::ActionCallback = Arc::new(move |frame, action| {
        if done_once.swap(true, Ordering::SeqCst) {
            return;
        }
        // Hide overlays first so GPU swapchains are released immediately.
        for h in &handles_for_close {
            h.hide();
            h.update(|st, _| st.clear());
        }
        let cfg = config.clone();
        let req_clone = req.clone();
        let busy_flag = busy.clone();
        let quit_handle = quit_on_done.clone();
        std::thread::spawn(move || {
            if let Err(err) = execute_action(frame, action, &cfg, &req_clone) {
                eprintln!("veil: export failed: {err}");
            }
            busy_flag.store(false, Ordering::SeqCst);
            if let Some(app_handle) = quit_handle {
                app_handle.quit();
            }
        });
    });

    let active_count = captures.len().min(handles.len());
    for (cap, handle) in captures.into_iter().take(active_count).zip(handles.iter()) {
        let display = DisplayTarget::Native(NativeDisplayId::Wayland(cap.monitor.wayland_name));
        let focused = cap.monitor.focused;
        let mon = cap.monitor;
        let frame = cap.frame;
        let cfg = config_for_overlay.clone();
        let cb = on_action.clone();
        handle.set_display(display);
        handle.set_placement(Some(OverlayPlacement::FullScreen));
        handle.update(move |st, tx| {
            tx.instant();
            st.load_capture(mon, frame, &cfg, Some(cb));
        });
        handle.show();
        if focused {
            handle.request_keys();
        }
    }
}

/// Run the resident `veil daemon` process (windowless Rune loop + IPC socket).
pub fn run_daemon(config: Config) -> Result<(), String> {
    let sock_path = veil_ipc::socket_path();
    let listener = veil_ipc::bind(&sock_path).map_err(|e| e.to_string())?;
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("failed setting nonblocking IPC socket: {e}"))?;

    let spec = AppSpec {
        fonts: theme::FONTS,
        families: theme::FAMILIES,
        ..AppSpec::new("Veil", (1.0, 1.0), || (), empty_view)
    };
    let mut app = App::new(spec)
        .windowless()
        .keep_running()
        .release_gpu_when_closed();
    let handles = attach_overlay_slots(&mut app, MAX_OVERLAY_SLOTS);
    let app_handle = app.handle();
    let busy = Arc::new(AtomicBool::new(false));
    let shutdown = Arc::new(AtomicBool::new(false));
    let config_arc = Arc::new(Mutex::new(config));

    let ipc_handles = handles.clone();
    let ipc_busy = busy.clone();
    let ipc_shutdown = shutdown.clone();
    let ipc_app = app_handle.clone();
    let ipc_config = config_arc.clone();

    std::thread::Builder::new()
        .name("veil-ipc".into())
        .spawn(move || {
            while !ipc_shutdown.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let handles = ipc_handles.clone();
                        let busy = ipc_busy.clone();
                        let app_handle = ipc_app.clone();
                        let shutdown = ipc_shutdown.clone();
                        let cfg = ipc_config.lock().unwrap().clone();
                        let _ = veil_ipc::handle_connection(stream, move |req| match req {
                            Request::Ping => Response::Pong,
                            Request::Status => Response::Status {
                                overlays: handles.len(),
                                busy: busy.load(Ordering::Relaxed),
                            },
                            Request::Shutdown => {
                                shutdown.store(true, Ordering::SeqCst);
                                app_handle.quit();
                                Response::Accepted
                            }
                            Request::Capture(cap_req) => {
                                if cap_req.target != CaptureTarget::Region {
                                    let cfg_imm = cfg.clone();
                                    std::thread::spawn(move || {
                                        if let Err(err) = capture_immediate(&cfg_imm, &cap_req) {
                                            eprintln!("veil: capture failed: {err}");
                                        }
                                    });
                                    return Response::Accepted;
                                }
                                if busy.swap(true, Ordering::SeqCst) {
                                    return Response::Error {
                                        message: "capture already active".into(),
                                    };
                                }
                                let handles_clone = handles.clone();
                                let busy_clone = busy.clone();
                                std::thread::spawn(move || {
                                    if cap_req.delay_ms > 0 {
                                        std::thread::sleep(Duration::from_millis(cap_req.delay_ms));
                                    }
                                    match veil_platform::capture_all_outputs(
                                        cfg.capture.include_cursor,
                                    ) {
                                        Ok(captures) => {
                                            present_captures(
                                                &handles_clone,
                                                captures,
                                                cfg,
                                                cap_req,
                                                busy_clone,
                                                None,
                                            );
                                        }
                                        Err(err) => {
                                            eprintln!("veil: capture failed: {err}");
                                            busy_clone.store(false, Ordering::SeqCst);
                                        }
                                    }
                                });
                                Response::Accepted
                            }
                        });
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(12));
                    }
                    Err(_) => break,
                }
            }
            let _ = std::fs::remove_file(&sock_path);
        })
        .map_err(|e| format!("failed spawning IPC thread: {e}"))?;

    let result = app.try_run();
    shutdown.store(true, Ordering::SeqCst);
    result
}

/// Run an interactive `--oneshot` capture without a running daemon.
pub fn run_oneshot_region(config: Config, req: CaptureRequest) -> Result<(), String> {
    if req.delay_ms > 0 {
        std::thread::sleep(Duration::from_millis(req.delay_ms));
    }
    let captures = veil_platform::capture_all_outputs(config.capture.include_cursor)
        .map_err(|e| e.to_string())?;
    let slot_count = captures.len().clamp(1, MAX_OVERLAY_SLOTS);

    let spec = AppSpec {
        fonts: theme::FONTS,
        families: theme::FAMILIES,
        ..AppSpec::new("Veil", (1.0, 1.0), || (), empty_view)
    };
    let mut app = App::new(spec)
        .windowless()
        .keep_running()
        .release_gpu_when_closed();
    let handles = attach_overlay_slots(&mut app, slot_count);
    let app_handle = app.handle();
    let busy = Arc::new(AtomicBool::new(true));

    present_captures(&handles, captures, config, req, busy, Some(app_handle));
    app.try_run()
}
