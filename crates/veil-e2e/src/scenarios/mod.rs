//! Things people do to a screenshot tool, and things their desktop does to it.

use std::path::Path;
use std::time::Instant;

use crate::desk::{self, pause};
use crate::rig::{clear_clipboard, last_look};
use crate::session::{Home, NeedsCompositor, is_sway, swaymsg};

type Check = fn(&Path, &Home) -> Result<(), String>;

macro_rules! check {
    ($cond:expr, $($why:tt)+) => {{
        let holds: bool = $cond;
        if !holds {
            return Err(format!($($why)+));
        }
    }};
}

mod commands;
mod core;
mod direct;
mod drawing;
mod ending;
mod everyday;
mod export;
mod failures;
mod getting_ready;
mod images;
mod integrations;
mod media;
mod names;
mod screens;
mod surroundings;
mod together;
mod windows;

/// The scenarios of every subject.
pub fn all() -> impl Iterator<Item = &'static (&'static str, Check)> {
    [
        everyday::ALL,
        getting_ready::ALL,
        surroundings::ALL,
        screens::ALL,
        direct::ALL,
        commands::ALL,
        images::ALL,
        names::ALL,
        core::ALL,
        drawing::ALL,
        failures::ALL,
        integrations::ALL,
        media::ALL,
        export::ALL,
        together::ALL,
        ending::ALL,
        windows::ALL,
    ]
    .into_iter()
    .flatten()
}

pub fn run(binary: &Path, root: &Path, filters: &[String]) -> usize {
    desk::hang_wallpaper(false);
    let (mut failed, mut left_out) = (0, 0);
    let chosen: Vec<_> = all()
        .filter(|(name, _)| filters.is_empty() || filters.iter().any(|f| name.contains(f.as_str())))
        .collect();
    for (name, check) in &chosen {
        if is_sway() {
            reset_screens();
        }
        clear_clipboard();
        let home = Home::create(root, name);
        let started = Instant::now();
        let result = match std::panic::catch_unwind(|| check(binary, &home)) {
            Ok(result) => result,
            Err(panic) => {
                if let Some(NeedsCompositor(which)) = panic.downcast_ref() {
                    left_out += 1;
                    println!("      {name} needs {which}");
                    continue;
                }
                Err(panic
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| panic.downcast_ref::<&str>().map(|s| (*s).to_string()))
                    .unwrap_or_else(|| "panicked".into()))
            }
        };
        let took = started.elapsed().as_secs_f64();
        last_look(result.is_err());
        match result {
            Ok(()) => println!("ok    {name} ({took:.1} s)"),
            Err(why) => {
                failed += 1;
                println!(
                    "FAIL  {name} ({took:.1} s)\n      {}",
                    why.trim().replace('\n', "\n      ")
                );
            }
        }
    }
    let passed = chosen.len() - failed - left_out;
    println!("\n{passed} passed, {failed} failed, {left_out} left out");
    failed
}

/// Two 2560x1440 screens side by side, awake and upright, whatever the last scenario did.
fn reset_screens() {
    let json = crate::session::swaymsg_json("get_outputs");
    let names: Vec<String> = json
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|o| Some(o["name"].as_str()?.to_string()))
        .collect();
    for name in &names {
        if name != "HEADLESS-1" && name != "HEADLESS-2" {
            swaymsg(&format!("output {name} unplug"));
        }
    }
    for (i, name) in ["HEADLESS-1", "HEADLESS-2"].iter().enumerate() {
        if names.iter().any(|n| n == name) {
            let (x, how) = (
                i * 2560,
                "enable power on scale 1 transform normal render_bit_depth 8",
            );
            swaymsg(&format!("output {name} {how} position {x} 0"));
        }
    }
    pause(150);
}

pub fn settle() {
    pause(400);
}
