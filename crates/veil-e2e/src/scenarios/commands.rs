//! Commands one after the other, and what they answer.

use std::fs;
use std::path::Path;
use std::time::Duration;

use super::direct::picture;
use super::everyday::copy_region;
use super::images::painted;
use super::{Check, settle};
use crate::desk::{CTRL, key, pause};
use crate::rig::{PATIENCE, Rig, Screen, clear_clipboard, clipboard_png, matches_desktop, same};
use crate::session::{Home, close_window, has_window};
use crate::veil::{Started, complaint, wait_until};

pub const ALL: &[(&str, Check)] = &[
    (
        "second-capture-is-refused-quietly",
        second_capture_is_refused,
    ),
    (
        "second-capture-replaces-the-countdown",
        second_capture_replaces_the_countdown,
    ),
    ("countdown-can-be-cancelled", countdown_can_be_cancelled),
    ("region-to-stdout", region_to_stdout),
    ("printed-and-copied", printed_and_copied),
    ("printed-although-not-saved", printed_although_not_saved),
    ("nobody-reads-the-picture", nobody_reads_the_picture),
    ("asked-file-of-another-kind", asked_file_of_another_kind),
    ("cancelled-capture-says-so", cancelled_capture_says_so),
    ("errors-without-a-daemon", errors_without_a_daemon),
    (
        "double-press-without-a-daemon",
        double_press_without_a_daemon,
    ),
    ("daemon-takes-over", daemon_takes_over),
    (
        "command-does-not-fail-for-another",
        command_does_not_fail_for_another,
    ),
    ("picture-beside-the-daemon", picture_beside_the_daemon),
    ("mistake-found-by-a-capture", mistake_found_by_a_capture),
    ("asking-again-begins-anew", asking_again_begins_anew),
    ("shortcut-without-a-daemon", shortcut_without_a_daemon),
    ("long-page-to-stdout", long_page_to_stdout),
    ("settings-outlive-the-pin", settings_outlive_the_pin),
];

fn second_capture_is_refused(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let screen = rig.screen(0);
    rig.freeze()?;
    settle();
    let before = rig
        .me
        .photo(&screen.name, None)
        .ok_or("the screen cannot be read")?;
    let out = rig.daemon.cli(&["capture"]);
    check!(!out.status.success(), "a second capture was accepted");
    check!(
        complaint(&out).contains("already open"),
        "it said: {}",
        complaint(&out)
    );
    settle();
    let after = rig
        .me
        .photo(&screen.name, None)
        .ok_or("the screen cannot be read")?;
    same(&after, &before)
        .map_err(|why| format!("something was drawn over the frozen screen: {why}"))?;
    rig.escape()
}

fn second_capture_replaces_the_countdown(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let out = rig.daemon.cli(&["capture", "--delay", "30"]);
    check!(out.status.success(), "capture --delay: {}", complaint(&out));
    settle();
    check!(
        rig.daemon.status() == Some(true),
        "it does not say that it is counting"
    );
    rig.freeze()?;
    rig.escape()
}

fn countdown_can_be_cancelled(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let waiting = rig
        .daemon
        .start_cli(&["capture", "--screen", "--delay", "30", "--save"]);
    // The button at the end of the bar, wherever the bar is.
    let list = rig.screens.clone();
    let mut bar = None;
    wait_until(PATIENCE, || {
        bar = list.iter().find(|screen| !rig.is_top_clear(screen));
        bar.is_some()
    });
    let bar = bar.ok_or("there is no countdown on any screen")?;
    settle();
    let (x, y) = bar.at(f64::from(bar.w) / 2.0 + 148.0, 34.0);
    rig.me.move_to(x, y);
    pause(150);
    rig.me.click();
    let out = waiting.finish(Duration::from_secs(3));
    check!(!out.status.success(), "a cancelled capture ended well");
    check!(
        complaint(&out).contains("cancelled"),
        "it said: {}",
        complaint(&out)
    );
    check!(
        wait_until(PATIENCE, || list
            .iter()
            .all(|screen| rig.is_top_clear(screen))),
        "the countdown stayed on screen"
    );
    check!(
        rig.daemon.saved_files().is_empty(),
        "it was captured all the same"
    );
    Ok(())
}

