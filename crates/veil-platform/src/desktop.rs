//! What only the compositor's own socket tells: which screen is in use, which ones are asleep and
//! where the windows are.

use std::collections::HashMap;
use std::io::{self, ErrorKind};
use std::path::PathBuf;
use std::time::Duration;

use veil_core::{MonitorGeometry, PhysicalRect, RectF, WindowCandidate};

use crate::{PlatformError, hyprland, niri, sway};

/// A screen as the compositor tells about it. It knows nothing of its `display_id`.
#[derive(Clone, Debug)]
pub struct Screen {
    pub geometry: MonitorGeometry,
    /// Its picture is off, and capturing it may wait until it is back on.
    pub asleep: bool,
}

/// A window, in the coordinates the screens are laid out in.
#[derive(Clone, Debug)]
pub struct Window {
    pub about: WindowCandidate,
    /// The name of the screen it belongs to.
    pub home: String,
    /// Whether the part of it that is over another screen is seen there.
    pub roams: bool,
}

/// The compositor in charge, with the socket it is asked over and what it said about its screens.
pub enum Desktop {
    Hyprland(PathBuf, Vec<hyprland::Monitor>),
    Sway(PathBuf, Vec<sway::Output>),
    Niri(Vec<Screen>),
    /// The one of that name, which can be asked and has not answered in time.
    Silent(&'static str),
    /// One that cannot be asked.
    Unknown,
}

impl Desktop {
    /// Ask whichever compositor is there, which has `limit` for each answer.
    pub fn ask(limit: Duration) -> Self {
        Self::behind(hyprland::socket_path(), sway::socket_path(), limit)
    }

    /// The one that answers over one of these sockets, or Niri.
    fn behind(hyprland: Option<PathBuf>, sway: Option<PathBuf>, limit: Duration) -> Self {
        // Nobody is behind a socket that refuses: it was left there by one that is gone.
        let is_late = |err: &io::Error| err.kind() == ErrorKind::TimedOut;
        if let Some(path) = hyprland {
            match hyprland::monitors(&path, limit) {
                Ok(Some(monitors)) => return Self::Hyprland(path, monitors),
                Err(err) if is_late(&err) => return Self::Silent("Hyprland"),
                _ => {}
            }
        }
        if let Some(path) = sway {
            match sway::outputs(&path, limit) {
                Ok(Some(outputs)) => return Self::Sway(path, outputs),
                Err(err) if is_late(&err) => return Self::Silent("Sway"),
                _ => {}
            }
        }
        niri::screens().map_or(Self::Unknown, Self::Niri)
    }

    pub fn screens(&self) -> Vec<Screen> {
        match self {
            Self::Hyprland(_, monitors) => monitors.iter().map(hyprland::Monitor::screen).collect(),
            Self::Sway(_, outputs) => outputs.iter().map(sway::Output::screen).collect(),
            Self::Niri(screens) => screens.clone(),
            Self::Silent(_) | Self::Unknown => Vec::new(),
        }
    }

    /// The windows to be seen on every screen by its name, front to back. Empty where the
    /// compositor does not tell, and then the panels found in the picture have to do.
    pub fn windows(&self) -> HashMap<String, Vec<WindowCandidate>> {
        let windows = match self {
            Self::Hyprland(path, monitors) => hyprland::windows(path, monitors),
            Self::Sway(path, outputs) => sway::windows(path, outputs),
            Self::Niri(_) | Self::Silent(_) | Self::Unknown => None,
        };
        by_screen(&windows.unwrap_or_default(), &self.screens())
    }

