//! What Veil asks of the system it runs on: pictures of the screens and where the windows are, the
//! clipboard, recording, reading text and the programs it works with.
//!
//! - On Linux, any Wayland compositor that lets its screens be captured. Hyprland, Sway and Niri
//!   also tell over their own socket which screen is in use, and the first two where the windows
//!   are. KDE Plasma goes its own way (`kde`).
//! - On Windows 10 and 11, GDI for the pictures and DWM for the windows.

// They end Veil when nobody reads them any more. `say!` and `complain!` do not.
#![cfg_attr(not(test), deny(clippy::print_stdout, clippy::print_stderr))]

#[cfg(target_os = "linux")]
mod bus;
#[cfg(any(target_os = "windows", test))]
mod clip_formats;
pub mod clipboard;
mod companion;
pub mod console;
#[cfg(target_os = "linux")]
mod desktop;
pub mod ditox_bridge;
#[cfg(all(test, unix))]
mod fake;
mod ffmpeg;
mod folders;
#[cfg(target_os = "linux")]
pub mod hyprland;
#[cfg(target_os = "linux")]
pub mod kde;
mod languages;
#[cfg(target_os = "linux")]
pub mod niri;
pub mod ocr;
mod pointer;
pub mod private_file;
pub mod programs;
pub mod record;
#[cfg(target_os = "linux")]
mod socket;
#[cfg(target_os = "linux")]
pub mod sway;
#[cfg(test)]
mod test_tools;
pub mod trim;
pub mod upload;
#[cfg(target_os = "linux")]
mod wayland;
#[cfg(target_os = "windows")]
pub mod windows;

use std::collections::HashMap;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use thiserror::Error;
use veil_core::{CaptureFrame, MonitorGeometry, PhysicalRect, WindowCandidate};

/// Suppress flashing black console windows when spawning background CLI tools
/// (`ffmpeg`, `tesseract`, `curl`) on Windows.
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

/// Print to the console Veil was started from. Only Windows needs to be asked.
pub fn attach_console() {
    #[cfg(target_os = "windows")]
    windows::console::attach();
}

/// Let go of that console, or of whoever else reads what is printed, so as to go on when they are
/// gone. The variables of the environment are not to be changed any more after this.
pub fn leave_console() {
    #[cfg(target_os = "windows")]
    windows::console::leave();
    #[cfg(target_os = "linux")]
    console::watch();
}

/// Ask the OS allocator/memory manager to return freed multi-MB capture pages when idle.
pub fn trim_heap() {
    #[cfg(target_os = "windows")]
    windows::trim_heap();
}

/// Let everything else go before this thread, and before the programs it starts from now on.
pub fn give_way() {
    #[cfg(target_os = "linux")]
    let _ = rustix::process::setpriority_process(None, 15);
}

/// Memory this process has for itself, in memory or swapped out. `0` when it cannot be told.
pub fn own_memory_kb() -> u64 {
    #[cfg(target_os = "windows")]
    {
        windows::own_memory_kb()
    }
    #[cfg(not(target_os = "windows"))]
    {
        let rollup = std::fs::read_to_string("/proc/self/smaps_rollup").unwrap_or_default();
        rollup
            .lines()
            .filter(|line| line.starts_with("Anonymous:") || line.starts_with("Swap:"))
            .filter_map(|line| line.split_whitespace().nth(1)?.parse::<u64>().ok())
            .sum()
    }
}

