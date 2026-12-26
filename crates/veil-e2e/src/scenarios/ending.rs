//! What is asked of a Veil that is about to begin something, or about to end.

use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::Duration;

use veil_ipc::{Request, Response};

use super::failures::{RECORDER, is_a_file, is_recording};
use super::images::painted;
use super::media::{QUIET_AND_PLAIN, SAVED_WITHIN, found, record};
use super::together::{is_a_screen, with_a_bar};
use super::{Check, settle};
use crate::desk::{key, pause};
use crate::rig::{PATIENCE, Rig};
use crate::session::{Home, swaymsg};
use crate::veil::{Cli, Daemon, Started, complaint, wait_until};

pub const ALL: &[(&str, Check)] = &[
    ("recording-stopped-while-it-starts", stopped_while_it_starts),
    ("recording-ended-by-leaving", ended_by_leaving),
    ("place-of-one-that-ended", place_of_one_that_ended),
    ("captures-while-the-daemon-ends", while_the_daemon_ends),
    ("bar-comes-back-after-scrolling", comes_back_after_scrolling),
    ("daemon-begins-before-a-recording", daemon_begins_before),
];

/// The path that a command printed.
fn printed(out: &Output) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(&out.stdout).trim())
}

/// What the scenario waits for, which its fake program makes.
fn has_come(mark: &Path) -> Result<(), String> {
    let has_come = wait_until(SAVED_WITHIN, || mark.exists());
    check!(has_come, "there is no {}", mark.display());
    Ok(())
}

/// Whoever stops it by then waits for its file like anybody else, or is told why there is none.
fn stopped_while_it_starts(binary: &Path, home: &Home) -> Result<(), String> {
    let [starts, broken] = ["starts", "broken"].map(|name| home.join(name));
    let slow = format!(
        "echo > '{}'; sleep 1.5\n[ -e '{}' ] && {{ echo no encoder >&2; exit 1; }}\n{RECORDER}",
        starts.display(),
        broken.display()
    );
    let cli = Cli::new(binary, home).with_fake("wf-recorder", &slow);
    let rig = Rig::of(home, Daemon::start(cli, QUIET_AND_PLAIN));
    let clip = rig.file("clip.mp4");
    let args = ["record", "-o", &clip.to_string_lossy()];

    let recording = rig.daemon.start_cli(&args);
    has_come(&starts)?;
    let stops = [(); 2].map(|()| rig.daemon.start_cli(&["record", "--stop"]));
    for stop in stops {
        let out = stop.finish(SAVED_WITHIN);
        check!(out.status.success(), "record --stop: {}", complaint(&out));
        check!(printed(&out) == clip, "it printed {:?}", printed(&out));
        check!(is_a_file(&clip), "it says so before there is a file");
    }
    let out = recording.finish(PATIENCE);
    check!(out.status.success(), "record: {}", complaint(&out));
    check!(!is_recording(&rig), "it goes on recording");

    let _ = std::fs::remove_file(&starts);
    std::fs::write(&broken, "").map_err(|err| err.to_string())?;
    let recording = rig.daemon.start_cli(&args);
    has_come(&starts)?;
    let stop = rig.daemon.start_cli(&["record", "--stop"]);
    for command in [recording, stop] {
        let out = command.finish(SAVED_WITHIN);
        check!(
            !out.status.success() && complaint(&out).contains("no encoder"),
            "it never began, and a command ended with {}: {}",
            out.status,
            complaint(&out)
        );
    }
    Ok(())
}

/// A recorder that takes a while to end, and a recording it has begun into the file.
fn slow_to_end(binary: &Path, home: &Home) -> Result<(Rig, PathBuf), String> {
    let slow = RECORDER.replace("exit 0", "sleep 2; exit 0");
    let cli = Cli::new(binary, home).with_fake("wf-recorder", &slow);
    let rig = Rig::of(home, Daemon::start(cli, QUIET_AND_PLAIN));
    let clip = rig.file("clip.mp4");
    record(&rig, &clip, &[])?;
    settle();
    Ok((rig, clip))
}

fn is_saving(rig: &Rig) -> bool {
    rig.daemon.report().is_some_and(|report| report.saving)
}