    /// The part of the window in use that can be seen, on the screen that shows most of it. The
    /// compositor has `limit` to say where it is.
    pub fn active_window(&self, limit: Duration) -> Result<(String, PhysicalRect), PlatformError> {
        let (name, window) = match self {
            Self::Hyprland(path, monitors) => {
                let window = hyprland::active_window(path, monitors, limit);
                ("Hyprland", window)
            }
            Self::Sway(path, _) => ("Sway", sway::active_window(path, limit)),
            Self::Silent(name) => return Err(PlatformError::NoAnswer(name)),
            Self::Niri(_) | Self::Unknown => return Err(PlatformError::WindowsNotTold),
        };
        window
            .map_err(|_| PlatformError::NoAnswer(name))?
            .and_then(|window| most_visible(&window, &self.screens()))
            .ok_or(PlatformError::NoActiveWindow)
    }
}

impl Window {
    /// Where it is on `screen`, or `None` when nothing of it is seen there.
    fn on(&self, screen: &MonitorGeometry) -> Option<RectF> {
        let is_there = self.roams || self.home == screen.name;
        is_there.then(|| seen_on(self.about.rect, screen)).flatten()
    }
}

/// `window` with its place on `screen`, or `None` when it is somewhere else.
fn seen_on(window: RectF, screen: &MonitorGeometry) -> Option<RectF> {
    let (width, height) = screen.logical_size();
    let local = RectF::new(
        window.x - screen.logical.x as f32,
        window.y - screen.logical.y as f32,
        window.w,
        window.h,
    );
    let apart =
        local.right() <= 0.0 || local.bottom() <= 0.0 || local.x >= width || local.y >= height;
    (!apart).then_some(local)
}

fn by_screen(windows: &[Window], screens: &[Screen]) -> HashMap<String, Vec<WindowCandidate>> {
    let on = |screen: &MonitorGeometry| {
        windows
            .iter()
            .filter_map(|window| {
                Some(WindowCandidate {
                    rect: window.on(screen)?,
                    ..window.about.clone()
                })
            })
            .collect()
    };
    screens
        .iter()
        .map(|screen| (screen.geometry.name.clone(), on(&screen.geometry)))
        .collect()
}

/// Where the screen that shows most of `window` shows it, in pixels.
fn most_visible(window: &Window, screens: &[Screen]) -> Option<(String, PhysicalRect)> {
    screens
        .iter()
        .filter_map(|screen| {
            let screen = &screen.geometry;
            let (width, height) = screen.logical_size();
            let shown = window.on(screen)?.clamped(width, height);
            let pixels = screen.logical_to_physical(shown);
            (!pixels.is_empty()).then(|| (shown.w * shown.h, screen.name.clone(), pixels))
        })
        .max_by(|one, other| one.0.total_cmp(&other.0))
        .map(|(_, name, pixels)| (name, pixels))
}

#[cfg(test)]
mod tests {
    use veil_core::{LogicalRect, MonitorTransform};

    use super::*;
    use crate::socket::tests::served_in_turn;