fn region_to_stdout(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let screen = rig.screen(0);
    for (how, mods, code) in [("Enter", 0, key::ENTER), ("Ctrl+S", CTRL, key::S)] {
        // Where there is nothing but the screen to choose.
        let (x, y) = screen.at(20.0, 20.0);
        rig.me.move_to(x, y);
        let capture = rig.daemon.start_cli(&["capture", "-o", "-"]);
        check!(
            rig.wait_marked(&screen),
            "{how}: the overlay never appeared"
        );
        check!(
            rig.daemon.status() == Some(true),
            "{how}: another process than the daemon froze the screens"
        );
        rig.select(&screen, (200.0, 150.0), (700.0, 450.0));
        rig.me.chord(mods, code);
        let out = capture.finish(PATIENCE);
        check!(out.status.success(), "{how}: {}", complaint(&out));
        let img = picture(&out.stdout).map_err(|e| format!("{how}: {e}"))?;
        check!(
            img.dimensions() == (500, 300),
            "{how}: it is {:?}, selected 500x300",
            img.dimensions()
        );
        matches_desktop(&img, &screen, 200, 150).map_err(|e| format!("{how}: {e}"))?;
        check!(rig.wait_clear(), "{how}: the overlay stayed on screen");
    }
    check!(rig.daemon.saved_files().is_empty(), "it was saved as well");
    Ok(())
}

/// Whoever wants it printed may want it somewhere else as well.
fn printed_and_copied(binary: &Path, home: &Home) -> Result<(), String> {
    let rig = Rig::new(binary, home, "");
    let is_a_screen = |img: &image::RgbaImage| {
        let mut screens = rig.screens.iter();
        screens.any(|screen| matches_desktop(img, screen, 0, 0).is_ok())
    };
    for (args, saved) in [
        (&["capture", "--screen", "-o", "-"][..], 0),
        (&["capture", "--screen", "--copy", "-o", "-"], 0),
        (&["capture", "--screen", "--save", "-o", "-"], 1),
    ] {
        clear_clipboard();
        let out = rig.daemon.cli(args);
        check!(out.status.success(), "{args:?}: {}", complaint(&out));
        check!(
            is_a_screen(&picture(&out.stdout)?),
            "{args:?} printed something else than a screen"
        );
        let files = rig.daemon.saved_files();
        check!(files.len() == saved, "{args:?} saved {files:?}");
        if let Some(file) = files.first() {
            let name = file.to_string_lossy();
            check!(
                complaint(&out).contains(&*name),
                "it does not say that it is in {name}: {}",
                complaint(&out)
            );
        }
        if args.contains(&"--copy") {
            let copied = clipboard_png(PATIENCE).ok_or("nothing was copied")?;
            check!(is_a_screen(&copied), "it copied something else");
        }
    }
    Ok(())
}

/// What goes wrong besides does not cost whoever reads it the picture.
fn printed_although_not_saved(binary: &Path, home: &Home) -> Result<(), String> {
    let taken = home.join("taken");
    fs::write(&taken, "").map_err(|err| err.to_string())?;
    let rig = Rig::new(binary, home, &format!("[general]\nsave_dir = {taken:?}\n"));
    for args in [
        &["capture", "--screen", "--save", "-o", "-"][..],
        &["capture", "--screen", "--save", "--delay", "1", "-o", "-"],
    ] {
        let out = rig.daemon.start_cli(args).finish(Duration::from_secs(10));
        check!(
            out.status.code() == Some(1) && complaint(&out).contains("taken"),
            "{args:?} ended with {}: {}",
            out.status,
            complaint(&out)
        );
        let image = picture(&out.stdout).map_err(|err| format!("{args:?}: {err}"))?;
        let mut screens = rig.screens.iter();
        check!(
            screens.any(|screen| matches_desktop(&image, screen, 0, 0).is_ok()),
            "{args:?} printed something else than a screen"
        );
    }
    Ok(())
}

