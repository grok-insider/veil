//! What is drawn on a capture: on the screen while someone works on it, and in the file.

use std::path::Path;

use super::{Check, settle};
use crate::desk::{CTRL, key, pause};
use crate::rig::{PATIENCE, Rig, Screen, near};
use crate::session::{Home, swaymsg};
use crate::veil::wait_until;

pub const ALL: &[(&str, Check)] = &[
    (
        "what-is-seen-is-what-is-saved",
        what_is_seen_is_what_is_saved,
    ),
    (
        "what-is-seen-is-saved-when-scaled",
        what_is_seen_is_saved_when_scaled,
    ),
];

const FROM: (f64, f64) = (300.0, 200.0);
const TO: (f64, f64) = (1100.0, 800.0);

/// One layer of every kind in the region, most of them over others.
fn draw_everything(rig: &mut Rig, screen: &Screen) {
    // The digits follow each other on the keyboard, as the tools do.
    let tools = [
        ((350.0, 250.0), (520.0, 330.0)),
        ((560.0, 240.0), (760.0, 340.0)),
        ((350.0, 380.0), (520.0, 460.0)),
        ((380.0, 300.0), (700.0, 300.0)),
        ((600.0, 400.0), (800.0, 520.0)),
        ((400.0, 600.0), (400.0, 600.0)),
        ((900.0, 300.0), (900.0, 300.0)),
        ((850.0, 500.0), (1050.0, 700.0)),
        ((650.0, 620.0), (720.0, 680.0)),
    ];
    for (key, (from, to)) in (key::ONE..).zip(tools) {
        rig.me.tap(key);
        if from != to {
            rig.select(screen, from, to);
            continue;
        }
        let (x, y) = screen.at(from.0, from.1);
        rig.me.move_to(x, y);
        pause(30);
        rig.me.click();
        pause(120);
        if from == (400.0, 600.0) {
            for letter in [key::T, key::R, key::S, key::SPACE, key::Y] {
                rig.me.tap(letter);
            }
            rig.me.tap(key::ENTER);
        }
    }
}

/// Every pixel of the region, but for the outline on its edge.
fn compare(binary: &Path, home: &Home, scale: f64) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let screen = rig.screen(0);
    rig.freeze()?;
    rig.select(&screen, FROM, TO);
    draw_everything(&mut rig, &screen);
    // With another tool nothing is selected, and the pointer is not in the way over there.
    rig.me.tap(key::ONE);
    let (x, y) = screen.at(60.0, f64::from(screen.h) - 60.0);
    rig.me.glide_to(x, y, 4);
    settle();
    settle();
    let photo = rig.me.photo(&screen.name, None).ok_or("no photo")?;
    rig.me.chord(CTRL, key::S);
    check!(
        wait_until(PATIENCE, || rig.daemon.saved_files().len() == 1),
        "nothing was saved: {}",
        rig.daemon.log_text()
    );
    let saved = image::open(&rig.daemon.saved_files()[0]).map_err(|err| err.to_string())?;
    let saved = saved.to_rgba8();
    let pixels = |points: f64| (points * scale).round() as u32;
    let size = (pixels(TO.0 - FROM.0), pixels(TO.1 - FROM.1));
    check!(
        saved.dimensions() == size,
        "saved {:?}, selected {size:?}",
        saved.dimensions()
    );
    let (left, top) = (pixels(FROM.0), pixels(FROM.1));
    let edge = pixels(12.0);
    let mut others = 0_u32;
    let mut first = None;
    for (x, y, is) in saved.enumerate_pixels() {
        if x < edge || y < edge || x + edge >= size.0 || y + edge >= size.1 {
            continue;
        }
        let was = photo.get_pixel(left + x, top + y);
        let [is, was] = [is, was].map(|pixel| [pixel[0], pixel[1], pixel[2]]);
        if !near(is, was, 1) {
            others += 1;
            first.get_or_insert((x, y, was, is));
        }
    }
    if let Some((x, y, was, is)) = first {
        let _ = photo.save(home.join("seen.png"));
        return Err(format!(
            "{others} pixels are not as they were seen, first ({x}, {y}): {was:?} is {is:?}"
        ));
    }
    Ok(())
}

fn what_is_seen_is_what_is_saved(binary: &Path, home: &Home) -> Result<(), String> {
    compare(binary, home, 1.0)
}

fn what_is_seen_is_saved_when_scaled(binary: &Path, home: &Home) -> Result<(), String> {
    swaymsg("output HEADLESS-1 scale 1.5");
    swaymsg("output HEADLESS-2 position 1707 0");
    settle();
    compare(binary, home, 1.5)
}
