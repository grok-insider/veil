//! The configuration, and the programs around Veil.

use std::io::Read;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};

use super::everyday::{copy_region, save_region};
use super::images::painted;
use super::{Check, settle};
use crate::desk::{key, pause};
use crate::rig::{PATIENCE, Rig, clipboard_png};
use crate::session::{Home, Sway};
use crate::veil::{Cli, Daemon, complaint, wait_until};

pub const ALL: &[(&str, Check)] = &[
    ("bad-config-value-keeps-the-rest", bad_config_value),
    ("bad-filename-template", bad_filename_template),
    ("silent-client-does-not-block", silent_client_does_not_block),
    ("daemon-survives-garbage", daemon_survives_garbage),
    (
        "clipboard-outlives-the-daemon",
        clipboard_outlives_the_daemon,
    ),
    ("stop-with-the-overlay-open", stop_with_the_overlay_open),
    ("compositor-dies", compositor_dies),
    ("many-captures-leak-nothing", many_captures_leak_nothing),
    ("mouse-movement-leaks-nothing", mouse_movement_leaks_nothing),
    ("rest-costs-nothing", rest_costs_nothing),
    ("rest-costs-nothing-without-a-card", rest_without_a_card),
];

fn bad_config_value(binary: &Path, home: &Home) -> Result<(), String> {
    let config = "[general]\nfilename_template = \"kept\"\njpeg_quality = \"high\"\n";
    let mut rig = Rig::new(binary, home, config);
    let screen = rig.screen(0);
    save_region(&mut rig, &screen, (100.0, 100.0), (400.0, 300.0))?;
    let files = rig.daemon.saved_files();
    check!(
        files
            .iter()
            .any(|f| f.file_stem().is_some_and(|s| s == "kept")),
        "one bad value threw away the rest of the config; saved {files:?}"
    );
    Ok(())
}

fn bad_filename_template(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "[general]\nfilename_template = \"100%\"\n");
    let screen = rig.screen(0);
    save_region(&mut rig, &screen, (100.0, 100.0), (500.0, 400.0))?;
    check!(
        rig.daemon.is_alive(),
        "the daemon died: {}",
        rig.daemon.log_text()
    );
    Ok(())
}

fn silent_client_does_not_block(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let mut time = || {
        let started = Instant::now();
        rig.freeze()?;
        let took = started.elapsed();
        rig.escape().map(|()| took)
    };
    // The first one of all is slower by itself.
    time()?;
    let alone = time()?;
    let hog = UnixStream::connect(veil_ipc::socket_path()).map_err(|e| e.to_string())?;
    let in_company = time()?;
    drop(hog);
    check!(
        in_company < alone + Duration::from_millis(500),
        "a client that says nothing delayed the capture: {in_company:?}, and {alone:?} without it"
    );
    Ok(())
}

fn daemon_survives_garbage(binary: &Path, home: &Home) -> Result<(), String> {
    use std::io::Write;
    let mut rig = Rig::new(binary, home, "");
    for bytes in [
        &b"\n"[..],
        b"{\n",
        b"\xff\xfe\n",
        b"{\"cmd\":\"nope\"}\n",
        &[b'a'; 70_000],
    ] {
        let mut s = UnixStream::connect(veil_ipc::socket_path()).map_err(|e| e.to_string())?;
        s.set_read_timeout(Some(Duration::from_secs(3)))
            .map_err(|e| e.to_string())?;
        let _ = s.write_all(bytes);
        let _ = s.shutdown(std::net::Shutdown::Write);
        let _ = s.read_to_end(&mut Vec::new());
    }
    check!(
        rig.daemon.is_alive(),
        "the daemon died: {}",
        rig.daemon.log_text()
    );
    rig.freeze()?;
    rig.escape()
}

fn clipboard_outlives_the_daemon(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let screen = rig.screen(0);
    let img = copy_region(&mut rig, &screen, (100, 100), (400, 300))?;
    drop(rig);
    let after =
        clipboard_png(Duration::from_secs(1)).ok_or("the copy vanished when the daemon stopped")?;
    check!(
        after == img,
        "the clipboard changed when the daemon stopped"
    );
    Ok(())
}

