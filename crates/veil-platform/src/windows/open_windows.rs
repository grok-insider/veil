//! The windows on the screens, as DWM draws them.

use std::collections::HashMap;
use std::path::Path;
use std::ptr::null_mut;

use veil_core::{PhysicalRect, RectF, WindowCandidate};
use windows_sys::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_EXSTYLE, GetClassNameW, GetForegroundWindow, GetLayeredWindowAttributes,
    GetWindowLongW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsIconic,
    IsWindowVisible, LWA_ALPHA, WINDOW_EX_STYLE, WS_EX_LAYERED, WS_EX_TOOLWINDOW,
    WS_EX_TRANSPARENT,
};
use windows_sys::core::BOOL;

use super::{WinMonitor, enumerate_win_monitors};

/// In front when somebody asks to see the desktop, and when there is no window.
const DESKTOP: [&str; 2] = ["Progman", "WorkerW"];
/// The desktop, the taskbars and what Start and the search are drawn on.
const PARTS_OF_THE_DESKTOP: [&str; 5] = [
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "Windows.UI.Core.CoreWindow",
];
/// Where the icons of programs are: the taskbars, and what unfolds with more of them in Windows 10
/// and 11.
const TRAYS: [&str; 4] = [
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "NotifyIconOverflowWindow",
    "TopLevelWindowForOverflowXamlIsland",
];
/// Less than this, in pixels, is nothing to point at.
const SMALLEST_WINDOW: i32 = 16;
const SMALLEST_PART: i32 = 8;

/// What can be seen of a window that is not a part of the desktop, from front to back, by the name
/// of the monitor it is on. Veil's own are left out.
pub(crate) fn visible_windows_for_monitors(
    monitors: &[WinMonitor],
) -> HashMap<String, Vec<WindowCandidate>> {
    let mut search = Search {
        monitors,
        programs: HashMap::new(),
        found: HashMap::new(),
    };
    // SAFETY: no arguments.
    let own = unsafe { GetCurrentProcessId() };
    from_the_front(|window| {
        let area = area_worth_pointing_at(window);
        if let Some(area) = area.filter(|_| process_of(window) != own) {
            search.add(window, area);
        }
        true
    });
    search.found
}

/// Show `visit` the windows from front to back, for as long as it wants more.
fn from_the_front<Visit: FnMut(HWND) -> bool>(mut visit: Visit) {
    unsafe extern "system" fn show<Visit: FnMut(HWND) -> bool>(
        window: HWND,
        visit: LPARAM,
    ) -> BOOL {
        // SAFETY: it is the one that is passed below, which lives until the call is over.
        let visit = unsafe { &mut *(visit as *mut Visit) };
        visit(window).into()
    }
    // SAFETY: `show` gets back what goes with it.
    unsafe { EnumWindows(Some(show::<Visit>), (&raw mut visit) as LPARAM) };
}

struct Search<'a> {
    monitors: &'a [WinMonitor],
    /// The programs already asked for, by process.
    programs: HashMap<u32, Option<String>>,
    found: HashMap<String, Vec<WindowCandidate>>,
}

impl Search<'_> {
    fn add(&mut self, window: HWND, area: RECT) {
        let mut named = None;
        for mon in self.monitors {
            let Some(part) = part_on(mon, area, SMALLEST_PART) else {
                continue;
            };
            let (class, title) = named.get_or_insert_with(|| {
                let process = process_of(window);
                let program = self.programs.entry(process);
                let program = program.or_insert_with(|| program_named(process)).clone();
                (
                    program.unwrap_or_else(|| class_of(window)),
                    title_of(window),
                )
            });
            let points = |pixels: u32| (f64::from(pixels) / mon.scale) as f32;
            let candidate = WindowCandidate {
                address: format!("{:#x}", window as usize),
                class: class.clone(),
                title: title.clone(),
                rect: RectF::new(
                    points(part.x),
                    points(part.y),
                    points(part.width),
                    points(part.height),
                ),
            };
            self.found
                .entry(mon.name.clone())
                .or_default()
                .push(candidate);
        }
    }
}

