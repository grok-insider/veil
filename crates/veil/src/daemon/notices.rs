//! The small notice in a corner of the screen that says what became of a capture.

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use rune::{
    Align, DisplayTarget, KeyPolicy, OverlayInput, OverlayLevel, OverlayOptions, OverlayPlacement,
    OverlaySpec, Pixels, ScreenEdge,
};
use veil_core::CaptureFrame;
use veil_platform::programs::Stop;

use super::capture::LEAVE_LIMIT;
use super::corner::{After, Numbered};
use super::live::Unseen;
use super::{Daemon, background, lock, windows};
use crate::picture::pixels_within;
use crate::theme;
use crate::toast::{
    self, Press, TOAST_MOST_HEIGHT, TOAST_NAMESPACE, TOAST_SIZE, Toast, ToastButton, ToastState,
};

/// How much of the corner a notice takes at most, with its shadow, and with a panel at the edge.
pub const CORNER: (f32, f32) = (
    TOAST_SIZE.0 + 2.0 * MARGIN + PANEL,
    TOAST_MOST_HEIGHT + 2.0 * MARGIN + PANEL,
);
const MARGIN: f32 = 18.0;
const PANEL: f32 = 64.0;

/// What a notice says and what can be done from it.
#[derive(Clone, Default)]
pub struct Notice {
    title: String,
    detail: String,
    is_error: bool,
    /// Shown small, and there to be pinned.
    image: Option<Arc<CaptureFrame>>,
    thumb: Option<Pixels>,
    /// A recording to open in the trimmer.
    recording: Option<PathBuf>,
    /// A link that is not in the clipboard.
    link: Option<String>,
    /// Calls off what it tells about, which is still going on.
    under_way: Option<Stop>,
    /// It is about what this process was started for, which may be told on a terminal instead.
    is_own: bool,
    /// How long it still has to stay, when it has been there before.
    left: Option<Duration>,
}

impl Notice {
    pub fn new(title: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            detail: detail.into(),
            ..Self::default()
        }
    }

    pub fn error(title: impl Into<String>, reason: impl Into<String>) -> Self {
        Self {
            is_error: true,
            ..Self::new(title, reason)
        }
    }

    pub fn image(mut self, image: Option<Arc<CaptureFrame>>) -> Self {
        self.image = image;
        self
    }

    pub fn recording(mut self, path: PathBuf) -> Self {
        self.recording = Some(path);
        self
    }

    pub fn link(mut self, link: impl Into<String>) -> Self {
        self.link = Some(link.into());
        self
    }

    pub fn own(mut self, is_own: bool) -> Self {
        self.is_own = is_own;
        self
    }

    /// It tells about something that goes on, which `stop` calls off.
    pub fn going_on(mut self, stop: &Stop) -> Self {
        self.under_way = Some(stop.clone());
        self
    }

    /// The same once more, to stay for that long.
    pub fn for_another(mut self, left: Duration) -> Self {
        self.left = Some(left);
        self
    }

    #[cfg(test)]
    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn is_under_way(&self) -> bool {
        self.under_way.is_some()
    }

    /// Whether something is lost when nobody reads it: what went wrong, or a link that is nowhere
    /// else.
    pub fn matters(&self) -> bool {
        (self.is_error || self.link.is_some()) && !self.is_under_way()
    }

    pub fn says_the_same(&self, other: &Self) -> bool {
        let words = |notice: &Self| (notice.title.clone(), notice.detail.clone());
        words(self) == words(other) && self.link == other.link
    }

    /// How long it stays: until it is over, or for as long as it takes to read it, or to decide
    /// where there is something to be done.
    pub fn stays(&self) -> Option<Duration> {
        if self.left.is_some() {
            return self.left;
        }
        let secs = if self.under_way.is_some() {
            return None;
        } else if self.is_error {
            (4 + self.detail.chars().count() / 30).min(12) as u64
        } else if self.recording.is_some() || self.link.is_some() {
            7
        } else {
            4
        };
        Some(Duration::from_secs(secs))
    }

    /// What matters is told even to who wants no notices.
    fn is_wanted(&self, show_toast: bool) -> bool {
        show_toast || self.matters()
    }

    fn button(&self, daemon: &Arc<Daemon>) -> Option<ToastButton> {
        let trim = self.recording.clone().map(|path| ToastButton {
            label: "Trim",
            icon: &theme::ICON_TRIM,
            press: daemon.on_press(move |daemon| {
                if let Err(err) = windows::start_trimmer(Some(&path)) {
                    daemon.warn(false, "Could not open the trimmer", &err);
                }
            }),
        });
        let copy = self.link.clone().map(|link| ToastButton {
            label: "Copy link",
            icon: &theme::ICON_COPY,
            press: daemon.on_press(move |daemon| match daemon.clipboard.copy_text(&link) {
                Ok(()) => daemon.show_notice(Notice::new("Link copied", &link)),
                Err(err) => daemon.warn(false, "Could not copy the link", &err),
            }),
        });
        let pin = self.image.clone().map(|image| ToastButton {
            label: "Pin",
            icon: &theme::ICON_PIN,
            press: daemon.on_press(move |daemon| daemon.pin(Arc::clone(&image), false)),
        });
        let cancel = self.under_way.clone().map(|stop| ToastButton {
            label: "Cancel",
            icon: &theme::ICON_STOP,
            press: Arc::new(move || stop.call_off()),
        });
        // There is room for one: the one that will not be there later.
        cancel.or(copy).or(trim).or(pin)
    }
}

