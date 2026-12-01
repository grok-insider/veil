//! Optimized native Windows 10/11 capture, multi-monitor DPI, DWM window snap,
//! working-set trimming, and cursor backend.
//!
//! Key performance properties:
//! - Per-Monitor-V2 DPI awareness enabled at process startup (`prepare_process`) so CLI
//!   and `--oneshot` captures always read native physical pixels on HiDPI displays.
//! - Multi-monitor freeze captures execute in parallel (`std::thread::scope`) sharing one
//!   monitor enumeration snapshot with DWM window snap.
//! - Auto-vectorized branchless BGRA->RGBA unpacker (`bgra_top_down_to_rgba`).
//! - Zero-allocation persistent `HDC` + `DIBSection` reuse inside `OutputCapturer` so
//!   vertical Scrolling Capture performs 0 kernel GDI allocations per frame.
//! - O(1), zero-allocation `cursor_pos()` and `active_window_physical()` via direct
//!   `MonitorFromPoint` / `MonitorFromWindow` lookups (no `EnumDisplayMonitors` churn).
//! - Real Windows heap & working-set trim (`HeapCompact` + `SetProcessWorkingSetSizeEx`)
//!   returning multi-MB capture buffers to the OS immediately when idle.

#![allow(unsafe_code)]

use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::Arc;

use veil_core::{
    CaptureFrame, LogicalRect, MonitorGeometry, MonitorTransform, PhysicalRect, RectF,
    WindowCandidate,
};
use windows_sys::Win32::Foundation::{CloseHandle, HWND, LPARAM, POINT, RECT};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleDC,
    CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, EnumDisplayMonitors, GetDC,
    GetMonitorInfoW, HBITMAP, HDC, HGDIOBJ, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MONITORINFOEXW, MonitorFromPoint, MonitorFromWindow, ReleaseDC, SRCCOPY, SelectObject,
};
use windows_sys::Win32::System::Memory::{
    GetProcessHeap, HeapCompact, SetProcessWorkingSetSizeEx,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId, OpenProcess,
    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI,
    SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey, UnregisterHotKey,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CURSOR_SHOWING, CURSORINFO, DI_NORMAL, DrawIconEx, EnumWindows, GWL_EXSTYLE, GetClassNameW,
    GetCursorInfo, GetCursorPos, GetForegroundWindow, GetIconInfo, GetMessageW, GetWindowLongW,
    GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, ICONINFO, IsIconic, IsWindowVisible,
    MONITORINFOF_PRIMARY, MSG, PeekMessageW, PM_NOREMOVE, PostThreadMessageW, WM_HOTKEY, WM_QUIT,
    WS_EX_TOOLWINDOW,
};
use windows_sys::core::BOOL;

use crate::{MonitorCapture, PlatformError};

/// Opt the process into Per-Monitor-V2 DPI awareness before any GDI or window call so
/// CLI-only captures (`--screen`, `--window`, `--last`) always receive true physical pixels.
pub fn prepare_process() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

/// Compact the default process heap and trim the process working set so multi-MB capture
/// buffers return to Windows immediately after hiding overlays or finishing exports.
pub fn trim_heap() {
    unsafe {
        let heap = GetProcessHeap();
        if !heap.is_null() {
            let _ = HeapCompact(heap, 0);
        }
        // Passing `(usize::MAX, usize::MAX)` asks the Windows memory manager to trim
        // unused pages from the working set (equivalent to EmptyWorkingSet without psapi.dll).
        let _ = SetProcessWorkingSetSizeEx(GetCurrentProcess(), usize::MAX, usize::MAX, 0);
    }
}

#[derive(Clone, Debug)]
pub(crate) struct WinMonitor {
    hmon: isize,
    pub(crate) name: String,
    /// Physical desktop virtual-screen rect in pixels.
    phys_x: i32,
    phys_y: i32,
    phys_w: u32,
    phys_h: u32,
    scale: f64,
    primary: bool,
    pub(crate) focused: bool,
}

impl WinMonitor {
    fn to_geometry(&self) -> MonitorGeometry {
        let log_w = (f64::from(self.phys_w) / self.scale).round().max(1.0) as u32;
        let log_h = (f64::from(self.phys_h) / self.scale).round().max(1.0) as u32;
        let log_x = (f64::from(self.phys_x) / self.scale).round() as i32;
        let log_y = (f64::from(self.phys_y) / self.scale).round() as i32;
        MonitorGeometry {
            display_id: self.hmon as i64,
            name: self.name.clone(),
            logical: LogicalRect {
                x: log_x,
                y: log_y,
                width: log_w,
                height: log_h,
            },
            physical_width: self.phys_w,
            physical_height: self.phys_h,
            scale: self.scale,
            transform: MonitorTransform::Normal,
            focused: self.focused,
        }
    }
}

fn utf16_nul_to_string(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

#[inline]
fn monitor_scale(hmon: HMONITOR) -> f64 {
    let mut dpi_x: u32 = 96;
    let mut dpi_y: u32 = 96;
    if unsafe { GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) } == 0
        && dpi_x >= 48
    {
        (f64::from(dpi_x) / 96.0).max(1.0)
    } else {
        1.0
    }
}

