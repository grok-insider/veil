//! From the shortcut until the frozen screens can be used. They look frozen well before that.

use std::path::Path;
use std::time::{Duration, Instant};

use super::{Check, settle};
use crate::desk::{self, key, pause};
use crate::rig::{PATIENCE, Rig, alike, clipboard_png, dimmed, matches_desktop, near};
use crate::session::{Home, swaymsg};
use crate::veil::{Cli, Daemon, complaint, wait_until};

pub const ALL: &[(&str, Check)] = &[
    ("frozen-without-a-gap", frozen_without_a_gap),
    ("same-picture-from-the-start", same_picture_from_the_start),
    ("button-held-too-early", button_held_too_early),
    ("compiled-ahead", compiled_ahead),
];

fn is_ready(rig: &Rig) -> bool {
    rig.daemon.report().is_some_and(|report| report.choosing)
}

/// Press the shortcut and wait only until every screen looks frozen.
fn press(rig: &mut Rig) -> Result<(), String> {
    let out = rig.daemon.cli(&["capture"]);
    check!(out.status.success(), "capture: {}", complaint(&out));
    for screen in rig.screens.clone() {
        check!(
            wait_until(PATIENCE, || rig.is_frozen(&screen)),
            "{} never froze: {}",
            screen.name,
            rig.daemon.log_text()
        );
    }
    Ok(())
}

/// The desktop is not seen again before the capture ends.
fn frozen_without_a_gap(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    for turn in 1..=4 {
        press(&mut rig)?;
        let began = Instant::now();
        let mut ready = None;
        while ready.is_none_or(|ready: Instant| ready.elapsed() < Duration::from_millis(250)) {
            for screen in rig.screens.clone() {
                check!(
                    rig.is_frozen(&screen),
                    "the desktop could be seen on {} for a moment, in capture {turn}, {} ms after \
                     it froze",
                    screen.name,
                    began.elapsed().as_millis()
                );
            }
            if ready.is_none() && is_ready(&rig) {
                ready = Some(Instant::now());
            }
            check!(began.elapsed() < PATIENCE * 2, "it was never ready");
        }
        rig.escape()?;
    }
    Ok(())
}

/// Nothing jumps, blurs or changes colour when what comes to stay takes over.
fn same_picture_from_the_start(binary: &Path, home: &Home) -> Result<(), String> {
    /// Enough to have some edges in it, and little enough to take the photo in time.
    const PART: Option<(i32, i32, i32, i32)> = Some((0, 0, 800, 500));
    for how in ["scale 1", "scale 1.6", "scale 1.5", "scale 1 transform 270"] {
        swaymsg(&format!("output HEADLESS-2 {how}"));
        settle();
        let mut early = None;
        // The first capture of a daemon is the slowest.
        for _ in 0..6 {
            let mut rig = Rig::new(binary, home, "");
            // Veil draws around the pointer, which is not here.
            let screen = rig.screen(1);
            let live = rig.me.photo(&screen.name, PART);
            press(&mut rig)?;
            let photo = rig.me.photo(&screen.name, PART);
            if is_ready(&rig) {
                rig.escape()?;
                continue;
            }
            check!(
                wait_until(PATIENCE, || is_ready(&rig)),
                "it was never ready"
            );
            pause(50);
            let later = rig.me.photo(&screen.name, PART);
            let (Some(photo), Some(later)) = (photo, later) else {
                return Err("the screen could not be photographed".into());
            };
            early = Some(photo.clone());
            alike(&photo, &later, 1).map_err(|e| {
                let _ = live.as_ref().map(|live| live.save(rig.file("live.png")));
                let _ = photo.save(rig.file("before.png"));
                let _ = later.save(rig.file("after.png"));
                format!("with {how}: {e}")
            })?;
            rig.escape()?;
            break;
        }
        if early.is_none() {
            println!("      with {how} it is ready too soon to see what comes before");
        }
    }
    Ok(())
}

/// A button that goes down before there is anything to choose on is not half a selection.
fn button_held_too_early(binary: &Path, home: &Home) -> Result<(), String> {
    for _ in 0..6 {
        let mut rig = Rig::new(binary, home, "");
        let screen = rig.screen(0);
        let (x, y) = screen.at(400.0, 300.0);
        rig.me.move_to(x, y);
        press(&mut rig)?;
        rig.me.press();
        let early = !is_ready(&rig);
        check!(
            wait_until(PATIENCE, || is_ready(&rig)),
            "it was never ready"
        );
        pause(100);
        let (x, y) = screen.at(900.0, 700.0);
        rig.me.glide_to(x, y, 12);
        rig.me.release();
        pause(200);
        if !early {
            rig.escape()?;
            continue;
        }
        check!(is_ready(&rig), "letting go of the button ended the capture");
        let live = desk::desktop_pixel(screen.index, 650, 500, screen.w, screen.h);
        let seen = rig.me.look_at(&screen.name, 650, 500);
        check!(
            seen.is_some_and(|seen| near(seen, dimmed(live), 6)),
            "part of the screen is chosen: it is {seen:?} where the desktop is {live:?}"
        );
        rig.select(&screen, (200.0, 150.0), (700.0, 450.0));
        rig.me.tap(key::ENTER);
        let img = clipboard_png(PATIENCE).ok_or("nothing reached the clipboard afterwards")?;
        check!(
            img.dimensions() == (500, 300),
            "copied {:?}, selected 500x300",
            img.dimensions()
        );
        return matches_desktop(&img, &screen, 200, 150);
    }
    println!("      it is ready too soon to press anything before");
    Ok(())
}

/// Graphics drivers take their time the first time something is drawn. The daemon has that done as
/// it starts, by a process that takes the memory it needs with it when it ends.
fn compiled_ahead(binary: &Path, home: &Home) -> Result<(), String> {
    let anything_in =
        |folder: &Path| std::fs::read_dir(folder).is_ok_and(|mut all| all.next().is_some());
    let fresh = home.with_nothing_compiled("first-cache");
    let mut rig = Rig::new(binary, &fresh, "");
    check!(
        wait_until(Duration::from_secs(40), || {
            rig.daemon.children().is_empty() && anything_in(fresh.cache())
        }),
        "nothing was compiled: {}",
        rig.daemon.log_text()
    );
    let own = rig.daemon.memory().own / 1024;
    check!(
        own < 8,
        "the daemon has {own} MB for itself before it was ever used"
    );
    rig.freeze()?;
    rig.escape()?;
    drop(rig);

    // It has no business staying when the daemon goes.
    let fresh = home.with_nothing_compiled("second-cache");
    let mut daemon = Daemon::start(Cli::new(binary, &fresh), "");
    let mut helpers = Vec::new();
    wait_until(PATIENCE, || {
        helpers = daemon.children();
        helpers.iter().any(|pid| niceness(*pid) > 0)
    });
    check!(!helpers.is_empty(), "there is nobody compiling");
    daemon.kill();
    check!(
        wait_until(PATIENCE, || {
            helpers
                .iter()
                .all(|pid| !Path::new(&format!("/proc/{pid}")).exists())
        }),
        "what was compiling went on without the daemon"
    );
    Ok(())
}

/// How much a process gives way to the others.
fn niceness(pid: u32) -> i32 {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
    let after = stat.rsplit(')').next().unwrap_or_default();
    let field = after.split_whitespace().nth(16);
    field.and_then(|value| value.parse().ok()).unwrap_or(0)
}