#[derive(Debug, Error)]
pub enum PlatformError {
    #[error("could not reach the Wayland compositor: {0}")]
    WaylandConnect(String),
    #[error("the connection to the Wayland compositor broke: {0}")]
    WaylandDispatch(String),
    #[error(
        "compositor supports neither ext-image-copy-capture-v1 nor zwlr-screencopy-v1 (supported: Hyprland, Sway, Niri, River, Wayfire, COSMIC, KDE Plasma 6)"
    )]
    UnsupportedCompositor,
    #[error("no active outputs found")]
    NoOutputs,
    #[error("there is no active window")]
    NoActiveWindow,
    #[error(
        "this compositor does not say where its windows are. Run `veil` and click the window instead"
    )]
    WindowsNotTold,
    /// The compositor of that name.
    #[error("{0} does not answer")]
    NoAnswer(&'static str),
    /// What a compositor finds wrong in its configuration.
    #[error("{0}")]
    ConfigRefused(String),
    #[error("{output} could not be captured: {reason}")]
    CaptureFailed { output: String, reason: String },
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("pixel unpack failed: {0}")]
    Pixel(#[from] veil_core::PixelError),
    #[error("{0}")]
    Clipboard(String),
    #[error("{0}")]
    Ocr(String),
    #[error("{0}")]
    Upload(String),
    #[error("recording error: {0}")]
    Record(String),
    #[error("command failed: {0}")]
    CommandFailed(String),
    #[error(transparent)]
    Program(#[from] programs::RunError),
}

/// Captured RGBA frame paired with its monitor geometry.
#[derive(Clone, Debug)]
pub struct MonitorCapture {
    pub monitor: MonitorGeometry,
    pub frame: Arc<CaptureFrame>,
}

pub use folders::{cache_folder, folders};
pub use pointer::{pointer, screen_beside};

#[cfg(target_os = "linux")]
use desktop::Desktop;
#[cfg(target_os = "linux")]
pub use wayland::{Cover, OutputCapturer};
#[cfg(target_os = "windows")]
pub use windows::{KeyboardOwner, OutputCapturer};

/// Which screens to capture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Which<'a> {
    All,
    /// The one with the keyboard.
    InUse,
    Named(&'a str),
}

/// Every screen there is, with where it is and which one is in use.
pub fn monitors() -> Vec<MonitorGeometry> {
    #[cfg(target_os = "linux")]
    {
        wayland::monitors(&Desktop::ask(socket::LIMIT).screens())
    }
    #[cfg(target_os = "windows")]
    {
        windows::monitors()
    }
}

/// How long a menu can still be seen after something was chosen from it. Compositors let it fade,
/// and say nothing of when it is gone.
pub fn menu_fade() -> Duration {
    // Hyprland takes this long over it and KWin 600 ms, unless their owner has chosen another time.
    #[cfg(target_os = "linux")]
    if hyprland::socket_path().is_some() || kde::is_kde_session() {
        return Duration::from_millis(800);
    }
    Duration::from_millis(400)
}

/// A compositor gives the keyboard back by itself when a surface of Veil goes.
#[cfg(target_os = "linux")]
pub struct KeyboardOwner;

#[cfg(target_os = "linux")]
impl KeyboardOwner {
    pub fn now() -> Self {
        Self
    }

    pub fn give_it_back(&self) {}
}

/// A picture with the active window in it, and the part of the picture where it can be seen.
pub fn capture_active_window(
    include_cursor: bool,
) -> Result<(MonitorCapture, PhysicalRect), PlatformError> {
    #[cfg(target_os = "linux")]
    let (mut screens, part) = {
        // A compositor that is changing the mode of a screen or reading its configuration is slow
        // to answer, and nothing can be done here without the answer.
        const LIMIT: Duration = Duration::from_secs(2);
        let desktop = Desktop::ask(LIMIT);
        match desktop.active_window(LIMIT) {
            Ok((name, part)) => {
                let (named, told) = (Which::Named(&name), desktop.screens());
                let (screens, _) = wayland::capture_outputs(include_cursor, named, &told, None)?;
                (screens, part)
            }
            // KWin does not say either, but it takes a picture of the window by itself.
            Err(PlatformError::WindowsNotTold) if kde::is_kde_session() => {
                let window = kde::capture_active_window(include_cursor, || wayland::monitors(&[]))?;
                let whole = PhysicalRect::new(0, 0, window.frame.width, window.frame.height);
                (vec![window], whole)
            }
            Err(err) => return Err(err),
        }
    };
    #[cfg(target_os = "windows")]
    let (mut screens, part) = {
        let (name, part) =
            windows::active_window_physical().ok_or(PlatformError::NoActiveWindow)?;
        let monitors = windows::enumerate_win_monitors();
        let named = Which::Named(&name);
        (
            windows::capture_outputs(&monitors, include_cursor, named)?,
            part,
        )
    };
    let screen = screens.pop().ok_or(PlatformError::NoOutputs)?;
    Ok((screen, part))
}

/// Capture the screens `which` asks for, all at once.
pub fn capture_outputs(
    include_cursor: bool,
    which: Which<'_>,
) -> Result<Vec<MonitorCapture>, PlatformError> {
    #[cfg(target_os = "linux")]
    {
        let told = Desktop::ask(socket::LIMIT).screens();
        Ok(wayland::capture_outputs(include_cursor, which, &told, None)?.0)
    }
    #[cfg(target_os = "windows")]
    {
        windows::capture_outputs(&windows::enumerate_win_monitors(), include_cursor, which)
    }
}

/// What to cover the screens with while there is nothing better to put over them.
#[derive(Clone, Copy, Debug)]
pub struct CoverStyle<'a> {
    /// The name its surfaces go by, for the rules that whoever is at the desk has for them.
    pub namespace: &'a str,
    /// How dark it is, from 0 to 1.
    pub opacity: f32,
}

/// Nothing gets there sooner than what comes to stay.
#[cfg(target_os = "windows")]
pub enum Cover {}

#[cfg(target_os = "windows")]
impl Cover {
    pub fn lift(&self, _: i64) {
        match *self {}
    }
}

/// Every screen as it is right now, and the windows on it.
#[derive(Default)]
pub struct Capture {
    pub screens: Vec<MonitorCapture>,
    /// Visible windows, front to back, by the name of the monitor they are on.
    pub windows: HashMap<String, Vec<WindowCandidate>>,
    /// What is over the screens until something better is, where that can be had.
    pub cover: Option<Cover>,
}

