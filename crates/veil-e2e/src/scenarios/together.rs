//! More than one thing at a time: several commands, several processes of Veil's, and a desktop that
//! has something of its own at the top.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use super::commands::scroll_from;
use super::direct::picture;
use super::failures::{RECORDER, is_a_file, is_recording};
use super::images::{PAINT, painted};
use super::integrations::copy_elsewhere;
use super::media::{QUIET_AND_PLAIN, SAVED_WITHIN, found, look_alike, noise, record, saved, stop};
use super::{Check, settle};
use crate::desk::{CTRL, Window, key, pause};
use crate::rig::{
    PATIENCE, Rig, Screen, clipboard_png, clipboard_text, matches_desktop, near, same,
};
use crate::session::{Home, swaymsg};
use crate::veil::{Cli, Daemon, complaint, wait_until};

pub const ALL: &[(&str, Check)] = &[
    ("captures-beside-each-other", captures_beside_each_other),
    ("countdown-in-no-other-picture", in_no_other_picture),
    ("edit-during-a-countdown", edit_during_a_countdown),
    ("nothing-over-a-page-to-come", nothing_over_a_page_to_come),
    ("page-through-the-daemon", page_through_the_daemon),
    ("asker-is-gone", asker_is_gone),
    ("recorded-instead-of-saved", recorded_instead_of_saved),
    ("save-that-fails-late", save_that_fails_late),
    ("told-to-end-with-a-stuck-save", with_a_stuck_save),
    ("pin-does-not-fail-for-another", does_not_fail_for_another),
    ("pin-keeps-nobody-waiting", keeps_nobody_waiting),
    ("pin-while-another-veil-leaves", while_another_veil_leaves),
    ("stopped-with-a-double-click", stopped_with_a_double_click),
    ("recording-while-another-is-made", while_another_is_made),
    ("bar-stays-out-of-the-picture", stays_out_of_the_picture),
    ("panel-is-in-nobodys-way", panel_is_in_nobodys_way),
    ("pin-stays-within-reach", pin_stays_within_reach),
    (
        "pin-goes-where-the-pointer-goes",
        goes_where_the_pointer_goes,
    ),
    ("pin-is-as-sharp-as-the-screen", as_sharp_as_the_screen),
];

const ALREADY_OPEN: &str = "already open";

pub(super) fn is_a_screen(rig: &Rig, img: &image::RgbaImage) -> bool {
    let mut screens = rig.screens.iter();
    screens.any(|screen| matches_desktop(img, screen, 0, 0).is_ok())
}

/// The screen that has the bar at its top.
pub(super) fn with_a_bar(rig: &mut Rig) -> Result<Screen, String> {
    let list = rig.screens.clone();
    let mut bar = None;
    wait_until(PATIENCE, || {
        bar = list.iter().find(|screen| !rig.is_top_clear(screen));
        bar.is_some()
    });
    bar.cloned()
        .ok_or_else(|| "there is no bar on any screen".into())
}

/// Two processes read the screens, or cover them, and neither has the other in its picture.
fn captures_beside_each_other(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let to_stdout = ["capture", "--screen", "-o", "-"];
    // The daemon was only just asked to cover them.
    for _ in 0..3 {
        let out = rig.daemon.cli(&["capture"]);
        check!(out.status.success(), "capture: {}", complaint(&out));
        let out = rig.daemon.cli(&to_stdout);
        if out.status.success() {
            check!(
                is_a_screen(&rig, &picture(&out.stdout)?),
                "the frozen screens are in the picture"
            );
        } else {
            check!(
                complaint(&out).contains(ALREADY_OPEN),
                "it said: {}",
                complaint(&out)
            );
        }
        check!(rig.wait_frozen().is_some(), "the overlay never appeared");
        rig.escape()?;
    }

    // Another process covers them, which the daemon has nothing to do with.
    let screen = rig.screen(0);
    let (x, y) = screen.at(20.0, 20.0);
    rig.me.move_to(x, y);
    let args = ["capture", "--oneshot", "-o", "-"];
    let choosing = rig.daemon.start_cli(&args);
    check!(rig.wait_marked(&screen), "the overlay never appeared");
    let file = rig.file("screen.png");
    let name = file.to_string_lossy();
    for args in [
        &to_stdout[..],
        &["capture", "-o", "-"],
        &["capture", "--screen", "-o", &name],
        &["capture", "--save"],
    ] {
        let out = rig.daemon.cli(args);
        check!(
            !out.status.success() && complaint(&out).contains(ALREADY_OPEN),
            "over the screens of another Veil, {args:?} ended with {}: {}",
            out.status,
            complaint(&out)
        );
    }
    check!(!file.exists(), "there is a picture of it all the same");
    rig.me.tap(key::ESC);
    let out = choosing.finish(PATIENCE);
    check!(
        complaint(&out).contains("cancelled"),
        "the first one ended with {}: {}",
        out.status,
        complaint(&out)
    );
    check!(rig.wait_clear(), "the overlay stayed on screen");
    rig.freeze()?;
    rig.escape()
}