unsafe extern "system" fn enum_monitor_cb(
    hmon: HMONITOR,
    _hdc: HDC,
    _rc: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    let list = unsafe { &mut *(lparam as *mut Vec<WinMonitor>) };
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    if unsafe { GetMonitorInfoW(hmon, &mut info.monitorInfo) } == 0 {
        return 1;
    }
    let rc = info.monitorInfo.rcMonitor;
    let phys_w = (rc.right - rc.left).max(1) as u32;
    let phys_h = (rc.bottom - rc.top).max(1) as u32;
    let scale = monitor_scale(hmon);
    let name = utf16_nul_to_string(&info.szDevice);
    let primary = (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0;
    list.push(WinMonitor {
        hmon: hmon as isize,
        name: if name.is_empty() {
            format!("DISPLAY{}", list.len() + 1)
        } else {
            name
        },
        phys_x: rc.left,
        phys_y: rc.top,
        phys_w,
        phys_h,
        scale,
        primary,
        focused: false,
    });
    1
}

pub(crate) fn enumerate_win_monitors() -> Vec<WinMonitor> {
    let mut list: Vec<WinMonitor> = Vec::with_capacity(4);
    unsafe {
        let _ = EnumDisplayMonitors(
            null_mut(),
            null(),
            Some(enum_monitor_cb),
            (&mut list as *mut Vec<WinMonitor>) as LPARAM,
        );
    }
    if list.is_empty() {
        return list;
    }

    let mut focused_hmon: isize = 0;
    let mut pt = POINT { x: 0, y: 0 };
    if unsafe { GetCursorPos(&mut pt) } != 0 {
        focused_hmon = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) } as isize;
    }
    if focused_hmon == 0 {
        let fg = unsafe { GetForegroundWindow() };
        if !fg.is_null() {
            focused_hmon = unsafe { MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) } as isize;
        }
    }

    let mut any_focused = false;
    for mon in &mut list {
        if mon.hmon == focused_hmon {
            mon.focused = true;
            any_focused = true;
        }
    }
    if !any_focused {
        if let Some(primary) = list.iter_mut().find(|m| m.primary) {
            primary.focused = true;
        } else if let Some(first) = list.first_mut() {
            first.focused = true;
        }
    }
    list
}

pub fn monitors() -> Vec<MonitorGeometry> {
    enumerate_win_monitors()
        .into_iter()
        .map(|m| m.to_geometry())
        .collect()
}

pub fn output_display_id(output_name: &str) -> Option<i64> {
    enumerate_win_monitors()
        .into_iter()
        .find(|m| m.name == output_name)
        .map(|m| m.hmon as i64)
}

/// Physical origin `(x, y)` in Windows virtual desktop coordinates for a named monitor.
pub fn monitor_physical_origin(output_name: &str) -> Option<(i32, i32)> {
    enumerate_win_monitors()
        .into_iter()
        .find(|m| m.name == output_name)
        .map(|m| (m.phys_x, m.phys_y))
}

/// O(1), zero-allocation pointer position in monitor-local logical points.
/// Called at 60–240 Hz while dragging a floating pin; avoids `EnumDisplayMonitors`.
pub fn cursor_pos() -> Option<(f32, f32)> {
    let mut pt = POINT { x: 0, y: 0 };
    if unsafe { GetCursorPos(&mut pt) } == 0 {
        return None;
    }
    let hmon = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) };
    if !hmon.is_null() {
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            rcMonitor: RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            },
            rcWork: RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            },
            dwFlags: 0,
        };
        if unsafe { GetMonitorInfoW(hmon, &mut info) } != 0 {
            let scale = monitor_scale(hmon);
            let lx = f64::from(pt.x - info.rcMonitor.left) / scale;
            let ly = f64::from(pt.y - info.rcMonitor.top) / scale;
            return Some((lx as f32, ly as f32));
        }
    }
    Some((pt.x as f32, pt.y as f32))
}

/// Branchless, auto-vectorized BGRA/BGRX (top-down 32-bit DIB) -> upright opaque RGBA8 unpacker.
/// LLVM lowers this tight 4-byte chunk loop to SSE2/AVX2 `pshufb` + `por` on x86_64.
#[inline]
pub(crate) fn bgra_top_down_to_rgba(raw: &[u8], w: u32, h: u32) -> Result<CaptureFrame, PlatformError> {
    let byte_len = (w as usize)
        .checked_mul(h as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| PlatformError::CaptureFailed {
            output: "win32".into(),
            reason: "capture dimensions overflow".into(),
        })?;
    if raw.len() < byte_len {
        return Err(PlatformError::CaptureFailed {
            output: "win32".into(),
            reason: "truncated DIB buffer".into(),
        });
    }
    let mut rgba: Vec<u8> = Vec::with_capacity(byte_len);
    let src_chunks = raw[..byte_len].as_chunks::<4>().0;
    let dst_chunks = rgba.spare_capacity_mut()[..byte_len].as_chunks_mut::<4>().0;
    for (s, d) in src_chunks.iter().zip(dst_chunks.iter_mut()) {
        d[0].write(s[2]);
        d[1].write(s[1]);
        d[2].write(s[0]);
        d[3].write(255);
    }
    // SAFETY: every byte in `0..byte_len` (exact multiple of 4) was just initialized above.
    unsafe { rgba.set_len(byte_len) };
    CaptureFrame::new(w, h, rgba).map_err(|e| PlatformError::CaptureFailed {
        output: "win32".into(),
        reason: e.to_string(),
    })
}

