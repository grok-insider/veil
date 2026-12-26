//! What everybody does every day.

use std::path::Path;
use std::time::{Duration, Instant};

use super::{Check, settle};
use crate::desk::{CTRL, key, pause};
use crate::rig::{PATIENCE, Rig, Screen, clipboard_png, matches_desktop, same};
use crate::session::Home;
use crate::veil::wait_until;

pub const ALL: &[(&str, Check)] = &[
    ("copy-is-pixel-exact", copy_is_pixel_exact),
    ("copy-on-the-second-screen", copy_on_the_second_screen),
    ("save-is-pixel-exact", save_is_pixel_exact),
    (
        "two-saves-under-one-name-keep-both",
        two_saves_under_one_name,
    ),
    ("escape-closes", escape_closes),
    ("right-click-closes", right_click_closes),
    ("double-press-opens-once", double_press_opens_once),
    ("last-region-repeats", last_region_repeats),
    ("delay-waits", delay_waits),
];

pub fn copy_region(
    rig: &mut Rig,
    screen: &Screen,
    from: (u32, u32),
    to: (u32, u32),
) -> Result<image::RgbaImage, String> {
    rig.freeze()?;
    rig.select(
        screen,
        (f64::from(from.0), f64::from(from.1)),
        (f64::from(to.0), f64::from(to.1)),
    );
    rig.me.tap(key::ENTER);
    let img = clipboard_png(PATIENCE).ok_or("nothing reached the clipboard")?;
    check!(rig.wait_idle(), "still busy after copying");
    check!(
        rig.wait_clear(),
        "the overlay stayed on screen after copying"
    );
    Ok(img)
}

fn copy_is_pixel_exact(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let screen = rig.screen(0);
    let img = copy_region(&mut rig, &screen, (200, 150), (1500, 1000))?;
    check!(
        img.dimensions() == (1300, 850),
        "copied {:?}, selected 1300x850",
        img.dimensions()
    );
    matches_desktop(&img, &screen, 200, 150)
}

fn copy_on_the_second_screen(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let screen = rig.screen(1);
    let img = copy_region(&mut rig, &screen, (333, 777), (1001, 1111))?;
    check!(
        img.dimensions() == (668, 334),
        "copied {:?}, selected 668x334",
        img.dimensions()
    );
    matches_desktop(&img, &screen, 333, 777)
}

/// Select an area and save it with Ctrl+S; the daemon is idle again afterwards.
pub fn save_region(
    rig: &mut Rig,
    screen: &Screen,
    from: (f64, f64),
    to: (f64, f64),
) -> Result<(), String> {
    let before = rig.daemon.saved_files().len();
    rig.freeze()?;
    rig.select(screen, from, to);
    rig.me.chord(CTRL, key::S);
    check!(
        rig.wait_idle(),
        "still busy after saving; log: {}",
        rig.daemon.log_text()
    );
    check!(
        rig.wait_clear(),
        "the overlay stayed on screen after saving"
    );
    check!(
        wait_until(PATIENCE, || rig.daemon.saved_files().len() > before),
        "saving added no file to {:?}; log: {}",
        rig.daemon.saved_files(),
        rig.daemon.log_text()
    );
    Ok(())
}

fn save_is_pixel_exact(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let screen = rig.screen(0);
    save_region(&mut rig, &screen, (640.0, 360.0), (1280.0, 720.0))?;
    let path = rig.daemon.saved_files().remove(0);
    let img = image::open(&path)
        .map_err(|e| format!("{}: {e}", path.display()))?
        .to_rgba8();
    check!(
        img.dimensions() == (640, 360),
        "saved {:?}, selected 640x360",
        img.dimensions()
    );
    matches_desktop(&img, &screen, 640, 360)
}

fn two_saves_under_one_name(binary: &Path, home: &Home) -> Result<(), String> {
    // A template with no time in it asks for the same name every time.
    let mut rig = Rig::new(binary, home, "[general]\nfilename_template = \"shot\"\n");
    let screen = rig.screen(0);
    save_region(&mut rig, &screen, (100.0, 100.0), (400.0, 300.0))?;
    save_region(&mut rig, &screen, (500.0, 500.0), (900.0, 600.0))
        .map_err(|e| format!("second save: {e}"))
}

fn escape_closes(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    rig.freeze()?;
    rig.escape()?;
    let screen = rig.screen(0);
    rig.freeze()?;
    rig.select(&screen, (300.0, 300.0), (900.0, 700.0));
    rig.escape()
}

fn right_click_closes(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    rig.freeze()?;
    rig.me.move_to(900.0, 700.0);
    rig.me.right_click();
    check!(rig.wait_idle(), "still busy after a right click");
    check!(
        rig.wait_clear(),
        "the overlay stayed on screen after a right click"
    );
    Ok(())
}

fn double_press_opens_once(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let first = std::process::Command::new(binary).arg("capture").spawn();
    let second = rig.daemon.cli(&["capture"]);
    let _ = first.map(|mut c| c.wait());
    let _ = second;
    check!(rig.wait_frozen().is_some(), "the overlay never appeared");
    settle();
    rig.escape()
}

fn last_region_repeats(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let screen = rig.screen(1);
    let first = copy_region(&mut rig, &screen, (400, 400), (900, 800))?;
    // Some compositors paint the mouse pointer into the picture, asked for or not.
    let (x, y) = screen.at(1000.0, 900.0);
    rig.me.move_to(x, y);
    settle();
    let out = rig.daemon.cli(&["capture", "--last", "-o", "-"]);
    check!(
        out.status.success(),
        "capture --last: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let again = image::load_from_memory(&out.stdout)
        .map_err(|e| e.to_string())?
        .to_rgba8();
    same(&again, &first).map_err(|why| format!("the region came out different: {why}"))
}

fn delay_waits(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let screen = rig.screen(0);
    let started = Instant::now();
    rig.daemon.cli(&["capture", "--delay", "1"]);
    pause(300);
    check!(!rig.is_frozen(&screen), "froze before the delay passed");
    check!(rig.wait_frozen().is_some(), "the overlay never appeared");
    let took = started.elapsed();
    check!(
        took >= Duration::from_millis(950),
        "froze after {took:?}, asked for 1 s"
    );
    rig.escape()
}