/// Whoever was to read it may be gone by the time somebody has chosen it.
fn nobody_reads_the_picture(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let screen = rig.screen(0);
    let (x, y) = screen.at(20.0, 20.0);
    rig.me.move_to(x, y);
    let capture = rig.daemon.start_cli_unread(&["capture", "-o", "-"]);
    check!(rig.wait_marked(&screen), "the overlay never appeared");
    rig.select(&screen, (200.0, 150.0), (700.0, 450.0));
    rig.me.tap(key::ENTER);
    let img = clipboard_png(PATIENCE);
    let out = capture.finish(Duration::from_secs(10));
    let img = img.ok_or_else(|| format!("what was chosen is lost: {}", complaint(&out)))?;
    check!(
        img.dimensions() == (500, 300),
        "copied {:?}, selected 500x300",
        img.dimensions()
    );
    matches_desktop(&img, &screen, 200, 150)?;
    check!(
        out.status.code() == Some(1) && complaint(&out).contains("Copied instead"),
        "it ended with {}: {}",
        out.status,
        complaint(&out)
    );

    // Where it went is only told. It is no failure when nobody listens.
    let args = ["capture", "--screen", "--save", "--oneshot"];
    let out = rig.daemon.start_cli_unread(&args).finish(PATIENCE);
    check!(
        out.status.success(),
        "{args:?} ended with {}: {}",
        out.status,
        complaint(&out)
    );
    let saved = rig.daemon.saved_files();
    check!(saved.len() == 1, "it was saved as {saved:?}");
    Ok(())
}

fn asked_file_of_another_kind(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let screen = rig.screen(0);
    let (jpeg, gif) = (rig.file("asked.jpg"), rig.file("asked.gif"));
    let out = rig.daemon.cli(&["capture", "-o", &gif.to_string_lossy()]);
    check!(
        !out.status.success() && complaint(&out).contains("not gif"),
        "it said: {}",
        complaint(&out)
    );
    let capture = rig
        .daemon
        .start_cli(&["capture", "-o", &jpeg.to_string_lossy()]);
    check!(rig.wait_frozen().is_some(), "the overlay never appeared");
    rig.select(&screen, (200.0, 150.0), (700.0, 450.0));
    rig.me.tap(key::ENTER);
    let out = capture.finish(PATIENCE);
    check!(out.status.success(), "capture -o: {}", complaint(&out));
    check!(
        String::from_utf8_lossy(&out.stdout).trim() == jpeg.to_string_lossy(),
        "it printed {:?}",
        out.stdout
    );
    let bytes = std::fs::read(&jpeg).map_err(|e| e.to_string())?;
    check!(bytes.starts_with(b"\xff\xd8"), "it is not a JPEG");
    Ok(())
}

fn cancelled_capture_says_so(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    for (args, fails) in [(&["capture", "--save"][..], true), (&["capture"], false)] {
        let capture = rig.daemon.start_cli(args);
        check!(rig.wait_frozen().is_some(), "the overlay never appeared");
        rig.escape()?;
        let out = capture.finish(PATIENCE);
        check!(
            out.status.success() != fails,
            "{args:?} ended with {}: {}",
            out.status,
            complaint(&out)
        );
    }
    Ok(())
}