/// Nothing of Veil is seen on the screens for as long as this is around.
pub struct Cleared {
    corner: Clear,
    /// Windows leaves these out of the pictures by itself.
    _unseen: Option<Unseen>,
}

impl Cleared {
    /// Everything but a notice may be seen again.
    pub fn but_the_corner(self) -> Clear {
        self.corner
    }
}

/// The corner stays clear for as long as this is around.
pub struct Clear(Arc<Daemon>);

impl Drop for Clear {
    fn drop(&mut self) {
        let mut corner = lock(&self.0.corner);
        if let Some(next) = corner.fill() {
            self.0.put(next);
        }
    }
}

/// Keeps the corner clear while the frozen screens are over it, where a notice would run out of time
/// or be in the way.
pub struct Sweeper {
    daemon: Arc<Daemon>,
    clear: Mutex<Option<Clear>>,
}

impl Sweeper {
    pub fn new(clear: Clear) -> Self {
        Self {
            daemon: Arc::clone(&clear.0),
            clear: Mutex::new(Some(clear)),
        }
    }

    /// The screens are out of the way for a while.
    pub fn rest(&self) {
        let clear = lock(&self.clear).take();
        drop(clear);
    }

    /// They are back. Not on the UI thread: it waits for the notice to go.
    pub fn go_on(&self) {
        let clear = self.daemon.clear_corner();
        *lock(&self.clear) = Some(clear);
    }
}

/// Something that goes on and can be called off. It is told about for as long as this is around.
pub struct UnderWay {
    daemon: Arc<Daemon>,
    number: u64,
}

impl Drop for UnderWay {
    fn drop(&mut self) {
        self.daemon.take_away(self.number);
    }
}

impl Daemon {
    /// Have nothing of Veil in what is read of the screens, until what this returns is dropped, and
    /// wait until nothing is.
    pub fn clear_screens(self: &Arc<Self>) -> Cleared {
        self.clear_all(false)
    }

    fn clear_all(self: &Arc<Self>, comes_back: bool) -> Cleared {
        const LIMIT: Duration = Duration::from_millis(200);
        let unseen = (!cfg!(target_os = "windows")).then(|| self.leave_unseen());
        let corner = self.empty_corner(comes_back);
        let unseen = unseen.map(|(unseen, is_drawn)| {
            let _ = is_drawn.recv_timeout(LIMIT);
            unseen
        });
        Cleared {
            corner,
            _unseen: unseen,
        }
    }

    /// Take the notice away and wait until it is gone, as well as what is left of the capture
    /// before. There is none until what this returns is dropped.
    pub fn clear_corner(self: &Arc<Self>) -> Clear {
        self.empty_corner(false)
    }

