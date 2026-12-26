//! Things that fail.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::direct::picture;
use super::everyday::copy_region;
use super::images::{PAINT, painted};
use super::{Check, settle};
use crate::desk::{CTRL, key, pause};
use crate::rig::{PATIENCE, Rig, Screen, clear_clipboard, clipboard_png, matches_desktop};
use crate::session::Home;
use crate::veil::{Cli, Daemon, complaint, wait_until};

pub const ALL: &[(&str, Check)] = &[
    ("save-into-a-locked-folder", save_into_a_locked_folder),
    ("copy-that-fails-is-saved", copy_that_fails_is_saved),
    ("record-and-stop", record_and_stop),
    ("record-without-a-daemon", record_without_a_daemon),
    ("recorder-dies", recorder_dies),
    ("told-to-end-while-recording", told_to_end_while_recording),
    ("scroll-from-the-keyboard", scroll_from_the_keyboard),
    ("no-gpu", no_gpu),
    ("terminal-closed", terminal_closed),
    ("gpu-lost-between-captures", gpu_lost_between_captures),
    ("gpu-lost-while-choosing", gpu_lost_while_choosing),
    ("gpu-lost-with-a-pin", gpu_lost_with_a_pin),
    ("gpu-lost-while-recording", gpu_lost_while_recording),
    ("gpu-away-for-a-while", gpu_away_for_a_while),
    ("gpu-that-stays-away", gpu_that_stays_away),
    (
        "pin-that-cannot-be-shown-is-copied",
        pin_that_cannot_be_shown_is_copied,
    ),
];

fn save_into_a_locked_folder(binary: &Path, home: &Home) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let locked = home.join("locked");
    std::fs::create_dir(&locked).map_err(|e| e.to_string())?;
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555))
        .map_err(|e| e.to_string())?;
    let mut rig = Rig::new(binary, home, &format!("[general]\nsave_dir = {locked:?}\n"));
    let screen = rig.screen(0);
    rig.freeze()?;
    rig.select(&screen, (200.0, 150.0), (700.0, 450.0));
    rig.me.chord(CTRL, key::S);
    let img = clipboard_png(PATIENCE);
    let _ = std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755));
    let img = img.ok_or_else(|| format!("the capture was lost; log: {}", rig.daemon.log_text()))?;
    check!(
        img.dimensions() == (500, 300),
        "copied {:?}, selected 500x300",
        img.dimensions()
    );
    check!(
        rig.daemon.log_text().contains("could not write"),
        "nobody was told why: {}",
        rig.daemon.log_text()
    );
    Ok(())
}

fn copy_that_fails_is_saved(binary: &Path, home: &Home) -> Result<(), String> {
    let cli = Cli::new(binary, home).with_fake("wl-copy", "exit 1");
    // One that stays does the copying itself.
    let mut rig = Rig::of(home, Daemon::none(cli, ""));
    let screen = rig.screen(0);
    let capture = rig.daemon.start_cli(&["capture"]);
    check!(rig.wait_frozen().is_some(), "the overlay never appeared");
    rig.select(&screen, (200.0, 150.0), (700.0, 450.0));
    rig.me.tap(key::ENTER);
    // It leaves once there has been time to read what went wrong.
    let out = capture.finish(Duration::from_secs(15));
    check!(
        rig.daemon.saved_files().len() == 1,
        "the capture was lost: {}",
        complaint(&out)
    );
    check!(
        !out.status.success() && complaint(&out).contains("could not copy"),
        "nobody was told: {}",
        complaint(&out)
    );
    Ok(())
}

/// Stands in for the program that records, which needs more than this compositor has: the file that
/// it is given open has a whole minute in it from the start, so that it is never behind.
pub(super) const RECORDER: &str = r#"ffmpeg -v error -f lavfi -i color=red:size=64x64:rate=10:duration=60 -pix_fmt yuv420p -f matroska pipe:1 >&0 < /dev/null
trap 'exit 0' INT TERM
echo "Output #0"
while kill -0 $TESTS 2> /dev/null; do sleep 1 & wait $!; done"#;

pub(super) fn is_recording(rig: &Rig) -> bool {
    rig.daemon
        .report()
        .is_some_and(|report| report.recording.is_some())
}

pub(super) fn is_a_file(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|file| file.len() > 500)
}