fn errors_without_a_daemon(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::alone(binary, home);
    let notes = rig.file("notes.txt");
    std::fs::write(&notes, "not a picture").map_err(|e| e.to_string())?;
    let notes = notes.to_string_lossy();
    for (args, reason) in [
        (&["pin", "/nowhere/a.png"][..], "/nowhere/a.png"),
        (&["edit", &notes], "not an image"),
        (&["record", "-o", "/tmp/a.webm"], "a.webm"),
        (&["record", "--stop"], "not running"),
        (&["scroll", "--cancel"], "not running"),
        (&["scroll", "-o", "-"], "to a file or to the clipboard"),
        (&["status"], "not running"),
        (&["capture", "--last"], "no region to repeat"),
        (&["capture", "--screen", "-o", "/tmp/a.gif"], "not gif"),
    ] {
        let out = rig.daemon.cli(args);
        let said = complaint(&out);
        check!(
            !out.status.success() && said.contains(reason),
            "{args:?} ended with {}: {said}",
            out.status
        );
    }
    let capture = rig.daemon.start_cli(&["capture", "--save"]);
    check!(rig.wait_frozen().is_some(), "the overlay never appeared");
    rig.me.tap(key::ESC);
    let out = capture.finish(PATIENCE);
    check!(
        !out.status.success() && complaint(&out).contains("cancelled"),
        "it said: {}",
        complaint(&out)
    );
    Ok(())
}

fn double_press_without_a_daemon(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::alone(binary, home);
    let mut pressed: Vec<_> = (0..2).map(|_| rig.daemon.start_cli(&["capture"])).collect();
    check!(rig.wait_frozen().is_some(), "the overlay never appeared");
    check!(
        wait_until(PATIENCE, || pressed
            .iter_mut()
            .map(Started::is_running)
            .filter(|running| *running)
            .count()
            == 1),
        "both opened, or none"
    );
    rig.me.tap(key::ESC);
    check!(
        wait_until(PATIENCE, || pressed
            .iter_mut()
            .all(|veil| !veil.is_running())),
        "one never left"
    );
    check!(rig.wait_clear(), "an overlay stayed on screen");
    Ok(())
}

/// The daemon can start while a command holds its place, and the capture goes on.
fn daemon_takes_over(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::alone(binary, home);
    let capture = rig
        .daemon
        .start_cli(&["capture", "-o", &rig.file("a.png").to_string_lossy()]);
    check!(rig.wait_frozen().is_some(), "the overlay never appeared");
    rig.daemon.begin();
    check!(
        wait_until(PATIENCE, || rig.daemon.status() == Some(false)),
        "the daemon does not answer in its place"
    );
    let out = rig.daemon.cli(&["daemon"]);
    check!(
        out.status.code() == Some(75),
        "a second daemon ended with {}: {}",
        out.status,
        complaint(&out)
    );
    let screen = rig.screen(0);
    rig.select(&screen, (200.0, 150.0), (700.0, 450.0));
    rig.me.tap(key::ENTER);
    let out = capture.finish(PATIENCE);
    check!(
        out.status.success(),
        "the capture that was open: {}",
        complaint(&out)
    );
    check!(rig.file("a.png").exists(), "it was not saved");
    Ok(())
}

/// What another command is refused does not make a failure of what Veil runs for.
fn command_does_not_fail_for_another(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::alone(binary, home);
    let screen = rig.screen(0);
    let capture = rig.daemon.start_cli(&["capture"]);
    check!(rig.wait_frozen().is_some(), "the overlay never appeared");
    let out = rig.daemon.cli(&["record", "--stop"]);
    check!(
        !out.status.success() && complaint(&out).contains("nothing is being recorded"),
        "record --stop ended with {}: {}",
        out.status,
        complaint(&out)
    );
    rig.select(&screen, (200.0, 150.0), (700.0, 450.0));
    rig.me.tap(key::ENTER);
    check!(clipboard_png(PATIENCE).is_some(), "nothing was copied");
    let out = capture.finish(Duration::from_secs(15));
    check!(
        out.status.success(),
        "the capture ended with {}: {}",
        out.status,
        complaint(&out)
    );
    Ok(())
}

