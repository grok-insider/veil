//! Daemon, person and screens put together, with the questions the scenarios ask of them.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::desk::{self, Person, desktop_pixel, key, pause};
use crate::session::{Home, hyprctl_json, is_hyprland, is_sway, swaymsg_json, wlr_outputs};
use crate::veil::{Cli, Daemon, wait_until};

/// Longest a person would wait for anything to happen before pressing the key again.
pub const PATIENCE: Duration = Duration::from_secs(4);

/// How long after being asked for a capture was there.
#[derive(Clone, Copy, Debug)]
pub struct Press {
    /// Until every screen looked frozen.
    pub frozen: Duration,
    /// Until they could be used.
    pub ready: Duration,
}

/// How strongly the default veil darkens the frozen screen (`appearance.veil_opacity`).
const VEIL: f32 = 0.48;

#[derive(Clone, Debug)]
pub struct Screen {
    pub index: usize,
    pub name: String,
    /// Position and size in logical pixels.
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl Screen {
    /// Global logical position of output-local `(x, y)`.
    pub fn at(&self, x: f64, y: f64) -> (f64, f64) {
        (f64::from(self.x) + x, f64::from(self.y) + y)
    }
}

/// Active outputs, in the order they were created.
pub fn screens() -> Vec<Screen> {
    let sway = is_sway();
    let hyprland = is_hyprland();
    let json = if sway {
        swaymsg_json("get_outputs")
    } else if hyprland {
        hyprctl_json("monitors")
    } else {
        wlr_outputs()
    };
    let mut list: Vec<Screen> = json
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|o| {
            let name = o["name"].as_str()?.to_string();
            let (rect, mode, scale, turned) = if sway {
                if o["active"] != true || o["power"] == false {
                    return None;
                }
                (&o["rect"], &o["rect"], 1.0, false)
            } else if hyprland {
                if o["disabled"] == true || o["dpmsStatus"] == false {
                    return None;
                }
                let turned = o["transform"].as_u64().unwrap_or_default() % 2 == 1;
                (o, o, o["scale"].as_f64()?, turned)
            } else {
                if o["enabled"] != true {
                    return None;
                }
                let mode = o["modes"]
                    .as_array()?
                    .iter()
                    .find(|mode| mode["current"] == true)?;
                let transform = o["transform"].as_str()?;
                let turned = transform.ends_with("90") || transform.ends_with("270");
                (&o["position"], mode, o["scale"].as_f64()?, turned)
            };
            let side = |name: &str| Some((mode[name].as_f64()? / scale).round() as u32);
            Some(Screen {
                index: name
                    .rsplit('-')
                    .next()?
                    .parse::<usize>()
                    .ok()?
                    .checked_sub(1)?,
                name,
                x: rect["x"].as_i64()? as i32,
                y: rect["y"].as_i64()? as i32,
                w: side(if turned { "height" } else { "width" })?,
                h: side(if turned { "width" } else { "height" })?,
            })
        })
        .collect();
    list.sort_by_key(|s| s.index);
    list
}

pub struct Rig {
    pub daemon: Daemon,
    pub me: Person,
    pub screens: Vec<Screen>,
    home: Home,
}

impl Rig {
    pub fn new(binary: &Path, home: &Home, config: &str) -> Self {
        Self::of(home, Daemon::start(Cli::new(binary, home), config))
    }

    /// Without a daemon: the commands do the work themselves.
    pub fn alone(binary: &Path, home: &Home) -> Self {
        Self::of(home, Daemon::none(Cli::new(binary, home), ""))
    }

    pub fn of(home: &Home, daemon: Daemon) -> Self {
        let screens = screens();
        let me = Person::sit_down(extent(&screens));
        let mut rig = Self {
            daemon,
            me,
            screens,
            home: home.clone(),
        };
        assert!(rig.wait_clear(), "the wallpaper never got to every screen");
        rig
    }

    /// The screens there are now, and a mouse that reaches all of them.
    pub fn look_around(&mut self) {
        self.screens = screens();
        self.me = Person::sit_down(extent(&self.screens));
    }

    /// Where a file of this scenario goes.
    pub fn file(&self, name: &str) -> PathBuf {
        self.home.join(name)
    }

    /// How many points of `screen` are of a colour nothing on the desktop has.
    pub fn count(&mut self, screen: &Screen, color: [u8; 3]) -> usize {
        let photo = self.me.photo(&screen.name, None);
        photo.map_or(0, |photo| {
            photo
                .pixels()
                .filter(|pixel| near([pixel[0], pixel[1], pixel[2]], color, 3))
                .count()
        })
    }

    pub fn screen(&self, i: usize) -> Screen {
        self.screens[i].clone()
    }

    /// Colour of the live desktop at a corner no control or hint covers.
    fn resting(&self, screen: &Screen) -> ((i32, i32), [u8; 3]) {
        let (x, y) = (screen.w - 12, screen.h / 3);
        (
            (x as i32, y as i32),
            desktop_pixel(screen.index, x, y, screen.w, screen.h),
        )
    }

