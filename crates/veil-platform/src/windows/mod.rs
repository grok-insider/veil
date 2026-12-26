//! Windows 10 and 11: GDI takes the pictures of the screens, and DWM knows where the windows are.

#![allow(unsafe_code)]

mod capture;
pub(crate) mod clipboard;
pub(crate) mod console;
mod job;
pub(crate) mod keyboard;
mod open_windows;
pub(crate) mod path;
pub(crate) mod shell;
mod shortcuts;

use std::ptr::{null, null_mut};

use veil_core::{LogicalRect, MonitorGeometry, MonitorTransform};
use windows_sys::Win32::Foundation::{APPMODEL_ERROR_NO_PACKAGE, LPARAM, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFOEXW,
    MonitorFromPoint, MonitorFromWindow,
};
use windows_sys::Win32::Storage::Packaging::Appx::GetCurrentPackageFullName;
use windows_sys::Win32::System::Memory::{GetProcessHeap, HeapCompact, SetProcessWorkingSetSizeEx};
use windows_sys::Win32::System::ProcessStatus::{
    K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI,
    SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetForegroundWindow, MONITORINFOF_PRIMARY,
};
use windows_sys::core::BOOL;

pub use capture::OutputCapturer;
pub(crate) use capture::capture_outputs;
pub(crate) use job::end_with_veil;
pub use keyboard::KeyboardOwner;
pub(crate) use open_windows::{
    active_window_physical, program_named, visible_windows_for_monitors,
};
pub use shortcuts::{GlobalShortcuts, Refused};

/// Ask Windows for true pixels from here on. Until a program says it knows about scaled screens,
/// it is answered as if every screen were at 100 %.
pub fn prepare_process() {
    // SAFETY: takes a constant. A process that already said so is refused, and nothing happens.
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

/// Whether this program came in a package of Windows.
pub fn is_packaged() -> bool {
    let mut length = 0;
    // SAFETY: with no room for the name of the package it only writes how long that is.
    let answer = unsafe { GetCurrentPackageFullName(&raw mut length, null_mut()) };
    answer != APPMODEL_ERROR_NO_PACKAGE
}

/// Open the place where Windows lists the programs that start with it.
pub fn open_startup_settings() -> std::io::Result<()> {
    shell::open("ms-settings:startupapps".as_ref())
}

/// Memory committed by this process alone.
pub fn own_memory_kb() -> u64 {
    let size = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    // SAFETY: the counters are plain numbers, and `size` is the size of the structure passed.
    let counters = unsafe {
        let mut counters: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
        let filled = K32GetProcessMemoryInfo(
            GetCurrentProcess(),
            (&raw mut counters).cast::<PROCESS_MEMORY_COUNTERS>(),
            size,
        );
        (filled != 0).then_some(counters)
    };
    counters.map_or(0, |counters| counters.PrivateUsage as u64 / 1024)
}

/// Give back the memory that pictures took, once nothing goes on.
pub fn trim_heap() {
    // SAFETY: the heap is the one every process has, and the two limits stand for "empty it".
    unsafe {
        HeapCompact(GetProcessHeap(), 0);
        SetProcessWorkingSetSizeEx(GetCurrentProcess(), usize::MAX, usize::MAX, 0);
    }
}

/// A monitor, and where it is on the desktop in pixels.
#[derive(Clone, Debug, Default)]
pub(crate) struct WinMonitor {
    hmon: isize,
    pub(crate) name: String,
    phys_x: i32,
    phys_y: i32,
    phys_w: u32,
    phys_h: u32,
    scale: f64,
    primary: bool,
    pub(crate) focused: bool,
}

impl WinMonitor {
    /// How far a place on the desktop is from its corner, in its points.
    fn points(&self, place: POINT) -> (f32, f32) {
        let points = |pixels: i32| (f64::from(pixels) / self.scale) as f32;
        (points(place.x - self.phys_x), points(place.y - self.phys_y))
    }

    fn of(handle: HMONITOR) -> Option<Self> {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: the size says that there is room for the name too.
        if unsafe { GetMonitorInfoW(handle, &mut info.monitorInfo) } == 0 {
            return None;
        }
        let area = info.monitorInfo.rcMonitor;
        let end = info.szDevice.iter().position(|unit| *unit == 0);
        let name = String::from_utf16_lossy(&info.szDevice[..end.unwrap_or(info.szDevice.len())]);
        Some(Self {
            hmon: handle as isize,
            // People read it and type it. What stands in front says only that it is a device.
            name: name.trim_start_matches(r"\\.\").to_owned(),
            phys_x: area.left,
            phys_y: area.top,
            phys_w: (area.right - area.left).max(1) as u32,
            phys_h: (area.bottom - area.top).max(1) as u32,
            scale: scale_of(handle),
            primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
            focused: false,
        })
    }

    fn to_geometry(&self) -> MonitorGeometry {
        let points = |pixels: f64| (pixels / self.scale).round();
        MonitorGeometry {
            display_id: self.hmon as i64,
            name: self.name.clone(),
            logical: LogicalRect {
                x: points(self.phys_x.into()) as i32,
                y: points(self.phys_y.into()) as i32,
                width: points(self.phys_w.into()).max(1.0) as u32,
                height: points(self.phys_h.into()).max(1.0) as u32,
            },
            physical_width: self.phys_w,
            physical_height: self.phys_h,
            scale: self.scale,
            transform: MonitorTransform::Normal,
            focused: self.focused,
            picture: None,
        }
    }
}

/// How many pixels a point is on that monitor.
fn scale_of(monitor: HMONITOR) -> f64 {
    const DPI_AT_100: u32 = 96;
    let (mut x, mut y) = (DPI_AT_100, DPI_AT_100);
    // SAFETY: both numbers are there to be filled in. They stay as they are when it fails.
    unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y) };
    (f64::from(x) / f64::from(DPI_AT_100)).max(1.0)
}

