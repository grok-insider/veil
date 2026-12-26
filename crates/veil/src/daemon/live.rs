//! What goes on for a while over a live screen: recording it (`recording`), stitching it while it
//! scrolls, or counting down to a capture. They share one small bar at the top of the screen, so
//! there is one at a time.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use rune::{
    Align, App, Display, ExclusiveZone, KeyPolicy, OverlayInput, OverlayLevel, OverlayOptions,
    OverlayPlacement, OverlaySpec, PresentedOutcome, ScreenEdge, el,
};
use veil_core::{
    CaptureFrame, Document, LogicalRect, MonitorGeometry, PhysicalRect, RectF, Scrolled,
    ScrollingStitcher,
};
use veil_ipc::{CaptureRequest, Response};
use veil_platform::{OutputCapturer, PlatformError};

use super::again::{Drawn, Lasting};
use super::capture::{ALREADY_OPEN, exporting};
use super::outcome::{Outcome, Teller};
use super::recording::{Saving, Take};
use super::tray::Doing;
use super::{Daemon, background, display_id, display_target, lock, notices};
use crate::record_hud::{
    self, FRAME_NAMESPACE, FrameKind, FrameState, HUD_NAMESPACE, HUD_SIZE, HudCallback, HudMode,
    HudState, PULSE_NAMESPACE, PULSE_SIZE,
};
use crate::settings::SettingsState;
use crate::startup;

pub struct Live {
    bar: Arc<Lasting<HudState>>,
    /// The outline around what is being taken.
    outline: Arc<Lasting<FrameState>>,
    at: Mutex<Where>,
    /// How many pictures are being taken that neither of them may be in.
    pictures: Mutex<u32>,
    /// Nothing to be seen, which makes the screen change whenever it is drawn.
    pulse: Arc<Lasting<Pulse>>,
    pub(super) now: Mutex<Now>,
    /// The captures and recordings that wait for their time.
    counting: Mutex<Vec<Arc<Count>>>,
    /// The recordings that are being turned into files.
    pub(super) saving: Mutex<Vec<Arc<Saving>>>,
    left: Mutex<Left>,
}

/// What leaving has ended, for the commands that come to end it.
#[derive(Clone, Default)]
pub(super) struct Left {
    /// How the recording ends.
    pub recording: Option<Arc<Outcome>>,
    pub was_scrolling: bool,
}

/// The displays that have something of what goes on.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Where {
    /// The one with the bar, while it is shown.
    bar: Option<i64>,
    /// The one with what is being taken.
    area: Option<i64>,
}

impl Where {
    /// Where the bar belongs when `there` are all the displays: where it is, or else on one where it
    /// does not get into the picture. `None` when nothing goes on, or when there is no such display.
    fn bar_among(self, there: &[i64]) -> Option<i64> {
        // There is always a primary one, whichever that is.
        let stays = |display: &i64| *display == 0 || there.contains(display);
        if let Some(display) = self.bar.filter(stays) {
            return Some(display);
        }
        let goes_on = self.bar.is_some() || self.area.is_some();
        let mut free = there.iter().filter(|there| Some(**there) != self.area);
        free.find(|_| goes_on).copied()
    }
}

/// What it is drawn from: nothing.
#[derive(Default)]
struct Pulse {
    on_lost: Option<HudCallback>,
}

impl Drawn for HudState {
    fn on_lost(&mut self) -> &mut Option<HudCallback> {
        &mut self.on_lost
    }
}

impl Drawn for FrameState {
    fn on_lost(&mut self) -> &mut Option<HudCallback> {
        &mut self.on_lost
    }
}

impl Drawn for Pulse {
    fn on_lost(&mut self) -> &mut Option<HudCallback> {
        &mut self.on_lost
    }
}

#[derive(Default)]
pub(super) enum Now {
    #[default]
    Nothing,
    /// The bar counts down to a capture.
    Counting,
    /// A scrolling capture is about to begin.
    StartingToScroll,
    /// A recording is about to begin, which will end like this.
    StartingToRecord(Arc<Outcome>),
    /// The same for one that has been stopped already.
    Recalled(Arc<Outcome>),
    Recording(Arc<Take>),
    /// The recorder has been told to stop.
    Stopping,
    /// The bar tells how far this is, unless something else needs it.
    Saving(Arc<Saving>),
    Scrolling(Arc<Scroll>),
}

/// A scrolling capture under way.
pub(super) struct Scroll {
    stitcher: Mutex<Option<ScrollingStitcher>>,
    stopped: AtomicBool,
    /// Read from the UI thread, which cannot wait for a frame to be stitched.
    progress: Mutex<Progress>,
    /// Where the picture goes.
    to: CaptureRequest,
    teller: Teller,
}

/// How far a scrolling capture is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Progress {
    width: u32,
    height: u32,
    frames: usize,
    /// What the screen shows has nothing in common with the picture any more.
    lost: bool,
}

/// The part of a screen something happens on.
#[derive(Clone, Debug, PartialEq)]
pub struct Area {
    pub rect: PhysicalRect,
    pub logical_rect: RectF,
    pub monitor_name: String,
    pub monitor_display_id: i64,
    pub monitor_logical: LogicalRect,
}