fn in_no_other_picture(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let args = ["capture", "--screen", "--save", "--delay", "30"];
    let mut waiting = rig.daemon.start_cli(&args);
    let screen = with_a_bar(&mut rig)?;
    settle();
    let file = rig.file("screen.png");
    let name = file.to_string_lossy();
    for args in [
        ["capture", "--screen", "-o", "-"],
        ["capture", "--screen", "-o", &name],
    ] {
        let out = rig.daemon.cli(&args);
        check!(out.status.success(), "{args:?}: {}", complaint(&out));
        let bytes = if args.contains(&"-") {
            out.stdout
        } else {
            std::fs::read(&file).map_err(|err| err.to_string())?
        };
        matches_desktop(&picture(&bytes)?, &screen, 0, 0).map_err(|e| format!("{args:?}: {e}"))?;
        check!(
            wait_until(PATIENCE, || !rig.is_top_clear(&screen)),
            "after {args:?} the countdown goes on unseen"
        );
    }
    check!(waiting.is_running(), "it does not wait any more");
    let out = rig.daemon.cli(&["stop"]);
    check!(out.status.success(), "stop: {}", complaint(&out));
    let out = waiting.finish(PATIENCE);
    check!(
        !out.status.success() && complaint(&out).contains("cancelled"),
        "left behind, it ended with {}: {}",
        out.status,
        complaint(&out)
    );
    Ok(())
}

/// Whoever opens a picture does not want to go on waiting for what they asked before.
fn edit_during_a_countdown(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let screen = rig.screen(0);
    let file = painted(&rig, "card.png", 400, 300)?;
    let edit = ["edit", &file];
    let is_open = |rig: &mut Rig| {
        let list = rig.screens.clone();
        wait_until(PATIENCE, || {
            list.iter().any(|screen| rig.count(screen, PAINT) > 90_000)
        })
    };
    let out = rig.daemon.cli(&["capture", "--delay", "30"]);
    check!(out.status.success(), "capture --delay: {}", complaint(&out));
    with_a_bar(&mut rig)?;
    let out = rig.daemon.cli(&edit);
    check!(out.status.success(), "edit: {}", complaint(&out));
    check!(is_open(&mut rig), "the picture never appeared");
    rig.escape()?;

    // The screens of the last capture are still leaving.
    rig.freeze()?;
    rig.select(&screen, (200.0, 150.0), (700.0, 450.0));
    rig.me.tap(key::ENTER);
    let out = rig.daemon.cli(&edit);
    check!(
        out.status.success(),
        "edit after a capture: {}",
        complaint(&out)
    );
    check!(is_open(&mut rig), "the picture never appeared after that");
    rig.escape()
}

/// On the only screen there is no place for the bar, so it says beforehand how to end it. In the
/// meantime nothing may cover what is about to be scrolled.
fn nothing_over_a_page_to_come(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    swaymsg("output HEADLESS-2 disable");
    settle();
    rig.look_around();
    let screen = rig.screen(0);
    let (page, card) = (rig.file("page.png"), painted(&rig, "card.png", 400, 300)?);
    let scroll = rig
        .daemon
        .start_cli(&["scroll", "-o", &page.to_string_lossy()]);
    with_a_bar(&mut rig)?;
    for args in [&["capture"][..], &["edit", &card]] {
        let out = rig.daemon.cli(args);
        check!(
            !out.status.success() && complaint(&out).contains("about to start"),
            "{args:?} ended with {}: {}",
            out.status,
            complaint(&out)
        );
    }
    let out = scroll.finish(PATIENCE);
    check!(out.status.success(), "scroll: {}", complaint(&out));
    settle();
    let out = rig.daemon.cli(&["scroll"]);
    check!(out.status.success(), "scroll again: {}", complaint(&out));
    let img = image::open(&page).map_err(|err| err.to_string())?;
    matches_desktop(&img.to_rgba8(), &screen, 0, 0)
}