pub(crate) fn enumerate_win_monitors() -> Vec<WinMonitor> {
    unsafe extern "system" fn visit(handle: HMONITOR, _: HDC, _: *mut RECT, list: LPARAM) -> BOOL {
        const GO_ON: BOOL = 1;
        // SAFETY: it is the list below, which outlives the call.
        let list = unsafe { &mut *(list as *mut Vec<WinMonitor>) };
        list.extend(WinMonitor::of(handle));
        GO_ON
    }
    let mut list: Vec<WinMonitor> = Vec::new();
    // SAFETY: `visit` gets the list back, which lives until the call is over.
    unsafe { EnumDisplayMonitors(null_mut(), null(), Some(visit), (&raw mut list) as LPARAM) };

    let in_use = monitor_in_use() as isize;
    let in_use = list
        .iter()
        .position(|mon| mon.hmon == in_use)
        .or_else(|| list.iter().position(|mon| mon.primary))
        .unwrap_or(0);
    if let Some(mon) = list.get_mut(in_use) {
        mon.focused = true;
    }
    list
}

/// The monitor with the pointer, or else with the active window.
fn monitor_in_use() -> HMONITOR {
    let mut pointer = POINT::default();
    // SAFETY: the point is there to be filled in, and any window will do, also none.
    unsafe {
        if GetCursorPos(&mut pointer) != 0 {
            MonitorFromPoint(pointer, MONITOR_DEFAULTTONEAREST)
        } else {
            MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTONEAREST)
        }
    }
}

pub fn monitors() -> Vec<MonitorGeometry> {
    enumerate_win_monitors()
        .iter()
        .map(WinMonitor::to_geometry)
        .collect()
}

/// Where the corner of the monitor of that name is on the desktop.
pub fn monitor_physical_origin(name: &str) -> Option<(i32, i32)> {
    enumerate_win_monitors()
        .iter()
        .find(|mon| mon.name == name)
        .map(|mon| (mon.phys_x, mon.phys_y))
}

/// How far the pointer is from the corner of the monitor `display`, in points of that one, wherever
/// it is. Asked for at every motion while a pin is dragged.
pub fn cursor_pos(display: i64) -> Option<(f32, f32)> {
    let mut pointer = POINT::default();
    // SAFETY: the point is there to be filled in.
    if unsafe { GetCursorPos(&mut pointer) } == 0 {
        return None;
    }
    Some(WinMonitor::of(display as isize as HMONITOR)?.points(pointer))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_way_goes_on_across_the_border_of_a_monitor() {
        let monitor = WinMonitor {
            phys_x: -2880,
            phys_y: 100,
            phys_w: 2880,
            phys_h: 1620,
            scale: 1.5,
            ..WinMonitor::default()
        };
        let at = |x, y| monitor.points(POINT { x, y });
        assert_eq!(at(-2880, 100), (0.0, 0.0));
        assert_eq!(at(-30, 130), (1900.0, 20.0));
        assert_eq!(at(30, 130), (1940.0, 20.0));
        assert_eq!(at(-2910, 70), (-20.0, -20.0));
    }

    #[test]
    fn a_monitor_goes_by_a_name_that_can_be_typed() {
        for monitor in monitors() {
            assert!(!monitor.name.contains('\\'), "{}", monitor.name);
            assert_ne!(monitor_physical_origin(&monitor.name), None);
        }
    }
}