/// A command that reads the screen by itself has nothing of the daemon's in its picture.
fn picture_beside_the_daemon(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let screen = rig.screen(0);
    let file = rig.file("screen.png");
    let name = file.to_string_lossy();
    let to_file = ["capture", "--screen", "--oneshot", "-o", &name];
    for args in [&["capture", "--screen", "-o", "-"][..], &to_file] {
        copy_region(&mut rig, &screen, (100, 100), (400, 300))?;
        check!(
            wait_until(PATIENCE, || rig.has_notice(&screen)),
            "there is no notice to be left out"
        );
        let out = rig.daemon.cli(args);
        check!(out.status.success(), "{args:?}: {}", complaint(&out));
        let bytes = if args.contains(&"-") {
            out.stdout
        } else {
            fs::read(&file).map_err(|err| err.to_string())?
        };
        matches_desktop(&picture(&bytes)?, &screen, 0, 0).map_err(|e| format!("{args:?}: {e}"))?;
    }

    rig.freeze()?;
    let out = rig.daemon.cli(&["capture", "--screen", "-o", "-"]);
    check!(
        !out.status.success() && complaint(&out).contains("already open"),
        "over the frozen screens it ended with {}: {}",
        out.status,
        complaint(&out)
    );
    rig.escape()
}

/// What is wrong in the settings is found by the capture that reads them. It is told when that is
/// over, and also when there is something to tell of the capture itself.
fn mistake_found_by_a_capture(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let screen = rig.screen(0);
    let settings = rig.file(".config/veil/config.toml");
    let make_a_mistake = |value: &str| {
        let text = format!("[general]\njpeg_quality = {value}\n");
        fs::write(&settings, text).map_err(|err| err.to_string())
    };
    make_a_mistake("\"best\"")?;
    rig.freeze()?;
    settle();
    check!(
        !rig.tells_a_mistake(&screen),
        "it is told over the frozen screen"
    );
    rig.escape()?;
    check!(
        wait_until(PATIENCE, || rig.tells_a_mistake(&screen)),
        "nobody was told after nothing was captured"
    );

    make_a_mistake("[7]")?;
    copy_region(&mut rig, &screen, (100, 100), (400, 300))?;
    check!(
        wait_until(PATIENCE, || rig.has_notice(&screen)),
        "the copy is not told"
    );
    check!(
        !rig.tells_a_mistake(&screen),
        "the copy has to wait for the mistake"
    );
    check!(
        wait_until(Duration::from_secs(10), || rig.tells_a_mistake(&screen)),
        "nobody was told after something was copied"
    );
    Ok(())
}

/// Whoever asks once more does not want to go on waiting for what they asked before.
fn asking_again_begins_anew(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let list = rig.screens.clone();
    let is_counting = |rig: &mut Rig| list.iter().any(|screen| !rig.is_top_clear(screen));
    let capture = |seconds| ["capture", "--screen", "--save", "--delay", seconds];
    let first = rig.daemon.start_cli(&capture("60"));
    check!(
        wait_until(PATIENCE, || is_counting(&mut rig)),
        "there is no countdown on any screen"
    );
    let second = rig.daemon.start_cli(&capture("2"));
    let out = first.finish(Duration::from_secs(1));
    check!(
        !out.status.success() && complaint(&out).contains("cancelled"),
        "the first ended with {}: {}",
        out.status,
        complaint(&out)
    );
    check!(
        wait_until(Duration::from_secs(1), || is_counting(&mut rig)),
        "the second counts down unseen"
    );
    let out = second.finish(PATIENCE);
    check!(out.status.success(), "the second: {}", complaint(&out));
    let saved = rig.daemon.saved_files();
    check!(saved.len() == 1, "it saved {saved:?}");
    let shot = image::open(&saved[0]).map_err(|err| err.to_string())?;
    let shot = shot.to_rgba8();
    let taken = list
        .iter()
        .find(|screen| matches_desktop(&shot, screen, 0, 0).is_ok());
    check!(taken.is_some(), "the countdown is in the picture");
    Ok(())
}