/// Capture an arbitrary physical virtual-desktop rectangle `(src_x, src_y, w, h)`
/// into upright RGBA8 pixels using a 32-bit top-down GDI DIB section.
fn capture_virtual_rect(
    src_x: i32,
    src_y: i32,
    w: u32,
    h: u32,
    include_cursor: bool,
    output_label: &str,
) -> Result<CaptureFrame, PlatformError> {
    if w == 0 || h == 0 {
        return Err(PlatformError::CaptureFailed {
            output: output_label.into(),
            reason: "empty capture dimensions".into(),
        });
    }

    let screen_dc = unsafe { GetDC(null_mut()) };
    if screen_dc.is_null() {
        return Err(PlatformError::CaptureFailed {
            output: output_label.into(),
            reason: "GetDC(NULL) failed".into(),
        });
    }

    let mem_dc = unsafe { CreateCompatibleDC(screen_dc) };
    if mem_dc.is_null() {
        unsafe { ReleaseDC(null_mut(), screen_dc) };
        return Err(PlatformError::CaptureFailed {
            output: output_label.into(),
            reason: "CreateCompatibleDC failed".into(),
        });
    }

    let bmi = top_down_bmi(w, h);
    let mut bits: *mut c_void = null_mut();
    let hbmp: HBITMAP =
        unsafe { CreateDIBSection(screen_dc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0) };
    if hbmp.is_null() || bits.is_null() {
        unsafe {
            DeleteDC(mem_dc);
            ReleaseDC(null_mut(), screen_dc);
        }
        return Err(PlatformError::CaptureFailed {
            output: output_label.into(),
            reason: "CreateDIBSection failed".into(),
        });
    }

    let old_obj = unsafe { SelectObject(mem_dc, hbmp) };
    let ok = unsafe {
        BitBlt(
            mem_dc,
            0,
            0,
            w as i32,
            h as i32,
            screen_dc,
            src_x,
            src_y,
            SRCCOPY | CAPTUREBLT,
        )
    };

    if ok != 0 && include_cursor {
        draw_cursor_onto_dc(mem_dc, src_x, src_y, w, h);
    }

    let byte_len = (w as usize) * (h as usize) * 4;
    let raw_slice = unsafe { std::slice::from_raw_parts(bits as *const u8, byte_len) };
    let unpacked = if ok != 0 {
        bgra_top_down_to_rgba(raw_slice, w, h)
    } else {
        Err(PlatformError::CaptureFailed {
            output: output_label.into(),
            reason: "BitBlt failed".into(),
        })
    };

    unsafe {
        SelectObject(mem_dc, old_obj);
        DeleteObject(hbmp);
        DeleteDC(mem_dc);
        ReleaseDC(null_mut(), screen_dc);
    }

    unpacked
}

#[inline]
fn top_down_bmi(w: u32, h: u32) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32), // negative height = top-down DIB
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        },
        bmiColors: [Default::default(); 1],
    }
}

fn draw_cursor_onto_dc(mem_dc: HDC, origin_x: i32, origin_y: i32, w: u32, h: u32) {
    let mut ci = CURSORINFO {
        cbSize: std::mem::size_of::<CURSORINFO>() as u32,
        flags: 0,
        hCursor: null_mut(),
        ptScreenPos: POINT { x: 0, y: 0 },
    };
    if unsafe { GetCursorInfo(&mut ci) } == 0
        || (ci.flags & CURSOR_SHOWING) == 0
        || ci.hCursor.is_null()
    {
        return;
    }
    // Skip `GetIconInfo` (which allocates 2 kernel GDI bitmaps) when the cursor is
    // comfortably outside this capture rectangle (e.g. on another monitor).
    const CURSOR_MARGIN: i32 = 128;
    if ci.ptScreenPos.x < origin_x - CURSOR_MARGIN
        || ci.ptScreenPos.y < origin_y - CURSOR_MARGIN
        || ci.ptScreenPos.x > origin_x + w as i32 + CURSOR_MARGIN
        || ci.ptScreenPos.y > origin_y + h as i32 + CURSOR_MARGIN
    {
        return;
    }
    let mut hot_x = 0i32;
    let mut hot_y = 0i32;
    let mut ii = ICONINFO {
        fIcon: 0,
        xHotspot: 0,
        yHotspot: 0,
        hbmMask: null_mut(),
        hbmColor: null_mut(),
    };
    if unsafe { GetIconInfo(ci.hCursor, &mut ii) } != 0 {
        hot_x = ii.xHotspot as i32;
        hot_y = ii.yHotspot as i32;
        if !ii.hbmMask.is_null() {
            unsafe { DeleteObject(ii.hbmMask) };
        }
        if !ii.hbmColor.is_null() {
            unsafe { DeleteObject(ii.hbmColor) };
        }
    }
    let x = ci.ptScreenPos.x - origin_x - hot_x;
    let y = ci.ptScreenPos.y - origin_y - hot_y;
    unsafe {
        let _ = DrawIconEx(mem_dc, x, y, ci.hCursor, 0, 0, 0, null_mut(), DI_NORMAL);
    }
}

pub fn capture_all_outputs(include_cursor: bool) -> Result<Vec<MonitorCapture>, PlatformError> {
    capture_outputs(include_cursor, None)
}

pub fn capture_outputs(
    include_cursor: bool,
    only_output: Option<&str>,
) -> Result<Vec<MonitorCapture>, PlatformError> {
    let all = enumerate_win_monitors();
    capture_outputs_for_monitors(&all, include_cursor, only_output)
}