/// Whoever waits for a capture waits for the page that is scrolled from it.
fn page_through_the_daemon(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let screen = rig.screen(0);
    let file = rig.file("page.png");
    let name = file.to_string_lossy();
    let args = ["capture", "-o", &name];
    let mut capture = scroll_from(&mut rig, &screen, &args)?;
    settle();
    check!(
        capture.is_running() && !file.exists(),
        "it did not wait for the page"
    );
    let out = rig.daemon.cli(&["scroll"]);
    check!(
        out.status.success() && file.exists(),
        "whoever ends it is told before the page is there: {}",
        complaint(&out)
    );
    let out = capture.finish(PATIENCE);
    check!(
        out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == name,
        "it ended with {} and printed {:?}: {}",
        out.status,
        String::from_utf8_lossy(&out.stdout),
        complaint(&out)
    );
    let img = image::open(&file)
        .map_err(|err| err.to_string())?
        .to_rgba8();
    check!(
        img.dimensions() == (500, 300),
        "it is {:?}, and nothing scrolled",
        img.dimensions()
    );
    matches_desktop(&img, &screen, 200, 150)?;

    std::fs::remove_file(&file).map_err(|err| err.to_string())?;
    let capture = scroll_from(&mut rig, &screen, &args)?;
    let out = rig.daemon.cli(&["scroll", "--cancel"]);
    check!(out.status.success(), "scroll --cancel: {}", complaint(&out));
    let out = capture.finish(PATIENCE);
    check!(
        !out.status.success() && complaint(&out).contains("cancelled"),
        "thrown away, it ended with {}: {}",
        out.status,
        complaint(&out)
    );
    check!(!file.exists(), "what was thrown away is there");
    Ok(())
}

/// What somebody chose is not lost with the command that was to print it.
fn asker_is_gone(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let screen = rig.screen(0);
    let (x, y) = screen.at(20.0, 20.0);
    rig.me.move_to(x, y);
    let capture = rig.daemon.start_cli(&["capture", "-o", "-"]);
    check!(rig.wait_marked(&screen), "the overlay never appeared");
    // That ends it.
    capture.finish(Duration::ZERO);
    rig.select(&screen, (200.0, 150.0), (700.0, 450.0));
    rig.me.tap(key::ENTER);
    let img = clipboard_png(PATIENCE).ok_or("what was chosen is lost")?;
    check!(
        img.dimensions() == (500, 300),
        "copied {:?}, selected 500x300",
        img.dimensions()
    );
    matches_desktop(&img, &screen, 200, 150)?;
    check!(
        rig.wait_idle() && rig.wait_clear(),
        "the overlay stayed on screen"
    );
    Ok(())
}

/// Whoever asked for a picture is told that there is a clip instead.
fn recorded_instead_of_saved(binary: &Path, home: &Home) -> Result<(), String> {
    let cli = Cli::new(binary, home).with_fake("wf-recorder", RECORDER);
    let mut rig = Rig::of(home, Daemon::start(cli, ""));
    let screen = rig.screen(0);
    let file = rig.file("page.png");
    let capture = rig
        .daemon
        .start_cli(&["capture", "-o", &file.to_string_lossy()]);
    check!(rig.wait_frozen().is_some(), "the overlay never appeared");
    rig.select(&screen, (300.0, 400.0), (900.0, 800.0));
    rig.me.chord(CTRL, key::R);
    check!(
        wait_until(PATIENCE, || is_recording(&rig)),
        "nothing is recorded: {}",
        rig.daemon.log_text()
    );
    settle();
    stop(&rig)?;
    let out = capture.finish(PATIENCE);
    let said = complaint(&out);
    let clip = said.rsplit(": ").next().unwrap_or_default().trim();
    check!(
        out.status.code() == Some(1) && said.contains("recorded instead"),
        "it ended with {}: {said}",
        out.status
    );
    check!(is_a_file(Path::new(clip)), "there is no {clip:?}");
    check!(!file.exists(), "there is a picture as well");
    Ok(())
}

/// Whoever writes into it waits until somebody reads.
fn pipe(rig: &Rig, name: &str) -> Result<PathBuf, String> {
    let path = rig.file(name);
    let made = Command::new("mkfifo").arg(&path).status();
    check!(made.is_ok_and(|how| how.success()), "mkfifo failed");
    Ok(path)
}