fn record_and_stop(binary: &Path, home: &Home) -> Result<(), String> {
    let cli = Cli::new(binary, home).with_fake("wf-recorder", RECORDER);
    let mut rig = Rig::of(home, Daemon::start(cli, ""));
    let clip = rig.file("made/up/clip.mp4");
    let out = rig.daemon.cli(&["record", "-o", &clip.to_string_lossy()]);
    check!(
        out.status.success() && is_recording(&rig),
        "record: {}",
        complaint(&out)
    );
    settle();
    let out = rig.daemon.cli(&["record", "--stop"]);
    check!(out.status.success(), "record --stop: {}", complaint(&out));
    check!(
        wait_until(PATIENCE, || is_a_file(&clip)),
        "there is no recording: {}",
        rig.daemon.log_text()
    );
    check!(!is_recording(&rig), "it says it is still recording");
    let out = rig.daemon.cli(&["record", "--stop"]);
    check!(
        !out.status.success(),
        "stopped a recording that is not there"
    );
    // The next capture has nothing of the bar or the notice in it.
    rig.freeze()?;
    rig.escape()
}

fn record_without_a_daemon(binary: &Path, home: &Home) -> Result<(), String> {
    let cli = Cli::new(binary, home).with_fake("wf-recorder", RECORDER);
    let rig = Rig::of(home, Daemon::none(cli, ""));
    let clip = rig.file("clip.mp4");
    let recording = rig
        .daemon
        .start_cli(&["record", "-o", &clip.to_string_lossy()]);
    check!(
        wait_until(PATIENCE, || is_recording(&rig)),
        "nothing is recorded: {}",
        complaint(&recording.finish(Duration::ZERO))
    );
    settle();
    let out = rig.daemon.cli(&["record", "--stop"]);
    check!(out.status.success(), "record --stop: {}", complaint(&out));
    let out = recording.finish(PATIENCE);
    check!(out.status.success(), "record: {}", complaint(&out));
    check!(
        String::from_utf8_lossy(&out.stdout).trim() == clip.to_string_lossy(),
        "it printed {:?}",
        out.stdout
    );
    check!(is_a_file(&clip), "there is no recording");
    Ok(())
}

fn recorder_dies(binary: &Path, home: &Home) -> Result<(), String> {
    let cli =
        Cli::new(binary, home).with_fake("wf-recorder", "sleep 0.7; echo no encoder >&2; exit 1");
    let mut rig = Rig::of(home, Daemon::start(cli, ""));
    let clip = rig.file("clip.mp4");
    let out = rig.daemon.cli(&["record", "-o", &clip.to_string_lossy()]);
    check!(
        !out.status.success() && complaint(&out).contains("no encoder"),
        "record: {}",
        complaint(&out)
    );
    check!(!is_recording(&rig), "it says it is recording");
    check!(!clip.exists(), "it left an empty file");
    rig.freeze()?;
    rig.escape()
}

fn told_to_end_while_recording(binary: &Path, home: &Home) -> Result<(), String> {
    let cli = Cli::new(binary, home).with_fake("wf-recorder", RECORDER);
    let mut rig = Rig::of(home, Daemon::start(cli, ""));
    let clip = rig.file("clip.mp4");
    let out = rig.daemon.cli(&["record", "-o", &clip.to_string_lossy()]);
    check!(out.status.success(), "record: {}", complaint(&out));
    settle();
    rig.daemon.terminate();
    let status = rig
        .daemon
        .wait_exit(Duration::from_secs(8))
        .ok_or("the daemon did not end")?;
    check!(
        status.success(),
        "the daemon ended with {status}: {}",
        rig.daemon.log_text()
    );
    check!(
        is_a_file(&clip),
        "the recording was lost: {}",
        rig.daemon.log_text()
    );
    Ok(())
}

fn scroll_from_the_keyboard(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let page = rig.file("page.png");
    let scrolling = |rig: &Rig| rig.daemon.report().is_some_and(|report| report.scrolling);
    let out = rig.daemon.cli(&["scroll", "-o", &page.to_string_lossy()]);
    check!(
        out.status.success() && scrolling(&rig),
        "scroll: {}",
        complaint(&out)
    );
    settle();
    let out = rig.daemon.cli(&["record", "--stop"]);
    check!(
        !out.status.success() && scrolling(&rig),
        "record --stop ended the scrolling capture"
    );
    let out = rig.daemon.cli(&["capture"]);
    check!(
        !out.status.success() && scrolling(&rig),
        "the screens were frozen over a scrolling capture"
    );
    // Whatever there is to say about that waits, or it would be in the picture.
    settle();
    let out = rig.daemon.cli(&["scroll"]);
    check!(
        out.status.success() && !scrolling(&rig),
        "scroll again: {}",
        complaint(&out)
    );
    check!(
        wait_until(PATIENCE, || is_a_file(&page)),
        "there is no picture: {}",
        rig.daemon.log_text()
    );
    let img = image::open(&page).map_err(|e| e.to_string())?.to_rgba8();
    let screen = rig
        .screens
        .iter()
        .find(|screen| matches_desktop(&img, screen, 0, 0).is_ok());
    check!(
        screen.is_some(),
        "the picture, {:?}, is not what the screen had",
        img.dimensions()
    );

    let out = rig
        .daemon
        .cli(&["scroll", "-o", &rig.file("other.png").to_string_lossy()]);
    check!(out.status.success(), "scroll: {}", complaint(&out));
    let out = rig.daemon.cli(&["scroll", "--cancel"]);
    check!(
        out.status.success() && !scrolling(&rig),
        "scroll --cancel: {}",
        complaint(&out)
    );
    settle();
    check!(
        !rig.file("other.png").exists(),
        "a cancelled scrolling capture was saved"
    );
    rig.freeze()?;
    rig.escape()
}