/// Capture one or all pre-enumerated monitors, using parallel worker threads when
/// capturing 2+ displays so multi-monitor freeze latency stays equal to a single display.
pub(crate) fn capture_outputs_for_monitors(
    all: &[WinMonitor],
    include_cursor: bool,
    only_output: Option<&str>,
) -> Result<Vec<MonitorCapture>, PlatformError> {
    if all.is_empty() {
        return Err(PlatformError::NoOutputs);
    }
    let targets: Vec<&WinMonitor> = match only_output {
        Some(name) => {
            let matched: Vec<&WinMonitor> = all.iter().filter(|m| m.name == name).collect();
            if matched.is_empty() {
                all.iter().collect()
            } else {
                matched
            }
        }
        None => all.iter().collect(),
    };

    if targets.len() == 1 {
        let mon = targets[0];
        let frame = capture_virtual_rect(
            mon.phys_x,
            mon.phys_y,
            mon.phys_w,
            mon.phys_h,
            include_cursor,
            &mon.name,
        )?;
        return Ok(vec![MonitorCapture {
            monitor: mon.to_geometry(),
            frame: Arc::new(frame),
        }]);
    }

    // Parallel multi-monitor capture across scoped threads (zero extra lifetime overhead).
    std::thread::scope(|scope| {
        let handles: Vec<_> = targets
            .into_iter()
            .map(|mon| {
                scope.spawn(move || {
                    let frame = capture_virtual_rect(
                        mon.phys_x,
                        mon.phys_y,
                        mon.phys_w,
                        mon.phys_h,
                        include_cursor,
                        &mon.name,
                    )?;
                    Ok::<MonitorCapture, PlatformError>(MonitorCapture {
                        monitor: mon.to_geometry(),
                        frame: Arc::new(frame),
                    })
                })
            })
            .collect();

        let mut out = Vec::with_capacity(handles.len());
        for h in handles {
            let cap = h.join().map_err(|_| PlatformError::CaptureFailed {
                output: "win32".into(),
                reason: "capture worker panicked".into(),
            })??;
            out.push(cap);
        }
        Ok(out)
    })
}

/// Persistent zero-allocation single-monitor capturer powering vertical Scrolling Capture.
///
/// Keeps `screen_dc`, `mem_dc`, and the top-down `DIBSection` alive across consecutive
/// `capture_rect` calls so steady-state scrolling performs zero kernel GDI allocations.
pub struct OutputCapturer {
    monitor: WinMonitor,
    include_cursor: bool,
    screen_dc: HDC,
    mem_dc: HDC,
    hbmp: HBITMAP,
    old_obj: HGDIOBJ,
    bits: *mut c_void,
    dib_w: u32,
    dib_h: u32,
}

// SAFETY: `OutputCapturer` is uniquely owned by the scrolling capture worker thread and
// never shared concurrently across threads.
unsafe impl Send for OutputCapturer {}

impl Drop for OutputCapturer {
    fn drop(&mut self) {
        self.release_dib();
        unsafe {
            if !self.mem_dc.is_null() {
                DeleteDC(self.mem_dc);
                self.mem_dc = null_mut();
            }
            if !self.screen_dc.is_null() {
                ReleaseDC(null_mut(), self.screen_dc);
                self.screen_dc = null_mut();
            }
        }
    }
}

impl OutputCapturer {
    pub fn new(output_name: &str, include_cursor: bool) -> Result<Self, PlatformError> {
        let all = enumerate_win_monitors();
        let monitor = all
            .iter()
            .find(|m| m.name == output_name)
            .or_else(|| all.iter().find(|m| m.focused))
            .or_else(|| all.first())
            .cloned()
            .ok_or(PlatformError::NoOutputs)?;

        let screen_dc = unsafe { GetDC(null_mut()) };
        if screen_dc.is_null() {
            return Err(PlatformError::CaptureFailed {
                output: monitor.name,
                reason: "GetDC(NULL) failed".into(),
            });
        }
        let mem_dc = unsafe { CreateCompatibleDC(screen_dc) };
        if mem_dc.is_null() {
            unsafe { ReleaseDC(null_mut(), screen_dc) };
            return Err(PlatformError::CaptureFailed {
                output: monitor.name,
                reason: "CreateCompatibleDC failed".into(),
            });
        }

        Ok(Self {
            monitor,
            include_cursor,
            screen_dc,
            mem_dc,
            hbmp: null_mut(),
            old_obj: null_mut(),
            bits: null_mut(),
            dib_w: 0,
            dib_h: 0,
        })
    }

    pub fn display_id(&self) -> i64 {
        self.monitor.hmon as i64
    }

    fn release_dib(&mut self) {
        unsafe {
            if !self.old_obj.is_null() && !self.mem_dc.is_null() {
                SelectObject(self.mem_dc, self.old_obj);
                self.old_obj = null_mut();
            }
            if !self.hbmp.is_null() {
                DeleteObject(self.hbmp);
                self.hbmp = null_mut();
            }
        }
        self.bits = null_mut();
        self.dib_w = 0;
        self.dib_h = 0;
    }