/// By then something else has been copied, which stays, and what was chosen is not lost.
fn save_that_fails_late(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let screen = rig.screen(0);
    swaymsg(&format!("focus output {}", screen.name));
    // More than there is room for in a pipe.
    let _window = Window::showing("veil-e2e-noise", (screen.w, screen.h), noise);
    let slow = pipe(&rig, "slow.png")?;
    let capture = rig
        .daemon
        .start_cli(&["capture", "-o", &slow.to_string_lossy()]);
    check!(
        wait_until(PATIENCE, || rig
            .daemon
            .report()
            .is_some_and(|report| report.choosing)),
        "the overlay never appeared"
    );
    settle();
    rig.select(&screen, (200.0, 150.0), (700.0, 450.0));
    rig.me.tap(key::ENTER);
    let img = clipboard_png(PATIENCE).ok_or("it is only copied once it is saved")?;
    check!(
        img.dimensions() == (500, 300),
        "copied {:?}, selected 500x300",
        img.dimensions()
    );
    copy_elsewhere("something newer");
    settle();
    drop(std::fs::File::open(&slow).map_err(|err| err.to_string())?);
    let out = capture.finish(PATIENCE);
    let files = rig.daemon.saved_files();
    check!(
        files.len() == 1,
        "what was chosen is lost, there are {files:?}: {}",
        complaint(&out)
    );
    let kept = image::open(&files[0]).map_err(|err| err.to_string())?;
    check!(
        kept.to_rgba8() == img,
        "it is something else than was chosen"
    );
    check!(
        out.status.code() == Some(1) && complaint(&out).contains("Saved as"),
        "it ended with {}: {}",
        out.status,
        complaint(&out)
    );
    let text = clipboard_text(PATIENCE);
    check!(
        text.as_deref() == Some("something newer"),
        "the clipboard has {text:?}"
    );
    Ok(())
}

/// It was told to end, and does, whatever it cannot finish.
fn with_a_stuck_save(binary: &Path, home: &Home) -> Result<(), String> {
    const LONGEST: Duration = Duration::from_secs(40);
    let mut rig = Rig::new(binary, home, "");
    let slow = pipe(&rig, "slow.png")?;
    let args = ["capture", "--screen", "-o", &slow.to_string_lossy()];
    let mut capture = rig.daemon.start_cli(&args);
    pause(700);
    check!(capture.is_running(), "nobody read it, and it is saved");
    let began = Instant::now();
    let stop = rig.daemon.start_cli(&["stop"]);
    let status = rig.daemon.wait_exit(LONGEST);
    let status = status.ok_or("the daemon does not end")?;
    check!(
        status.success(),
        "after {:?} the daemon ended with {status}, and would be started again: {}",
        began.elapsed(),
        rig.daemon.log_text()
    );
    let out = stop.finish(PATIENCE);
    check!(out.status.success(), "stop: {}", complaint(&out));
    let out = capture.finish(PATIENCE);
    check!(!out.status.success(), "whoever waited is told it is there");
    Ok(())
}

/// Without a daemon the pin does what other commands ask as well, and does not fail with them.
fn does_not_fail_for_another(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::alone(binary, home);
    let file = painted(&rig, "card.png", 300, 200)?;
    let mut pin = rig.daemon.start_cli(&["pin", &file]);
    let is_pinned = || rig.daemon.report().is_some_and(|report| report.pins == 1);
    check!(wait_until(PATIENCE, is_pinned), "there is no pin");
    for (args, ends_well) in [
        (&["scroll"][..], true),
        (&["scroll", "--cancel"], true),
        (&["scroll", "--cancel"], false),
        (&["capture", "--screen", "-o", "/nowhere/x.png"], false),
    ] {
        let out = rig.daemon.cli(args);
        check!(
            out.status.success() == ends_well,
            "{args:?} ended with {}: {}",
            out.status,
            complaint(&out)
        );
    }
    check!(pin.is_running() && is_pinned(), "the pin is gone");
    let out = rig.daemon.cli(&["pin", "--close-all"]);
    check!(out.status.success(), "pin --close-all: {}", complaint(&out));
    let out = pin.finish(Duration::from_secs(15));
    check!(
        out.status.success(),
        "it ended with {}: {}",
        out.status,
        complaint(&out)
    );
    check!(rig.wait_clear(), "something is still on the screens");
    Ok(())
}

/// Whoever waits for a picture does not wait until somebody closes the pin of another command.
fn keeps_nobody_waiting(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::alone(binary, home);
    let list = rig.screens.clone();
    let file = painted(&rig, "card.png", 300, 200)?;
    let args = ["capture", "--screen", "--delay", "4", "-o", "-"];
    let capture = rig.daemon.start_cli(&args);
    check!(
        wait_until(PATIENCE, || rig.daemon.report().is_some()),
        "nobody finds it"
    );
    let mut pin = rig.daemon.start_cli(&["pin", &file]);
    let mut at = None;
    let is_seen = wait_until(PATIENCE, || {
        at = list.iter().find_map(|screen| {
            let [left, top, right, bottom] = whereabouts(&mut rig, screen, PAINT)?;
            let middle = |from: u32, to: u32| f64::from(from + to) / 2.0;
            (right - left > 200).then(|| screen.at(middle(left, right), middle(top, bottom)))
        });
        at.is_some()
    });
    check!(is_seen, "there is no pin");
    let out = capture.finish(Duration::from_secs(10));
    check!(out.status.success(), "capture: {}", complaint(&out));
    picture(&out.stdout)?;
    check!(pin.is_running(), "the pin went with it");
    let (x, y) = at.unwrap_or_default();
    rig.me.move_to(x, y);
    settle();
    rig.me.right_click();
    let out = pin.finish(PATIENCE);
    check!(out.status.success(), "pin: {}", complaint(&out));
    Ok(())
}

