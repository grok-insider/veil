//! `veil setup`: the shortcuts of the whole desktop, and Veil started with the session.
//!
//! Nothing is said to work before the compositor and systemd have confirmed it, and what they do
//! not accept is put back as it was.

#[cfg(target_os = "linux")]
mod compositor;
#[cfg(target_os = "linux")]
mod files;
#[cfg(target_os = "linux")]
mod service;
#[cfg(target_os = "linux")]
mod shortcuts;

use veil_core::{HotkeyAction, HotkeysConfig};

#[cfg(target_os = "linux")]
use compositor::Compositor;
#[cfg(target_os = "linux")]
use shortcuts::give;
#[cfg(target_os = "linux")]
pub use shortcuts::sync;

/// How the shortcuts come to be known to this desktop.
pub enum Shortcuts {
    /// Veil takes them itself.
    Taken,
    /// They go in a file, for the compositor of this name.
    Written(&'static str),
    /// Only the person can add them, which this says how.
    ByHand(String),
}

#[cfg(target_os = "linux")]
pub fn shortcuts_here() -> Shortcuts {
    let compositor = Compositor::detect();
    if Compositor::WITH_FILES.contains(&compositor) {
        Shortcuts::Written(compositor.label())
    } else {
        Shortcuts::ByHand(shortcuts::advice(compositor))
    }
}

/// What can be put on keys on this desktop.
#[cfg(target_os = "linux")]
pub fn actions_here() -> Vec<HotkeyAction> {
    Compositor::detect().actions()
}

/// Give this desktop the shortcuts, and say how that went.
#[cfg(target_os = "linux")]
pub fn give_here(hotkeys: &HotkeysConfig) -> Result<String, String> {
    give(Compositor::detect(), hotkeys, false)
}

/// Do what `veil setup` was asked to, and say what came of it.
#[cfg(target_os = "linux")]
pub fn run_cli(compositor: Option<&str>, dry_run: bool, uninstall: bool) -> Result<(), String> {
    let compositor = Compositor::named(compositor.unwrap_or("auto"))?;
    let systemd = service::Systemd::of_the_user()?;
    let done = if uninstall {
        [
            shortcuts::take(compositor, dry_run),
            systemd.remove(dry_run),
        ]
    } else {
        let config = crate::daemon::certain_config()?;
        [
            give(compositor, &config.hotkeys, dry_run),
            systemd.add(dry_run),
        ]
    };
    let mut problems = Vec::new();
    for done in done {
        match done {
            Ok(done) => veil_platform::say!("{}", done.trim_end()),
            Err(problem) => problems.push(problem),
        }
    }
    if problems.is_empty() {
        return Ok(());
    }
    Err(problems.join("\nveil: "))
}

/// Windows gives shortcuts to the program that asks for them, which Veil does whenever it runs.
#[cfg(target_os = "windows")]
pub fn run_cli(_compositor: Option<&str>, dry_run: bool, uninstall: bool) -> Result<(), String> {
    crate::autostart::set_up(dry_run, uninstall)
}

#[cfg(target_os = "windows")]
pub fn shortcuts_here() -> Shortcuts {
    Shortcuts::Taken
}

#[cfg(target_os = "windows")]
pub fn actions_here() -> Vec<HotkeyAction> {
    HotkeyAction::ALL.to_vec()
}

#[cfg(target_os = "windows")]
pub fn give_here(_hotkeys: &HotkeysConfig) -> Result<String, String> {
    Err("Veil takes the shortcuts itself on Windows, whenever it runs".into())
}

#[cfg(target_os = "windows")]
pub fn sync(_hotkeys: &HotkeysConfig, _is_choice: bool) -> Result<Option<String>, String> {
    Ok(None)
}