fn stop_with_the_overlay_open(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    rig.freeze()?;
    let out = rig.daemon.cli(&["stop"]);
    check!(
        out.status.success(),
        "veil stop: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let status = rig
        .daemon
        .wait_exit(PATIENCE)
        .ok_or("the daemon kept running after veil stop")?;
    check!(status.success(), "the daemon exited with {status}");
    check!(rig.wait_clear(), "the overlay outlived the daemon");
    Ok(())
}

/// The daemon cannot do anything without its compositor. It says that it failed, for the service to
/// be started again when there is another one.
fn compositor_dies(binary: &Path, home: &Home) -> Result<(), String> {
    for (folder, open) in [("idle", false), ("open", true)] {
        let sway = Sway::start(&home.join(folder), 1, binary).map_err(|e| e.to_string())?;
        let cli = Cli::new(binary, home)
            .with("WAYLAND_DISPLAY", &sway.display)
            .with("SWAYSOCK", &sway.orders);
        let mut daemon = Daemon::start(cli, "");
        if open {
            let out = daemon.cli(&["capture"]);
            check!(out.status.success(), "capture: {}", complaint(&out));
            let is_open = || daemon.report().is_some_and(|report| report.choosing);
            check!(wait_until(PATIENCE, is_open), "the overlay never appeared");
        }
        drop(sway);
        let status = daemon
            .wait_exit(PATIENCE)
            .ok_or_else(|| format!("{folder}: the daemon outlived its compositor"))?;
        check!(
            !status.success(),
            "{folder}: it ended as if it had been told to"
        );
    }
    Ok(())
}

fn many_captures_leak_nothing(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let screen = rig.screen(0);
    let round = |rig: &mut Rig, n: usize| -> Result<(), String> {
        for i in 0..n {
            rig.freeze().map_err(|e| format!("capture {i}: {e}"))?;
            rig.select(&screen, (300.0, 200.0), (1200.0, 900.0));
            if i % 4 == 0 {
                rig.me.tap(key::ENTER);
                check!(
                    rig.wait_idle() && rig.wait_clear(),
                    "capture {i}: stuck after copying"
                );
            } else {
                rig.escape().map_err(|e| format!("capture {i}: {e}"))?;
            }
        }
        Ok(())
    };
    round(&mut rig, 8)?;
    pause(1500);
    let (files, threads) = (rig.daemon.open_files(), rig.daemon.threads());
    let kinds = rig.daemon.open_files_by_kind();
    let mut memory = vec![rig.daemon.memory().own];
    for _ in 0..3 {
        round(&mut rig, 12)?;
        pause(1500);
        memory.push(rig.daemon.memory().own);
    }
    // Drivers and allocators take a while to settle. A leak does not settle.
    let settled = memory.windows(2).any(|pair| pair[1] < pair[0] + 2 * 1024);
    check!(
        settled,
        "memory keeps growing, in KiB after every 12 captures: {memory:?}"
    );
    check!(
        rig.daemon.open_files() <= files + 2,
        "open files went from {files} to {}: {kinds:?} -> {:?}",
        rig.daemon.open_files(),
        rig.daemon.open_files_by_kind()
    );
    check!(
        rig.daemon.threads() <= threads + 2,
        "threads went from {threads} to {}",
        rig.daemon.threads()
    );
    let zombies = rig.daemon.zombies();
    check!(zombies.is_empty(), "children never waited for: {zombies:?}");
    Ok(())
}

fn mouse_movement_leaks_nothing(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let wiggle = |rig: &mut Rig, moves: u32| -> Result<u64, String> {
        rig.freeze()?;
        rig.me.sweep(moves);
        // Whatever is still queued is somebody else's scenario.
        wait_until(Duration::from_secs(20), || {
            rig.daemon.status().is_some() && rig.daemon.is_resting()
        });
        rig.escape()?;
        pause(1000);
        Ok(rig.daemon.memory().own)
    };
    wiggle(&mut rig, 200)?;
    let before = wiggle(&mut rig, 200)?;
    let after = wiggle(&mut rig, 10_000)?;
    let grown = after.saturating_sub(before);
    check!(
        grown < 1024,
        "10 000 pointer moves left {grown} KiB behind ({before} -> {after} KiB)"
    );
    Ok(())
}

/// How long a notice about a capture stays on screen, and some more.
const NOTICE: u64 = 6000;

/// With nothing to do it takes no processor, not even now and then.
fn rests(rig: &Rig, after: &str) -> Result<(), String> {
    settle();
    let before = rig.daemon.cpu_ticks();
    pause(2000);
    let used = (rig.daemon.cpu_ticks() - before) * 10;
    check!(used <= 20, "{after}: {used} ms of processor in 2 s");
    Ok(())
}

fn rest_costs_nothing(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let screen = rig.screen(0);
    // It compiles what the graphics card needs as it starts.
    pause(2500);
    rests(&rig, "it had just started")?;
    rig.freeze()?;
    rests(&rig, "the screens were frozen")?;
    rig.select(&screen, (300.0, 250.0), (700.0, 450.0));
    rests(&rig, "a region was chosen")?;
    rig.escape()?;
    rests(&rig, "a capture was given up")?;
    copy_region(&mut rig, &screen, (200, 150), (700, 450))?;
    pause(NOTICE);
    rests(&rig, "a capture was copied")?;
    let file = painted(&rig, "pin.png", 400, 300)?;
    let out = rig.daemon.cli(&["pin", &file]);
    check!(out.status.success(), "pin: {}", complaint(&out));
    settle();
    rests(&rig, "a picture was pinned")
}

/// The same when there is nothing to draw with, and so a capture that could not be shown.
fn rest_without_a_card(binary: &Path, home: &Home) -> Result<(), String> {
    let cli = Cli::new(binary, home)
        .with("VK_DRIVER_FILES", "/nowhere.json")
        .with("VEIL_ALL_GPU_DRIVERS", "1");
    let mut rig = Rig::of(home, Daemon::start(cli, ""));
    pause(2500);
    rests(&rig, "it had just started")?;
    let out = rig.daemon.cli(&["capture"]);
    check!(out.status.success(), "capture: {}", complaint(&out));
    if rig.wait_frozen().is_some() {
        rig.escape()?;
    }
    check!(rig.wait_idle(), "it never gave the capture up");
    pause(NOTICE);
    rests(&rig, "a capture could not be shown")
}
