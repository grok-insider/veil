//! The icon in the system tray, which also tells what is going on.

use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use rune::tray::{Tray, TrayEvent, TrayItem, TraySpec};
use veil_ipc::{CaptureRequest, CaptureTarget, Request};
use veil_platform::KeyboardOwner;

use super::{Daemon, lock, windows};
use crate::theme;

/// What goes on for a while and can be ended from the tray.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Doing {
    Nothing,
    Recording,
    Scrolling,
}

impl Doing {
    fn tooltip(self) -> &'static str {
        match self {
            Self::Nothing => "Veil — Freeze-first screenshots and recording",
            Self::Recording => "Veil — Recording · click to stop",
            Self::Scrolling => "Veil — Scrolling capture · click to finish",
        }
    }

    fn menu(self) -> Vec<TrayItem> {
        let now = match self {
            Self::Nothing => vec![],
            Self::Recording => vec![
                TrayItem::action("end", "Stop Recording"),
                TrayItem::Separator,
            ],
            Self::Scrolling => vec![
                TrayItem::action("end", "Finish Scrolling Capture"),
                TrayItem::action("cancel-scroll", "Cancel Scrolling Capture"),
                TrayItem::Separator,
            ],
        };
        let always = [
            TrayItem::action("capture-region", "Capture Region"),
            TrayItem::action("capture-last", "Capture Last Region"),
            TrayItem::action("capture-screen", "Capture Screen"),
            TrayItem::action("capture-window", "Capture Window"),
        ];
        let begin = (self == Self::Nothing).then(|| TrayItem::action("record", "Record Screen"));
        let rest = [
            TrayItem::Separator,
            TrayItem::action("pin-clipboard", "Pin Clipboard"),
            TrayItem::action("edit-clipboard", "Edit Clipboard…"),
            TrayItem::action("restore-pins", "Restore Click-Through Pins"),
            TrayItem::action("close-pins", "Close All Pins"),
            TrayItem::Separator,
            TrayItem::action("trim-last", "Trim Video / GIF…"),
            TrayItem::action("show-last", "Show Last Saved"),
            TrayItem::action("settings", "Settings…"),
            TrayItem::Separator,
            TrayItem::action("quit", "Quit Veil"),
        ];
        now.into_iter()
            .chain(always)
            .chain(begin)
            .chain(rest)
            .collect()
    }
}

/// Whether `item` of the menu has a picture taken of the screens, or many.
fn takes_a_picture(item: &str) -> bool {
    item == "record" || item.starts_with("capture-")
}

/// Put the icon in the tray unless it is there already.
pub fn show(daemon: &Arc<Daemon>) {
    let mut tray = lock(&daemon.tray);
    if tray.is_some() {
        return;
    }
    let spec = TraySpec::new(crate::APP_ID, "Veil", theme::tray_icon(false))
        .tooltip(Doing::Nothing.tooltip())
        .menu(Doing::Nothing.menu());
    let chosen = {
        let daemon = Arc::clone(daemon);
        move |event| {
            let item = match event {
                TrayEvent::Activate { .. } => "click".to_string(),
                TrayEvent::Menu(item) => item,
                _ => return,
            };
            daemon.work_on(move |daemon| daemon.do_from_tray(&item));
        }
    };
    match Tray::new(spec, chosen) {
        Ok(new) => *tray = Some(new),
        Err(err) => veil_platform::complain!("no tray icon: {err}"),
    }
}

impl Daemon {
    /// Whether there is an icon to click. Some desktops have no tray, and it takes a moment to find
    /// out when the icon is new. Not on the UI thread.
    pub fn has_tray(&self) -> bool {
        const LIMIT: Duration = Duration::from_millis(400);
        const TRY_EVERY: Duration = Duration::from_millis(20);
        let began = Instant::now();
        loop {
            let shown = match &*lock(&self.tray) {
                None => return false,
                Some(tray) => tray.host_shown(),
            };
            match shown {
                Some(shown) => return shown,
                None if began.elapsed() > LIMIT => return false,
                None => thread::sleep(TRY_EVERY),
            }
        }
    }

