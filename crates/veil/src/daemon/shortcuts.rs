//! Global shortcuts, which on Windows Veil takes itself.

use std::sync::{Arc, Mutex};

use veil_core::config::HotkeysConfig;
use veil_core::shortcut::Shortcut;
use veil_ipc::{CaptureRequest, CaptureTarget, Request};
use veil_platform::windows::GlobalShortcuts;

use super::{Daemon, background, lock};

#[derive(Default)]
pub struct Shortcuts(Mutex<Held>);

#[derive(Default)]
struct Held {
    shortcuts: Option<GlobalShortcuts>,
    problems: Vec<String>,
}

impl Shortcuts {
    /// Take the ones in `config` instead of the ones there are. What is wrong with those that could
    /// not be had is told, a line for each.
    pub fn take(&self, daemon: &Arc<Daemon>, config: &HotkeysConfig) -> Vec<String> {
        let mut held = lock(&self.0);
        // The old ones have to be free before the new ones can be taken.
        *held = Held::default();
        if !config.enabled {
            return Vec::new();
        }
        let (wanted, mut problems) = wanted(config);
        let requests: Vec<Request> = wanted
            .iter()
            .map(|(_, _, request)| request.clone())
            .collect();
        let shortcuts = wanted.iter().map(|(_, shortcut, _)| *shortcut).collect();
        let daemon = Arc::clone(daemon);
        let taken = GlobalShortcuts::take(shortcuts, move |pressed| {
            let Some(request) = requests.get(pressed).cloned() else {
                return;
            };
            let daemon = Arc::clone(&daemon);
            background(move || {
                daemon.answer(request, false);
            });
        });
        match taken {
            Ok((shortcuts, taken)) => {
                held.shortcuts = Some(shortcuts);
                for ((what, shortcut, _), taken) in wanted.iter().zip(taken) {
                    if let Err(err) = taken {
                        problems.push(problem(what, shortcut, &err));
                    }
                }
            }
            Err(err) => problems.push(format!("no shortcut works: {err}")),
        }
        held.problems.clone_from(&problems);
        problems
    }

    /// Have none until they are taken again.
    pub fn let_go(&self) {
        lock(&self.0).shortcuts = None;
    }

    /// What was wrong with the ones that could not be had.
    pub fn problems(&self) -> Vec<String> {
        lock(&self.0).problems.clone()
    }
}

type Wanted = (&'static str, Shortcut, Request);

/// The shortcuts in `config` with what each is for, and what is wrong with the ones that are none.
fn wanted(config: &HotkeysConfig) -> (Vec<Wanted>, Vec<String>) {
    let capture = |target| {
        Request::Capture(CaptureRequest {
            target,
            ..CaptureRequest::default()
        })
    };
    let all = [
        ("Region", &config.capture, capture(CaptureTarget::Region)),
        ("Screen", &config.screen, capture(CaptureTarget::Screen)),
        ("Window", &config.window, capture(CaptureTarget::Window)),
        ("Pin", &config.pin, Request::PinClipboard),
        ("Restore pins", &config.restore_pins, Request::RestorePins),
    ];
    let mut wanted: Vec<Wanted> = Vec::new();
    let mut problems = Vec::new();
    for (what, text, request) in all {
        match Shortcut::parse(text) {
            Ok(None) => {}
            Ok(Some(shortcut)) => match wanted.iter().find(|(_, other, _)| *other == shortcut) {
                Some((other, _, _)) => {
                    problems.push(problem(what, &shortcut, &format!("{other} has it already")));
                }
                None => wanted.push((what, shortcut, request)),
            },
            Err(err) => problems.push(problem(what, text, &err)),
        }
    }
    (wanted, problems)
}

fn problem(what: &str, shortcut: &dyn std::fmt::Display, reason: &dyn std::fmt::Display) -> String {
    format!("{what}, {shortcut}: {reason}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_that_are_none_are_told_and_the_others_kept() {
        let config = HotkeysConfig {
            capture: "Ctrl+Shift+F9".into(),
            screen: "shift + ctrl + f9".into(),
            window: "S".into(),
            pin: String::new(),
            restore_pins: "Ctrl+Alt+Hyper".into(),
            ..HotkeysConfig::default()
        };
        let (wanted, problems) = wanted(&config);
        assert_eq!(wanted.len(), 1);
        assert_eq!(wanted[0].0, "Region");
        assert_eq!(
            problems,
            [
                "Screen, Ctrl+Shift+F9: Region has it already",
                "Window, S: add Ctrl, Alt or Win: nobody could type with S any more",
                "Restore pins, Ctrl+Alt+Hyper: there is no key called “Hyper”",
            ]
        );
    }

    #[test]
    fn the_shortcuts_veil_comes_with_are_fine() {
        let (wanted, problems) = wanted(&HotkeysConfig::default());
        assert_eq!((wanted.len(), problems.len()), (5, 0));
    }
}