/// What is asked of a Veil that is about to end is not lost with it.
fn while_another_veil_leaves(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::alone(binary, home);
    let list = rig.screens.clone();
    let file = painted(&rig, "card.png", 300, 200)?;
    let is_seen = |rig: &mut Rig| {
        wait_until(PATIENCE, || {
            list.iter().any(|screen| rig.count(screen, PAINT) > 40_000)
        })
    };
    let mut asked = vec![rig.daemon.start_cli(&["pin", &file])];
    for turn in 0..6 {
        check!(is_seen(&mut rig), "time {turn}: there is no pin");
        let out = rig.daemon.cli(&["pin", "--close-all"]);
        check!(out.status.success(), "pin --close-all: {}", complaint(&out));
        // Sooner or later while it leaves.
        pause(turn * 12);
        asked.push(rig.daemon.start_cli(&["pin", &file]));
        // The one before is gone by then.
        settle();
    }
    check!(is_seen(&mut rig), "the last one is not there");
    let out = rig.daemon.cli(&["pin", "--close-all"]);
    check!(out.status.success(), "pin --close-all: {}", complaint(&out));
    for (turn, command) in asked.into_iter().enumerate() {
        let out = command.finish(PATIENCE);
        check!(
            out.status.success(),
            "time {turn}: it ended with {}: {}",
            out.status,
            complaint(&out)
        );
    }
    check!(rig.wait_clear(), "something is still on the screens");
    Ok(())
}

/// The second click comes when what was the button to stop calls off the file.
fn stopped_with_a_double_click(binary: &Path, home: &Home) -> Result<(), String> {
    let slow = format!("sleep 1.5; exec {} \"$@\"", found("ffmpeg")?);
    let recorder = RECORDER.replace("ffmpeg", &found("ffmpeg")?);
    let cli = Cli::new(binary, home)
        .with_fake("wf-recorder", &recorder)
        .with_fake("ffmpeg", &slow);
    let mut rig = Rig::of(home, Daemon::start(cli, ""));
    let clip = rig.file("clip.mp4");
    let out = rig.daemon.cli(&["record", "-o", &clip.to_string_lossy()]);
    check!(out.status.success(), "record: {}", complaint(&out));
    let bar = with_a_bar(&mut rig)?;
    settle();
    let (x, y) = bar.at(f64::from(bar.w) / 2.0 + 148.0, 34.0);
    rig.me.move_to(x, y);
    pause(150);
    rig.me.click();
    pause(130);
    rig.me.click();
    check!(
        wait_until(SAVED_WITHIN, || is_a_file(&clip)),
        "there is no recording; {}",
        rig.daemon.log_text()
    );
    Ok(())
}

/// The bar that tells how far the last one is may not be in the next one.
fn while_another_is_made(binary: &Path, home: &Home) -> Result<(), String> {
    let is_made = home.join("is-made");
    let slow = format!(
        "case \"$*\" in *palettegen*) echo > '{}'; sleep 5 ;; esac; exec {} \"$@\"",
        is_made.display(),
        found("ffmpeg")?
    );
    let cli = Cli::new(binary, home).with_fake("ffmpeg", &slow);
    let mut rig = Rig::of(home, Daemon::start(cli, QUIET_AND_PLAIN));
    let list = rig.screens.clone();
    // What the first one leaves until it is over is not beside the second.
    let (gif, clip) = (rig.file("first/one.gif"), rig.file("two.mp4"));
    record(&rig, &gif, &["--gif", "--region", "300,200,320x240"])?;
    pause(500);
    let ending = rig.daemon.start_cli(&["record", "--stop"]);
    check!(
        wait_until(SAVED_WITHIN, || is_made.exists()),
        "it goes on recording"
    );
    settle();
    let screen = with_a_bar(&mut rig)?;
    let around_the_bar = (screen.w as i32 / 2 - 300, 0, 600, 200);
    let (x, y, w, h) = around_the_bar;
    let region = format!("{},{},{w}x{h}", screen.x + x, screen.y + y);
    record(&rig, &clip, &["--region", &region])?;
    pause(1000);
    let photo = rig.me.photo(&screen.name, Some(around_the_bar));
    let photo = photo.ok_or("the screen could not be read")?;
    matches_desktop(&photo, &screen, x as u32, y as u32)
        .map_err(|e| format!("something is in the way: {e}"))?;
    stop(&rig)?;
    let clip = saved(&rig, &clip)?;
    for at in [0.0, 0.2, -0.1] {
        look_alike(&clip.picture(at)?, &photo).map_err(|e| format!("at {at} s: {e}"))?;
    }
    let out = ending.finish(SAVED_WITHIN);
    check!(
        out.status.success() && is_a_file(&gif),
        "the first one ended with {}: {}",
        out.status,
        complaint(&out)
    );
    check!(
        wait_until(PATIENCE, || list
            .iter()
            .all(|screen| rig.is_top_clear(screen))),
        "the bar stayed on screen"
    );
    Ok(())
}