/// Where `window` is on the desktop, when somebody can see it and may want it in a picture.
fn area_worth_pointing_at(window: HWND) -> Option<RECT> {
    let style = style_of(window);
    if !is_shown(window)
        || !can_be_pointed_at(style)
        || (style & WS_EX_LAYERED != 0 && is_see_through(window))
        || PARTS_OF_THE_DESKTOP.contains(&class_of(window).as_str())
    {
        return None;
    }
    area_of(window).filter(|area| {
        area.right - area.left >= SMALLEST_WINDOW && area.bottom - area.top >= SMALLEST_WINDOW
    })
}

fn style_of(window: HWND) -> WINDOW_EX_STYLE {
    // SAFETY: it takes any handle, also one of a window that is gone.
    unsafe { GetWindowLongW(window, GWL_EXSTYLE) as WINDOW_EX_STYLE }
}

/// Not the small ones that belong to others, nor those that the mouse goes through. Drivers of
/// graphics cards and recorders keep one of these over the whole screen.
const fn can_be_pointed_at(style: WINDOW_EX_STYLE) -> bool {
    style & (WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT) == 0
}

/// Whether nothing at all of `window` is drawn, although it is there.
fn is_see_through(window: HWND) -> bool {
    let (mut alpha, mut told) = (0, 0);
    // SAFETY: both are there to be filled in, and nobody wants the color.
    let known =
        unsafe { GetLayeredWindowAttributes(window, null_mut(), &mut alpha, &mut told) != 0 };
    known && told & LWA_ALPHA != 0 && alpha == 0
}

/// The window somebody is in. After a click on the tray it is the first one from the front: the
/// taskbar has the keyboard then, or, once there was a menu, a window that nobody can see.
pub(super) fn window_in_use() -> Option<HWND> {
    // SAFETY: no arguments, and a null handle when there is none.
    let window = unsafe { GetForegroundWindow() };
    if is_shown(window) && !TRAYS.contains(&class_of(window).as_str()) {
        return Some(window);
    }
    first_from_the_front()
}

fn first_from_the_front() -> Option<HWND> {
    let mut first = None;
    from_the_front(|window| {
        first = area_worth_pointing_at(window).map(|_| window);
        first.is_none()
    });
    first
}

/// Whose picture is wanted when `window` is the one in use. A pin can have the keyboard, and gets
/// it when another window goes. It can belong to another Veil than this one. The settings are a
/// window like any other.
fn window_wanted(window: HWND) -> Option<HWND> {
    // SAFETY: no arguments.
    let own = program_named(unsafe { GetCurrentProcessId() });
    if !can_be_pointed_at(style_of(window)) && program_of(window) == own {
        return first_from_the_front();
    }
    (!DESKTOP.contains(&class_of(window).as_str())).then_some(window)
}

/// The part of the active window that can be seen: the name of its monitor and where on it.
pub fn active_window_physical() -> Option<(String, PhysicalRect)> {
    let area = area_of(window_wanted(window_in_use()?)?)?;
    // The monitor with the most of it.
    enumerate_win_monitors()
        .iter()
        .filter_map(|mon| Some((mon.name.clone(), part_on(mon, area, 1)?)))
        .max_by_key(|(_, part)| u64::from(part.width) * u64::from(part.height))
}

/// The part of `area` on `mon`, from the corner of `mon`, unless a side of it is below `smallest`.
fn part_on(mon: &WinMonitor, area: RECT, smallest: i32) -> Option<PhysicalRect> {
    let left = area.left.max(mon.phys_x) - mon.phys_x;
    let top = area.top.max(mon.phys_y) - mon.phys_y;
    let right = (area.right - mon.phys_x).min(mon.phys_w as i32);
    let bottom = (area.bottom - mon.phys_y).min(mon.phys_h as i32);
    let (width, height) = (right - left, bottom - top);
    (width >= smallest && height >= smallest)
        .then(|| PhysicalRect::new(left as u32, top as u32, width as u32, height as u32))
}

/// Where the frame of `window` is, without the margin around it that takes the mouse and shows
/// nothing.
fn area_of(window: HWND) -> Option<RECT> {
    let mut area = RECT::default();
    // SAFETY: both fill in the rectangle they are given.
    let known = unsafe {
        let size = size_of::<RECT>() as u32;
        let attribute = DWMWA_EXTENDED_FRAME_BOUNDS as u32;
        DwmGetWindowAttribute(window, attribute, (&raw mut area).cast(), size) == 0
            || GetWindowRect(window, &mut area) != 0
    };
    (known && area.right > area.left && area.bottom > area.top).then_some(area)
}