/// Whoever presses a shortcut has no terminal to read in how it went.
fn shortcut_without_a_daemon(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::alone(binary, home);
    let screen = rig.screen(0);
    let (x, y) = screen.at(300.0, 300.0);
    rig.me.move_to(x, y);
    let capture = rig.daemon.start_cli(&["capture", "--screen"]);
    let image = clipboard_png(PATIENCE).ok_or("nothing was copied")?;
    check!(
        wait_until(PATIENCE, || rig.has_notice(&screen)),
        "nobody is told"
    );
    let taken = rig
        .screens
        .iter()
        .find(|screen| matches_desktop(&image, screen, 0, 0).is_ok());
    check!(taken.is_some(), "what was copied is not what a screen had");
    let out = capture.finish(Duration::from_secs(10));
    check!(out.status.success(), "it ended with {}", complaint(&out));
    check!(rig.wait_clear(), "the notice stayed on screen");

    // Whoever is after the picture is not kept waiting for a notice to go.
    let out = rig.daemon.start_cli(&["capture", "--screen", "--copy"]);
    let out = out.finish(Duration::from_secs(2));
    check!(out.status.success(), "with --copy: {}", complaint(&out));
    Ok(())
}

/// Begin to scroll from the capture that `args` ask for.
pub(super) fn scroll_from(
    rig: &mut Rig,
    screen: &Screen,
    args: &[&str],
) -> Result<Started, String> {
    let (x, y) = screen.at(20.0, 20.0);
    rig.me.move_to(x, y);
    let capture = rig.daemon.start_cli(args);
    check!(rig.wait_marked(screen), "the overlay never appeared");
    rig.select(screen, (200.0, 150.0), (700.0, 450.0));
    rig.me.chord(CTRL, key::L);
    let is_scrolling = || rig.daemon.report().is_some_and(|report| report.scrolling);
    check!(wait_until(PATIENCE, is_scrolling), "it never began");
    Ok(capture)
}

/// What is scrolled from a capture goes where the capture was to go.
fn long_page_to_stdout(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::alone(binary, home);
    let screen = rig.screen(0);
    let begin = |rig: &mut Rig| scroll_from(rig, &screen, &["capture", "-o", "-"]);
    let capture = begin(&mut rig)?;
    let out = rig.daemon.cli(&["scroll"]);
    check!(out.status.success(), "scroll: {}", complaint(&out));
    let out = capture.finish(PATIENCE);
    check!(out.status.success(), "it ended with {}", complaint(&out));
    let image = picture(&out.stdout)?;
    check!(
        image.dimensions() == (500, 300),
        "it is {:?}, and nothing scrolled",
        image.dimensions()
    );
    matches_desktop(&image, &screen, 200, 150)?;

    let capture = begin(&mut rig)?;
    let out = rig.daemon.cli(&["scroll", "--cancel"]);
    check!(out.status.success(), "scroll --cancel: {}", complaint(&out));
    let out = capture.finish(PATIENCE);
    check!(
        !out.status.success() && out.stdout.is_empty() && complaint(&out).contains("cancelled"),
        "thrown away, it ended with {}: {}",
        out.status,
        complaint(&out)
    );
    Ok(())
}

/// What is changed in the settings is not lost with the pin of the command that had opened them.
fn settings_outlive_the_pin(binary: &Path, home: &Home) -> Result<(), String> {
    const TITLE: &str = "Veil Settings";
    let rig = Rig::alone(binary, home);
    let file = painted(&rig, "card.png", 300, 200)?;
    let mut pin = rig.daemon.start_cli(&["pin", &file]);
    let is_pinned = || rig.daemon.report().is_some_and(|report| report.pins == 1);
    check!(wait_until(PATIENCE, is_pinned), "there is no pin");
    let out = rig.daemon.cli(&["settings"]);
    check!(out.status.success(), "settings: {}", complaint(&out));
    let is_open = || has_window(TITLE);
    check!(wait_until(PATIENCE, is_open), "there is no window");
    let out = rig.daemon.cli(&["pin", "--close-all"]);
    check!(out.status.success(), "pin --close-all: {}", complaint(&out));
    settle();
    settle();
    check!(
        is_open() && pin.is_running(),
        "the settings went with the pin"
    );
    close_window(TITLE);
    check!(
        wait_until(PATIENCE, || !pin.is_running()),
        "it stays with nothing on screen"
    );
    Ok(())
}
