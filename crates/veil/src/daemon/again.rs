//! Overlays that come back. A graphics card that starts again, or a computer that wakes up, takes
//! away what they are drawn on. Rune gives them up then, although the next surface would do.

use std::ops::Deref;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::thread;
use std::time::{Duration, Instant};

use rune::{App, Availability, OverlayHandle, OverlaySpec};

use super::{background, lock};
use crate::settings::SettingsState;

/// When an overlay was last shown again.
#[derive(Clone, Default)]
pub struct Again(Arc<Mutex<Option<Instant>>>);

impl Again {
    /// Have `show` show `overlay` again after it failed, unless it is not `wanted` any more.
    /// `false` when there is nothing to show it on. Not on the UI thread: it waits for what comes
    /// of it.
    pub fn show<T: 'static>(
        &self,
        overlay: &OverlayHandle<T>,
        show: impl Fn(),
        wanted: impl Fn() -> bool,
    ) -> bool {
        /// Whatever failed this soon after the last time will fail again.
        const APART: Duration = Duration::from_secs(2);
        /// A screen that was unplugged takes its overlay away too, and by now that is known.
        const TOLD: Duration = Duration::from_millis(150);
        /// The card may take a while to be back.
        const LIMIT: Duration = Duration::from_secs(10);
        /// And is asked again this often until it is.
        const EVERY: Duration = Duration::from_secs(1);
        let last = lock(&self.0).replace(Instant::now());
        if last.is_some_and(|last| last.elapsed() < APART) {
            return false;
        }
        thread::sleep(TOLD);
        if !wanted() {
            return true;
        }
        let began = Instant::now();
        let mut asked = began;
        show();
        // Having no failure is not enough: there is none either while it is being tried.
        while overlay.availability() != Availability::Available {
            if !wanted() {
                overlay.hide();
                return true;
            }
            if began.elapsed() > LIMIT {
                return false;
            }
            thread::sleep(Duration::from_millis(50));
            if asked.elapsed() > EVERY && overlay.failure().is_some() {
                asked = Instant::now();
                show();
            }
        }
        // It may have been hidden just before it was shown.
        if !wanted() {
            overlay.hide();
        }
        true
    }
}

/// What an overlay is drawn from, which tells that there is nothing to draw it on any more.
pub trait Drawn: Send + 'static {
    fn on_lost(&mut self) -> &mut Option<Arc<dyn Fn() + Send + Sync>>;
}

/// An overlay that is there for as long as it is shown, whatever goes away meanwhile.
pub struct Lasting<T: 'static> {
    overlay: OverlayHandle<T>,
    is_shown: AtomicBool,
    again: Again,
}

impl<T: Drawn> Lasting<T> {
    pub fn new(app: &mut App<SettingsState>, spec: OverlaySpec<T>, mut state: T) -> Arc<Self> {
        let spec = spec.on_availability(|state, availability, _| {
            if availability == Availability::Unavailable
                && let Some(lost) = state.on_lost().clone()
            {
                lost();
            }
        });
        Arc::new_cyclic(|this: &Weak<Self>| {
            let this = Weak::clone(this);
            *state.on_lost() = Some(Arc::new(move || {
                if let Some(this) = this.upgrade() {
                    background(move || this.come_back());
                }
            }));
            Self {
                overlay: app.overlay(spec, state),
                is_shown: AtomicBool::new(false),
                again: Again::default(),
            }
        })
    }

    pub fn show(&self) {
        self.is_shown.store(true, Ordering::SeqCst);
        self.overlay.show();
    }

    pub fn hide(&self) {
        self.is_shown.store(false, Ordering::SeqCst);
        self.overlay.hide();
    }

    pub fn is_shown(&self) -> bool {
        self.is_shown.load(Ordering::SeqCst)
    }

    fn come_back(&self) {
        let wanted = || self.is_shown();
        let show = || self.overlay.show();
        if !self.again.show(&self.overlay, show, wanted) {
            let why = self.overlay.failure();
            veil_platform::complain!("something over the screen could not be shown again: {why:?}");
        }
    }
}

impl<T> Deref for Lasting<T> {
    type Target = OverlayHandle<T>;

    fn deref(&self) -> &Self::Target {
        &self.overlay
    }
}
