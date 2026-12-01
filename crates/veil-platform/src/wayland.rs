//! Parallel multi-monitor Wayland screen capture directly to RGBA memory.
//!
//! Prefers `ext-image-copy-capture-v1` (with `ext-output-image-capture-source-manager-v1`)
//! and falls back automatically to `zwlr-screencopy-v1`. Every active `wl_output`
//! is captured in parallel on a single Wayland roundtrip cycle via `memfd` + `wl_shm`.

use std::collections::HashMap;
use std::os::fd::{AsFd, OwnedFd};
use std::sync::Arc;

use memmap2::MmapMut;
use rustix::fs::{MemfdFlags, ftruncate, memfd_create};
use veil_core::pixel::{unpack_shm_rect_to_rgba, unpack_shm_to_rgba};
use veil_core::{CaptureFrame, LogicalRect, MonitorGeometry, MonitorTransform, PhysicalRect, PixelFormat};
use wayland_client::protocol::{
    wl_buffer::WlBuffer,
    wl_output::{self, WlOutput},
    wl_registry::{self, WlRegistry},
    wl_shm::{self, WlShm},
    wl_shm_pool::WlShmPool,
};
use wayland_client::{Connection, Dispatch, QueueHandle, WEnum};
use wayland_protocols::ext::image_capture_source::v1::client::{
    ext_image_capture_source_v1::ExtImageCaptureSourceV1,
    ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1,
};
use wayland_protocols::ext::image_copy_capture::v1::client::{
    ext_image_copy_capture_frame_v1::{self, ExtImageCopyCaptureFrameV1},
    ext_image_copy_capture_manager_v1::{self, ExtImageCopyCaptureManagerV1},
    ext_image_copy_capture_session_v1::{self, ExtImageCopyCaptureSessionV1},
};
use wayland_protocols::xdg::xdg_output::zv1::client::{
    zxdg_output_manager_v1::ZxdgOutputManagerV1,
    zxdg_output_v1::{self, ZxdgOutputV1},
};
use wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1::{self, ZwlrScreencopyFrameV1},
    zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1,
};

use crate::{MonitorCapture, PlatformError, kde};

struct OutputInfo {
    wayland_name: u32,
    wl_output: WlOutput,
    name: String,
    logical_x: i32,
    logical_y: i32,
    logical_w: u32,
    logical_h: u32,
    mode_w: u32,
    mode_h: u32,
    scale: i32,
    transform: MonitorTransform,
    xdg_output: Option<ZxdgOutputV1>,
}

impl OutputInfo {
    fn to_geometry(&self, focused: bool) -> MonitorGeometry {
        let (phys_w, phys_h) = if self.mode_w > 0 && self.mode_h > 0 {
            if self.transform.swaps_axes() {
                (self.mode_h, self.mode_w)
            } else {
                (self.mode_w, self.mode_h)
            }
        } else {
            let s = self.scale.max(1) as u32;
            (self.logical_w.max(1) * s, self.logical_h.max(1) * s)
        };
        let logical_w = if self.logical_w > 0 {
            self.logical_w
        } else {
            (phys_w / self.scale.max(1) as u32).max(1)
        };
        let logical_h = if self.logical_h > 0 {
            self.logical_h
        } else {
            (phys_h / self.scale.max(1) as u32).max(1)
        };
        let scale = if logical_w > 0 && phys_w > 0 {
            (f64::from(phys_w) / f64::from(logical_w)).max(1.0)
        } else {
            f64::from(self.scale.max(1))
        };
        MonitorGeometry {
            display_id: i64::from(self.wayland_name),
            name: self.name.clone(),
            logical: LogicalRect {
                x: self.logical_x,
                y: self.logical_y,
                width: logical_w,
                height: logical_h,
            },
            physical_width: phys_w,
            physical_height: phys_h,
            scale,
            transform: self.transform,
            focused,
        }
    }
}

struct ShmBuffer {
    _fd: OwnedFd,
    mmap: MmapMut,
    pool: WlShmPool,
    buffer: WlBuffer,
    width: u32,
    height: u32,
    stride: u32,
    format: PixelFormat,
}

impl ShmBuffer {
    fn create(
        shm: &WlShm,
        qh: &QueueHandle<State>,
        width: u32,
        height: u32,
        stride: u32,
        wl_format: wl_shm::Format,
        format: PixelFormat,
    ) -> Result<Self, PlatformError> {
        let size = (stride as usize)
            .checked_mul(height as usize)
            .ok_or_else(|| {
                PlatformError::Shm(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "shm size overflow",
                ))
            })?;
        let fd = memfd_create("veil-capture", MemfdFlags::CLOEXEC)
            .map_err(|e| PlatformError::Shm(std::io::Error::from_raw_os_error(e.raw_os_error())))?;
        ftruncate(&fd, size as u64)
            .map_err(|e| PlatformError::Shm(std::io::Error::from_raw_os_error(e.raw_os_error())))?;
        // SAFETY: `fd` is a freshly created, uniquely owned memfd truncated to `size`.
        #[allow(unsafe_code)]
        let mmap = unsafe { MmapMut::map_mut(&fd)? };
        let pool = shm.create_pool(fd.as_fd(), size as i32, qh, ());
        let buffer = pool.create_buffer(
            0,
            width as i32,
            height as i32,
            stride as i32,
            wl_format,
            qh,
            (),
        );
        Ok(Self {
            _fd: fd,
            mmap,
            pool,
            buffer,
            width,
            height,
            stride,
            format,
        })
    }

    fn destroy(self) {
        self.buffer.destroy();
        self.pool.destroy();
    }
}