/// Whoever comes to end a recording that ends already is told where it is. Nobody wants another.
fn ended_by_leaving(binary: &Path, home: &Home) -> Result<(), String> {
    let (mut rig, clip) = slow_to_end(binary, home)?;
    let stop = rig.daemon.start_cli(&["stop"]);
    check!(
        wait_until(PATIENCE, || is_saving(&rig)),
        "it goes on recording"
    );
    let commands = [&["record"][..], &["record", "--stop"]];
    let commands = commands.map(|args| (args, rig.daemon.start_cli(args)));
    for (args, command) in commands {
        let out = command.finish(SAVED_WITHIN);
        check!(
            out.status.success() && printed(&out) == clip,
            "{args:?} ended with {}, and printed {:?}: {}",
            out.status,
            printed(&out),
            complaint(&out)
        );
    }
    let out = stop.finish(SAVED_WITHIN);
    check!(out.status.success(), "stop: {}", complaint(&out));
    check!(is_a_file(&clip), "there is no recording");
    check!(
        rig.daemon.wait_exit(PATIENCE).is_some(),
        "the daemon did not end"
    );
    check!(rig.daemon.report().is_none(), "another Veil goes on");
    Ok(())
}

/// Somebody else may have its place at once, and stay there. Whoever waits for its end does not
/// wait for them.
fn place_of_one_that_ended(binary: &Path, home: &Home) -> Result<(), String> {
    let (rig, clip) = slow_to_end(binary, home)?;
    let file = painted(&rig, "card.png", 300, 200)?;
    let stop = rig.daemon.start_cli(&["stop"]);
    check!(
        wait_until(PATIENCE, || is_saving(&rig)),
        "it goes on recording"
    );
    let mut pin = rig.daemon.start_cli(&["pin", &file]);
    let out = stop.finish(Duration::from_secs(10));
    check!(out.status.success(), "stop: {}", complaint(&out));
    check!(is_a_file(&clip), "there is no recording");
    let is_pinned = || rig.daemon.report().is_some_and(|report| report.pins == 1);
    check!(
        wait_until(PATIENCE, is_pinned) && pin.is_running(),
        "there is no pin"
    );
    let out = rig.daemon.cli(&["pin", "--close-all"]);
    check!(out.status.success(), "pin --close-all: {}", complaint(&out));
    let out = pin.finish(PATIENCE);
    check!(out.status.success(), "pin: {}", complaint(&out));
    Ok(())
}

/// A GIF that takes so long to be made that everything else happens before it is, and the command
/// that waits for it.
fn slow_gif(binary: &Path, home: &Home, seconds: u32) -> Result<(Rig, PathBuf, Started), String> {
    let is_made = home.join("is-made");
    let slow = format!(
        "case \"$*\" in *palettegen*) echo > '{}'; sleep {seconds} ;; esac; exec {} \"$@\"",
        is_made.display(),
        found("ffmpeg")?
    );
    let cli = Cli::new(binary, home).with_fake("ffmpeg", &slow);
    let rig = Rig::of(home, Daemon::start(cli, QUIET_AND_PLAIN));
    let gif = rig.file("one.gif");
    record(&rig, &gif, &["--gif", "--region", "300,200,320x240"])?;
    pause(500);
    let ending = rig.daemon.start_cli(&["record", "--stop"]);
    has_come(&is_made)?;
    Ok((rig, gif, ending))
}