impl Area {
    /// The whole screen in use.
    pub fn screen_in_use() -> Result<Self, String> {
        let monitors = veil_platform::monitors();
        let in_use = monitors.iter().find(|monitor| monitor.focused);
        let monitor = in_use.or(monitors.first()).ok_or("no screen was found")?;
        Ok(Self::whole(monitor))
    }

    pub(super) fn whole(monitor: &MonitorGeometry) -> Self {
        let (width, height) = (monitor.physical_width, monitor.physical_height);
        Self::part(monitor, PhysicalRect::new(0, 0, width, height))
    }

    /// `rect` of `monitor`, in its pixels.
    pub(super) fn part(monitor: &MonitorGeometry, rect: PhysicalRect) -> Self {
        Self {
            rect,
            logical_rect: monitor.physical_to_logical(rect),
            monitor_name: monitor.name.clone(),
            monitor_display_id: monitor.display_id,
            monitor_logical: monitor.logical,
        }
    }

    fn is_whole_screen(&self) -> bool {
        let (rect, screen) = (self.logical_rect, self.monitor_logical);
        rect.x <= 0.0
            && rect.y <= 0.0
            && rect.right() >= screen.width as f32
            && rect.bottom() >= screen.height as f32
    }

    /// Whether a notice in the corner of its screen would be in the picture.
    pub(super) fn has_the_corner(&self) -> bool {
        let (rect, screen) = (self.logical_rect, self.monitor_logical);
        let (width, height) = notices::CORNER;
        rect.right() > screen.width as f32 - width && rect.bottom() > screen.height as f32 - height
    }
}

/// What a countdown is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Before {
    /// A region to be chosen, of which there is one at a time.
    Choosing,
    Capture,
    Recording,
    Scrolling,
}

impl Before {
    fn in_tray(self) -> Doing {
        match self {
            Self::Choosing | Self::Capture => Doing::Nothing,
            Self::Recording => Doing::Recording,
            Self::Scrolling => Doing::Scrolling,
        }
    }
}

/// Why something did not begin.
pub(super) enum NotBegun {
    /// Nobody wants it any more.
    CalledOff,
    Because(String),
}

/// The wait before something, which can be called off.
struct Count {
    before: Before,
    called_off: Mutex<bool>,
    changed: Condvar,
}

impl Count {
    fn new(before: Before) -> Self {
        Self {
            before,
            called_off: Mutex::default(),
            changed: Condvar::new(),
        }
    }

    fn call_off(&self) {
        *lock(&self.called_off) = true;
        self.changed.notify_all();
    }

    /// `false` when it was called off before `time` went by.
    fn wait(&self, time: Duration) -> bool {
        let called_off = lock(&self.called_off);
        let waited = self
            .changed
            .wait_timeout_while(called_off, time, |called_off| !*called_off);
        !*waited.unwrap_or_else(PoisonError::into_inner).0
    }
}

/// Something that is about to begin and can be called off by everybody until this is dropped.
pub(super) struct Counting {
    daemon: Arc<Daemon>,
    count: Arc<Count>,
}

impl Counting {
    pub(super) fn to(daemon: &Arc<Daemon>, before: Before) -> Self {
        let count = Arc::new(Count::new(before));
        lock(&daemon.live.counting).push(Arc::clone(&count));
        if daemon.leaving.load(Ordering::SeqCst) {
            count.call_off();
        }
        Self {
            daemon: Arc::clone(daemon),
            count,
        }
    }

    /// From now on it is too late to call it off. `false` when somebody has.
    pub(super) fn goes_ahead(self) -> bool {
        let mut counting = lock(&self.daemon.live.counting);
        counting.retain(|other| !Arc::ptr_eq(other, &self.count));
        !*lock(&self.count.called_off)
    }
}

impl Drop for Counting {
    fn drop(&mut self) {
        let mut counting = lock(&self.daemon.live.counting);
        counting.retain(|other| !Arc::ptr_eq(other, &self.count));
    }
}

/// Where the bar goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Place {
    display: i64,
    edge: ScreenEdge,
    align: Align,
}

impl Place {
    const MARGIN: f32 = 14.0;

    pub(super) fn top_of(display: i64) -> Self {
        Self {
            display,
            edge: ScreenEdge::Top,
            align: Align::Center,
        }
    }

    /// Somewhere it does not cover `area`, which would put it in the picture: on the same screen,
    /// or else on another one. `None` when there is no such place.
    fn outside(area: &Area, monitors: &[MonitorGeometry]) -> Option<Self> {
        const SHADOW: f32 = 16.0;
        let (width, height) = HUD_SIZE;
        let screen = (
            area.monitor_logical.width as f32,
            area.monitor_logical.height as f32,
        );
        let covers = |place: &Self| {
            let x = match place.align {
                Align::Start => Self::MARGIN,
                Align::End => screen.0 - width - Self::MARGIN,
                _ => (screen.0 - width) / 2.0,
            };
            let y = match place.edge {
                ScreenEdge::Top => Self::MARGIN,
                _ => screen.1 - height - Self::MARGIN,
            };
            let area = area.logical_rect;
            x - SHADOW < area.right()
                && x + width + SHADOW > area.x
                && y - SHADOW < area.bottom()
                && y + height + SHADOW > area.y
        };
        let mut here = [Align::Center, Align::Start, Align::End]
            .into_iter()
            .flat_map(|align| {
                [ScreenEdge::Top, ScreenEdge::Bottom].map(|edge| Self {
                    display: area.monitor_display_id,
                    edge,
                    align,
                })
            });
        here.find(|place| !covers(place)).or_else(|| {
            let other = monitors
                .iter()
                .find(|monitor| monitor.name != area.monitor_name)?;
            Some(Self::top_of(other.display_id))
        })
    }