/// The command where there is no graphics card.
fn without_a_card(binary: &Path, home: &Home) -> Cli {
    Cli::new(binary, home)
        .with("VK_DRIVER_FILES", "/nowhere.json")
        .with("VEIL_ALL_GPU_DRIVERS", "1")
}

/// Without a graphics card there is nothing to draw with, but the pictures can still be taken.
fn no_gpu(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::of(home, Daemon::start(without_a_card(binary, home), ""));
    let out = rig.daemon.cli(&["capture"]);
    check!(out.status.success(), "capture: {}", complaint(&out));
    if rig.wait_frozen().is_some() {
        // Something else drew them.
        rig.escape()?;
    } else {
        check!(
            rig.wait_idle(),
            "busy with screens that nobody can see: {}",
            rig.daemon.log_text()
        );
        check!(
            rig.daemon.log_text().contains("could not be shown"),
            "nobody was told: {}",
            rig.daemon.log_text()
        );
        check!(rig.wait_clear(), "the screens stayed frozen");
    }
    let shot = rig.daemon.cli(&["capture", "--screen", "-o", "-"]);
    check!(
        shot.status.success(),
        "capture --screen: {}",
        complaint(&shot)
    );
    picture(&shot.stdout).map(drop)
}

/// Nobody reads any more what the daemon says. Without a graphics card Rune has something to say
/// as well.
fn terminal_closed(binary: &Path, home: &Home) -> Result<(), String> {
    let (daemon, terminal) = Daemon::in_a_terminal(without_a_card(binary, home), "");
    let mut rig = Rig::of(home, daemon);
    drop(terminal);
    let out = rig.daemon.cli(&["record", "--stop"]);
    check!(
        !out.status.success() && complaint(&out).contains("nothing is being recorded"),
        "record --stop ended with {}: {}",
        out.status,
        complaint(&out)
    );
    let out = rig.daemon.cli(&["capture"]);
    check!(out.status.success(), "capture: {}", complaint(&out));
    if rig.wait_frozen().is_some() {
        rig.escape()?;
    }
    check!(
        rig.wait_idle() && rig.daemon.is_alive(),
        "the daemon ended with its terminal"
    );
    check!(rig.wait_clear(), "the screens stayed frozen");
    Ok(())
}

/// The graphics card of a scenario, which can go away. That is the work of a Vulkan layer,
/// `lose_gpu.rs`.
struct Card {
    lost: PathBuf,
    gone: PathBuf,
}

impl Card {
    /// Everything on it is lost, as when its driver starts again or the computer slept.
    fn lose(&self) -> Result<(), String> {
        std::fs::write(&self.lost, "").map_err(|e| e.to_string())
    }

    /// The same, and it cannot be used until it comes back.
    fn go_away(&self) -> Result<(), String> {
        std::fs::write(&self.gone, "").map_err(|e| e.to_string())?;
        self.lose()
    }

    fn come_back(&self) -> Result<(), String> {
        std::fs::remove_file(&self.gone).map_err(|e| e.to_string())
    }
}

