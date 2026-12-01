//! Native Windows 10/11 capture, multi-monitor DPI, DWM window snap, and cursor backend.
//!
//! Uses Per-Monitor-V2 physical desktop coordinates via `EnumDisplayMonitors`,
//! `GetDpiForMonitor`, top-down 32-bit `CreateDIBSection` + `BitBlt(SRCCOPY | CAPTUREBLT)`
//! for zero-latency freeze capture across physical GPUs and VMs alike, and DWM
//! `DWMWA_EXTENDED_FRAME_BOUNDS` / `DWMWA_CLOAKED` for pixel-exact window snapping.

#![allow(unsafe_code)]

use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::Arc;

use veil_core::pixel::{PixelFormat, unpack_shm_to_rgba};
use veil_core::{
    CaptureFrame, LogicalRect, MonitorGeometry, MonitorTransform, PhysicalRect, RectF,
    WindowCandidate,
};
use windows_sys::Win32::Foundation::{CloseHandle, HWND, LPARAM, POINT, RECT};
use windows_sys::core::BOOL;
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleDC,
    CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, EnumDisplayMonitors, GetDC,
    GetMonitorInfoW, HBITMAP, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFOEXW,
    MonitorFromPoint, MonitorFromWindow, ReleaseDC, SRCCOPY, SelectObject,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CURSOR_SHOWING, CURSORINFO, DI_NORMAL, DrawIconEx, EnumWindows, GWL_EXSTYLE, GetClassNameW,
    GetCursorInfo, GetCursorPos, GetForegroundWindow, GetIconInfo, GetWindowLongW, GetWindowRect,
    GetWindowTextW, GetWindowThreadProcessId, ICONINFO, IsIconic, IsWindowVisible,
    MONITORINFOF_PRIMARY, WS_EX_TOOLWINDOW,
};

use crate::{MonitorCapture, PlatformError};

#[derive(Clone, Debug)]
struct WinMonitor {
    hmon: isize,
    name: String,
    /// Physical desktop virtual-screen rect in pixels.
    phys_x: i32,
    phys_y: i32,
    phys_w: u32,
    phys_h: u32,
    scale: f64,
    primary: bool,
    focused: bool,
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
    let mut dpi_x: u32 = 96;
    let mut dpi_y: u32 = 96;
    let scale = if unsafe { GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) } == 0
        && dpi_x >= 48
    {
        (f64::from(dpi_x) / 96.0).max(1.0)
    } else {
        1.0
    };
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

fn enumerate_win_monitors() -> Vec<WinMonitor> {
    let mut list: Vec<WinMonitor> = Vec::new();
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

    // Focus determination: prefer monitor under cursor (most natural for freeze-first screenshot),
    // falling back to foreground window's monitor or primary monitor.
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

/// Global pointer position in logical points relative to the monitor under the cursor.
pub fn cursor_pos() -> Option<(f32, f32)> {
    let mut pt = POINT { x: 0, y: 0 };
    if unsafe { GetCursorPos(&mut pt) } == 0 {
        return None;
    }
    let hmon = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) } as isize;
    let mons = enumerate_win_monitors();
    if let Some(mon) = mons.iter().find(|m| m.hmon == hmon) {
        let lx = f64::from(pt.x - mon.phys_x) / mon.scale;
        let ly = f64::from(pt.y - mon.phys_y) / mon.scale;
        Some((lx as f32, ly as f32))
    } else {
        Some((pt.x as f32, pt.y as f32))
    }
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

    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32), // top-down DIB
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
    };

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
        draw_cursor_onto_dc(mem_dc, src_x, src_y);
    }

    let byte_len = (w as usize) * (h as usize) * 4;
    let raw_slice = unsafe { std::slice::from_raw_parts(bits as *const u8, byte_len) };
    let unpacked = if ok != 0 {
        unpack_shm_to_rgba(
            raw_slice,
            w,
            h,
            w * 4,
            PixelFormat::Xrgb8888,
            false,
            MonitorTransform::Normal,
        )
        .map_err(PlatformError::Pixel)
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

fn draw_cursor_onto_dc(mem_dc: HDC, origin_x: i32, origin_y: i32) {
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
    if all.is_empty() {
        return Err(PlatformError::NoOutputs);
    }
    let targets: Vec<WinMonitor> = match only_output {
        Some(name) => {
            let matched: Vec<WinMonitor> =
                all.iter().filter(|m| m.name == name).cloned().collect();
            if matched.is_empty() { all } else { matched }
        }
        None => all,
    };

    let mut out = Vec::with_capacity(targets.len());
    for mon in targets {
        let frame = capture_virtual_rect(
            mon.phys_x,
            mon.phys_y,
            mon.phys_w,
            mon.phys_h,
            include_cursor,
            &mon.name,
        )?;
        out.push(MonitorCapture {
            monitor: mon.to_geometry(),
            frame: Arc::new(frame),
        });
    }
    Ok(out)
}

/// Reusable single-monitor capturer powering vertical Scrolling Capture on Windows.
pub struct OutputCapturer {
    monitor: WinMonitor,
    include_cursor: bool,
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
        Ok(Self {
            monitor,
            include_cursor,
        })
    }

    pub fn display_id(&self) -> i64 {
        self.monitor.hmon as i64
    }

    pub fn capture_rect(&mut self, rect: PhysicalRect) -> Result<CaptureFrame, PlatformError> {
        let clamped = rect.clamped_to(self.monitor.phys_w, self.monitor.phys_h);
        if clamped.is_empty() {
            return Err(PlatformError::CaptureFailed {
                output: self.monitor.name.clone(),
                reason: "scroll crop is empty".into(),
            });
        }
        capture_virtual_rect(
            self.monitor.phys_x + clamped.x as i32,
            self.monitor.phys_y + clamped.y as i32,
            clamped.width,
            clamped.height,
            self.include_cursor,
            &self.monitor.name,
        )
    }
}

