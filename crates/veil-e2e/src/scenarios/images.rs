//! Images from outside.

use std::path::Path;
use std::process::Command;

use super::{Check, settle};
use crate::desk::key;
use crate::rig::{PATIENCE, Rig, clipboard_png};
use crate::session::{Home, swaymsg};
use crate::veil::{complaint, wait_until};

pub const ALL: &[(&str, Check)] = &[
    ("tall-image-pinned", tall_image_pinned),
    ("tall-image-edited", tall_image_edited),
    ("pin-survives-its-screen", pin_survives_its_screen),
    ("image-from-a-pipe", image_from_a_pipe),
    ("pin-on-a-small-screen", pin_on_a_small_screen),
];

/// Nothing else on the desktop is of this colour.
pub const PAINT: [u8; 3] = [230, 20, 160];

pub fn painted(rig: &Rig, name: &str, width: u32, height: u32) -> Result<String, String> {
    let path = rig.file(name);
    let [r, g, b] = PAINT;
    image::RgbImage::from_pixel(width, height, image::Rgb([r, g, b]))
        .save(&path)
        .map_err(|e| e.to_string())?;
    Ok(path.to_string_lossy().into_owned())
}

fn tall_image_pinned(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let file = painted(&rig, "tall.png", 600, 9000)?;
    let out = rig.daemon.cli(&["pin", &file]);
    check!(out.status.success(), "pin: {}", complaint(&out));
    let list = rig.screens.clone();
    let mut seen = 0;
    wait_until(PATIENCE, || {
        seen = list.iter().map(|screen| rig.count(screen, PAINT)).sum();
        seen > 0
    });
    // 60 × 900 points, less its rounded corners and the bar over it.
    check!(
        (40_000..=54_000).contains(&seen),
        "{seen} points of the pin are seen"
    );
    let out = rig.daemon.cli(&["pin", "--close-all"]);
    check!(out.status.success(), "pin --close-all: {}", complaint(&out));
    check!(
        wait_until(PATIENCE, || list
            .iter()
            .all(|screen| rig.count(screen, PAINT) == 0)),
        "the pin stayed on screen"
    );
    Ok(())
}

fn tall_image_edited(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let file = painted(&rig, "tall.png", 600, 7200)?;
    let out = rig.daemon.cli(&["edit", &file]);
    check!(out.status.success(), "edit: {}", complaint(&out));
    let list = rig.screens.clone();
    check!(
        wait_until(PATIENCE, || list
            .iter()
            .any(|screen| rig.count(screen, PAINT) > 100_000)),
        "the image is not seen whole; log: {}",
        rig.daemon.log_text()
    );
    rig.me.tap(key::ENTER);
    let img = clipboard_png(PATIENCE).ok_or("nothing reached the clipboard")?;
    check!(
        img.dimensions() == (600, 7200),
        "it is {:?}, the image is 600x7200",
        img.dimensions()
    );
    check!(
        img.pixels().all(|pixel| pixel.0[..3] == PAINT),
        "it is not the same image"
    );
    Ok(())
}

fn pin_survives_its_screen(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    swaymsg("focus output HEADLESS-2");
    let second = rig.screen(1);
    let (x, y) = second.at(2000.0, 1200.0);
    rig.me.move_to(x, y);
    let file = painted(&rig, "card.png", 300, 200)?;
    let out = rig.daemon.cli(&["pin", &file]);
    check!(out.status.success(), "pin: {}", complaint(&out));
    check!(
        wait_until(PATIENCE, || rig.count(&second, PAINT) > 40_000),
        "the pin is not on the screen in use"
    );
    swaymsg("output HEADLESS-2 disable");
    settle();
    rig.look_around();
    let left = rig.screen(0);
    check!(
        wait_until(PATIENCE, || rig.count(&left, PAINT) > 40_000),
        "the pin was lost with its screen"
    );
    let pins = rig.daemon.report().map(|report| report.pins);
    check!(pins == Some(1), "it says there are {pins:?} pins");
    Ok(())
}

/// The daemon shows it like one from a file, and the command does not stay for that.
fn image_from_a_pipe(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let file = painted(&rig, "card.png", 400, 300)?;
    let image = std::fs::read(file).map_err(|e| e.to_string())?;
    let pipe = rig.file("pipe");
    let made = Command::new("mkfifo").arg(&pipe).status();
    check!(made.is_ok_and(|how| how.success()), "mkfifo failed");
    // Whoever writes to it waits until somebody reads.
    let writer = pipe.clone();
    std::thread::spawn(move || std::fs::write(writer, image));
    let out = rig.daemon.cli(&["pin", &pipe.to_string_lossy()]);
    check!(out.status.success(), "pin: {}", complaint(&out));
    let list = rig.screens.clone();
    check!(
        wait_until(PATIENCE, || list
            .iter()
            .any(|screen| rig.count(screen, PAINT) > 100_000)),
        "the pin was never seen; log: {}",
        rig.daemon.log_text()
    );
    let pins = rig.daemon.report().map(|report| report.pins);
    check!(pins == Some(1), "the daemon has {pins:?} pins");
    let out = rig.daemon.cli(&["pin", "--close-all"]);
    check!(out.status.success(), "pin --close-all: {}", complaint(&out));
    check!(rig.wait_clear(), "the pin stayed on screen");
    Ok(())
}

/// A large image is seen whole on a screen that has less room than pins may take.
fn pin_on_a_small_screen(binary: &Path, home: &Home) -> Result<(), String> {
    swaymsg("output HEADLESS-2 disable");
    swaymsg("output HEADLESS-1 scale 4");
    settle();
    let mut rig = Rig::new(binary, home, "");
    let screen = rig.screen(0);
    let file = painted(&rig, "large.png", 2560, 2000)?;
    let out = rig.daemon.cli(&["pin", &file]);
    check!(out.status.success(), "pin: {}", complaint(&out));
    let mut seen = 0;
    wait_until(PATIENCE, || {
        seen = rig.count(&screen, PAINT);
        seen > 0
    });
    settle();
    seen = seen.max(rig.count(&screen, PAINT));
    // 461 × 360 points of 16 pixels, less the corners and the bar. The screen has 640 × 360.
    check!(
        (2_200_000..=2_660_000).contains(&seen),
        "{seen} pixels of the pin are seen"
    );
    Ok(())
}