/// It takes as long as its last file does. Meanwhile nobody waits for it but the next daemon.
fn while_the_daemon_ends(binary: &Path, home: &Home) -> Result<(), String> {
    let (mut rig, gif, ending) = slow_gif(binary, home, 10)?;
    let screen = rig.screen(0);
    with_a_bar(&mut rig)?;
    check!(
        matches!(
            rig.daemon.send(&Request::GiveWay),
            Some(Response::Error { .. })
        ),
        "the resident daemon gave up its place before stop"
    );
    let stop = rig.daemon.start_cli(&["stop"]);
    check!(
        wait_until(PATIENCE, || matches!(
            rig.daemon.send(&Request::GiveWay),
            Some(Response::Accepted)
        )),
        "the daemon did not start shutting down while the GIF was being made"
    );
    let next = rig.daemon.start_cli(&["daemon"]);

    let shot = rig.file("shot.png");
    let out = rig
        .daemon
        .cli(&["capture", "--screen", "-o", &shot.to_string_lossy()]);
    check!(out.status.success(), "capture: {}", complaint(&out));
    let shot = image::open(&shot).map_err(|err| err.to_string())?;
    check!(
        is_a_screen(&rig, &shot.to_rgba8()),
        "the bar is in the picture"
    );

    let (x, y) = screen.at(20.0, 20.0);
    rig.me.move_to(x, y);
    let mut capture = rig.daemon.start_cli(&["capture"]);
    check!(
        rig.wait_marked(&screen) || rig.wait_marked(&screen),
        "the overlay never appeared"
    );
    rig.me.tap(key::ESC);
    check!(
        wait_until(PATIENCE, || !capture.is_running()),
        "it goes on after Escape"
    );

    let out = ending.finish(SAVED_WITHIN);
    check!(
        out.status.success() && is_a_file(&gif),
        "the GIF: {}",
        complaint(&out)
    );
    let out = stop.finish(SAVED_WITHIN);
    check!(out.status.success(), "stop: {}", complaint(&out));
    let is_next = || {
        let report = rig.daemon.report();
        report.is_some_and(|report| report.pid == next.pid())
    };
    check!(
        wait_until(PATIENCE, is_next),
        "nobody came after it: {}",
        complaint(&next.finish(Duration::ZERO))
    );
    let out = rig.daemon.cli(&["stop"]);
    check!(out.status.success(), "stop: {}", complaint(&out));
    Ok(())
}

/// It was lent to a scrolling capture by a file that is still being made.
fn comes_back_after_scrolling(binary: &Path, home: &Home) -> Result<(), String> {
    let (mut rig, gif, ending) = slow_gif(binary, home, 10)?;
    with_a_bar(&mut rig)?;
    for args in [&["scroll"][..], &["scroll", "--cancel"]] {
        let out = rig.daemon.cli(args);
        check!(out.status.success(), "{args:?}: {}", complaint(&out));
        settle();
    }
    let bar = with_a_bar(&mut rig).map_err(|err| format!("afterwards {err}"))?;
    let (x, y) = bar.at(f64::from(bar.w) / 2.0 + 148.0, 34.0);
    rig.me.move_to(x, y);
    settle();
    rig.me.click();
    let out = ending.finish(PATIENCE);
    check!(
        !out.status.success() && complaint(&out).contains("no GIF was made"),
        "it is not the button to call it off: {}",
        complaint(&out)
    );
    check!(!is_a_file(&gif), "there is a GIF");
    Ok(())
}

/// The commands go to the daemon from then on, and nothing but the bar is left to end it with.
fn daemon_begins_before(binary: &Path, home: &Home) -> Result<(), String> {
    let starts = home.join("starts");
    let recorder = format!("echo > '{}'\n{RECORDER}", starts.display());
    let cli = Cli::new(binary, home).with_fake("wf-recorder", &recorder);
    let mut rig = Rig::of(home, Daemon::none(cli, QUIET_AND_PLAIN));
    swaymsg(&format!("output {} disable", rig.screen(1).name));
    settle();
    rig.look_around();
    let clip = rig.file("clip.mp4");
    let recording = rig
        .daemon
        .start_cli(&["record", "-o", &clip.to_string_lossy()]);
    // It counts down, since there will be no bar when nothing comes between.
    with_a_bar(&mut rig)?;
    check!(!starts.exists(), "it began at once");
    rig.daemon.begin();
    has_come(&starts)?;
    settle();
    check!(!is_recording(&rig), "it is the daemon that records");
    let bar = with_a_bar(&mut rig)?;
    let (x, y) = bar.at(f64::from(bar.w) / 2.0 + 148.0, 34.0);
    rig.me.move_to(x, y);
    settle();
    rig.me.click();
    let out = recording.finish(SAVED_WITHIN);
    check!(
        out.status.success() && printed(&out) == clip && is_a_file(&clip),
        "record: {}",
        complaint(&out)
    );
    Ok(())
}