    /// Whether the frozen, darkened capture covers `screen` right now.
    pub fn is_frozen(&mut self, screen: &Screen) -> bool {
        let ((x, y), live) = self.resting(screen);
        self.me
            .look_at(&screen.name, x, y)
            .is_some_and(|seen| near(seen, dimmed(live), 6))
    }

    /// Whether `screen` shows the plain desktop again.
    pub fn is_clear(&mut self, screen: &Screen) -> bool {
        let ((x, y), live) = self.resting(screen);
        self.me
            .look_at(&screen.name, x, y)
            .is_some_and(|seen| near(seen, live, 3))
    }

    /// Whether there is anything of Veil on `screen` that does not cover it, such as a notice.
    pub fn has_notice(&mut self, screen: &Screen) -> bool {
        let photo = self.me.photo(&screen.name, None);
        photo.is_some_and(|photo| matches_desktop(&photo, screen, 0, 0).is_err())
    }

    /// Whether the notice in the corner of `screen` says that something went wrong. Nothing else
    /// there is red.
    pub fn tells_a_mistake(&mut self, screen: &Screen) -> bool {
        const CORNER: (i32, i32) = (400, 200);
        let at = (screen.w as i32 - CORNER.0, screen.h as i32 - CORNER.1);
        let corner = (at.0, at.1, CORNER.0, CORNER.1);
        let photo = self.me.photo(&screen.name, Some(corner));
        photo.is_some_and(|photo| {
            let is_red = |[r, g, b, _]: [u8; 4]| r > g.max(b).saturating_add(60);
            photo.pixels().any(|pixel| is_red(pixel.0))
        })
    }

    /// Whether there is nothing but desktop where the bar goes, at the top of `screen`.
    pub fn is_top_clear(&mut self, screen: &Screen) -> bool {
        let (x, y) = (screen.w / 2 - 160, 34);
        let live = desktop_pixel(screen.index, x, y, screen.w, screen.h);
        self.me
            .look_at(&screen.name, x as i32, y as i32)
            .is_some_and(|seen| near(seen, live, 3))
    }

    /// Wait until every active screen is frozen and can be used. `None` when that never happens.
    pub fn wait_frozen(&mut self) -> Option<Press> {
        let started = Instant::now();
        let list = self.screens.clone();
        if !wait_until(PATIENCE, || list.iter().all(|s| self.is_frozen(s))) {
            return None;
        }
        let frozen = started.elapsed();
        let is_ready = || {
            let report = self.daemon.report();
            report.is_some_and(|report| report.choosing)
        };
        wait_until(PATIENCE, is_ready).then(|| Press {
            frozen,
            ready: started.elapsed(),
        })
    }

    /// Wait until `screen`, where the pointer is, can be used. The daemon does not know when it is
    /// another process that froze it, but it shows: what is under the pointer is marked, which
    /// is all of the screen where there are no windows.
    pub fn wait_marked(&mut self, screen: &Screen) -> bool {
        wait_until(PATIENCE, || {
            let top = self
                .me
                .photo(&screen.name, Some((0, 0, screen.w as i32, 1)));
            top.is_some_and(|top| {
                top.enumerate_pixels().any(|(x, _, seen)| {
                    let live = desktop_pixel(screen.index, x, 0, screen.w, screen.h);
                    !near([seen[0], seen[1], seen[2]], dimmed(live), 6)
                        && !near([seen[0], seen[1], seen[2]], live, 6)
                })
            })
        })
    }

    pub fn wait_clear(&mut self) -> bool {
        let list = self.screens.clone();
        wait_until(PATIENCE, || list.iter().all(|s| self.is_clear(s)))
    }

    pub fn wait_idle(&self) -> bool {
        wait_until(PATIENCE, || self.daemon.status() == Some(false))
    }