fn with_a_card_to_lose(cli: Cli, home: &Home) -> Result<(Rig, Card), String> {
    let harness = std::env::current_exe().map_err(|e| e.to_string())?;
    let library = ["deps/libveil_lose_gpu.so", "libveil_lose_gpu.so"]
        .map(|name| harness.with_file_name(name))
        .into_iter()
        .find(|file| file.exists())
        .ok_or("libveil_lose_gpu.so is not next to veil-e2e")?;
    let folder = home.join("layers");
    std::fs::create_dir(&folder).map_err(|e| e.to_string())?;
    let about = serde_json::json!({
        "file_format_version": "1.2.0",
        "layer": {
            "name": "VK_LAYER_VEIL_lose_gpu",
            "type": "GLOBAL",
            "library_path": library,
            "api_version": "1.4.0",
            "implementation_version": "1",
            "description": "Loses the graphics card",
        },
    });
    std::fs::write(folder.join("lose_gpu.json"), about.to_string()).map_err(|e| e.to_string())?;
    let card = Card {
        lost: home.join("lost"),
        gone: home.join("gone"),
    };
    let cli = cli
        .with("VK_ADD_LAYER_PATH", folder)
        .with("VK_INSTANCE_LAYERS", "VK_LAYER_VEIL_lose_gpu")
        .with("VEIL_LOSE_GPU", &card.lost)
        .with("VEIL_NO_GPU", &card.gone);
    Ok((Rig::of(home, Daemon::start(cli, "")), card))
}

fn gpu_lost_between_captures(binary: &Path, home: &Home) -> Result<(), String> {
    let (mut rig, card) = with_a_card_to_lose(Cli::new(binary, home), home)?;
    let screen = rig.screen(0);
    for turn in 0..=3 {
        let img = copy_region(&mut rig, &screen, (200, 150), (700, 450))
            .map_err(|why| format!("lost {turn} times: {why}; {}", rig.daemon.log_text()))?;
        matches_desktop(&img, &screen, 200, 150)?;
        card.lose()?;
    }
    Ok(())
}

/// What was done on the frozen screens is still there afterwards.
fn gpu_lost_while_choosing(binary: &Path, home: &Home) -> Result<(), String> {
    let (mut rig, card) = with_a_card_to_lose(Cli::new(binary, home), home)?;
    let screen = rig.screen(1);
    for turn in 1..=3 {
        clear_clipboard();
        rig.freeze()?;
        rig.select(&screen, (300.0, 250.0), (700.0, 450.0));
        card.lose()?;
        // Outside of the region: Hyprland leaves the pointer in the picture of a screen without a
        // cable.
        move_about(&mut rig, &screen);
        settle();
        let list = rig.screens.clone();
        check!(
            wait_until(PATIENCE, || list.iter().all(|screen| rig.is_frozen(screen))),
            "time {turn}: the screens are not frozen any more; {}",
            rig.daemon.log_text()
        );
        settle();
        rig.me.tap(key::ENTER);
        let img = clipboard_png(PATIENCE)
            .ok_or_else(|| format!("time {turn}: nothing was copied; {}", rig.daemon.log_text()))?;
        check!(
            img.dimensions() == (400, 200),
            "time {turn}: copied {:?}, selected 400x200",
            img.dimensions()
        );
        matches_desktop(&img, &screen, 300, 250)?;
        check!(
            rig.wait_idle() && rig.wait_clear(),
            "time {turn}: the screens stayed frozen"
        );
        settle();
    }
    Ok(())
}

fn gpu_lost_with_a_pin(binary: &Path, home: &Home) -> Result<(), String> {
    let (mut rig, card) = with_a_card_to_lose(Cli::new(binary, home), home)?;
    let file = painted(&rig, "pin.png", 400, 300)?;
    let out = rig.daemon.cli(&["pin", &file]);
    check!(out.status.success(), "pin: {}", complaint(&out));
    let screen = rig.screen(0);
    let is_there = |rig: &mut Rig| wait_until(PATIENCE, || rig.count(&screen, PAINT) > 100_000);
    check!(is_there(&mut rig), "the pin was never seen");
    for turn in 1..=3 {
        card.lose()?;
        // It is drawn again when the pointer goes over it.
        rig.me.move_to(900.0, 900.0);
        rig.me.glide_to(300.0, 250.0, 10);
        rig.me.glide_to(900.0, 900.0, 10);
        settle();
        settle();
        check!(
            is_there(&mut rig),
            "lost {turn} times: the pin is gone; {}",
            rig.daemon.log_text()
        );
        let pins = rig.daemon.report().map(|report| report.pins);
        check!(pins == Some(1), "there should be one pin: {pins:?}");
        // One loss right after another counts as a card that does not come back.
        pause(1500);
    }
    Ok(())
}