/// Its screen goes away, and the only one that is left is the one that is recorded.
fn stays_out_of_the_picture(binary: &Path, home: &Home) -> Result<(), String> {
    let cli = Cli::new(binary, home).with_fake("wf-recorder", RECORDER);
    let mut rig = Rig::of(home, Daemon::start(cli, ""));
    let (recorded, other) = (rig.screen(0), rig.screen(1));
    let clip = rig.file("clip.mp4");
    record(&rig, &clip, &["--screen", &recorded.name])?;
    let bar = with_a_bar(&mut rig)?;
    check!(bar.name == other.name, "the bar is on {}", bar.name);
    swaymsg(&format!("output {} disable", other.name));
    settle();
    rig.look_around();
    for _ in 0..4 {
        let photo = rig.me.photo(&recorded.name, None);
        let photo = photo.ok_or("the screen could not be read")?;
        matches_desktop(&photo, &recorded, 0, 0)
            .map_err(|e| format!("something is in the picture: {e}"))?;
        settle();
    }
    // It is there again as soon as there is a place for it.
    swaymsg(&format!("output {} enable", other.name));
    settle();
    rig.look_around();
    let bar = with_a_bar(&mut rig)?;
    check!(bar.name == other.name, "the bar came back on {}", bar.name);
    stop(&rig)?;
    check!(is_a_file(&clip), "there is no recording");
    Ok(())
}

/// What the desktop keeps to itself does not move anything of Veil's.
fn panel_is_in_nobodys_way(binary: &Path, home: &Home) -> Result<(), String> {
    const HIGH: u32 = 40;
    let cli = Cli::new(binary, home).with_fake("wf-recorder", RECORDER);
    let mut rig = Rig::of(home, Daemon::start(cli, ""));
    let screen = rig.screen(0);
    let _panel = Window::panel(&screen.name, HIGH);
    settle();
    let photo = |rig: &mut Rig, (x, y, w, h): (u32, u32, u32, u32)| {
        let area = (x as i32, y as i32, w as i32, h as i32);
        let photo = rig.me.photo(&screen.name, Some(area));
        let photo = photo.ok_or("the screen could not be read")?;
        Ok::<_, String>(matches_desktop(&photo, &screen, x, y))
    };

    // A pin lies over what it shows.
    rig.freeze()?;
    rig.select(&screen, (200.0, 150.0), (700.0, 450.0));
    rig.me.chord(CTRL, key::P);
    let (x, y) = screen.at(1500.0, 1000.0);
    rig.me.move_to(x, y);
    let is_pinned = || rig.daemon.report().is_some_and(|report| report.pins == 1);
    check!(wait_until(PATIENCE, is_pinned), "there is no pin");
    check!(rig.wait_idle(), "still busy after pinning");
    let is_around =
        |rig: &mut Rig| photo(rig, (150, 100, 600, 400)).is_ok_and(|same| same.is_err());
    check!(
        wait_until(PATIENCE, || is_around(&mut rig)),
        "nobody can see the pin"
    );
    settle();
    photo(&mut rig, (210, 160, 480, 280))?.map_err(|e| format!("the pin is not in place: {e}"))?;
    let out = rig.daemon.cli(&["pin", "--close-all"]);
    check!(out.status.success(), "pin --close-all: {}", complaint(&out));

    // The bar has just enough room above what is recorded.
    let clip = rig.file("clip.mp4");
    let (w, h, top) = (700, 300, 90);
    let left = (screen.w - w) / 2;
    let region = format!(
        "{},{},{w}x{h}",
        screen.x + left as i32,
        screen.y + top as i32
    );
    record(&rig, &clip, &["--region", &region])?;
    for _ in 0..4 {
        settle();
        photo(&mut rig, (left, top, w, h))?
            .map_err(|e| format!("something is in the picture: {e}"))?;
    }
    stop(&rig)?;
    check!(is_a_file(&clip), "there is no recording");
    Ok(())
}

