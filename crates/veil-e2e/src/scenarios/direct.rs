//! Captures that need nobody to choose, and windows.

use std::path::Path;

use super::everyday::copy_region;
use super::{Check, settle};
use crate::desk::{self, key, pause};
use crate::rig::{PATIENCE, Rig, clipboard_png, matches_desktop};
use crate::session::{Home, is_sway, order, swaymsg};
use crate::veil::{Cli, complaint};

pub const ALL: &[(&str, Check)] = &[
    ("screen-in-use", screen_in_use),
    (
        "last-region-on-a-changed-screen",
        last_region_on_a_changed_screen,
    ),
    ("active-window", active_window),
    ("click-takes-the-window", click_takes_the_window),
    ("window-put-away", window_put_away),
    ("keys-follow-the-selection", keys_follow_the_selection),
];

pub fn picture(bytes: &[u8]) -> Result<image::RgbaImage, String> {
    Ok(image::load_from_memory(bytes)
        .map_err(|e| format!("{e} ({} bytes)", bytes.len()))?
        .to_rgba8())
}

fn screen_in_use(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    // The second command does not know which compositor it is on.
    let anywhere = Cli::new(binary, home)
        .without("SWAYSOCK")
        .without("XDG_CURRENT_DESKTOP");
    for (i, name) in ["HEADLESS-2", "HEADLESS-1"].into_iter().enumerate() {
        swaymsg(&format!("focus output {name}"));
        let screen = rig.screen(1 - i);
        let (x, y) = screen.at(1300.0, 700.0);
        rig.me.move_to(x, y);
        pause(100);
        let asked = rig.daemon.cli(&["capture", "--screen", "-o", "-"]);
        for (shot, how) in [
            (asked, "with sway"),
            (
                anywhere.run(&["capture", "--screen", "-o", "-"]),
                "by itself",
            ),
        ] {
            check!(shot.status.success(), "{how}: {}", complaint(&shot));
            let img = picture(&shot.stdout)?;
            matches_desktop(&img, &screen, 0, 0).map_err(|e| format!("{name}, {how}: {e}"))?;
        }
    }
    Ok(())
}

fn last_region_on_a_changed_screen(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let screen = rig.screen(1);
    copy_region(&mut rig, &screen, (1800, 500), (2500, 900))?;
    let repeat = |rig: &Rig| rig.daemon.cli(&["capture", "--last", "-o", "-"]);
    swaymsg("output HEADLESS-2 transform 90");
    settle();
    let out = repeat(&rig);
    check!(
        !out.status.success(),
        "repeated a region that is not on the turned screen"
    );
    check!(
        complaint(&out).contains("1440 × 2560 now, and was 2560 × 1440"),
        "it said: {}",
        complaint(&out)
    );
    swaymsg("output HEADLESS-2 disable");
    settle();
    let out = repeat(&rig);
    check!(
        !out.status.success(),
        "repeated a region of a screen that is not there"
    );
    check!(
        complaint(&out).contains("HEADLESS-2"),
        "it said: {}",
        complaint(&out)
    );
    Ok(())
}

/// Open the window of a program called `name` at `(x, y)` of the first screen, `(w, h)` large.
fn open(rig: &Rig, name: &str, (x, y): (u32, u32), (w, h): (u32, u32)) -> desk::Window {
    let screen = rig.screen(0).name;
    // Hyprland is told of windows to come, and sway of those that are there.
    order(
        &format!("focus output {screen}"),
        &format!(
            "hl.window_rule({{ match = {{ class = \"^{name}$\" }}, monitor = \"{screen}\", \
             float = true, size = {{ {w}, {h} }}, move = {{ {x}, {y} }} }})"
        ),
    );
    let window = desk::Window::open(name, (w, h));
    if is_sway() {
        swaymsg(&format!(
            "[app_id={name:?}] floating enable, resize set {w} {h}, move absolute position {x} {y}, \
             focus"
        ));
    }
    settle();
    window
}

/// Open a window of 800x600 with its corner at (300, 200) of the first screen.
fn open_window(rig: &Rig) -> desk::Window {
    open(rig, "veil-e2e-window", (300, 200), (800, 600))
}

/// Whether `img` is all of the window and nothing else.
fn is_the_window(img: &image::RgbaImage) -> Result<(), String> {
    check!(
        img.dimensions() == (800, 600),
        "it is {:?}, the window is 800x600",
        img.dimensions()
    );
    for (x, y, seen) in img.enumerate_pixels() {
        let want = desk::window_pixel(x, y);
        check!(
            seen.0[..3] == want,
            "pixel ({x}, {y}) is {:?}, the window has {want:?}",
            &seen.0[..3]
        );
    }
    Ok(())
}

/// A window put away in a scratchpad is still where it was as far as the compositor tells, but
/// there is nothing of it to see or to choose.
fn window_put_away(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let away = open(&rig, "veil-e2e-away", (250, 150), (1000, 700));
    order(
        "[app_id=\"veil-e2e-away\"] move scratchpad",
        "hl.dispatch(hl.dsp.window.move({ window = \"class:veil-e2e-away\", \
         workspace = \"special:away\", follow = false }))",
    );
    settle();
    let window = open_window(&rig);
    let img = click_and_copy(&mut rig)?;
    drop(window);
    drop(away);
    is_the_window(&img)
}

/// Whoever selects on another screen can press Enter at once. The keyboard is on its way there
/// then, and the window that had it before the capture must not get it back in between.
fn keys_follow_the_selection(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let window = open_window(&rig);
    rig.me.tap(key::S);
    check!(
        window.typed() == [key::S],
        "the window does not hear the keyboard: {:?}",
        window.typed()
    );
    for (turn, slot) in [1, 0, 1, 1, 0, 1].into_iter().enumerate() {
        let screen = rig.screen(slot);
        rig.freeze()?;
        rig.me
            .drag(screen.at(1300.0, 900.0), screen.at(1500.0, 1000.0));
        rig.me.tap(key::ENTER);
        check!(
            window.typed().len() == 1,
            "capture {turn}: what was typed went to the window underneath"
        );
        check!(
            rig.wait_idle(),
            "capture {turn}: Enter never got to the screen with the selection"
        );
        check!(
            rig.wait_clear(),
            "capture {turn}: the screens stayed frozen"
        );
    }
    let img = clipboard_png(PATIENCE).ok_or("nothing reached the clipboard")?;
    check!(
        img.dimensions() == (200, 100),
        "copied {:?}, selected 200x100",
        img.dimensions()
    );
    Ok(())
}

fn active_window(binary: &Path, home: &Home) -> Result<(), String> {
    let rig = Rig::new(binary, home, "");
    let window = open_window(&rig);
    let out = rig.daemon.cli(&["capture", "--window", "-o", "-"]);
    drop(window);
    check!(
        out.status.success(),
        "capture --window: {}",
        complaint(&out)
    );
    is_the_window(&picture(&out.stdout)?)
}

fn click_takes_the_window(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let window = open_window(&rig);
    let img = click_and_copy(&mut rig)?;
    drop(window);
    is_the_window(&img)
}

/// Freeze the screens and copy what a click takes where the window is.
fn click_and_copy(rig: &mut Rig) -> Result<image::RgbaImage, String> {
    rig.freeze()?;
    let (x, y) = rig.screen(0).at(700.0, 500.0);
    rig.me.move_to(x, y);
    pause(150);
    rig.me.click();
    pause(150);
    rig.me.tap(key::ENTER);
    clipboard_png(PATIENCE).ok_or_else(|| "nothing reached the clipboard".into())
}