    /// Longer than a compositor takes when it has nothing else to do.
    const LATE: Duration = Duration::from_millis(500);
    const NEVER: Duration = Duration::from_secs(3);
    const MONITORS: &[u8] = br#"[{"id":0,"name":"DP-1","x":0,"y":0,"width":2560,"height":1440,
        "scale":1.0,"transform":0,"focused":true}]"#;
    const WINDOW: &[u8] = br#"{"address":"0x1","at":[10,20],"size":[300,200],"monitor":0}"#;

    fn from_sway(answer: &str) -> Vec<u8> {
        let length = (answer.len() as u32).to_le_bytes();
        [&b"i3-ipc"[..], &length, &[0; 4], answer.as_bytes()].concat()
    }

    #[test]
    fn a_compositor_that_is_busy_is_waited_for() {
        let limit = Duration::from_secs(20);
        let hyprland = served_in_turn(vec![
            (b"j/monitors", LATE, MONITORS.into()),
            (b"j/activewindow", LATE, WINDOW.into()),
        ]);
        let window = Desktop::behind(Some(hyprland), None, limit).active_window(limit);
        let here = ("DP-1".into(), PhysicalRect::new(10, 20, 300, 200));
        assert_eq!(window.unwrap(), here);

        let outputs =
            r#"[{"name":"DP-1","active":true,"rect":{"x":0,"y":0,"width":2560,"height":1440}}]"#;
        let tree = r#"{"type":"root","nodes":[{"type":"output","name":"DP-1","nodes":[
            {"type":"workspace","nodes":[{"type":"con","focused":true,
             "rect":{"x":10,"y":20,"width":300,"height":200}}]}]}]}"#;
        let sway = served_in_turn(vec![
            (b"i3-ipc\0\0\0\0\x03\0\0\0", LATE, from_sway(outputs)),
            (b"i3-ipc\0\0\0\0\x04\0\0\0", LATE, from_sway(tree)),
        ]);
        let window = Desktop::behind(None, Some(sway), limit).active_window(limit);
        assert_eq!(window.unwrap(), here);
    }

    #[test]
    fn one_that_does_not_answer_is_not_said_to_have_no_window() {
        let limit = Duration::from_millis(100);
        let silent = served_in_turn(vec![(b"j/monitors", NEVER, Vec::new())]);
        let window = Desktop::behind(Some(silent), None, limit).active_window(limit);
        assert_eq!(window.unwrap_err().to_string(), "Hyprland does not answer");

        let half = served_in_turn(vec![
            (b"j/monitors", Duration::ZERO, MONITORS.into()),
            (b"j/activewindow", NEVER, Vec::new()),
        ]);
        let patient = Duration::from_secs(20);
        let window = Desktop::behind(Some(half), None, patient).active_window(limit);
        assert_eq!(window.unwrap_err().to_string(), "Hyprland does not answer");

        let gone = std::env::temp_dir().join("veil-nobody-is-here");
        let window = Desktop::behind(Some(gone), None, limit).active_window(limit);
        assert!(matches!(window, Err(PlatformError::WindowsNotTold)));
    }

    fn screen(name: &str, x: i32, pixels: (u32, u32), scale: f64) -> Screen {
        let points = |pixels: u32| (f64::from(pixels) / scale).round() as u32;
        Screen {
            geometry: MonitorGeometry {
                display_id: 0,
                name: name.into(),
                logical: LogicalRect {
                    x,
                    y: 0,
                    width: points(pixels.0),
                    height: points(pixels.1),
                },
                physical_width: pixels.0,
                physical_height: pixels.1,
                scale,
                transform: MonitorTransform::Normal,
                focused: false,
                picture: None,
            },
            asleep: false,
        }
    }

    fn window(id: &str, rect: RectF, home: &str, roams: bool) -> Window {
        Window {
            about: WindowCandidate {
                address: id.into(),
                class: String::new(),
                title: String::new(),
                rect,
            },
            home: home.into(),
            roams,
        }
    }

    /// Where a window that floats is seen best.
    fn most_visible_at(rect: RectF, screens: &[Screen]) -> Option<(String, PhysicalRect)> {
        most_visible(&window("it", rect, "DP-1", true), screens)
    }

    #[test]
    fn only_the_visible_part_of_a_window_is_captured() {
        let one = [screen("DP-1", 0, (2560, 1440), 1.0)];
        let part = most_visible_at(RectF::new(-400.0, -150.0, 900.0, 600.0), &one);
        assert_eq!(
            part,
            Some(("DP-1".into(), PhysicalRect::new(0, 0, 500, 450)))
        );
        assert_eq!(
            most_visible_at(RectF::new(-900.0, 0.0, 900.0, 600.0), &one),
            None
        );
        let nothing = RectF::new(100.0, 100.0, 300.0, 0.0);
        assert_eq!(most_visible_at(nothing, &one), None);
    }

    #[test]
    fn a_window_past_the_edge_of_its_screen_is_not_on_the_next() {
        let two = [
            screen("DP-1", 0, (2560, 1440), 1.0),
            screen("DP-2", 2560, (2560, 1440), 1.0),
        ];
        // A column of a layout that scrolls, most of which is out of sight.
        let column = RectF::new(1580.0, 0.0, 1280.0, 1400.0);
        let part = most_visible(&window("it", column, "DP-2", false), &two);
        assert_eq!(
            part,
            Some(("DP-2".into(), PhysicalRect::new(0, 0, 300, 1400)))
        );
        let part = most_visible(&window("it", column, "DP-2", true), &two);
        assert_eq!(part.unwrap().0, "DP-1");
    }

    #[test]
    fn a_window_over_two_screens_is_on_the_one_that_shows_more_of_it() {
        let two = [
            screen("DP-1", 0, (2560, 1440), 1.0),
            screen("DP-2", 2560, (2560, 1440), 2.0),
        ];
        let part = most_visible_at(RectF::new(2460.0, 100.0, 500.0, 300.0), &two);
        assert_eq!(
            part,
            Some(("DP-2".into(), PhysicalRect::new(0, 200, 800, 600)))
        );
        let part = most_visible_at(RectF::new(2160.0, 100.0, 500.0, 300.0), &two);
        assert_eq!(
            part,
            Some(("DP-1".into(), PhysicalRect::new(2160, 100, 400, 300)))
        );
    }

    #[test]
    fn scales_below_one_are_as_good_as_any() {
        let large = [screen("HDMI-A-1", 0, (2560, 1440), 0.75)];
        let part = most_visible_at(RectF::new(0.0, 1280.0, 3413.0, 640.0), &large);
        assert_eq!(
            part,
            Some(("HDMI-A-1".into(), PhysicalRect::new(0, 960, 2560, 480)))
        );
    }

    #[test]
    fn a_window_is_offered_wherever_it_is_seen() {
        let over_both = RectF::new(2460.0, 100.0, 500.0, 300.0);
        let elsewhere = RectF::new(9000.0, 0.0, 10.0, 10.0);
        let windows = [
            window("floating", over_both, "DP-1", true),
            window("tiled", over_both, "DP-1", false),
            window("elsewhere", elsewhere, "DP-1", true),
        ];
        let two = [
            screen("DP-1", 0, (2560, 1440), 1.0),
            screen("DP-2", 2560, (2560, 1440), 1.0),
        ];
        let seen = by_screen(&windows, &two);
        let names = |screen: &str| {
            seen[screen]
                .iter()
                .map(|w| w.address.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(names("DP-1"), ["floating", "tiled"]);
        assert_eq!(names("DP-2"), ["floating"]);
        assert_eq!(
            seen["DP-2"][0].rect,
            RectF::new(-100.0, 100.0, 500.0, 300.0)
        );
    }
}