/// A pin that lies on what it shows can be told from it by its edge alone, whatever the scale.
fn as_sharp_as_the_screen(binary: &Path, home: &Home) -> Result<(), String> {
    // In points. It is away from what goes on changing on the desktop.
    let area = (100, 100, 500, 400);
    let mut rig = Rig::new(binary, home, "");
    swaymsg("focus output HEADLESS-1");
    let _window = Window::showing("veil-e2e-noise", (2560, 1440), noise);
    for scale in ["1", "1.25", "1.5", "1.6"] {
        swaymsg(&format!("output HEADLESS-1 scale {scale}"));
        settle();
        rig.look_around();
        let screen = rig.screen(0);
        let photo = |rig: &mut Rig| rig.me.photo(&screen.name, Some(area));
        let before = photo(&mut rig).ok_or("the screen could not be read")?;
        let out = rig.daemon.cli(&["capture"]);
        check!(out.status.success(), "capture: {}", complaint(&out));
        let is_choosing = || rig.daemon.report().is_some_and(|report| report.choosing);
        check!(
            wait_until(PATIENCE, is_choosing),
            "at {scale} the overlay never appeared"
        );
        settle();
        rig.select(&screen, (160.0, 160.0), (480.0, 400.0));
        rig.me.chord(CTRL, key::P);
        let (x, y) = screen.at(1400.0, 800.0);
        rig.me.move_to(x, y);
        let is_pinned = || rig.daemon.report().is_some_and(|report| report.pins == 1);
        check!(
            wait_until(PATIENCE, is_pinned),
            "at {scale} there is no pin"
        );
        let (mut is_seen, mut is_sharp) = (false, false);
        wait_until(PATIENCE, || {
            let now = photo(&mut rig).filter(|now| now.dimensions() == before.dimensions());
            let Some(now) = now else {
                return false;
            };
            is_seen = same(&now, &before).is_err();
            is_sharp = shows_the_same_within(&now, &before, area.2);
            is_seen && is_sharp
        });
        check!(is_seen, "at {scale} nobody can see the pin");
        check!(is_sharp, "at {scale} the pin is not what was on the screen");
        let out = rig.daemon.cli(&["pin", "--close-all"]);
        check!(out.status.success(), "pin --close-all: {}", complaint(&out));
        let is_gone = || photo(&mut rig).is_some_and(|now| same(&now, &before).is_ok());
        check!(
            wait_until(PATIENCE, is_gone),
            "at {scale} the pin stays on the screen"
        );
    }
    Ok(())
}

/// Whether the middle of `now`, which is `across` points wide, has the pixels it had `before`, and
/// at most one pixel away from there: a window begins on a whole point.
fn shows_the_same_within(now: &image::RgbaImage, before: &image::RgbaImage, across: i32) -> bool {
    let scale = f64::from(now.width()) / f64::from(across);
    let at = |points: f64| (points * scale) as u32;
    let part = |img: &image::RgbaImage, dx: u32, dy: u32| {
        let (x, y) = (at(66.0) + dx, at(66.0) + dy);
        image::imageops::crop_imm(img, x, y, at(300.0), at(220.0)).to_image()
    };
    let want = part(before, 1, 1);
    (0..=2).any(|dx| (0..=2).any(|dy| same(&part(now, dx, dy), &want).is_ok()))
}

/// The part of `screen` that is of `color`, in pixels: left, top, right and bottom.
fn whereabouts(rig: &mut Rig, screen: &Screen, color: [u8; 3]) -> Option<[u32; 4]> {
    let photo = rig.me.photo(&screen.name, None)?;
    let mut found: Option<[u32; 4]> = None;
    for (x, y, pixel) in photo.enumerate_pixels() {
        if near([pixel[0], pixel[1], pixel[2]], color, 3) {
            let [left, top, right, bottom] = found.unwrap_or([x, y, x, y]);
            found = Some([left.min(x), top.min(y), right.max(x), bottom.max(y)]);
        }
    }
    found
}