/// Read every screen, and the windows on them at the same time when `window_snap` wants them. The
/// screens stay covered with what they looked like, in `style`, for as long as `Capture::cover` is
/// there.
pub fn capture(
    include_cursor: bool,
    window_snap: bool,
    style: CoverStyle<'_>,
) -> Result<Capture, PlatformError> {
    #[cfg(target_os = "linux")]
    {
        let desktop = Desktop::ask(socket::LIMIT);
        read_both(
            || {
                let told = desktop.screens();
                wayland::capture_outputs(include_cursor, Which::All, &told, Some(style))
            },
            window_snap.then_some(|| desktop.windows()),
        )
    }
    #[cfg(target_os = "windows")]
    {
        let _ = style;
        let monitors = windows::enumerate_win_monitors();
        read_both(
            || {
                windows::capture_outputs(&monitors, include_cursor, Which::All)
                    .map(|screens| (screens, None))
            },
            window_snap.then_some(|| windows::visible_windows_for_monitors(&monitors)),
        )
    }
}

/// Read the screens and list the windows at once, so that they show the same moment.
fn read_both(
    screens: impl FnOnce() -> Result<(Vec<MonitorCapture>, Option<Cover>), PlatformError>,
    windows: Option<impl FnOnce() -> HashMap<String, Vec<WindowCandidate>> + Send>,
) -> Result<Capture, PlatformError> {
    std::thread::scope(|scope| {
        let windows = windows.map(|list| scope.spawn(list));
        let (screens, cover) = screens()?;
        let windows = windows
            .and_then(|list| list.join().ok())
            .unwrap_or_default();
        Ok(Capture {
            screens,
            windows,
            cover,
        })
    })
}

/// Start a program and let it go its own way.
pub fn start_detached(command: &mut Command) -> std::io::Result<()> {
    start_detached_then(command, || {})
}

/// The same, with something to be done once it ends. Something has to wait for it in any case, or
/// it stays around as a zombie for as long as this process lives.
pub fn start_detached_then(
    command: &mut Command,
    then: impl FnOnce() + Send + 'static,
) -> std::io::Result<()> {
    use std::process::Stdio;
    hide_console(command);
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    #[cfg(target_os = "windows")]
    windows::keyboard::hand_on_to(child.id());
    let _ = std::thread::Builder::new().spawn(move || {
        let _ = child.wait();
        then();
    });
    Ok(())
}

/// Open an `http://` or `https://` address in the browser.
pub fn open_url(url: &str) -> Result<(), PlatformError> {
    let url = url.trim();
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err(PlatformError::CommandFailed(format!(
            "refusing non-HTTP(S) URL: {url}"
        )));
    }
    open_with_desktop(url)
}

/// Show `path` in the file manager.
pub fn show_in_folder(path: &Path) -> Result<(), PlatformError> {
    #[cfg(target_os = "windows")]
    {
        windows::shell::show_in_folder(path)
            .map_err(|e| PlatformError::CommandFailed(format!("could not open Explorer: {e}")))
    }
    #[cfg(target_os = "linux")]
    {
        // Not every file manager can be asked to point at the file.
        bus::show_file(&file_uri(path))
            .or_else(|_| open_with_desktop(path.parent().unwrap_or(path)))
    }
}

/// Have the desktop tell something, for when Veil can draw nothing. On Windows that is a box, and
/// this waits until it is closed.
pub fn notify(title: &str, text: &str) -> Result<(), PlatformError> {
    #[cfg(target_os = "linux")]
    let told = bus::notify(title, text);
    #[cfg(target_os = "windows")]
    let told = windows::shell::say(title, text);
    told.map_err(|err| PlatformError::CommandFailed(err.to_string()))
}

/// The address of the file at `path`, as programs take it from the clipboard.
pub fn file_uri(path: &Path) -> String {
    let mut uri = String::from(if cfg!(windows) { "file:///" } else { "file://" });
    for &byte in path.as_os_str().as_encoded_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                uri.push(char::from(byte));
            }
            b':' if cfg!(windows) => uri.push(':'),
            b'\\' if cfg!(windows) => uri.push('/'),
            other => uri.push_str(&format!("%{other:02X}")),
        }
    }
    uri
}

/// Open an address or a folder with whatever the desktop uses for it.
fn open_with_desktop(target: impl AsRef<std::ffi::OsStr>) -> Result<(), PlatformError> {
    let target = target.as_ref();
    #[cfg(target_os = "windows")]
    let opened = windows::shell::open(target);
    #[cfg(target_os = "linux")]
    let opened = start_detached(Command::new("xdg-open").arg(target));
    opened.map_err(|e| {
        PlatformError::CommandFailed(format!("could not open {}: {e}", target.display()))
    })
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

    #[cfg(unix)]
    #[test]
    fn the_address_of_a_file_survives_any_name() {
        let uri = file_uri(Path::new("/home/a/My Videos/Demo #1 100% ñ (2).mp4"));
        assert_eq!(
            uri,
            "file:///home/a/My%20Videos/Demo%20%231%20100%25%20%C3%B1%20%282%29.mp4"
        );
    }
}