    /// Have the tray tell what is going on. Without a daemon it is only there meanwhile.
    pub fn show_in_tray(self: &Arc<Self>, doing: Doing) {
        if doing == Doing::Nothing && self.errand.is_some() {
            drop(lock(&self.tray).take());
            return;
        }
        show(self);
        if let Some(tray) = &*lock(&self.tray) {
            tray.set_menu(doing.menu());
            tray.set_tooltip(doing.tooltip());
            if let Err(err) = tray.set_icon(theme::tray_icon(doing == Doing::Recording)) {
                veil_platform::complain!("the tray icon could not be changed: {err}");
            }
        }
    }

    fn do_from_tray(self: &Arc<Self>, item: &str) {
        const OPENS_A_WINDOW: [&str; 6] = [
            "click",
            "capture-region",
            "edit-clipboard",
            "trim-last",
            "show-last",
            "settings",
        ];
        if !OPENS_A_WINDOW.contains(&item) {
            // The menu took the keyboard, and would keep it.
            KeyboardOwner::now().give_it_back();
        }
        let capture = |target| {
            Request::Capture(CaptureRequest {
                target,
                ..CaptureRequest::default()
            })
        };
        let request = match item {
            // The icon may be a moment behind what is really going on.
            "click" if self.ends_with_a_click() => return,
            "end" => {
                self.end_what_goes_on();
                return;
            }
            "cancel-scroll" => {
                self.cancel_or_call_off_scroll();
                return;
            }
            "click" | "capture-region" => capture(CaptureTarget::Region),
            "capture-last" => capture(CaptureTarget::Last),
            "capture-screen" => capture(CaptureTarget::Screen),
            "capture-window" => capture(CaptureTarget::Window),
            "record" => Request::Record(Default::default()),
            "pin-clipboard" => Request::PinClipboard,
            "edit-clipboard" => Request::Edit { path: None },
            "restore-pins" => Request::RestorePins,
            "close-pins" => Request::CloseAllPins,
            "trim-last" => {
                let last = lock(&self.last_saved).clone();
                let path = last.filter(|path| windows::can_be_trimmed(path));
                Request::Trim { path }
            }
            "show-last" => return self.show_last_saved(),
            "settings" => Request::Settings,
            "quit" => Request::Shutdown,
            _ => return,
        };
        if takes_a_picture(item) {
            // The menu would be in it.
            thread::sleep(veil_platform::menu_fade());
        }
        self.answer(request, false);
    }

    /// End whatever goes on for a while, if anything does. Some click such an icon twice, and the
    /// second click is not for the frozen screens.
    fn ends_with_a_click(self: &Arc<Self>) -> bool {
        const TWICE: Duration = Duration::from_millis(500);
        let mut ended = lock(&self.ended_with_a_click);
        if self.end_what_goes_on() {
            *ended = Some(Instant::now());
            return true;
        }
        ended.is_some_and(|ended| ended.elapsed() < TWICE)
    }

    fn show_last_saved(self: &Arc<Self>) {
        const TITLE: &str = "Show Last Saved";
        let last = lock(&self.last_saved).clone();
        let shown = match last {
            Some(path) if path.exists() => {
                veil_platform::show_in_folder(&path).map_err(|err| err.to_string())
            }
            Some(path) => Err(format!("{} is not there any more", path.display())),
            None => Err("nothing has been saved yet".into()),
        };
        if let Err(reason) = shown {
            self.warn(false, TITLE, &reason);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(doing: Doing) -> Vec<String> {
        let items = doing.menu().into_iter();
        items
            .filter_map(|item| match item {
                TrayItem::Action { id, .. } => Some(id),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_menu_ends_what_goes_on_and_begins_nothing_else_like_it() {
        let has = |doing, id: &str| ids(doing).iter().any(|item| item == id);
        assert!(has(Doing::Nothing, "record") && !has(Doing::Nothing, "end"));
        for busy in [Doing::Recording, Doing::Scrolling] {
            assert_eq!(ids(busy)[0], "end");
            assert!(!has(busy, "record") && has(busy, "capture-region"));
        }
        assert!(has(Doing::Scrolling, "cancel-scroll"));
        assert!(!has(Doing::Recording, "cancel-scroll"));
    }

    #[test]
    fn only_pictures_wait_until_the_menu_is_gone() {
        let mut waiting = ids(Doing::Nothing);
        waiting.retain(|item| takes_a_picture(item));
        assert_eq!(
            waiting,
            [
                "capture-region",
                "capture-last",
                "capture-screen",
                "capture-window",
                "record"
            ]
        );
        assert!(!takes_a_picture("click"), "there was no menu");
    }
}