/// Compositors do not agree on where the pointer is in a window that is held and moves.
fn goes_where_the_pointer_goes(binary: &Path, home: &Home) -> Result<(), String> {
    const HOLD: (f64, f64) = (220.0, 150.0);
    let mut rig = Rig::new(binary, home, "");
    let (first, second) = (rig.screen(0), rig.screen(1));
    let (x, y) = first.at(1200.0, 900.0);
    rig.me.move_to(x, y);
    let file = painted(&rig, "card.png", 300, 200)?;
    let out = rig.daemon.cli(&["pin", &file]);
    check!(out.status.success(), "pin: {}", complaint(&out));
    let corner = |rig: &mut Rig, screen: &Screen| {
        let [left, top, ..] = whereabouts(rig, screen, PAINT)?;
        Some((f64::from(left), f64::from(top)))
    };
    let is_at = |rig: &mut Rig, screen: &Screen, at: (f64, f64)| {
        let mut seen = None;
        let is_there = wait_until(PATIENCE, || {
            seen = corner(rig, screen);
            seen.is_some_and(|(x, y)| (x - at.0).abs() <= 2.0 && (y - at.1).abs() <= 2.0)
        });
        (is_there, seen)
    };
    let mut at = None;
    check!(
        wait_until(PATIENCE, || {
            at = corner(&mut rig, &first);
            at.is_some()
        }),
        "there is no pin"
    );
    settle();
    let mut at = corner(&mut rig, &first).or(at).unwrap_or_default();
    let mut on = &first;
    for (to, (x, y)) in [
        (&first, (100.0, 60.0)),
        (&first, (900.0, 700.0)),
        (&first, (-1000.0, -650.0)),
        (&second, (300.0, 200.0)),
        (&second, (400.0, -150.0)),
        (&first, (0.0, 500.0)),
    ] {
        let end = (at.0 + x, at.1 + y);
        let what = format!("from {at:?} on {} to {end:?} on {}", on.name, to.name);
        let held = on.at(at.0 + HOLD.0, at.1 + HOLD.1);
        rig.me.move_to(held.0, held.1);
        pause(30);
        rig.me.press();
        let let_go = to.at(end.0 + HOLD.0, end.1 + HOLD.1);
        rig.me.glide_to(let_go.0, let_go.1, 12);
        if on.name == to.name {
            let (is_there, seen) = is_at(&mut rig, on, end);
            check!(is_there, "held, {what}: it is at {seen:?}");
        }
        rig.me.release();
        let (is_there, seen) = is_at(&mut rig, to, end);
        check!(is_there, "let go, {what}: it is at {seen:?}");
        if on.name != to.name {
            let left = corner(&mut rig, on);
            check!(left.is_none(), "{what}: some of it is still at {left:?}");
        }
        (at, on) = (end, to);
    }
    // It would close the pin if its window were larger than what is seen of it.
    let beside = on.at(at.0 + 700.0, at.1);
    rig.me.move_to(beside.0, beside.1);
    pause(30);
    rig.me.right_click();
    settle();
    let pins = rig.daemon.report().map(|report| report.pins);
    check!(
        pins == Some(1),
        "after a click beside it there are {pins:?} pins"
    );
    Ok(())
}

/// Its screen gets smaller, and the pin was in the corner that is gone.
fn pin_stays_within_reach(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let screen = rig.screen(0);
    let (x, y) = screen.at(1200.0, 900.0);
    rig.me.move_to(x, y);
    let file = painted(&rig, "card.png", 300, 200)?;
    let out = rig.daemon.cli(&["pin", &file]);
    check!(out.status.success(), "pin: {}", complaint(&out));
    let mut place = None;
    check!(
        wait_until(PATIENCE, || {
            place = whereabouts(&mut rig, &screen, PAINT);
            place.is_some()
        }),
        "there is no pin on {}",
        screen.name
    );
    settle();
    let [left, top, right, bottom] = place.unwrap_or_default();
    let middle = screen.at(f64::from(left + right) / 2.0, f64::from(top + bottom) / 2.0);
    let corner = screen.at(f64::from(screen.w) - 170.0, f64::from(screen.h) - 120.0);
    rig.me.drag(middle, corner);
    settle();
    let place = whereabouts(&mut rig, &screen, PAINT);
    check!(
        place.is_some_and(|[left, top, ..]| left > screen.w * 3 / 4 && top > screen.h * 3 / 4),
        "it could not be dragged into the corner: it is at {place:?}"
    );
    for change in ["scale 2", "transform 90"] {
        swaymsg(&format!("output {} {change}", screen.name));
        settle();
        rig.look_around();
        let now = rig.screen(0);
        check!(
            wait_until(PATIENCE, || rig.count(&now, PAINT) > 10_000),
            "after {change:?} nobody can get at the pin any more"
        );
    }
    Ok(())
}