/// Whether `window` can be seen where nothing covers it.
pub(super) fn is_shown(window: HWND) -> bool {
    // SAFETY: they take any handle, also one of a window that is gone.
    let shown = unsafe { IsWindowVisible(window) != 0 && IsIconic(window) == 0 };
    shown && !is_cloaked(window)
}

/// Whether `window` is there and not shown, like one on another virtual desktop or a closed Start.
fn is_cloaked(window: HWND) -> bool {
    let mut cloaked = 0u32;
    // SAFETY: the attribute is a number of this size.
    let known = unsafe {
        let size = size_of::<u32>() as u32;
        DwmGetWindowAttribute(
            window,
            DWMWA_CLOAKED as u32,
            (&raw mut cloaked).cast(),
            size,
        )
    };
    known == 0 && cloaked != 0
}

fn title_of(window: HWND) -> String {
    text(|buffer, len| {
        // SAFETY: the buffer has room for `len` characters.
        unsafe { GetWindowTextW(window, buffer, len) }
    })
}

fn class_of(window: HWND) -> String {
    text(|buffer, len| {
        // SAFETY: the buffer has room for `len` characters.
        unsafe { GetClassNameW(window, buffer, len) }
    })
}

/// The text that `fill` puts in the buffer it is given, whose length it returns.
fn text(fill: impl FnOnce(*mut u16, i32) -> i32) -> String {
    let mut buffer = [0; 256];
    let len = fill(buffer.as_mut_ptr(), buffer.len() as i32);
    let len = usize::try_from(len).unwrap_or(0).min(buffer.len());
    String::from_utf16_lossy(&buffer[..len])
}

/// The program that has `window`, by the name of its file.
pub fn program_of(window: HWND) -> Option<String> {
    program_named(process_of(window))
}

/// The process that has `window`, or 0.
pub(super) fn process_of(window: HWND) -> u32 {
    let mut process = 0;
    // SAFETY: it takes any handle, and leaves the number alone for one of no window.
    unsafe { GetWindowThreadProcessId(window, &mut process) };
    process
}

/// The program that runs as `process`, by the name of its file.
pub fn program_named(process: u32) -> Option<String> {
    let mut path = [0; 1024];
    let mut len = path.len() as u32;
    // SAFETY: the handle is checked before it is used and closed after, and `len` is the room there
    // is for the path.
    let known = unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process);
        if handle.is_null() {
            return None;
        }
        let known = QueryFullProcessImageNameW(handle, 0, path.as_mut_ptr(), &mut len) != 0;
        CloseHandle(handle);
        known
    };
    let path = String::from_utf16_lossy(path.get(..len as usize).filter(|_| known)?);
    let name = Path::new(&path).file_stem()?;
    Some(name.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn a_window_is_cut_at_the_edges_of_its_monitor() {
        // To the left of the first one, and higher.
        let mon = WinMonitor {
            phys_x: -1920,
            phys_y: -200,
            phys_w: 1920,
            phys_h: 1080,
            ..WinMonitor::default()
        };
        let part = |area| part_on(&mon, area, SMALLEST_PART);
        assert_eq!(
            part(area(-1900, -100, -900, 500)),
            Some(PhysicalRect::new(20, 100, 1000, 600))
        );
        assert_eq!(
            part(area(-3000, -900, 40, 2000)),
            Some(PhysicalRect::new(0, 0, 1920, 1080))
        );
        assert_eq!(part(area(-7, 0, 300, 300)), None);
        assert_eq!(part(area(0, 0, 300, 300)), None);
        assert_eq!(part(area(-3000, 0, -2000, 300)), None);
    }

    #[test]
    fn what_the_mouse_goes_through_is_not_pointed_at() {
        assert!(can_be_pointed_at(0) && can_be_pointed_at(WS_EX_LAYERED));
        assert!(!can_be_pointed_at(WS_EX_LAYERED | WS_EX_TRANSPARENT));
        assert!(!can_be_pointed_at(WS_EX_TOOLWINDOW));
    }

    #[test]
    fn a_program_goes_by_the_name_of_its_file() {
        // SAFETY: no arguments.
        let name = program_named(unsafe { GetCurrentProcessId() }).unwrap();
        assert!(name.starts_with("veil_platform-"), "{name}");
        assert_eq!(program_named(0), None);
    }
}