    /// The same, for a notice that `comes_back` for the time it had left, even if it only says what
    /// has been done.
    fn empty_corner(self: &Arc<Self>, comes_back: bool) -> Clear {
        const LIMIT: Duration = Duration::from_millis(300);
        if self.screens.is_leaving() {
            self.turn.wait_until_none(LEAVE_LIMIT);
        }
        let gone = {
            let mut corner = lock(&self.corner);
            corner.empty(comes_back).then(|| {
                let (gone, is_gone) = mpsc::channel();
                self.toast.hide();
                self.toast.after_hidden(move |state, _| {
                    state.clear();
                    let _ = gone.send(());
                });
                is_gone
            })
        };
        if let Some(is_gone) = gone {
            let _ = is_gone.recv_timeout(LIMIT);
        }
        Clear(Arc::clone(self))
    }

    /// Clear the screens for another process, until it says that it has read them, or for as long
    /// as that can take.
    pub fn step_aside(self: &Arc<Self>) {
        const READING: Duration = Duration::from_secs(2);
        let cleared = self.clear_all(true);
        let asked = Instant::now();
        lock(&self.aside).push((asked, cleared));
        let daemon = Arc::clone(self);
        background(move || {
            thread::sleep(READING);
            daemon.step_back(Some(asked));
        });
    }

    /// The process that asked at that moment has read the screens, or the one that waits longest.
    pub fn step_back(&self, asked: Option<Instant>) {
        let done = {
            let mut aside = lock(&self.aside);
            let at = aside
                .iter()
                .position(|(at, _)| asked.is_none_or(|asked| asked == *at));
            at.map(|at| aside.remove(at))
        };
        drop(done);
    }

    /// Say that something went wrong, on screen and to whoever started Veil.
    pub fn warn(self: &Arc<Self>, is_own: bool, title: &str, reason: &str) {
        self.fail(is_own, &format!("{title}: {reason}"));
        self.show_notice(Notice::error(title, reason).own(is_own));
    }

    /// The same when nothing can be drawn, which leaves it to the desktop to show.
    pub fn alarm(&self, is_own: bool, title: &str, reason: &str) {
        self.fail(is_own, &format!("{title}: {reason}"));
        if !self.is_told_on_screen(is_own) {
            return;
        }
        let (title, reason, stay) = (title.to_string(), reason.to_string(), self.stay());
        background(move || {
            if let Err(err) = veil_platform::notify(&title, &reason) {
                veil_platform::complain!("the desktop could not be asked to show it: {err}");
            }
            drop(stay);
        });
    }

    /// Say it only to whoever started Veil. A command gets it as the reason it ended, when it was
    /// about its own errand. What went wrong for another one is for that one to say.
    pub fn fail(&self, is_own: bool, reason: &str) {
        if is_own {
            *lock(&self.failure) = Some(reason.to_string());
        } else if self.errand.is_none() {
            veil_platform::complain!("{reason}");
        }
    }

    /// Not on the UI thread when it has an image, which takes a moment to be made small.
    pub fn show_notice(self: &Arc<Self>, notice: Notice) {
        if !self.tells(&notice) {
            return;
        }
        let notice = with_thumb(notice);
        let mut corner = lock(&self.corner);
        if let Some(shown) = corner.tell(notice) {
            self.put(shown);
        }
    }

    /// Tell about something that goes on, with the means to call it off, until what this returns
    /// is dropped.
    pub fn tell_under_way(self: &Arc<Self>, notice: Notice, stop: &Stop) -> UnderWay {
        let notice = notice.going_on(stop);
        let notice = self.tells(&notice).then(|| with_thumb(notice));
        let mut corner = lock(&self.corner);
        let (number, shown) = corner.begin(notice);
        if let Some(shown) = shown {
            self.put(shown);
        }
        UnderWay {
            daemon: Arc::clone(self),
            number,
        }
    }