    fn placement(self) -> OverlayPlacement {
        OverlayPlacement::Edge {
            edge: self.edge,
            margin: Self::MARGIN,
            align: self.align,
            inset: if self.align == Align::Center {
                0.0
            } else {
                Self::MARGIN
            },
        }
    }
}

impl Live {
    pub fn new(app: &mut App<SettingsState>) -> Self {
        Self {
            bar: Lasting::new(app, bar_spec(), HudState::default()),
            outline: Lasting::new(app, outline_spec(), FrameState::default()),
            at: Mutex::default(),
            pictures: Mutex::default(),
            pulse: Lasting::new(app, pulse_spec(), Pulse::default()),
            now: Mutex::default(),
            counting: Mutex::default(),
            saving: Mutex::default(),
            left: Mutex::default(),
        }
    }

    /// What leaving has ended.
    pub(super) fn left(&self) -> Left {
        lock(&self.left).clone()
    }

    pub fn is_scrolling(&self) -> bool {
        matches!(*lock(&self.now), Now::Scrolling(_))
    }

    /// Whether the screens can be covered. What scrolls has to be seen for that.
    pub fn check_free(&self) -> Result<(), String> {
        match *lock(&self.now) {
            Now::Scrolling(_) => Err(SCROLLING.into()),
            Now::StartingToScroll => Err(ABOUT_TO_SCROLL.into()),
            _ => Ok(()),
        }
    }

    /// Call off every countdown, or only the ones to this. `false` when there is none.
    pub fn call_off(&self, only: Option<Before>) -> bool {
        let counting = lock(&self.counting);
        let mut called_off = counting
            .iter()
            .filter(|count| only.is_none_or(|only| only == count.before))
            .peekable();
        let any = called_off.peek().is_some();
        called_off.for_each(|count| count.call_off());
        any
    }

    /// Leave the recordings that are over without their files.
    pub fn give_up_saving(&self) {
        for saving in lock(&self.saving).iter() {
            saving.give_up();
        }
    }

    /// The bar comes along when its display goes away, or there would be no way to stop. Where there
    /// was no room for it, it comes with the first display that has some.
    pub fn stay_on(&self, displays: &[Display]) {
        let there: Vec<_> = displays.iter().map(display_id).collect();
        if there.is_empty() {
            return;
        }
        let mut at = lock(&self.at);
        if at.area.is_some_and(|on| on != 0 && !there.contains(&on)) {
            self.outline.hide();
        }
        let bar = at.bar_among(&there);
        if bar == at.bar {
            return;
        }
        match bar {
            Some(display) => self.show_at(&mut at, Place::top_of(display)),
            None => self.hide_bar(&mut at),
        }
    }

    /// Something is about to happen on `area`, or happens there.
    fn is_about(&self, area: &Area) {
        lock(&self.at).area = Some(area.monitor_display_id);
    }

    pub(super) fn outline(&self, area: &Area, kind: FrameKind, dark: Option<bool>) {
        self.is_about(area);
        if area.is_whole_screen() {
            // There is nothing around it.
            return;
        }
        let rect = area.logical_rect;
        self.outline
            .set_display(display_target(area.monitor_display_id));
        self.outline.update(move |state, tx| {
            tx.instant();
            state.dark = dark;
            state.show(rect, kind);
        });
        self.outline.show();
    }

    pub(super) fn clear(&self) {
        self.clear_outline();
        self.clear_bar();
    }

    pub(super) fn clear_outline(&self) {
        lock(&self.at).area = None;
        self.outline.hide();
        self.outline.update(|state, _| state.clear());
    }

    fn clear_bar(&self) {
        self.hide_bar(&mut lock(&self.at));
        self.bar.update(|state, _| state.clear());
    }

    /// Take the bar away, and wait until it is gone.
    fn take_bar_away(&self) {
        if !self.bar.is_shown() {
            return;
        }
        self.clear_bar();
        let (gone, is_gone) = mpsc::channel();
        self.bar.after_hidden(move |_, _| {
            let _ = gone.send(());
        });
        let _ = is_gone.recv_timeout(TAKEN_AWAY);
    }

    pub(super) fn has_bar(&self) -> bool {
        lock(&self.at).bar.is_some()
    }

    /// Have the bar and the outline drawn, or not. They stay where they are, and the pointer finds
    /// them all the same.
    fn draw(&self, is_drawn: bool) {
        self.bar.update(move |bar, tx| {
            tx.instant();
            bar.unseen = !is_drawn;
        });
        self.outline.update(move |outline, tx| {
            tx.instant();
            outline.unseen = !is_drawn;
        });
    }