    fn ensure_dib(&mut self, w: u32, h: u32) -> Result<(), PlatformError> {
        if self.dib_w == w && self.dib_h == h && !self.hbmp.is_null() && !self.bits.is_null() {
            return Ok(());
        }
        self.release_dib();
        let bmi = top_down_bmi(w, h);
        let mut bits: *mut c_void = null_mut();
        let hbmp = unsafe {
            CreateDIBSection(
                self.screen_dc,
                &bmi,
                DIB_RGB_COLORS,
                &mut bits,
                null_mut(),
                0,
            )
        };
        if hbmp.is_null() || bits.is_null() {
            return Err(PlatformError::CaptureFailed {
                output: self.monitor.name.clone(),
                reason: "CreateDIBSection failed".into(),
            });
        }
        let old_obj = unsafe { SelectObject(self.mem_dc, hbmp) };
        self.hbmp = hbmp;
        self.old_obj = old_obj;
        self.bits = bits;
        self.dib_w = w;
        self.dib_h = h;
        Ok(())
    }

    pub fn capture_rect(&mut self, rect: PhysicalRect) -> Result<CaptureFrame, PlatformError> {
        let clamped = rect.clamped_to(self.monitor.phys_w, self.monitor.phys_h);
        if clamped.is_empty() {
            return Err(PlatformError::CaptureFailed {
                output: self.monitor.name.clone(),
                reason: "scroll crop is empty".into(),
            });
        }
        self.ensure_dib(clamped.width, clamped.height)?;

        let src_x = self.monitor.phys_x + clamped.x as i32;
        let src_y = self.monitor.phys_y + clamped.y as i32;
        let ok = unsafe {
            BitBlt(
                self.mem_dc,
                0,
                0,
                clamped.width as i32,
                clamped.height as i32,
                self.screen_dc,
                src_x,
                src_y,
                SRCCOPY | CAPTUREBLT,
            )
        };
        if ok == 0 {
            return Err(PlatformError::CaptureFailed {
                output: self.monitor.name.clone(),
                reason: "BitBlt failed".into(),
            });
        }
        if self.include_cursor {
            draw_cursor_onto_dc(self.mem_dc, src_x, src_y, clamped.width, clamped.height);
        }
        let byte_len = (clamped.width as usize) * (clamped.height as usize) * 4;
        let raw_slice = unsafe { std::slice::from_raw_parts(self.bits as *const u8, byte_len) };
        bgra_top_down_to_rgba(raw_slice, clamped.width, clamped.height)
    }
}

// ---------------------------------------------------------------------------
// DWM window snap & O(1) active window bounds
// ---------------------------------------------------------------------------

fn dwm_window_rect(hwnd: HWND) -> Option<RECT> {
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    let hr = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            (&mut rc as *mut RECT).cast(),
            std::mem::size_of::<RECT>() as u32,
        )
    };
    if hr == 0 && rc.right > rc.left && rc.bottom > rc.top {
        return Some(rc);
    }
    if unsafe { GetWindowRect(hwnd, &mut rc) } != 0 && rc.right > rc.left && rc.bottom > rc.top {
        return Some(rc);
    }
    None
}

#[inline]
fn is_window_cloaked(hwnd: HWND) -> bool {
    let mut cloaked: u32 = 0;
    let hr = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED as u32,
            (&mut cloaked as *mut u32).cast(),
            std::mem::size_of::<u32>() as u32,
        )
    };
    hr == 0 && cloaked != 0
}

#[inline]
fn utf16_eq_ascii(wide: &[u16], ascii: &str) -> bool {
    wide.len() == ascii.len()
        && wide
            .iter()
            .zip(ascii.bytes())
            .all(|(&w, b)| w == u16::from(b))
}

fn is_shell_excluded_class(wide: &[u16]) -> bool {
    utf16_eq_ascii(wide, "Progman")
        || utf16_eq_ascii(wide, "WorkerW")
        || utf16_eq_ascii(wide, "Shell_TrayWnd")
        || utf16_eq_ascii(wide, "Shell_SecondaryTrayWnd")
        || utf16_eq_ascii(wide, "Windows.UI.Core.CoreWindow")
}

fn window_text(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    let len = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    if len <= 0 {
        String::new()
    } else {
        String::from_utf16_lossy(&buf[..len as usize])
    }
}

fn process_stem(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return None;
    }
    let mut buf = [0u16; 512];
    let mut len = buf.len() as u32;
    let ok = unsafe { QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut len) };
    unsafe { CloseHandle(handle) };
    if ok == 0 || len == 0 {
        return None;
    }
    let full = String::from_utf16_lossy(&buf[..len as usize]);
    std::path::Path::new(&full)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
}

struct EnumWindowsCtx<'a> {
    self_pid: u32,
    monitors: &'a [WinMonitor],
    pid_cache: HashMap<u32, Option<String>>,
    out: HashMap<String, Vec<WindowCandidate>>,
}

