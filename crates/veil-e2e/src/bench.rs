//! Latency and memory as the person at the desk experiences them.

use std::path::Path;
use std::time::{Duration, Instant};

use crate::desk::{self, key, pause};
use crate::rig::{Rig, clear_clipboard, clipboard_png};
use crate::session::Home;

/// Shortcut presses averaged per figure.
const PRESSES: usize = 12;

pub fn run(binary: &Path, root: &Path) {
    desk::hang_wallpaper(false);
    let home = Home::create(root, "bench");
    // A first run fills the driver's shader cache on disk, as any earlier day of use would have.
    let mut warm_up = Rig::new(binary, &home, "");
    if let Err(e) = warm_up.freeze().and_then(|_| warm_up.escape()) {
        return println!("FAILED: {e}");
    }
    drop(warm_up);

    let launched = Instant::now();
    let mut rig = Rig::new(binary, &home, "");
    let ready = launched.elapsed();
    pause(1500);
    let idle = rig.daemon.memory();
    let ticks = rig.daemon.cpu_ticks();
    pause(3000);
    let idle_cpu = rig.daemon.cpu_ticks() - ticks;
    let mb = |kib: u64| format!("{:.1} MB", kib as f64 / 1024.0);

    println!("{} screens, {}", rig.screens.len(), describe(&rig));
    row("daemon ready", ms(ready));
    row(
        "idle: own / resident",
        format!("{} / {}", mb(idle.own), mb(idle.rss)),
    );
    row(
        "idle: threads / open files",
        format!("{} / {}", rig.daemon.threads(), rig.daemon.open_files()),
    );
    row("idle: CPU in 3 s", format!("{} ms", idle_cpu * 10));

    match rig.freeze() {
        Ok(first) => {
            row("first press to frozen", ms(first.frozen));
            row("first press to ready", ms(first.ready));
        }
        Err(e) => return row("first press to frozen", format!("FAILED: {e}")),
    }
    let open = rig.daemon.memory();
    row(
        "overlay open: own / resident",
        format!("{} / {}", mb(open.own), mb(open.rss)),
    );
    if let Err(e) = rig.escape() {
        return row("close", format!("FAILED: {e}"));
    }

    let (mut frozen, mut ready) = (Vec::new(), Vec::new());
    for _ in 0..PRESSES {
        pause(250);
        match rig.freeze() {
            Ok(press) => {
                frozen.push(press.frozen);
                ready.push(press.ready);
            }
            Err(e) => return row("press to frozen", format!("FAILED: {e}")),
        }
        if let Err(e) = rig.escape() {
            return row("close", format!("FAILED: {e}"));
        }
    }
    row("press to frozen: median (worst)", spread(&mut frozen));
    row("press to ready: median (worst)", spread(&mut ready));

    if rig.freeze().is_ok() {
        let ticks = rig.daemon.cpu_ticks();
        let swept = rig.me.sweep(2000);
        let asked = Instant::now();
        rig.me.tap(key::ESC);
        rig.wait_idle();
        let lag = asked.elapsed();
        let cpu = (rig.daemon.cpu_ticks() - ticks) * 10;
        row(
            "2000 pointer moves: CPU / time / lag",
            format!("{cpu} ms / {} / {}", ms(swept), ms(lag)),
        );
        rig.wait_clear();
    }

    let mut copies = Vec::new();
    for _ in 0..5 {
        clear_clipboard();
        if rig.freeze().is_err() {
            break;
        }
        let screen = rig.screen(0);
        rig.select(&screen, (300.0, 200.0), (2100.0, 1200.0));
        let started = Instant::now();
        rig.me.tap(key::ENTER);
        if clipboard_png(Duration::from_secs(5)).is_none() {
            row("copy", "FAILED: nothing on the clipboard".into());
            break;
        }
        copies.push(started.elapsed());
        rig.wait_idle();
        rig.wait_clear();
    }
    row("Enter to clipboard (1800x1000)", spread(&mut copies));

    let mut shots = Vec::new();
    for _ in 0..10 {
        let started = Instant::now();
        rig.daemon.cli(&["capture", "--screen", "-o", "-"]);
        shots.push(started.elapsed());
    }
    row("capture --screen to stdout", spread(&mut shots));

    pause(2000);
    let after = rig.daemon.memory();
    row(
        "closed 2 s: own / resident",
        format!("{} / {}", mb(after.own), mb(after.rss)),
    );
    pause(10_000);
    let later = rig.daemon.memory();
    row(
        "closed 12 s: own / resident",
        format!("{} / {}", mb(later.own), mb(later.rss)),
    );
    row(
        "after: threads / open files",
        format!("{} / {}", rig.daemon.threads(), rig.daemon.open_files()),
    );
    let zombies = rig.daemon.zombies();
    if !zombies.is_empty() {
        row("zombie children", zombies.join(", "));
    }
}

fn describe(rig: &Rig) -> String {
    rig.screens
        .iter()
        .map(|s| format!("{}x{}", s.w, s.h))
        .collect::<Vec<_>>()
        .join(" + ")
}

fn row(name: &str, value: String) {
    println!("{name:<36}{value}");
}

fn ms(d: Duration) -> String {
    format!("{:.0} ms", d.as_secs_f64() * 1000.0)
}

fn spread(times: &mut [Duration]) -> String {
    times.sort();
    match (times.get(times.len() / 2), times.last()) {
        (Some(mid), Some(worst)) => format!("{} ({})", ms(*mid), ms(*worst)),
        _ => "no data".into(),
    }
}