    /// Be able to `repaint` this display.
    pub(super) fn begin_to_repaint(&self, display: i64) {
        self.pulse.set_display(display_target(display));
        self.pulse.show();
    }

    /// Make the screen change, for whoever waits for that, and tell once it did.
    pub(super) fn repaint(&self) -> mpsc::Receiver<()> {
        let (changed, has_changed) = mpsc::channel();
        // Asking to be told once it has been drawn is what has it drawn again.
        self.pulse.after_presented(move |_, outcome, _| {
            if let PresentedOutcome::Presented(_) = outcome {
                let _ = changed.send(());
            }
        });
        has_changed
    }

    pub(super) fn end_repainting(&self) {
        self.pulse.hide();
    }

    fn show_at(&self, at: &mut Where, place: Place) {
        at.bar = Some(place.display);
        self.bar.set_display(display_target(place.display));
        self.bar.set_placement(Some(place.placement()));
        self.bar.show();
    }

    fn hide_bar(&self, at: &mut Where) {
        at.bar = None;
        self.bar.hide();
    }

    /// Keep the bar up to date from now on, and show it where there is a place for it.
    pub(super) fn show_bar(
        &self,
        place: Option<Place>,
        dark: Option<bool>,
        set: impl FnOnce(&mut HudState) + Send + 'static,
    ) {
        self.bar.update(move |state, tx| {
            tx.instant();
            state.dark = dark;
            set(state);
            tx.wake_after(record_hud::TICK);
        });
        if let Some(place) = place {
            self.show_at(&mut lock(&self.at), place);
        }
    }
}

const SCROLLING: &str = "a scrolling capture is under way";
const ABOUT_TO_SCROLL: &str = "a scrolling capture is about to start";
/// The bar needs this long to be gone from the screen.
const TAKEN_AWAY: Duration = Duration::from_millis(200);

/// Nobody sees the bar and the outline for as long as this is around.
pub(super) struct Unseen(Arc<Daemon>);

impl Drop for Unseen {
    fn drop(&mut self) {
        let mut pictures = lock(&self.0.live.pictures);
        *pictures -= 1;
        if *pictures == 0 {
            self.0.live.draw(true);
        }
    }
}

/// Leaves the bar free again unless something did begin.
pub(super) struct Beginning {
    daemon: Arc<Daemon>,
    begun: bool,
}

impl Beginning {
    /// `false` when it has been stopped in the meantime.
    pub(super) fn begun(mut self, now: Now) -> bool {
        self.begun = true;
        let before = std::mem::replace(&mut *lock(&self.daemon.live.now), now);
        !matches!(before, Now::Recalled(_))
    }
}

impl Drop for Beginning {
    fn drop(&mut self) {
        if self.begun {
            return;
        }
        self.daemon.live.clear();
        let before = std::mem::take(&mut *lock(&self.daemon.live.now));
        if !matches!(before, Now::Counting) {
            self.daemon.show_in_tray(Doing::Nothing);
        }
        self.daemon.go_on_showing_saving();
    }
}

impl Daemon {
    /// Take the bar for something about to begin, which is `first` until then.
    pub(super) fn begin(self: &Arc<Self>, first: Now) -> Result<Beginning, String> {
        let mut now = lock(&self.live.now);
        match *now {
            Now::Nothing | Now::Saving(_) => {}
            Now::Counting => return Err("a capture is about to be taken".into()),
            Now::StartingToScroll => return Err(ABOUT_TO_SCROLL.into()),
            Now::StartingToRecord(_) => return Err("another recording is about to start".into()),
            Now::Recording(_) => return Err("the screen is already being recorded".into()),
            Now::Stopping | Now::Recalled(_) => {
                return Err("the last recording is still being stopped".into());
            }
            Now::Scrolling(_) => return Err(SCROLLING.into()),
        }
        *now = first;
        Ok(Beginning {
            daemon: Arc::clone(self),
            begun: false,
        })
    }