unsafe extern "system" fn enum_windows_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = unsafe { &mut *(lparam as *mut EnumWindowsCtx<'_>) };
    if unsafe { IsWindowVisible(hwnd) } == 0 || unsafe { IsIconic(hwnd) } != 0 {
        return 1;
    }
    let ex_style = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
    if (ex_style & WS_EX_TOOLWINDOW) != 0 {
        return 1;
    }
    let mut pid: u32 = 0;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    if pid == ctx.self_pid {
        return 1;
    }
    if is_window_cloaked(hwnd) {
        return 1;
    }
    let Some(rc) = dwm_window_rect(hwnd) else {
        return 1;
    };
    if (rc.right - rc.left) < 16 || (rc.bottom - rc.top) < 16 {
        return 1;
    }

    // Zero-allocation stack class filter before querying process name or title.
    let mut cls_buf = [0u16; 128];
    let cls_len = unsafe { GetClassNameW(hwnd, cls_buf.as_mut_ptr(), cls_buf.len() as i32) };
    let cls_slice = if cls_len > 0 {
        &cls_buf[..cls_len as usize]
    } else {
        &[]
    };
    if is_shell_excluded_class(cls_slice) {
        return 1;
    }

    // Check monitor intersection before allocating title/process strings.
    let mut hits_any = false;
    for mon in ctx.monitors {
        let ix0 = rc.left.max(mon.phys_x);
        let iy0 = rc.top.max(mon.phys_y);
        let ix1 = rc.right.min(mon.phys_x + mon.phys_w as i32);
        let iy1 = rc.bottom.min(mon.phys_y + mon.phys_h as i32);
        if ix1 - ix0 >= 8 && iy1 - iy0 >= 8 {
            hits_any = true;
            break;
        }
    }
    if !hits_any {
        return 1;
    }

    let title = window_text(hwnd);
    let app = ctx
        .pid_cache
        .entry(pid)
        .or_insert_with(|| process_stem(pid))
        .clone()
        .unwrap_or_else(|| String::from_utf16_lossy(cls_slice));
    let addr = format!("0x{:x}", hwnd as usize);

    for mon in ctx.monitors {
        let mx0 = mon.phys_x;
        let my0 = mon.phys_y;
        let mx1 = mx0 + mon.phys_w as i32;
        let my1 = my0 + mon.phys_h as i32;
        let ix0 = rc.left.max(mx0);
        let iy0 = rc.top.max(my0);
        let ix1 = rc.right.min(mx1);
        let iy1 = rc.bottom.min(my1);
        if ix1 - ix0 < 8 || iy1 - iy0 < 8 {
            continue;
        }
        let local_rect = RectF::new(
            ((ix0 - mx0) as f64 / mon.scale) as f32,
            ((iy0 - my0) as f64 / mon.scale) as f32,
            ((ix1 - ix0) as f64 / mon.scale) as f32,
            ((iy1 - iy0) as f64 / mon.scale) as f32,
        );
        ctx.out
            .entry(mon.name.clone())
            .or_default()
            .push(WindowCandidate {
                address: addr.clone(),
                class: app.clone(),
                title: title.clone(),
                rect: local_rect,
            });
    }
    1
}

/// Enumerate all visible, non-cloaked windows per monitor in Z-order (topmost first),
/// reusing a pre-enumerated monitor slice.
pub(crate) fn visible_windows_for_monitors(
    monitors: &[WinMonitor],
) -> HashMap<String, Vec<WindowCandidate>> {
    if monitors.is_empty() {
        return HashMap::new();
    }
    let mut ctx = EnumWindowsCtx {
        self_pid: unsafe { GetCurrentProcessId() },
        monitors,
        pid_cache: HashMap::with_capacity(16),
        out: HashMap::with_capacity(monitors.len()),
    };
    unsafe {
        let _ = EnumWindows(
            Some(enum_windows_cb),
            (&mut ctx as *mut EnumWindowsCtx<'_>) as LPARAM,
        );
    }
    ctx.out
}

/// Enumerate all visible, non-cloaked windows per monitor in Z-order (topmost first).
pub fn visible_windows_by_monitor() -> HashMap<String, Vec<WindowCandidate>> {
    let monitors = enumerate_win_monitors();
    visible_windows_for_monitors(&monitors)
}

/// O(1) active foreground window lookup using `MonitorFromWindow` + `DWMWA_EXTENDED_FRAME_BOUNDS`
/// (avoids `EnumDisplayMonitors`).
pub fn active_window_physical() -> Option<(String, PhysicalRect)> {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_null() {
        return None;
    }
    let rc = dwm_window_rect(hwnd)?;
    let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    if hmon.is_null() {
        return None;
    }
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    if unsafe { GetMonitorInfoW(hmon, &mut info.monitorInfo) } == 0 {
        return None;
    }
    let mrc = info.monitorInfo.rcMonitor;
    let ix0 = rc.left.max(mrc.left);
    let iy0 = rc.top.max(mrc.top);
    let ix1 = rc.right.min(mrc.right);
    let iy1 = rc.bottom.min(mrc.bottom);
    if ix1 <= ix0 || iy1 <= iy0 {
        return None;
    }
    let name = utf16_nul_to_string(&info.szDevice);
    Some((
        if name.is_empty() {
            "DISPLAY1".into()
        } else {
            name
        },
        PhysicalRect::new(
            (ix0 - mrc.left) as u32,
            (iy0 - mrc.top) as u32,
            (ix1 - ix0) as u32,
            (iy1 - iy0) as u32,
        ),
    ))
}

// ---------------------------------------------------------------------------
// Native Windows Global Hotkeys (`RegisterHotKey` + zero-CPU `GetMessageW`)
// ---------------------------------------------------------------------------

/// Parse a human-readable hotkey combo (e.g. `"Alt+Shift+S"`, `"PrintScreen"`,
/// `"Ctrl+Alt+F12"`) into `(win32_modifiers, virtual_key)`.
pub fn parse_hotkey(combo: &str) -> Option<(u32, u32)> {
    let mut mods: u32 = 0;
    let mut vk: Option<u32> = None;
    for part in combo.split('+').map(str::trim).filter(|s| !s.is_empty()) {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => mods |= MOD_CONTROL,
            "alt" => mods |= MOD_ALT,
            "shift" => mods |= MOD_SHIFT,
            "win" | "super" | "meta" => mods |= MOD_WIN,
            "printscreen" | "prtsc" | "prtscr" | "print" | "snapshot" => vk = Some(0x2C),
            "space" => vk = Some(0x20),
            "tab" => vk = Some(0x09),
            "insert" | "ins" => vk = Some(0x2D),
            "delete" | "del" => vk = Some(0x2E),
            "home" => vk = Some(0x24),
            "end" => vk = Some(0x23),
            key if key.len() == 1 => {
                let b = key.as_bytes()[0].to_ascii_uppercase();
                if b.is_ascii_uppercase() || b.is_ascii_digit() {
                    vk = Some(u32::from(b));
                } else {
                    return None;
                }
            }
            key if key.starts_with('f') && key.len() <= 3 => {
                let n: u32 = key[1..].parse().ok()?;
                if (1..=24).contains(&n) {
                    vk = Some(0x70 + (n - 1));
                } else {
                    return None;
                }
            }
            _ => return None,
        }
    }
    Some((mods | MOD_NOREPEAT, vk?))
}

/// Zero-CPU background thread owning registered Win32 global hotkeys (`WM_HOTKEY`).
/// Dropping the handle posts `WM_QUIT`, unregisters all bindings, and joins cleanly.
pub struct GlobalHotkeyListener {
    thread_id: u32,
    join: Option<std::thread::JoinHandle<()>>,
}

impl GlobalHotkeyListener {
    pub fn start<F>(bindings: Vec<(i32, String)>, on_trigger: F) -> Option<Self>
    where
        F: Fn(i32) + Send + 'static,
    {
        let parsed: Vec<(i32, u32, u32)> = bindings
            .into_iter()
            .filter_map(|(id, combo)| {
                let (mods, vk) = parse_hotkey(&combo)?;
                Some((id, mods, vk))
            })
            .collect();
        if parsed.is_empty() {
            return None;
        }

        let (tx, rx) = std::sync::mpsc::sync_channel::<u32>(1);
        let join = std::thread::Builder::new()
            .name("veil-win-hotkeys".into())
            .spawn(move || {
                // Force creation of this thread's Win32 message queue before signaling ready.
                let mut msg = MSG::default();
                unsafe {
                    let _ = PeekMessageW(&mut msg, null_mut(), 0, 0, PM_NOREMOVE);
                }
                let mut active_ids = Vec::with_capacity(parsed.len());
                for (id, mods, vk) in parsed {
                    if unsafe { RegisterHotKey(null_mut(), id, mods, vk) } != 0 {
                        active_ids.push(id);
                    }
                }
                let tid = unsafe { GetCurrentThreadId() };
                let _ = tx.send(tid);
                if active_ids.is_empty() {
                    return;
                }
                loop {
                    let ret = unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) };
                    if ret <= 0 {
                        break;
                    }
                    if msg.message == WM_HOTKEY {
                        on_trigger(msg.wParam as i32);
                    }
                }
                for id in active_ids {
                    unsafe {
                        let _ = UnregisterHotKey(null_mut(), id);
                    }
                }
            })
            .ok()?;

        let thread_id = rx.recv().ok()?;
        Some(Self {
            thread_id,
            join: Some(join),
        })
    }
}