    /// Press the capture shortcut and wait for the frozen screen.
    pub fn freeze(&mut self) -> Result<Press, String> {
        let started = Instant::now();
        let out = self.daemon.cli(&["capture"]);
        let asked = started.elapsed();
        if !out.status.success() {
            return Err(format!(
                "veil capture failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        let press = self.wait_frozen().ok_or_else(|| {
            format!(
                "the overlay never appeared; daemon log: {}",
                self.daemon.log_text()
            )
        })?;
        Ok(Press {
            frozen: asked + press.frozen,
            ready: asked + press.ready,
        })
    }

    /// Leave the overlay with Escape, as many times as it takes a person to get out (2 at most).
    pub fn escape(&mut self) -> Result<(), String> {
        for _ in 0..2 {
            self.me.tap(key::ESC);
            pause(120);
            if self.daemon.status() == Some(false) {
                break;
            }
        }
        if !self.wait_idle() {
            return Err("still busy after Escape".into());
        }
        if !self.wait_clear() {
            return Err("the overlay stayed on screen after Escape".into());
        }
        Ok(())
    }

    /// Drag a rectangle given in output-local logical pixels.
    pub fn select(&mut self, screen: &Screen, from: (f64, f64), to: (f64, f64)) {
        self.me
            .drag(screen.at(from.0, from.1), screen.at(to.0, to.1));
        pause(120);
    }
}

/// What every screen looked like when the last scenario was over.
static LAST_LOOK: Mutex<Vec<(PathBuf, image::RgbaImage)>> = Mutex::new(Vec::new());

impl Drop for Rig {
    /// Look at every screen while whatever went wrong is still on them.
    fn drop(&mut self) {
        let mut look = Vec::new();
        for screen in self.screens.clone() {
            if let Some(img) = self.me.photo(&screen.name, None) {
                look.push((self.home.join(&format!("{}.png", screen.name)), img));
            }
        }
        *LAST_LOOK.lock().unwrap_or_else(PoisonError::into_inner) = look;
    }
}

/// Leave what the screens looked like next to the daemon's log, for whoever reads a failure, or
/// forget it: writing such pictures takes longer than most scenarios.
pub fn last_look(is_wanted: bool) {
    let look = std::mem::take(&mut *LAST_LOOK.lock().unwrap_or_else(PoisonError::into_inner));
    for (file, img) in look.into_iter().filter(|_| is_wanted) {
        let _ = img.save(file);
    }
}

pub fn extent(screens: &[Screen]) -> (u32, u32) {
    let w = screens.iter().map(|s| s.x + s.w as i32).max().unwrap_or(1);
    let h = screens.iter().map(|s| s.y + s.h as i32).max().unwrap_or(1);
    (w.max(1) as u32, h.max(1) as u32)
}

pub fn dimmed(rgb: [u8; 3]) -> [u8; 3] {
    rgb.map(|c| (f32::from(c) * (1.0 - VEIL)).round() as u8)
}

pub fn near(a: [u8; 3], b: [u8; 3], slack: u8) -> bool {
    a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= slack)
}

/// The PNG on the nested clipboard, once there is one.
pub fn clipboard_png(limit: Duration) -> Option<image::RgbaImage> {
    let mut found = None;
    wait_until(limit, || {
        let out = Command::new("wl-paste")
            .args(["-n", "-t", "image/png"])
            .output()
            .ok();
        found = out
            .filter(|o| o.status.success())
            .and_then(|o| {
                image::load_from_memory_with_format(&o.stdout, image::ImageFormat::Png).ok()
            })
            .map(|i| i.to_rgba8());
        found.is_some()
    });
    found
}

/// The text on the nested clipboard, once there is some.
pub fn clipboard_text(limit: Duration) -> Option<String> {
    let mut found = None;
    wait_until(limit, || {
        let pasted = Command::new("wl-paste").args(["-n", "-t", "text"]).output();
        found = pasted
            .ok()
            .filter(|out| out.status.success() && !out.stdout.is_empty())
            .and_then(|out| String::from_utf8(out.stdout).ok());
        found.is_some()
    });
    found
}

pub fn clear_clipboard() {
    let _ = Command::new("wl-copy").arg("--clear").status();
}

/// Nothing when both pictures are the same, and otherwise where they are not.
pub fn same(seen: &image::RgbaImage, want: &image::RgbaImage) -> Result<(), String> {
    alike(seen, want, 0)
}

/// The same for pictures that may be `slack` apart, as when a compositor and a graphics card each
/// round in their own way.
pub fn alike(seen: &image::RgbaImage, want: &image::RgbaImage, slack: u8) -> Result<(), String> {
    if seen.dimensions() != want.dimensions() {
        return Err(format!(
            "one is {:?} and the other {:?}",
            seen.dimensions(),
            want.dimensions()
        ));
    }
    let mut other = seen.enumerate_pixels().filter(|(x, y, pixel)| {
        let want = want.get_pixel(*x, *y);
        pixel
            .0
            .iter()
            .zip(want.0)
            .any(|(a, b)| a.abs_diff(b) > slack)
    });
    let Some((x, y, pixel)) = other.next() else {
        return Ok(());
    };
    let (mut count, mut left, mut right, mut bottom) = (1, x, x, y);
    for (x, y, _) in other {
        (count, left, right, bottom) = (count + 1, left.min(x), right.max(x), y);
    }
    Err(format!(
        "{count} pixels are not the same, all within ({left}, {y}) and ({right}, {bottom}); the \
         first is {pixel:?} and was {:?}",
        want.get_pixel(x, y)
    ))
}

/// Compare a picture with the desktop area starting at physical `(x, y)` of `screen`.
pub fn matches_desktop(
    img: &image::RgbaImage,
    screen: &Screen,
    x: u32,
    y: u32,
) -> Result<(), String> {
    for (px, py, seen) in img.enumerate_pixels() {
        let want = desktop_pixel(screen.index, x + px, y + py, screen.w, screen.h);
        // The corner square animates, so its colour is not known.
        if x + px < desk::TICKER && y + py < desk::TICKER {
            continue;
        }
        if seen.0[..3] != want {
            return Err(format!(
                "pixel ({px}, {py}) is {:?}, the desktop had {want:?}",
                &seen.0[..3]
            ));
        }
    }
    Ok(())
}