#[derive(Default)]
struct WlrFrameState {
    output_idx: usize,
    pending_format: Option<(wl_shm::Format, PixelFormat, u32, u32, u32)>,
    buffer_done: bool,
    shm: Option<ShmBuffer>,
    y_invert: bool,
    ready: bool,
    failed: bool,
}

#[derive(Default)]
struct ExtSessionState {
    output_idx: usize,
    width: u32,
    height: u32,
    formats: Vec<(wl_shm::Format, PixelFormat)>,
    constraints_done: bool,
    stopped: bool,
    frame_started: bool,
    shm: Option<ShmBuffer>,
    transform: Option<MonitorTransform>,
    ready: bool,
    failed: bool,
    frame: Option<ExtImageCopyCaptureFrameV1>,
}

struct State {
    shm: Option<WlShm>,
    xdg_output_mgr: Option<ZxdgOutputManagerV1>,
    wlr_screencopy: Option<ZwlrScreencopyManagerV1>,
    ext_source_mgr: Option<ExtOutputImageCaptureSourceManagerV1>,
    ext_capture_mgr: Option<ExtImageCopyCaptureManagerV1>,
    outputs: Vec<OutputInfo>,
    wlr_frames: Vec<WlrFrameState>,
    ext_sessions: Vec<ExtSessionState>,
    reusable_shm: Option<ShmBuffer>,
}

impl State {
    fn new() -> Self {
        Self {
            shm: None,
            xdg_output_mgr: None,
            wlr_screencopy: None,
            ext_source_mgr: None,
            ext_capture_mgr: None,
            outputs: Vec::new(),
            wlr_frames: Vec::new(),
            ext_sessions: Vec::new(),
            reusable_shm: None,
        }
    }

    fn take_or_create_shm(
        &mut self,
        qh: &QueueHandle<State>,
        width: u32,
        height: u32,
        stride: u32,
        wl_format: wl_shm::Format,
        format: PixelFormat,
    ) -> Result<ShmBuffer, PlatformError> {
        if let Some(prev) = self.reusable_shm.take() {
            if prev.width == width
                && prev.height == height
                && prev.stride == stride
                && prev.format == format
            {
                return Ok(prev);
            }
            prev.destroy();
        }
        let shm = self.shm.as_ref().ok_or(PlatformError::UnsupportedCompositor)?;
        ShmBuffer::create(shm, qh, width, height, stride, wl_format, format)
    }
}

impl Dispatch<WlRegistry, ()> for State {
    fn event(
        state: &mut Self,
        registry: &WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            match interface.as_str() {
                "wl_shm" => {
                    state.shm = Some(registry.bind::<WlShm, _, _>(name, version.min(1), qh, ()));
                }
                "wl_output" => {
                    let idx = state.outputs.len();
                    let wl_output = registry.bind::<WlOutput, _, _>(name, version.min(4), qh, idx);
                    state.outputs.push(OutputInfo {
                        wayland_name: name,
                        wl_output,
                        name: format!("output-{name}"),
                        logical_x: 0,
                        logical_y: 0,
                        logical_w: 0,
                        logical_h: 0,
                        mode_w: 0,
                        mode_h: 0,
                        scale: 1,
                        transform: MonitorTransform::Normal,
                        xdg_output: None,
                    });
                }
                "zxdg_output_manager_v1" => {
                    state.xdg_output_mgr =
                        Some(registry.bind::<ZxdgOutputManagerV1, _, _>(name, version.min(3), qh, ()));
                }
                "zwlr_screencopy_manager_v1" => {
                    state.wlr_screencopy = Some(registry.bind::<ZwlrScreencopyManagerV1, _, _>(
                        name,
                        version.min(3),
                        qh,
                        (),
                    ));
                }
                "ext_output_image_capture_source_manager_v1" => {
                    state.ext_source_mgr = Some(
                        registry.bind::<ExtOutputImageCaptureSourceManagerV1, _, _>(
                            name,
                            version.min(1),
                            qh,
                            (),
                        ),
                    );
                }
                "ext_image_copy_capture_manager_v1" => {
                    state.ext_capture_mgr = Some(
                        registry.bind::<ExtImageCopyCaptureManagerV1, _, _>(
                            name,
                            version.min(1),
                            qh,
                            (),
                        ),
                    );
                }
                _ => {}
            }
        }
    }
}