impl Drop for GlobalHotkeyListener {
    fn drop(&mut self) {
        if self.thread_id != 0 {
            unsafe {
                let _ = PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0);
            }
        }
        if let Some(h) = self.join.take() {
            let _ = h.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_windows_global_hotkeys() {
        assert_eq!(
            parse_hotkey("Alt+Shift+S"),
            Some((MOD_ALT | MOD_SHIFT | MOD_NOREPEAT, u32::from(b'S')))
        );
        assert_eq!(
            parse_hotkey("PrintScreen"),
            Some((MOD_NOREPEAT, 0x2C))
        );
        assert_eq!(
            parse_hotkey("Ctrl+Alt+F12"),
            Some((MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, 0x7B))
        );
        assert_eq!(parse_hotkey("Ctrl+Alt"), None);
    }

    #[test]
    fn bgra_fast_unpack_swizzles_and_forces_opaque_alpha() {
        // BGRA input with alpha=0 and alpha=42 must unpack to opaque RGBA (alpha=255).
        let raw = [
            77, 72, 229, 0, // Garnet
            255, 196, 156, 42, // Stormlight
        ];
        let frame = bgra_top_down_to_rgba(&raw, 2, 1).unwrap();
        assert_eq!(frame.rgba, vec![229, 72, 77, 255, 156, 196, 255, 255]);
    }

    #[test]
    fn output_capturer_reuses_dib_across_consecutive_captures() {
        let mons = monitors();
        if mons.is_empty() {
            return;
        }
        let mon = &mons[0];
        let mut cap = OutputCapturer::new(&mon.name, false).unwrap();

        // Always verify persistent DIB handle reuse (works even in Session 0 / headless CI).
        cap.ensure_dib(128, 64).unwrap();
        let hbmp1 = cap.hbmp;
        assert!(!hbmp1.is_null());
        cap.ensure_dib(128, 64).unwrap();
        assert_eq!(
            hbmp1, cap.hbmp,
            "DIB section must be reused across same-size scroll frames"
        );
        cap.ensure_dib(64, 32).unwrap();
        assert_eq!((cap.dib_w, cap.dib_h), (64, 32));
        assert!(!cap.hbmp.is_null());

        // When running on an interactive desktop (not Session 0 `WinDisc`), also verify live BitBlt reuse.
        if mon.name != "WinDisc" {
            let r1 = PhysicalRect::new(0, 0, 128.min(mon.physical_width), 64.min(mon.physical_height));
            let f1 = cap.capture_rect(r1).unwrap();
            let h1 = cap.hbmp;
            let f2 = cap.capture_rect(r1).unwrap();
            assert_eq!((f1.width, f1.height), (r1.width, r1.height));
            assert_eq!((f2.width, f2.height), (r1.width, r1.height));
            assert_eq!(h1, cap.hbmp);
        }
    }

    #[test]
    #[ignore = "manual Windows 11 hotpath benchmark (--release -- --ignored --nocapture)"]
    fn bench_windows_hotpaths() {
        use std::hint::black_box;
        use std::time::Instant;

        // 1. 4K BGRA -> RGBA unpack throughput
        let (w4k, h4k) = (3840u32, 2160u32);
        let raw_4k = vec![0x5Au8; (w4k * h4k * 4) as usize];
        let iters = 10u32;
        let t0 = Instant::now();
        let mut last_frame = None;
        for _ in 0..iters {
            last_frame = Some(black_box(bgra_top_down_to_rgba(&raw_4k, w4k, h4k).unwrap()));
        }
        let unpack_ms = t0.elapsed().as_secs_f64() * 1000.0 / f64::from(iters);
        let unpack_gbps = (raw_4k.len() as f64 / 1e9) / (unpack_ms / 1000.0);
        println!("BENCH bgra_4k_unpack: {unpack_ms:.2} ms/frame ({unpack_gbps:.2} GB/s)");

        // 2. 4K RGBA -> bottom-up CF_DIB direct write throughput
        let frame = last_frame.unwrap();
        let dib_len = crate::clipboard::dib_byte_len(w4k, h4k).unwrap();
        let mut dib_buf = vec![0u8; dib_len];
        let t1 = Instant::now();
        for _ in 0..iters {
            crate::clipboard::write_rgba_to_dib(w4k, h4k, &frame.rgba, black_box(&mut dib_buf))
                .unwrap();
        }
        let dib_ms = t1.elapsed().as_secs_f64() * 1000.0 / f64::from(iters);
        let dib_gbps = (frame.rgba.len() as f64 / 1e9) / (dib_ms / 1000.0);
        println!("BENCH dib_4k_write:   {dib_ms:.2} ms/frame ({dib_gbps:.2} GB/s)");

        // 3. O(1) cursor_pos latency (drag hotpath)
        let cursor_iters = 5_000u32;
        let t2 = Instant::now();
        for _ in 0..cursor_iters {
            black_box(cursor_pos());
        }
        let cursor_us = t2.elapsed().as_secs_f64() * 1e6 / f64::from(cursor_iters);
        println!("BENCH cursor_pos:     {cursor_us:.2} us/call");

        // 4. DWM window snap enumeration latency
        let win_iters = 20u32;
        let t3 = Instant::now();
        let mut total_wins = 0usize;
        for _ in 0..win_iters {
            let m = black_box(visible_windows_by_monitor());
            total_wins = m.values().map(Vec::len).sum();
        }
        let win_ms = t3.elapsed().as_secs_f64() * 1000.0 / f64::from(win_iters);
        println!("BENCH dwm_win_enum:   {win_ms:.2} ms/call ({total_wins} windows)");

        // 5. Live monitor capture + persistent OutputCapturer scrolling frames
        let mons = monitors();
        if let Some(mon) = mons.first()
            && mon.name != "WinDisc"
        {
            let t4 = Instant::now();
            let (caps_res, wins) = crate::capture_with_windows(false, true);
            let caps = caps_res.unwrap();
            let freeze_ms = t4.elapsed().as_secs_f64() * 1000.0;
            println!(
                "BENCH freeze_capture: {freeze_ms:.2} ms ({}x{}, {} outputs, {} windows)",
                caps[0].frame.width,
                caps[0].frame.height,
                caps.len(),
                wins.values().map(Vec::len).sum::<usize>()
            );

            let mut cap = OutputCapturer::new(&mon.name, false).unwrap();
            let rect = PhysicalRect::new(0, 0, mon.physical_width, mon.physical_height);
            // Warm up DIB once, then time steady-state 0-alloc scrolling frames.
            let _ = cap.capture_rect(rect).unwrap();
            let hbmp = cap.hbmp;
            let scroll_iters = 20u32;
            let t5 = Instant::now();
            for _ in 0..scroll_iters {
                black_box(cap.capture_rect(rect).unwrap());
            }
            assert_eq!(cap.hbmp, hbmp);
            let scroll_ms = t5.elapsed().as_secs_f64() * 1000.0 / f64::from(scroll_iters);
            println!(
                "BENCH scroll_capture: {scroll_ms:.2} ms/frame ({}x{}, 0 DIB reallocs)",
                rect.width, rect.height
            );
        }
    }
}
