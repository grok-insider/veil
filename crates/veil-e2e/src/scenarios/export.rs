//! What goes into a file.

use std::path::Path;

use super::{Check, settle};
use crate::desk::{CTRL, Window, key, pause};
use crate::rig::{PATIENCE, Rig};
use crate::session::{Home, swaymsg};
use crate::veil::{complaint, wait_until};

pub const ALL: &[(&str, Check)] = &[
    ("a-long-page", a_long_page),
    ("too-low-to-scroll", too_low_to_scroll),
    ("scroll-called-off-in-time", scroll_called_off_in_time),
];

/// A page of lines with letters of their own.
fn page(x: u32, y: u32) -> [u8; 3] {
    const PAPER: [u8; 3] = [250, 249, 246];
    const INK: [u8; 3] = [40, 42, 50];
    let (line, letter) = (y / 26, x / 14);
    let (row, column) = (y % 26 / 2, x % 14 / 2);
    let mix = |n: u32| {
        n.wrapping_mul(0x9e37_79b1)
            .rotate_left(13)
            .wrapping_mul(0x85eb_ca6b)
    };
    let shape = mix(line * 977 + letter);
    let is_there = (3..10).contains(&row) && column < 5 && !shape.is_multiple_of(6);
    if is_there && mix(shape ^ (row * 5 + column)) >> 31 == 1 {
        INK
    } else {
        PAPER
    }
}

/// Scrolls slowly, then too far, then back, and gets every row of the page once.
fn a_long_page(binary: &Path, home: &Home) -> Result<(), String> {
    let rig = Rig::new(binary, home, "");
    let (screen, file) = (rig.screen(0), rig.file("page.png"));
    swaymsg(&format!("focus output {}", screen.name));
    let window = Window::showing("veil-e2e-page", (screen.w, screen.h), page);
    swaymsg("[app_id=\"veil-e2e-page\"] fullscreen enable");
    settle();
    let out = rig.daemon.cli(&["scroll", "-o", &file.to_string_lossy()]);
    check!(out.status.success(), "scroll: {}", complaint(&out));
    settle();
    for top in [90, 180, 420, 700, 9000, 640, 760, 300, 900, 1100] {
        window.scroll_to(top);
        pause(120);
    }
    let out = rig.daemon.cli(&["scroll"]);
    check!(out.status.success(), "scroll again: {}", complaint(&out));
    check!(
        wait_until(PATIENCE, || file.exists()),
        "there is no picture: {}",
        rig.daemon.log_text()
    );
    let img = image::open(&file).map_err(|e| e.to_string())?.to_rgba8();
    check!(
        img.dimensions() == (screen.w, screen.h + 1100),
        "it is {:?} on a screen of {} x {}",
        img.dimensions(),
        screen.w,
        screen.h
    );
    let wrong = img
        .enumerate_pixels()
        .find(|(x, y, pixel)| pixel.0[..3] != page(*x, *y));
    check!(wrong.is_none(), "it is not the page at {wrong:?}");
    Ok(())
}

/// A single line of text has too little on it to tell how far it has moved.
fn too_low_to_scroll(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let screen = rig.screen(0);
    rig.freeze()?;
    rig.select(&screen, (300.0, 300.0), (900.0, 330.0));
    rig.me.chord(CTRL, key::L);
    let is_told = || rig.daemon.log_text().contains("at least 64 pixels high");
    check!(
        wait_until(PATIENCE, is_told),
        "nobody was told: {}",
        rig.daemon.log_text()
    );
    let is_scrolling = rig.daemon.report().is_none_or(|report| report.scrolling);
    check!(!is_scrolling, "it began all the same");
    Ok(())
}

/// On the only screen there is no place for the bar, so it says beforehand how to end it. Whoever
/// does so while it says that is not left with a scrolling capture.
fn scroll_called_off_in_time(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    swaymsg("output HEADLESS-2 disable");
    settle();
    rig.look_around();
    let screen = rig.screen(0);
    let file = rig.file("page.png");
    for args in [&["scroll"][..], &["scroll", "--cancel"]] {
        let scroll = rig
            .daemon
            .start_cli(&["scroll", "-o", &file.to_string_lossy()]);
        check!(
            wait_until(PATIENCE, || !rig.is_top_clear(&screen)),
            "nobody is told how to end it"
        );
        let out = rig.daemon.cli(args);
        check!(out.status.success(), "{args:?}: {}", complaint(&out));
        let out = scroll.finish(PATIENCE);
        check!(
            !out.status.success() && complaint(&out).contains("cancelled"),
            "after {args:?} it ended with {}: {}",
            out.status,
            complaint(&out)
        );
        let is_scrolling = rig.daemon.report().is_none_or(|report| report.scrolling);
        check!(!is_scrolling, "it began in spite of {args:?}");
        check!(rig.wait_clear(), "the bar stayed on screen");
    }
    check!(!file.exists(), "there is a picture");
    Ok(())
}