impl Dispatch<WlShm, ()> for State {
    fn event(_: &mut Self, _: &WlShm, _: wl_shm::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<WlShmPool, ()> for State {
    fn event(
        _: &mut Self,
        _: &WlShmPool,
        _: wayland_client::protocol::wl_shm_pool::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlBuffer, ()> for State {
    fn event(
        _: &mut Self,
        _: &WlBuffer,
        _: wayland_client::protocol::wl_buffer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlOutput, usize> for State {
    fn event(
        state: &mut Self,
        _: &WlOutput,
        event: wl_output::Event,
        &idx: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(out) = state.outputs.get_mut(idx) else {
            return;
        };
        match event {
            wl_output::Event::Geometry {
                transform: WEnum::Value(t),
                ..
            } => {
                out.transform = MonitorTransform::from_wl_value(u32::from(t));
            }
            wl_output::Event::Mode {
                flags,
                width,
                height,
                ..
            } => {
                let is_current = matches!(flags, WEnum::Value(f) if f.contains(wl_output::Mode::Current));
                if is_current || (out.mode_w == 0 && out.mode_h == 0) {
                    out.mode_w = width.max(0) as u32;
                    out.mode_h = height.max(0) as u32;
                }
            }
            wl_output::Event::Scale { factor } => {
                out.scale = factor.max(1);
            }
            wl_output::Event::Name { name } => {
                out.name = name;
            }
            _ => {}
        }
    }
}

impl Dispatch<ZxdgOutputManagerV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &ZxdgOutputManagerV1,
        _: wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZxdgOutputV1, usize> for State {
    fn event(
        state: &mut Self,
        _: &ZxdgOutputV1,
        event: zxdg_output_v1::Event,
        &idx: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(out) = state.outputs.get_mut(idx) else {
            return;
        };
        match event {
            zxdg_output_v1::Event::LogicalPosition { x, y } => {
                out.logical_x = x;
                out.logical_y = y;
            }
            zxdg_output_v1::Event::LogicalSize { width, height } => {
                out.logical_w = width.max(0) as u32;
                out.logical_h = height.max(0) as u32;
            }
            zxdg_output_v1::Event::Name { name } => {
                out.name = name;
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwlrScreencopyManagerV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &ZwlrScreencopyManagerV1,
        _: wayland_protocols_wlr::screencopy::v1::client::zwlr_screencopy_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwlrScreencopyFrameV1, usize> for State {
    fn event(
        state: &mut Self,
        frame: &ZwlrScreencopyFrameV1,
        event: zwlr_screencopy_frame_v1::Event,
        &slot: &usize,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        let Some(fs) = state.wlr_frames.get_mut(slot) else {
            return;
        };
        match event {
            zwlr_screencopy_frame_v1::Event::Buffer {
                format,
                width,
                height,
                stride,
            } => {
                if let WEnum::Value(wl_fmt) = format
                    && let Some(pf) = PixelFormat::from_wl_shm(u32::from(wl_fmt))
                {
                    let replace = fs
                        .pending_format
                        .is_none_or(|(_, cur, _, _, _)| pf.preference() > cur.preference());
                    if replace {
                        fs.pending_format = Some((wl_fmt, pf, width, height, stride));
                    }
                }
            }
            zwlr_screencopy_frame_v1::Event::BufferDone => {
                fs.buffer_done = true;
                let pending = fs.pending_format;
                if let Some((wl_fmt, pf, w, h, stride)) = pending {
                    match state.take_or_create_shm(qh, w, h, stride, wl_fmt, pf) {
                        Ok(buf) => {
                            frame.copy(&buf.buffer);
                            if let Some(fs) = state.wlr_frames.get_mut(slot) {
                                fs.shm = Some(buf);
                            } else {
                                buf.destroy();
                            }
                        }
                        Err(_) => {
                            if let Some(fs) = state.wlr_frames.get_mut(slot) {
                                fs.failed = true;
                            }
                        }
                    }
                } else {
                    fs.failed = true;
                }
            }
            zwlr_screencopy_frame_v1::Event::Flags {
                flags: WEnum::Value(f),
            } => {
                fs.y_invert = f.contains(zwlr_screencopy_frame_v1::Flags::YInvert);
            }
            zwlr_screencopy_frame_v1::Event::Ready { .. } => {
                fs.ready = true;
            }
            zwlr_screencopy_frame_v1::Event::Failed => {
                fs.failed = true;
            }
            _ => {}
        }
    }
}

impl Dispatch<ExtOutputImageCaptureSourceManagerV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &ExtOutputImageCaptureSourceManagerV1,
        _: wayland_protocols::ext::image_capture_source::v1::client::ext_output_image_capture_source_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ExtImageCaptureSourceV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &ExtImageCaptureSourceV1,
        _: wayland_protocols::ext::image_capture_source::v1::client::ext_image_capture_source_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ExtImageCopyCaptureManagerV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &ExtImageCopyCaptureManagerV1,
        _: ext_image_copy_capture_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ExtImageCopyCaptureSessionV1, usize> for State {
    fn event(
        state: &mut Self,
        session: &ExtImageCopyCaptureSessionV1,
        event: ext_image_copy_capture_session_v1::Event,
        &slot: &usize,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        let Some(ss) = state.ext_sessions.get_mut(slot) else {
            return;
        };
        match event {
            ext_image_copy_capture_session_v1::Event::BufferSize { width, height } => {
                ss.width = width;
                ss.height = height;
            }
            ext_image_copy_capture_session_v1::Event::ShmFormat { format } => {
                if let WEnum::Value(wl_fmt) = format
                    && let Some(pf) = PixelFormat::from_wl_shm(u32::from(wl_fmt))
                {
                    ss.formats.push((wl_fmt, pf));
                }
            }
            ext_image_copy_capture_session_v1::Event::Done => {
                ss.constraints_done = true;
                if ss.frame_started || ss.width == 0 || ss.height == 0 {
                    return;
                }
                let w = ss.width;
                let h = ss.height;
                let best = ss
                    .formats
                    .iter()
                    .copied()
                    .max_by_key(|(_, pf)| pf.preference());
                if let Some((wl_fmt, pf)) = best {
                    let stride = w * 4;
                    match state.take_or_create_shm(qh, w, h, stride, wl_fmt, pf) {
                        Ok(buf) => {
                            let frame = session.create_frame(qh, slot);
                            frame.attach_buffer(&buf.buffer);
                            frame.damage_buffer(0, 0, w as i32, h as i32);
                            frame.capture();
                            if let Some(ss) = state.ext_sessions.get_mut(slot) {
                                ss.shm = Some(buf);
                                ss.frame = Some(frame);
                                ss.frame_started = true;
                            } else {
                                frame.destroy();
                                buf.destroy();
                            }
                        }
                        Err(_) => {
                            if let Some(ss) = state.ext_sessions.get_mut(slot) {
                                ss.failed = true;
                            }
                        }
                    }
                } else {
                    ss.failed = true;
                }
            }
            ext_image_copy_capture_session_v1::Event::Stopped => {
                ss.stopped = true;
                if !ss.ready {
                    ss.failed = true;
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureFrameV1, usize> for State {
    fn event(
        state: &mut Self,
        _: &ExtImageCopyCaptureFrameV1,
        event: ext_image_copy_capture_frame_v1::Event,
        &slot: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(ss) = state.ext_sessions.get_mut(slot) else {
            return;
        };
        match event {
            ext_image_copy_capture_frame_v1::Event::Transform {
                transform: WEnum::Value(t),
            } => {
                ss.transform = Some(MonitorTransform::from_wl_value(u32::from(t)));
            }
            ext_image_copy_capture_frame_v1::Event::Ready => {
                ss.ready = true;
            }
            ext_image_copy_capture_frame_v1::Event::Failed { .. } => {
                ss.failed = true;
            }
            _ => {}
        }
    }
}

/// Capture all active Wayland outputs in parallel into canonical RGBA8 frames.
pub fn capture_all_outputs(include_cursor: bool) -> Result<Vec<MonitorCapture>, PlatformError> {
    capture_outputs(include_cursor, None, None)
}

/// Capture either all Wayland outputs or a single named output (`only_output`),
/// optionally merging compositor focus/scale hints (from Hyprland, Sway, or Niri).
/// Automatically falls back to KDE Plasma 6 (`spectacle -b -n`) when neither
/// `ext-image-copy-capture-v1` nor `zwlr-screencopy-v1` is exposed.
pub fn capture_outputs(
    include_cursor: bool,
    only_output: Option<&str>,
    focus_hints: Option<&HashMap<String, (bool, f64)>>,
) -> Result<Vec<MonitorCapture>, PlatformError> {
    let conn =
        Connection::connect_to_env().map_err(|e| PlatformError::WaylandConnect(e.to_string()))?;
    let display = conn.display();
    let mut queue = conn.new_event_queue();
    let qh = queue.handle();
    let mut state = State::new();

    let _registry = display.get_registry(&qh, ());
    queue
        .roundtrip(&mut state)
        .map_err(|e| PlatformError::WaylandDispatch(e.to_string()))?;

    if state.outputs.is_empty() {
        return Err(PlatformError::NoOutputs);
    }

    // Bind xdg_output for every wl_output to get exact logical coordinates & sizes.
    if let Some(mgr) = state.xdg_output_mgr.clone() {
        for (idx, out) in state.outputs.iter_mut().enumerate() {
            out.xdg_output = Some(mgr.get_xdg_output(&out.wl_output, &qh, idx));
        }
    }
    queue
        .roundtrip(&mut state)
        .map_err(|e| PlatformError::WaylandDispatch(e.to_string()))?;

    let target_indices: Vec<usize> = match only_output {
        Some(target) => {
            let matched: Vec<usize> = state
                .outputs
                .iter()
                .enumerate()
                .filter(|(_, o)| o.name == target)
                .map(|(i, _)| i)
                .collect();
            if matched.is_empty() {
                (0..state.outputs.len()).collect()
            } else {
                matched
            }
        }
        None => (0..state.outputs.len()).collect(),
    };

    let empty_hints = HashMap::new();
    let hints = focus_hints.unwrap_or(&empty_hints);

    // Prefer ext-image-copy-capture-v1, fall back to zwlr-screencopy-v1, and on
    // KDE Plasma 6 (KWin without screencopy) fall back to authorized `spectacle -b -n`.
    let raw_results = if let (Some(src_mgr), Some(cap_mgr)) =
        (state.ext_source_mgr.clone(), state.ext_capture_mgr.clone())
    {
        capture_via_ext(
            &mut queue,
            &qh,
            &mut state,
            &target_indices,
            &src_mgr,
            &cap_mgr,
            include_cursor,
        )?
    } else if let Some(wlr_mgr) = state.wlr_screencopy.clone() {
        capture_via_wlr(
            &mut queue,
            &qh,
            &mut state,
            &target_indices,
            &wlr_mgr,
            include_cursor,
        )?
    } else if kde::is_kde_session() {
        let wl_mons: Vec<MonitorGeometry> = state
            .outputs
            .iter()
            .enumerate()
            .map(|(i, o)| o.to_geometry(i == 0))
            .collect();
        for out in &state.outputs {
            if let Some(xo) = &out.xdg_output {
                xo.destroy();
            }
        }
        let _ = conn.flush();
        return kde::capture_outputs(include_cursor, only_output, &wl_mons);
    } else {
        return Err(PlatformError::UnsupportedCompositor);
    };

    let any_hint_focused = hints.values().any(|(f, _)| *f);
    let mut captures = Vec::with_capacity(raw_results.len());
    for (idx, frame, transform) in raw_results {
        let out = &state.outputs[idx];
        let (focused, hint_scale) = hints
            .get(out.name.as_str())
            .copied()
            .unwrap_or((!any_hint_focused && idx == 0, 0.0));
        let logical_w = if out.logical_w > 0 {
            out.logical_w
        } else {
            (frame.width / out.scale.max(1) as u32).max(1)
        };
        let logical_h = if out.logical_h > 0 {
            out.logical_h
        } else {
            (frame.height / out.scale.max(1) as u32).max(1)
        };
        let scale = if hint_scale > 0.0 {
            hint_scale
        } else if logical_w > 0 {
            f64::from(frame.width) / f64::from(logical_w)
        } else {
            f64::from(out.scale.max(1))
        };
        let monitor = MonitorGeometry {
            display_id: i64::from(out.wayland_name),
            name: out.name.clone(),
            logical: LogicalRect {
                x: out.logical_x,
                y: out.logical_y,
                width: logical_w,
                height: logical_h,
            },
            physical_width: frame.width,
            physical_height: frame.height,
            scale,
            transform,
            focused,
        };
        captures.push(MonitorCapture {
            monitor,
            frame: Arc::new(frame),
        });
    }

    // Clean up xdg_outputs.
    for out in &state.outputs {
        if let Some(xo) = &out.xdg_output {
            xo.destroy();
        }
    }
    let _ = conn.flush();
    Ok(captures)
}

fn unpack_batch(
    jobs: Vec<(usize, ShmBuffer, bool, MonitorTransform)>,
) -> Result<Vec<(usize, veil_core::CaptureFrame, MonitorTransform)>, PlatformError> {
    if jobs.len() <= 1 {
        let mut out = Vec::with_capacity(jobs.len());
        for (idx, shm, y_invert, transform) in jobs {
            let frame = unpack_shm_to_rgba(
                &shm.mmap,
                shm.width,
                shm.height,
                shm.stride,
                shm.format,
                y_invert,
                transform,
            )?;
            shm.destroy();
            out.push((idx, frame, transform));
        }
        return Ok(out);
    }

    // Unpack multiple captured monitors simultaneously while borrowing each mmap.
    let results: Vec<Result<veil_core::CaptureFrame, veil_core::pixel::PixelError>> =
        std::thread::scope(|scope| {
            let handles: Vec<_> = jobs
                .iter()
                .map(|(_, shm, y_invert, transform)| {
                    scope.spawn(move || {
                        unpack_shm_to_rgba(
                            &shm.mmap,
                            shm.width,
                            shm.height,
                            shm.stride,
                            shm.format,
                            *y_invert,
                            *transform,
                        )
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().expect("unpack worker panicked"))
                .collect()
        });

    let mut out = Vec::with_capacity(jobs.len());
    for ((idx, shm, _, transform), res) in jobs.into_iter().zip(results) {
        shm.destroy();
        out.push((idx, res?, transform));
    }
    Ok(out)
}

fn capture_via_ext(
    queue: &mut wayland_client::EventQueue<State>,
    qh: &QueueHandle<State>,
    state: &mut State,
    target_indices: &[usize],
    src_mgr: &ExtOutputImageCaptureSourceManagerV1,
    cap_mgr: &ExtImageCopyCaptureManagerV1,
    include_cursor: bool,
) -> Result<Vec<(usize, veil_core::CaptureFrame, MonitorTransform)>, PlatformError> {
    let options = if include_cursor {
        ext_image_copy_capture_manager_v1::Options::PaintCursors
    } else {
        ext_image_copy_capture_manager_v1::Options::empty()
    };
    let mut sources = Vec::with_capacity(target_indices.len());
    let mut sessions = Vec::with_capacity(target_indices.len());
    state.ext_sessions.clear();
    for (slot, &idx) in target_indices.iter().enumerate() {
        let out = &state.outputs[idx];
        let source = src_mgr.create_source(&out.wl_output, qh, ());
        let session = cap_mgr.create_session(&source, options, qh, slot);
        sources.push(source);
        sessions.push(session);
        state.ext_sessions.push(ExtSessionState {
            output_idx: idx,
            ..Default::default()
        });
    }

    // Dispatch until every session reaches ready or failed.
    while state.ext_sessions.iter().any(|s| !s.ready && !s.failed) {
        queue
            .blocking_dispatch(state)
            .map_err(|e| PlatformError::WaylandDispatch(e.to_string()))?;
    }

    let mut jobs = Vec::with_capacity(state.ext_sessions.len());
    let ext_sessions = std::mem::take(&mut state.ext_sessions);
    for (ss, (source, session)) in ext_sessions.into_iter().zip(sources.into_iter().zip(sessions)) {
        if let Some(frame_obj) = ss.frame {
            frame_obj.destroy();
        }
        session.destroy();
        source.destroy();
        let output_name = state.outputs[ss.output_idx].name.clone();
        if ss.failed || !ss.ready {
            if let Some(shm) = ss.shm {
                shm.destroy();
            }
            return Err(PlatformError::CaptureFailed {
                output: output_name,
                reason: "ext-image-copy-capture frame failed".into(),
            });
        }
        let shm = ss.shm.ok_or_else(|| PlatformError::CaptureFailed {
            output: output_name.clone(),
            reason: "missing shm buffer".into(),
        })?;
        let transform = ss
            .transform
            .unwrap_or(state.outputs[ss.output_idx].transform);
        jobs.push((ss.output_idx, shm, false, transform));
    }
    unpack_batch(jobs)
}

fn capture_via_wlr(
    queue: &mut wayland_client::EventQueue<State>,
    qh: &QueueHandle<State>,
    state: &mut State,
    target_indices: &[usize],
    wlr_mgr: &ZwlrScreencopyManagerV1,
    include_cursor: bool,
) -> Result<Vec<(usize, veil_core::CaptureFrame, MonitorTransform)>, PlatformError> {
    let overlay_cursor = i32::from(include_cursor);
    let mut frame_objs = Vec::with_capacity(target_indices.len());
    state.wlr_frames.clear();
    for (slot, &idx) in target_indices.iter().enumerate() {
        let out = &state.outputs[idx];
        let frame = wlr_mgr.capture_output(overlay_cursor, &out.wl_output, qh, slot);
        frame_objs.push(frame);
        state.wlr_frames.push(WlrFrameState {
            output_idx: idx,
            ..Default::default()
        });
    }

    // Handle compositors speaking screencopy v2 (no buffer_done event) vs v3.
    queue
        .roundtrip(state)
        .map_err(|e| PlatformError::WaylandDispatch(e.to_string()))?;

    for (slot, frame_obj) in frame_objs.iter().enumerate() {
        let fs = &mut state.wlr_frames[slot];
        if !fs.buffer_done
            && fs.shm.is_none()
            && !fs.failed
            && let (Some(shm), Some((wl_fmt, pf, w, h, stride))) =
                (state.shm.as_ref(), fs.pending_format)
        {
            match ShmBuffer::create(shm, qh, w, h, stride, wl_fmt, pf) {
                Ok(buf) => {
                    frame_obj.copy(&buf.buffer);
                    fs.shm = Some(buf);
                }
                Err(_) => fs.failed = true,
            }
        }
    }

    while state.wlr_frames.iter().any(|f| !f.ready && !f.failed) {
        queue
            .blocking_dispatch(state)
            .map_err(|e| PlatformError::WaylandDispatch(e.to_string()))?;
    }

    let mut jobs = Vec::with_capacity(state.wlr_frames.len());
    let wlr_frames = std::mem::take(&mut state.wlr_frames);
    for (fs, frame_obj) in wlr_frames.into_iter().zip(frame_objs) {
        frame_obj.destroy();
        let output_name = state.outputs[fs.output_idx].name.clone();
        if fs.failed || !fs.ready {
            if let Some(shm) = fs.shm {
                shm.destroy();
            }
            return Err(PlatformError::CaptureFailed {
                output: output_name,
                reason: "zwlr-screencopy frame failed".into(),
            });
        }
        let shm = fs.shm.ok_or_else(|| PlatformError::CaptureFailed {
            output: output_name.clone(),
            reason: "missing shm buffer".into(),
        })?;
        let transform = state.outputs[fs.output_idx].transform;
        jobs.push((fs.output_idx, shm, fs.y_invert, transform));
    }
    unpack_batch(jobs)
}

/// Persistent single-output Wayland capturer for high-FPS scrolling screenshots.
/// Keeps the Wayland connection, output handles, and `wl_shm` memfd buffer alive across
/// frames and unpacks only the requested sub-rectangle, avoiding full-frame allocations and
/// per-frame Wayland/Hyprland roundtrips.
pub struct OutputCapturer {
    conn: Connection,
    queue: wayland_client::EventQueue<State>,
    qh: QueueHandle<State>,
    state: State,
    output_idx: usize,
    include_cursor: bool,
    kde_fallback: Option<kde::KdeCapturer>,
}

impl OutputCapturer {
    pub fn new(output_name: &str, include_cursor: bool) -> Result<Self, PlatformError> {
        let conn = Connection::connect_to_env()
            .map_err(|e| PlatformError::WaylandConnect(e.to_string()))?;
        let display = conn.display();
        let mut queue = conn.new_event_queue();
        let qh = queue.handle();
        let mut state = State::new();

        let _registry = display.get_registry(&qh, ());
        queue
            .roundtrip(&mut state)
            .map_err(|e| PlatformError::WaylandDispatch(e.to_string()))?;
        if state.outputs.is_empty() {
            return Err(PlatformError::NoOutputs);
        }
        if let Some(mgr) = state.xdg_output_mgr.clone() {
            for (idx, out) in state.outputs.iter_mut().enumerate() {
                out.xdg_output = Some(mgr.get_xdg_output(&out.wl_output, &qh, idx));
            }
        }
        queue
            .roundtrip(&mut state)
            .map_err(|e| PlatformError::WaylandDispatch(e.to_string()))?;

        let output_idx = state
            .outputs
            .iter()
            .position(|o| o.name == output_name)
            .unwrap_or(0);

        let has_wayland_capture = (state.ext_source_mgr.is_some()
            && state.ext_capture_mgr.is_some())
            || state.wlr_screencopy.is_some();

        let kde_fallback = if !has_wayland_capture {
            if kde::is_kde_session() {
                let all: Vec<MonitorGeometry> = state
                    .outputs
                    .iter()
                    .enumerate()
                    .map(|(i, o)| o.to_geometry(i == output_idx))
                    .collect();
                let target = all[output_idx].clone();
                Some(kde::KdeCapturer::new(target, all, include_cursor))
            } else {
                return Err(PlatformError::UnsupportedCompositor);
            }
        } else {
            None
        };

        Ok(Self {
            conn,
            queue,
            qh,
            state,
            output_idx,
            include_cursor,
            kde_fallback,
        })
    }

    pub fn display_id(&self) -> i64 {
        i64::from(self.state.outputs[self.output_idx].wayland_name)
    }

    /// Capture the output and unpack only `rect` into an RGBA8 `CaptureFrame`.
    pub fn capture_rect(&mut self, rect: PhysicalRect) -> Result<CaptureFrame, PlatformError> {
        if let Some(kde_cap) = &mut self.kde_fallback {
            return kde_cap.capture_rect(rect);
        }
        let (shm, y_invert, transform) = if let (Some(src_mgr), Some(cap_mgr)) = (
            self.state.ext_source_mgr.clone(),
            self.state.ext_capture_mgr.clone(),
        ) {
            let options = if self.include_cursor {
                ext_image_copy_capture_manager_v1::Options::PaintCursors
            } else {
                ext_image_copy_capture_manager_v1::Options::empty()
            };
            let out = &self.state.outputs[self.output_idx];
            let source = src_mgr.create_source(&out.wl_output, &self.qh, ());
            let session = cap_mgr.create_session(&source, options, &self.qh, 0);
            self.state.ext_sessions.clear();
            self.state.ext_sessions.push(ExtSessionState {
                output_idx: self.output_idx,
                ..Default::default()
            });
            while self.state.ext_sessions.iter().any(|s| !s.ready && !s.failed) {
                self.queue
                    .blocking_dispatch(&mut self.state)
                    .map_err(|e| PlatformError::WaylandDispatch(e.to_string()))?;
            }
            let ss = self.state.ext_sessions.pop().expect("single session");
            if let Some(frame_obj) = ss.frame {
                frame_obj.destroy();
            }
            session.destroy();
            source.destroy();
            let output_name = self.state.outputs[self.output_idx].name.clone();
            if ss.failed || !ss.ready {
                if let Some(shm) = ss.shm {
                    self.state.reusable_shm = Some(shm);
                }
                return Err(PlatformError::CaptureFailed {
                    output: output_name,
                    reason: "ext-image-copy-capture frame failed".into(),
                });
            }
            let shm = ss.shm.ok_or_else(|| PlatformError::CaptureFailed {
                output: output_name,
                reason: "missing shm buffer".into(),
            })?;
            let transform = ss
                .transform
                .unwrap_or(self.state.outputs[self.output_idx].transform);
            (shm, false, transform)
        } else if let Some(wlr_mgr) = self.state.wlr_screencopy.clone() {
            let overlay_cursor = i32::from(self.include_cursor);
            let out = &self.state.outputs[self.output_idx];
            let frame_obj = wlr_mgr.capture_output(overlay_cursor, &out.wl_output, &self.qh, 0);
            self.state.wlr_frames.clear();
            self.state.wlr_frames.push(WlrFrameState {
                output_idx: self.output_idx,
                ..Default::default()
            });
            self.queue
                .roundtrip(&mut self.state)
                .map_err(|e| PlatformError::WaylandDispatch(e.to_string()))?;
            let need_v2_copy = self
                .state
                .wlr_frames
                .first()
                .and_then(|fs| {
                    (!fs.buffer_done && fs.shm.is_none() && !fs.failed)
                        .then_some(fs.pending_format)
                        .flatten()
                });
            if let Some((wl_fmt, pf, w, h, stride)) = need_v2_copy {
                match self
                    .state
                    .take_or_create_shm(&self.qh, w, h, stride, wl_fmt, pf)
                {
                    Ok(buf) => {
                        frame_obj.copy(&buf.buffer);
                        self.state.wlr_frames[0].shm = Some(buf);
                    }
                    Err(_) => self.state.wlr_frames[0].failed = true,
                }
            }
            while self.state.wlr_frames.iter().any(|f| !f.ready && !f.failed) {
                self.queue
                    .blocking_dispatch(&mut self.state)
                    .map_err(|e| PlatformError::WaylandDispatch(e.to_string()))?;
            }
            let fs = self.state.wlr_frames.pop().expect("single wlr frame");
            frame_obj.destroy();
            let output_name = self.state.outputs[self.output_idx].name.clone();
            if fs.failed || !fs.ready {
                if let Some(shm) = fs.shm {
                    self.state.reusable_shm = Some(shm);
                }
                return Err(PlatformError::CaptureFailed {
                    output: output_name,
                    reason: "zwlr-screencopy frame failed".into(),
                });
            }
            let shm = fs.shm.ok_or_else(|| PlatformError::CaptureFailed {
                output: output_name,
                reason: "missing shm buffer".into(),
            })?;
            let transform = self.state.outputs[self.output_idx].transform;
            (shm, fs.y_invert, transform)
        } else {
            return Err(PlatformError::UnsupportedCompositor);
        };

        let result = unpack_shm_rect_to_rgba(
            &shm.mmap,
            shm.width,
            shm.height,
            shm.stride,
            shm.format,
            y_invert,
            transform,
            rect,
        );
        self.state.reusable_shm = Some(shm);
        let _ = self.conn.flush();
        Ok(result?)
    }
}

impl Drop for OutputCapturer {
    fn drop(&mut self) {
        if let Some(shm) = self.state.reusable_shm.take() {
            shm.destroy();
        }
        for out in &self.state.outputs {
            if let Some(xo) = &out.xdg_output {
                xo.destroy();
            }
        }
        let _ = self.conn.flush();
    }
}

/// Resolve Wayland registry global `name` (`i64`) for every active output in a single
/// Wayland connection (avoids opening N connections on multi-monitor setups).
pub fn output_display_ids() -> HashMap<String, i64> {
    let Ok(conn) = Connection::connect_to_env() else {
        return HashMap::new();
    };
    let display = conn.display();
    let mut queue = conn.new_event_queue();
    let qh = queue.handle();
    let mut state = State::new();

    let _registry = display.get_registry(&qh, ());
    if queue.roundtrip(&mut state).is_err() {
        return HashMap::new();
    }
    if let Some(mgr) = state.xdg_output_mgr.clone() {
        for (idx, out) in state.outputs.iter_mut().enumerate() {
            out.xdg_output = Some(mgr.get_xdg_output(&out.wl_output, &qh, idx));
        }
    }
    let _ = queue.roundtrip(&mut state);

    let map: HashMap<String, i64> = state
        .outputs
        .iter()
        .map(|o| (o.name.clone(), i64::from(o.wayland_name)))
        .collect();
    for out in &state.outputs {
        if let Some(xo) = &out.xdg_output {
            xo.destroy();
        }
    }
    let _ = conn.flush();
    map
}

/// Resolve the Wayland registry global `name` (`i64`) for a named output (e.g. `"DP-2"`).
pub fn output_display_id(output_name: &str) -> Option<i64> {
    output_display_ids().remove(output_name)
}

/// Enumerate active Wayland outputs using `wl_output` + `zxdg_output_manager_v1`.
/// Works on every Wayland compositor (Hyprland, Sway, Niri, River, Wayfire, COSMIC, KDE Plasma 6).
pub fn monitors() -> Vec<MonitorGeometry> {
    let Ok(conn) = Connection::connect_to_env() else {
        return Vec::new();
    };
    let display = conn.display();
    let mut queue = conn.new_event_queue();
    let qh = queue.handle();
    let mut state = State::new();

    let _registry = display.get_registry(&qh, ());
    if queue.roundtrip(&mut state).is_err() || state.outputs.is_empty() {
        return Vec::new();
    }
    if let Some(mgr) = state.xdg_output_mgr.clone() {
        for (idx, out) in state.outputs.iter_mut().enumerate() {
            out.xdg_output = Some(mgr.get_xdg_output(&out.wl_output, &qh, idx));
        }
    }
    let _ = queue.roundtrip(&mut state);

    let mons: Vec<MonitorGeometry> = state
        .outputs
        .iter()
        .enumerate()
        .map(|(i, o)| o.to_geometry(i == 0))
        .collect();
    for out in &state.outputs {
        if let Some(xo) = &out.xdg_output {
            xo.destroy();
        }
    }
    let _ = conn.flush();
    mons
}

/// Check whether the active Wayland compositor advertises `zwlr_screencopy_manager_v1`
/// (supported by Hyprland, Sway, Niri, River, Wayfire, LabWC; absent on KWin / COSMIC).
pub fn supports_wlr_screencopy() -> bool {
    let Ok(conn) = Connection::connect_to_env() else {
        return false;
    };
    let display = conn.display();
    let mut queue = conn.new_event_queue();
    let qh = queue.handle();
    let mut state = State::new();
    let _registry = display.get_registry(&qh, ());
    if queue.roundtrip(&mut state).is_err() {
        return false;
    }
    state.wlr_screencopy.is_some()
}