/// The bar is what a recording is stopped with.
fn gpu_lost_while_recording(binary: &Path, home: &Home) -> Result<(), String> {
    let cli = Cli::new(binary, home).with_fake("wf-recorder", RECORDER);
    let (mut rig, card) = with_a_card_to_lose(cli, home)?;
    let clip = rig.file("clip.mp4");
    let out = rig.daemon.cli(&["record", "-o", &clip.to_string_lossy()]);
    check!(
        out.status.success() && is_recording(&rig),
        "record: {}",
        complaint(&out)
    );
    let list = rig.screens.clone();
    let mut bar = None;
    let mut is_there = |rig: &mut Rig| {
        wait_until(PATIENCE, || {
            bar = list.iter().find(|screen| !rig.is_top_clear(screen));
            bar.is_some()
        })
    };
    check!(is_there(&mut rig), "there is no bar on any screen");
    card.lose()?;
    // It is drawn again when the time on it changes.
    pause(2500);
    check!(
        is_there(&mut rig),
        "the bar is gone; {}",
        rig.daemon.log_text()
    );
    let bar = bar.expect("it was just found");
    let (x, y) = bar.at(f64::from(bar.w) / 2.0 + 148.0, 34.0);
    rig.me.move_to(x, y);
    pause(150);
    rig.me.click();
    check!(
        wait_until(PATIENCE, || is_a_file(&clip) && !is_recording(&rig)),
        "its button does not stop it; {}",
        rig.daemon.log_text()
    );
    Ok(())
}

/// How long the screens are asked to come back.
const LONG: Duration = Duration::from_secs(16);

/// Nothing is drawn, and so nothing noticed, until something changes.
fn move_about(rig: &mut Rig, screen: &Screen) {
    let (x, y) = screen.at(900.0, 650.0);
    rig.me.glide_to(x, y, 5);
}

/// The driver of a card that comes back needs a while.
fn gpu_away_for_a_while(binary: &Path, home: &Home) -> Result<(), String> {
    let (mut rig, card) = with_a_card_to_lose(Cli::new(binary, home), home)?;
    let screen = rig.screen(1);
    rig.freeze()?;
    rig.select(&screen, (300.0, 250.0), (700.0, 450.0));
    card.go_away()?;
    move_about(&mut rig, &screen);
    pause(2500);
    check!(
        rig.daemon.status() == Some(true),
        "it gave up too soon; {}",
        rig.daemon.log_text()
    );
    card.come_back()?;
    let list = rig.screens.clone();
    check!(
        wait_until(LONG, || list.iter().all(|screen| rig.is_frozen(screen))),
        "the screens did not come back; {}",
        rig.daemon.log_text()
    );
    settle();
    rig.me.tap(key::ENTER);
    let img = clipboard_png(PATIENCE).ok_or("nothing was copied")?;
    check!(
        img.dimensions() == (400, 200),
        "copied {:?}, selected 400x200",
        img.dimensions()
    );
    matches_desktop(&img, &screen, 300, 250)?;
    check!(
        rig.wait_idle() && rig.wait_clear(),
        "the screens stayed frozen"
    );
    Ok(())
}

/// Nobody can choose anything on screens that cannot be drawn.
fn gpu_that_stays_away(binary: &Path, home: &Home) -> Result<(), String> {
    let (mut rig, card) = with_a_card_to_lose(Cli::new(binary, home), home)?;
    let screen = rig.screen(0);
    rig.freeze()?;
    card.go_away()?;
    move_about(&mut rig, &screen);
    check!(
        wait_until(LONG, || rig.daemon.status() == Some(false)),
        "busy with screens that nobody can see; {}",
        rig.daemon.log_text()
    );
    check!(rig.wait_clear(), "the screens stayed frozen");
    card.come_back()?;
    rig.freeze()
        .map_err(|why| format!("once it was back: {why}"))?;
    rig.escape()
}

/// What was chosen is nowhere else.
fn pin_that_cannot_be_shown_is_copied(binary: &Path, home: &Home) -> Result<(), String> {
    let (mut rig, card) = with_a_card_to_lose(Cli::new(binary, home), home)?;
    let screen = rig.screen(0);
    rig.freeze()?;
    rig.select(&screen, (200.0, 150.0), (700.0, 450.0));
    card.go_away()?;
    rig.me.chord(CTRL, key::P);
    let img = clipboard_png(LONG)
        .ok_or_else(|| format!("what was chosen is lost; {}", rig.daemon.log_text()))?;
    check!(
        img.dimensions() == (500, 300),
        "copied {:?}, selected 500x300",
        img.dimensions()
    );
    matches_desktop(&img, &screen, 200, 150)?;
    check!(
        wait_until(PATIENCE, || rig.daemon.log_text().contains("Could not pin")),
        "nobody was told: {}",
        rig.daemon.log_text()
    );
    let pins = rig.daemon.report().map(|report| report.pins);
    check!(pins == Some(0), "the daemon has {pins:?} pins");
    card.come_back()
}