    /// Wait for `countdown`, and find somewhere for the bar to be while `area` is taken. When there
    /// is only `area` there is no bar, and whoever is there is told before it begins what is going
    /// to happen and how to end it: from the tray, or with a command where there is none.
    pub(super) fn place_for_bar(
        self: &Arc<Self>,
        area: &Area,
        countdown: Duration,
        (counting, what): (&Counting, &'static str),
        [from_tray, with_command]: [&'static str; 2],
    ) -> Result<Option<Place>, NotBegun> {
        const NOTICE: Duration = Duration::from_secs(3);
        let place = Place::outside(area, &veil_platform::monitors());
        let (wait, at, note) = match place {
            Some(place) => (countdown, place, ""),
            None => {
                self.show_in_tray(counting.count.before.in_tray());
                let how = if self.has_tray() {
                    from_tray
                } else if self.can_be_reached() {
                    with_command
                } else {
                    return Err(NotBegun::Because(
                        "it takes the whole screen, and there would be nothing to end it with"
                            .into(),
                    ));
                };
                let here = Place::top_of(area.monitor_display_id);
                (countdown.max(NOTICE), here, how)
            }
        };
        if wait.is_zero() {
            // It may tell how far the last recording is, in the middle of the next one.
            self.live.take_bar_away();
        } else if !self.count(&counting.count, wait, Some(at), what, note) {
            return Err(NotBegun::CalledOff);
        }
        // In the meantime another process may have come to answer the commands instead of this one.
        // Then a bar in the picture is better than none.
        let is_found = place.is_some() || self.has_tray() || self.can_be_reached();
        Ok(if is_found { place } else { Some(at) })
    }

    /// Have the bar and the outline not be seen, until what this returns is dropped.
    pub(super) fn leave_unseen(self: &Arc<Self>) -> (Unseen, mpsc::Receiver<()>) {
        let mut pictures = lock(&self.live.pictures);
        *pictures += 1;
        self.live.draw(false);
        // It ends when the last one that could tell something has been drawn.
        let (drawn, is_drawn) = mpsc::channel();
        if self.live.bar.is_shown() {
            let drawn = drawn.clone();
            self.live.bar.after_presented(move |_, _, _| drop(drawn));
        }
        if self.live.outline.is_shown() {
            self.live
                .outline
                .after_presented(move |_, _, _| drop(drawn));
        }
        (Unseen(Arc::clone(self)), is_drawn)
    }

    /// Whoever goes on without a bar and without the tray gets the bar, now that no command finds
    /// this process any more. It may be in the picture there.
    pub(super) fn show_how_to_end(self: &Arc<Self>) {
        if self.has_tray() {
            return;
        }
        let mut at = lock(&self.live.at);
        if let (None, Some(display)) = (at.bar, at.area) {
            self.live.show_at(&mut at, Place::top_of(display));
        }
    }

    /// Stitch `area` together while its content scrolls, until told to stop, for the picture to go
    /// where `to` says. `None` when it was called off before it began.
    pub fn scroll(
        self: &Arc<Self>,
        area: Area,
        to: CaptureRequest,
    ) -> Result<Option<Arc<Outcome>>, String> {
        // A screen unplugged for a moment has this long to come back.
        const GIVE_UP_AFTER: Duration = Duration::from_secs(5);
        let (tell, told) = mpsc::channel();
        let daemon = Arc::clone(self);
        // On Windows, what takes the pictures belongs to the thread that made it.
        background(move || {
            let _stay = daemon.stay();
            // No notice is worth being in the picture.
            let _clear = area.has_the_corner().then(|| daemon.clear_corner());
            let begun = daemon.begin_scroll(&area, to);
            let outcome = begun.as_ref().map(|begun| {
                let begun = begun.as_ref();
                begun.map(|(_, scroll)| scroll.teller.outcome())
            });
            let _ = tell.send(outcome.map_err(String::clone));
            let Ok(Some((mut screen, scroll))) = begun else {
                return;
            };
            if let Err(why) = scroll.follow(GIVE_UP_AFTER, || screen.capture_rect(area.rect)) {
                // What was stitched until now is still good.
                daemon.finish_scroll(None, Some(why));
            }
        });
        told.recv()
            .unwrap_or_else(|_| Err("a thread could not be started".into()))
    }

    /// Take the first picture of `area`, and show that more are to follow. `None` when it was called
    /// off before that.
    fn begin_scroll(
        self: &Arc<Self>,
        area: &Area,
        to: CaptureRequest,
    ) -> Result<Option<(OutputCapturer, Arc<Scroll>)>, String> {
        const LOWEST: u32 = ScrollingStitcher::LOWEST_VIEW;
        if area.rect.height < LOWEST {
            return Err(format!(
                "the region has to be at least {LOWEST} pixels high"
            ));
        }
        let beginning = self.begin(Now::StartingToScroll)?;
        self.live.is_about(area);
        let counting = Counting::to(self, Before::Scrolling);
        let place = match self.place_for_bar(
            area,
            Duration::ZERO,
            (&counting, "Scroll capture in"),
            ["the tray icon ends it", "veil scroll ends it"],
        ) {
            Ok(place) => place,
            Err(NotBegun::CalledOff) => return Ok(None),
            Err(NotBegun::Because(why)) => return Err(why),
        };
        // Without the pointer, or it would be stamped on every frame.
        let mut screen =
            OutputCapturer::new(&area.monitor_name, false).map_err(|err| err.to_string())?;
        let first = self
            .read_screens(|| screen.capture_rect(area.rect))
            .ok_or(ALREADY_OPEN)?
            .map_err(|err| err.to_string())?
            .ok_or("the screen could not be read")?;
        let scroll = Arc::new(Scroll::new(first, to));
        beginning.begun(Now::Scrolling(Arc::clone(&scroll)));
        self.show_in_tray(Doing::Scrolling);

        let dark = self.config.get().appearance.theme.dark();
        self.live.outline(area, FrameKind::Scrolling, dark);
        let on_done = self.when_pressed(|daemon| {
            daemon.finish_scroll(None, None);
        });
        let on_cancel = self.when_pressed(|daemon| {
            daemon.cancel_scroll();
        });
        let on_tick: record_hud::HudTick = Arc::new({
            let scroll = Arc::clone(&scroll);
            move || Some(HudMode::from(*lock(&scroll.progress)))
        });
        let mode = HudMode::from(*lock(&scroll.progress));
        self.live.show_bar(place, dark, move |bar| {
            bar.show_scrolling(mode, on_done, on_cancel, on_tick);
        });
        if !counting.goes_ahead() {
            // Somebody was quicker than the first picture.
            self.end_scroll();
            return Ok(None);
        }
        Ok(Some((screen, scroll)))
    }

    fn end_scroll(self: &Arc<Self>) -> Option<Arc<Scroll>> {
        let scroll = {
            let mut now = lock(&self.live.now);
            match std::mem::take(&mut *now) {
                Now::Scrolling(scroll) => scroll,
                other => {
                    *now = other;
                    return None;
                }
            }
        };
        scroll.stopped.store(true, Ordering::SeqCst);
        self.live.clear();
        self.show_in_tray(Doing::Nothing);
        self.go_on_showing_saving();
        Some(scroll)
    }

    /// Throw away the scrolling capture under way. `false` when there is none.
    pub fn cancel_scroll(self: &Arc<Self>) -> bool {
        // Without the bar there may be no other reason not to leave.
        let _work = self.work();
        let Some(scroll) = self.end_scroll() else {
            return false;
        };
        scroll.teller.tell(Response::Cancelled);
        background(move || {
            drop(lock(&scroll.stitcher).take());
            startup::trim_heap();
        });
        true
    }

    /// Finish the scrolling capture under way, whose picture goes to `name` when there is one.
    /// `early` tells why it ends, when nobody asked for that. `None` when there is none.
    pub fn finish_scroll(
        self: &Arc<Self>,
        name: Option<PathBuf>,
        early: Option<String>,
    ) -> Option<Arc<Outcome>> {
        let _work = self.work();
        let scroll = self.end_scroll()?;
        let outcome = scroll.teller.outcome();
        self.work_on(move |daemon| {
            let Some(stitcher) = lock(&scroll.stitcher).take() else {
                return;
            };
            if let Some(why) = &early {
                veil_platform::complain!("the scrolling capture ended early: {why}");
            }
            let mut to = scroll.to.clone();
            to.output_path = name.or(to.output_path);
            let whole = PhysicalRect::new(0, 0, u32::MAX, u32::MAX);
            let document = Document::new(Arc::new(stitcher.finish()), whole);
            let config = daemon.config.get();
            let mut done = daemon.export(exporting(document, &to), &config, &to);
            if let Ok(Some(done)) = &mut done {
                done.ended_early = early;
            }
            scroll.teller.tell(daemon.report(done, &config, to.is_own));
        });
        Some(outcome)
    }

    /// Whether the picture that is being made goes to whoever reads what this process writes.
    pub fn scrolls_to_stdout(&self) -> bool {
        matches!(&*lock(&self.live.now), Now::Scrolling(scroll) if scroll.to.is_printed())
    }

    /// Finish what is under way before leaving. A recording is kept, and a scrolling capture is
    /// not: nobody said it was complete.
    pub fn stop_live(self: &Arc<Self>) {
        let was_scrolling = self.cancel_scroll();
        let recording = self.stop_recording();
        *lock(&self.live.left) = Left {
            recording,
            was_scrolling,
        };
    }

    /// Wait before a capture, counting down on screen, and leave nothing of it there. `false` when
    /// it was called off.
    pub fn count_down(self: &Arc<Self>, wait: Duration, before: Before) -> bool {
        const WORTH_SHOWING: Duration = Duration::from_millis(400);
        if wait.is_zero() {
            return true;
        }
        let counting = Counting::to(self, before);
        // Whatever has the bar keeps it, and the wait goes unseen.
        let beginning = (wait >= WORTH_SHOWING).then(|| self.begin(Now::Counting));
        let place = matches!(beginning, Some(Ok(_))).then(|| Place::top_of(0));
        self.count(&counting.count, wait, place, "Capturing in", "") && counting.goes_ahead()
    }

    /// Wait for `wait`, with a countdown at `place` that is gone by then. `false` when it was called
    /// off.
    fn count(
        self: &Arc<Self>,
        count: &Arc<Count>,
        wait: Duration,
        place: Option<Place>,
        what: &'static str,
        note: &'static str,
    ) -> bool {
        let until = Instant::now() + wait;
        if let Some(place) = place {
            let on_cancel: record_hud::HudCallback = Arc::new({
                let count = Arc::clone(count);
                move || count.call_off()
            });
            let counting = move || HudMode::Countdown {
                what,
                note,
                seconds: record_hud::seconds_to(until),
            };
            let dark = self.config.get().appearance.theme.dark();
            self.live.show_bar(Some(place), dark, move |bar| {
                let tick = Arc::new(move || Some(counting()));
                bar.show_until_called_off(counting(), on_cancel, tick);
            });
        }
        let taken_away = if place.is_some() {
            TAKEN_AWAY
        } else {
            Duration::ZERO
        };
        let on = count.wait(wait.saturating_sub(taken_away));
        if place.is_some() {
            self.live.take_bar_away();
        }
        on && count.wait(until.saturating_duration_since(Instant::now()))
    }

    /// A button of the bar, which also keeps Veil from leaving while it is there.
    pub(super) fn when_pressed(
        self: &Arc<Self>,
        act: impl Fn(&Arc<Self>) + Send + Sync + 'static,
    ) -> record_hud::HudCallback {
        let (daemon, stay) = (Arc::clone(self), self.stay());
        Arc::new(move || {
            // Stays until the bar is gone.
            let _ = &stay;
            act(&daemon);
        })
    }
}

impl From<Progress> for HudMode {
    fn from(progress: Progress) -> Self {
        Self::Scrolling {
            width: progress.width,
            height: progress.height,
            frames: progress.frames,
            lost: progress.lost,
        }
    }
}

impl Scroll {
    fn new(first: CaptureFrame, to: CaptureRequest) -> Self {
        let progress = Progress {
            width: first.width,
            height: first.height,
            frames: 1,
            lost: false,
        };
        Self {
            stitcher: Mutex::new(Some(ScrollingStitcher::new(first))),
            stopped: AtomicBool::new(false),
            progress: Mutex::new(progress),
            to,
            teller: Teller::default(),
        }
    }

    /// Take frames until told to stop: often enough for a brisk turn of the wheel to leave plenty
    /// in common between one and the next. Fails when there is no good one for `patience`, and when
    /// the picture has no room for more.
    fn follow(
        &self,
        patience: Duration,
        mut take: impl FnMut() -> Result<Option<CaptureFrame>, PlatformError>,
    ) -> Result<(), String> {
        const EVERY: Duration = Duration::from_millis(45);
        // Something that has not been drawn yet is not worth a word.
        const WORTH_TELLING: Duration = Duration::from_millis(250);
        let mut last_good = Instant::now();
        let mut lost_since = None;
        while !self.stopped.load(Ordering::Relaxed) {
            let began = Instant::now();
            match take() {
                // Nothing moved.
                Ok(None) => last_good = began,
                Ok(Some(frame)) => {
                    last_good = began;
                    let mut stitcher = lock(&self.stitcher);
                    let Some(stitcher) = stitcher.as_mut() else {
                        return Ok(());
                    };
                    match stitcher.push_frame(frame) {
                        Scrolled::Added(_) | Scrolled::Known => lost_since = None,
                        Scrolled::Lost => _ = lost_since.get_or_insert(began),
                        Scrolled::Full => return Err("the picture has no room for more".into()),
                    }
                    let mut progress = lock(&self.progress);
                    progress.height = stitcher.height();
                    progress.frames = stitcher.frame_count();
                }
                Err(err) if last_good.elapsed() > patience => return Err(err.to_string()),
                Err(_) => {}
            }
            let is_lost = |since: Instant| since.elapsed() >= WORTH_TELLING;
            lock(&self.progress).lost = lost_since.is_some_and(is_lost);
            thread::sleep(EVERY.saturating_sub(began.elapsed()));
        }
        Ok(())
    }
}

fn bar_spec() -> OverlaySpec<HudState> {
    let options = OverlayOptions {
        placement: Some(Place::top_of(0).placement()),
        level: OverlayLevel::AboveOverlays,
        // Windows can leave it out of the picture. Elsewhere it goes where it is not in it.
        exclude_from_capture: true,
        keys: KeyPolicy::None,
        input: OverlayInput::All,
        ..Default::default()
    };
    OverlaySpec::new(HUD_NAMESPACE, HUD_SIZE, record_hud::view)
        .options(options)
        // Where it goes was worked out with the whole screen in mind. A panel does not move it.
        .exclusive_zone(ExclusiveZone::Ignore)
        .on_key(record_hud::on_key)
        .poll(record_hud::poll)
        .release_gpu_when_hidden()
}

fn pulse_spec() -> OverlaySpec<Pulse> {
    let options = OverlayOptions {
        level: OverlayLevel::AboveOverlays,
        exclude_from_capture: true,
        keys: KeyPolicy::None,
        input: OverlayInput::None,
        // A screen that goes to sleep is not worth recording.
        inhibit_idle: true,
        ..Default::default()
    };
    OverlaySpec::new(PULSE_NAMESPACE, PULSE_SIZE, |_, _| el().w_full().h_full())
        .options(options)
        .release_gpu_when_hidden()
}

fn outline_spec() -> OverlaySpec<FrameState> {
    let options = OverlayOptions {
        placement: Some(OverlayPlacement::FullScreen),
        level: OverlayLevel::AboveOverlays,
        exclude_from_capture: true,
        keys: KeyPolicy::None,
        input: OverlayInput::None,
        ..Default::default()
    };
    OverlaySpec::new(FRAME_NAMESPACE, (1280.0, 720.0), record_hud::frame_view)
        .options(options)
        .release_gpu_when_hidden()
}

#[cfg(test)]
mod tests {
    use veil_core::MonitorTransform;

    use super::*;

    fn monitor(name: &str, display_id: i64) -> MonitorGeometry {
        MonitorGeometry {
            display_id,
            name: name.into(),
            logical: LogicalRect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
            physical_width: 1920,
            physical_height: 1080,
            scale: 1.0,
            transform: MonitorTransform::Normal,
            focused: false,
            picture: None,
        }
    }

    fn area(x: f32, y: f32, width: f32, height: f32) -> Area {
        Area {
            rect: PhysicalRect::default(),
            logical_rect: RectF::new(x, y, width, height),
            monitor_name: "DP-1".into(),
            monitor_display_id: 1,
            monitor_logical: monitor("DP-1", 1).logical,
        }
    }

    #[test]
    fn the_bar_is_never_in_the_picture() {
        let one = [monitor("DP-1", 1)];
        let place = |area| Place::outside(&area, &one).map(|place| (place.edge, place.align));
        let (top, bottom) = (ScreenEdge::Top, ScreenEdge::Bottom);
        assert_eq!(
            place(area(200.0, 300.0, 800.0, 600.0)),
            Some((top, Align::Center))
        );
        assert_eq!(
            place(area(0.0, 0.0, 1920.0, 500.0)),
            Some((bottom, Align::Center))
        );
        assert_eq!(
            place(area(500.0, 0.0, 900.0, 1080.0)),
            Some((top, Align::Start))
        );
        assert_eq!(
            place(area(0.0, 0.0, 1400.0, 1080.0)),
            Some((top, Align::End))
        );
        assert_eq!(place(area(0.0, 0.0, 1920.0, 1080.0)), None);

        let two = [monitor("DP-1", 1), monitor("DP-2", 2)];
        let place = Place::outside(&area(0.0, 0.0, 1920.0, 1080.0), &two);
        assert_eq!(place, Some(Place::top_of(2)));
    }

    #[test]
    fn there_is_always_a_way_to_end_it() {
        let at = |bar, area| Where { bar, area };
        // It stays where it is, whatever comes and goes elsewhere.
        assert_eq!(at(Some(1), Some(1)).bar_among(&[1, 2]), Some(1));
        assert_eq!(at(Some(2), Some(1)).bar_among(&[2]), Some(2));
        assert_eq!(at(Some(0), None).bar_among(&[5]), Some(0));
        // Its screen is gone.
        assert_eq!(at(Some(2), Some(1)).bar_among(&[1, 3]), Some(3));
        assert_eq!(at(Some(2), Some(1)).bar_among(&[1]), None);
        assert_eq!(at(Some(1), Some(1)).bar_among(&[7]), Some(7));
        // There was no room for it before.
        assert_eq!(at(None, Some(1)).bar_among(&[1]), None);
        assert_eq!(at(None, Some(1)).bar_among(&[1, 2]), Some(2));
        assert_eq!(at(None, None).bar_among(&[1, 2]), None);
    }

    #[test]
    fn scrolling_ends_when_the_screen_cannot_be_read() {
        let scroll = Scroll::new(CaptureFrame::blank(40, 30), CaptureRequest::default());
        let mut asked = 0;
        // One good picture after a bad one, and nothing good after that.
        let ended = scroll.follow(Duration::from_millis(300), || {
            asked += 1;
            if asked == 2 {
                Ok(None)
            } else {
                Err(PlatformError::NoOutputs)
            }
        });
        assert_eq!(ended, Err(PlatformError::NoOutputs.to_string()));
        assert!(asked > 3, "{asked}");
    }

    #[test]
    fn a_page_that_has_gone_too_far_is_told_until_it_is_back() {
        let view = |top: u32| {
            let rows = (top..top + 90).flat_map(|row| {
                let shade = move |x: u32| (((x + 7) * (row + 3) * 7919) >> 5) as u8;
                (0..80).flat_map(move |x| [shade(x), shade(x), shade(x), 255])
            });
            CaptureFrame::new(80, 90, rows.collect::<Vec<_>>()).unwrap()
        };
        let scroll = Scroll::new(view(0), CaptureRequest::default());
        for (top, height, is_lost) in [(30, 120, false), (400, 120, true), (70, 160, false)] {
            let began = Instant::now();
            let mut shown = Some(view(top));
            scroll.stopped.store(false, Ordering::Relaxed);
            let ended = scroll.follow(Duration::from_secs(60), || {
                let is_told = shown.is_none() && lock(&scroll.progress).lost == is_lost;
                let is_over = is_told || began.elapsed() > Duration::from_secs(20);
                scroll.stopped.store(is_over, Ordering::Relaxed);
                Ok(shown.take())
            });
            assert_eq!(ended, Ok(()));
            let progress = *lock(&scroll.progress);
            assert_eq!(
                (progress.height, progress.lost),
                (height, is_lost),
                "at {top}"
            );
        }
    }

    #[test]
    fn a_countdown_that_is_called_off_does_not_wait() {
        let count = Arc::new(Count::new(Before::Capture));
        assert!(count.wait(Duration::from_millis(1)));
        let calling = thread::spawn({
            let count = Arc::clone(&count);
            move || count.call_off()
        });
        let began = Instant::now();
        assert!(!count.wait(Duration::from_secs(60)));
        assert!(began.elapsed() < Duration::from_secs(30));
        calling.join().unwrap();
        assert!(!count.wait(Duration::ZERO));
    }
}