// ---------------------------------------------------------------------------
// DWM window snap & active window bounds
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

fn window_text(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    let len = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    if len <= 0 {
        String::new()
    } else {
        String::from_utf16_lossy(&buf[..len as usize])
    }
}

fn window_class(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let len = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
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
    let class = window_class(hwnd);
    if matches!(
        class.as_str(),
        "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "Windows.UI.Core.CoreWindow"
    ) {
        return 1;
    }
    let Some(rc) = dwm_window_rect(hwnd) else {
        return 1;
    };
    if (rc.right - rc.left) < 16 || (rc.bottom - rc.top) < 16 {
        return 1;
    }
    let title = window_text(hwnd);
    let app = process_stem(pid).unwrap_or(class);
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

/// Enumerate all visible, non-cloaked windows per monitor in Z-order (topmost first).
pub fn visible_windows_by_monitor() -> HashMap<String, Vec<WindowCandidate>> {
    let monitors = enumerate_win_monitors();
    if monitors.is_empty() {
        return HashMap::new();
    }
    let mut ctx = EnumWindowsCtx {
        self_pid: unsafe { GetCurrentProcessId() },
        monitors: &monitors,
        out: HashMap::new(),
    };
    unsafe {
        let _ = EnumWindows(
            Some(enum_windows_cb),
            (&mut ctx as *mut EnumWindowsCtx<'_>) as LPARAM,
        );
    }
    ctx.out
}

/// Active foreground window's monitor name and monitor-local physical crop rect.
pub fn active_window_physical() -> Option<(String, PhysicalRect)> {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_null() {
        return None;
    }
    let rc = dwm_window_rect(hwnd)?;
    let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) } as isize;
    let mons = enumerate_win_monitors();
    let mon = mons.iter().find(|m| m.hmon == hmon).or_else(|| mons.first())?;
    let mx0 = mon.phys_x;
    let my0 = mon.phys_y;
    let mx1 = mx0 + mon.phys_w as i32;
    let my1 = my0 + mon.phys_h as i32;
    let ix0 = rc.left.max(mx0);
    let iy0 = rc.top.max(my0);
    let ix1 = rc.right.min(mx1);
    let iy1 = rc.bottom.min(my1);
    if ix1 <= ix0 || iy1 <= iy0 {
        return None;
    }
    Some((
        mon.name.clone(),
        PhysicalRect::new(
            (ix0 - mx0) as u32,
            (iy0 - my0) as u32,
            (ix1 - ix0) as u32,
            (iy1 - iy0) as u32,
        ),
    ))
}