    /// Do `work`, and tell about it as `title` once it takes long. `stop` has to call it off.
    pub fn patiently<T>(
        self: &Arc<Self>,
        title: &str,
        stop: &Stop,
        is_own: bool,
        work: impl FnOnce() -> T,
    ) -> T {
        const SOON: Duration = Duration::from_millis(500);
        let (working, is_over) = mpsc::channel::<()>();
        thread::scope(|scope| {
            let tell = move || {
                if is_over.recv_timeout(SOON) == Err(RecvTimeoutError::Timeout) {
                    let notice = Notice::new(title, "").own(is_own);
                    let _told = self.tell_under_way(notice, stop);
                    let _ = is_over.recv();
                }
            };
            // Without it the work is done all the same.
            let _ = thread::Builder::new().spawn_scoped(scope, tell);
            let done = work();
            drop(working);
            done
        })
    }

    /// A button that does `act`, off the UI thread.
    fn on_press(self: &Arc<Self>, act: impl Fn(&Arc<Self>) + Send + Sync + 'static) -> Press {
        let (daemon, act) = (Arc::clone(self), Arc::new(act));
        Arc::new(move || {
            let act = Arc::clone(&act);
            daemon.work_on(move |daemon| act(daemon));
        })
    }

    fn tells(&self, notice: &Notice) -> bool {
        self.is_told_on_screen(notice.is_own)
            && notice.is_wanted(self.config.get().general.show_toast)
            && !self.leaving.load(Ordering::SeqCst)
    }

    /// Whoever ran the command this process is for may read the terminal. Nobody else does.
    fn is_told_on_screen(&self, is_own: bool) -> bool {
        self.speaks || !is_own
    }

    /// Show that one. The corner is to be held until this is done, for the last one that was told to
    /// be the one that is seen.
    fn put(self: &Arc<Self>, (number, notice): Numbered) {
        let toast = Toast {
            is_error: notice.is_error,
            dark: self.config.get().appearance.theme.dark(),
            stays: notice.stays(),
            button: notice.button(self),
            on_hide: Some(Arc::new({
                let (daemon, stay) = (Arc::clone(self), self.stay());
                move || {
                    // Stays until the notice is gone.
                    let _ = &stay;
                    daemon.take_away(number);
                }
            })),
            thumb: notice.thumb,
            title: notice.title,
            detail: notice.detail,
        };
        self.toast.update(move |state, tx| {
            tx.instant();
            state.show(toast);
            // The toast's own poll goes on from here.
            tx.wake_after(Duration::ZERO);
        });
        self.toast.show();
    }

    /// Nobody wants to be told what notice `number` says any more. Another one that waits, or what
    /// still goes on, takes its place.
    fn take_away(self: &Arc<Self>, number: u64) {
        let mut corner = lock(&self.corner);
        match corner.take_away(number) {
            After::Nothing => {}
            After::Next(next) => self.put(next),
            After::Empty => {
                self.toast.hide();
                self.toast.update(|state, _| state.clear());
            }
        }
    }
}

fn with_thumb(notice: Notice) -> Notice {
    let thumb = notice
        .image
        .as_ref()
        .map(|image| pixels_within(image, toast::THUMB_SIDE));
    Notice { thumb, ..notice }
}

pub fn spec() -> OverlaySpec<ToastState> {
    let options = OverlayOptions {
        placement: Some(OverlayPlacement::Edge {
            edge: ScreenEdge::Bottom,
            margin: MARGIN,
            align: Align::End,
            inset: MARGIN,
        }),
        display: DisplayTarget::Primary,
        level: OverlayLevel::AboveStatus,
        // It may come while the screen is being recorded.
        exclude_from_capture: true,
        keys: KeyPolicy::None,
        input: OverlayInput::All,
        ..Default::default()
    };
    OverlaySpec::new(TOAST_NAMESPACE, TOAST_SIZE, toast::view)
        .options(options)
        .fit_content_height()
        .min_size(TOAST_SIZE)
        .max_size((TOAST_SIZE.0, TOAST_MOST_HEIGHT))
        .poll(toast::poll)
        .release_gpu_when_hidden()
}
