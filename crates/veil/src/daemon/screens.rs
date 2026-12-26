//! The frozen screens: one fullscreen overlay per monitor, sharing one selection and one keyboard.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, Weak};
use std::thread;
use std::time::{Duration, Instant};

use rune::{
    AppHandle, Availability, Display, KeyEvent, KeyPolicy, Mods, OverlayHandle, OverlayInput,
    OverlayLevel, OverlayOptions, OverlayPlacement, OverlaySpec,
};
use veil_core::{
    CaptureFrame, Config, Document, PhysicalRect, Rgba8, SessionAction, Timeline, Travel,
};
use veil_ipc::Screens;
use veil_platform::programs::Stop;
use veil_platform::{Capture, Cover, KeyboardOwner, ditox_bridge};

use super::again::Again;
use super::dialog::ask_where;
use super::notices::Sweeper;
use super::{Holding, background, display_id, display_target, images, lock};
use crate::clipboard::Clipboard;
use crate::last_region::LastRegion;
use crate::last_tools::LastTools;
use crate::overlay::{self, CodeSearch, OVERLAY_NAMESPACE, OverlayState, PasteFrom};
use crate::picture::pixels_of;
use crate::settings::SettingsState;

type Overlay = OverlayHandle<OverlayState>;

/// What it takes to cover the screens.
pub struct Covering {
    pub turn: Holding,
    /// Nobody else covers them, or reads them.
    pub screens: Screens,
    /// Nothing is told over them.
    pub sweeper: Sweeper,
}

/// Every overlay made so far. A screen gets its own the first time there is one screen more than
/// ever before.
pub struct ScreenPool {
    app: AppHandle<SettingsState>,
    clipboard: Clipboard,
    /// The displays there are, once somebody has told.
    there: Mutex<Option<Vec<i64>>>,
    made: Mutex<Vec<Overlay>>,
    /// The capture on screen.
    open: Mutex<Weak<Board>>,
}

impl ScreenPool {
    pub fn new(app: AppHandle<SettingsState>, clipboard: Clipboard) -> Self {
        Self {
            app,
            clipboard,
            there: Mutex::default(),
            made: Mutex::default(),
            open: Mutex::default(),
        }
    }

    pub fn len(&self) -> usize {
        lock(&self.made).len()
    }

    /// Whether every frozen screen is there to choose on.
    pub fn is_choosing(&self) -> bool {
        lock(&self.open).upgrade().is_some_and(|board| {
            !board.finished.load(Ordering::SeqCst)
                && !*lock(&board.aside)
                && board.screens.iter().all(|screen| {
                    screen.seen.load(Ordering::SeqCst) || screen.lost.load(Ordering::SeqCst)
                })
        })
    }

    fn take(&self, count: usize) -> Vec<Overlay> {
        let mut made = lock(&self.made);
        while made.len() < count {
            made.push(self.app.overlay(|| (spec(), OverlayState::default())));
        }
        made[..count].to_vec()
    }

    /// Whoever is choosing leaves it.
    pub fn cancel(&self) {
        if let Some(board) = lock(&self.open).upgrade() {
            board.finish(SessionAction::Cancel, 0);
        }
    }

    /// Whether they are out of the way of a dialog that asks for the name of the file.
    pub fn is_asking(&self) -> bool {
        lock(&self.open)
            .upgrade()
            .is_some_and(|board| !board.finished.load(Ordering::SeqCst) && *lock(&board.aside))
    }

    /// Whether they are over everything else, or about to be, for somebody to choose on.
    pub fn is_covering(&self) -> bool {
        lock(&self.open)
            .upgrade()
            .is_some_and(|board| !board.finished.load(Ordering::SeqCst) && !*lock(&board.aside))
    }

    /// Whether something was decided on them and they are still on their way out.
    pub fn is_leaving(&self) -> bool {
        lock(&self.open)
            .upgrade()
            .is_some_and(|board| board.finished.load(Ordering::SeqCst))
    }

    /// Have the keyboard again when somebody is choosing.
    pub fn ask_for_keys(&self) {
        if let Some(board) = lock(&self.open).upgrade()
            && !board.finished.load(Ordering::SeqCst)
            && !*lock(&board.aside)
        {
            let at = board.typed_at.load(Ordering::SeqCst);
            board.screens[at].overlay.request_keys();
        }
    }

    /// These are the displays there are now. A capture goes on without the others.
    pub fn stay_on(&self, displays: &[Display]) {
        *lock(&self.there) = Some(displays.iter().map(display_id).collect());
        self.leave_what_is_gone();
    }

    fn leave_what_is_gone(&self) {
        let there = lock(&self.there).clone();
        let board = lock(&self.open).upgrade();
        let (Some(there), Some(board)) = (there, board) else {
            return;
        };
        for (slot, screen) in board.screens.iter().enumerate() {
            if !there.contains(&screen.display) {
                board.lose(slot);
            }
        }
    }

    /// Show every captured screen frozen, the one in use first and with `chosen` selected on it.
    /// `asks` says whether a name for the file may still be chosen. `finish` is told once what was
    /// decided, and on which screen. Not on the UI thread: a large image takes a while to get ready.
    pub fn show(
        &self,
        capture: Capture,
        chosen: Option<PhysicalRect>,
        config: &Arc<Config>,
        covering: Covering,
        asks: bool,
        finish: Finish,
    ) -> Showing {
        let mut captured = capture.screens;
        captured.sort_by_key(|screen| !screen.monitor.focused);
        let mut windows = capture.windows;
        let screens =
            self.take(captured.len())
                .into_iter()
                .zip(&captured)
                .map(|(overlay, captured)| Screen {
                    overlay,
                    display: captured.monitor.display_id,
                    name: captured.monitor.name.clone(),
                    seen: AtomicBool::new(false),
                    has_keys: AtomicBool::new(false),
                    is_worked_on: AtomicBool::new(false),
                    lost: AtomicBool::new(false),
                    again: Again::default(),
                });
        let (tell, told) = mpsc::channel();
        let board = Arc::new(Board {
            screens: screens.collect(),
            active: AtomicUsize::new(0),
            chosen: AtomicUsize::new(NOBODY),
            held: AtomicUsize::new(NOBODY),
            typed_at: AtomicUsize::new(0),
            is_moving: AtomicBool::new(false),
            typed_before: KeyboardOwner::now(),
            mods: Mutex::new(Mods::NONE),
            tools_at: AtomicUsize::new(0),
            timeline: Timeline::default(),
            finished: AtomicBool::new(false),
            aside: Mutex::new(false),
            pasted: Mutex::default(),
            config: Arc::clone(config),
            asks,
            finish,
            tell,
            cover: Mutex::new(capture.cover),
            clipboard: self.clipboard.clone(),
            covered: Mutex::new(Some(covering.screens)),
            sweeper: covering.sweeper,
            _turn: covering.turn,
        });
        *lock(&self.open) = Arc::downgrade(&board);
        let last = LastRegion::load();
        let tools = LastTools::load().and_then(|last| last.with(config));
        for (slot, captured) in captured.into_iter().enumerate() {
            let Screen {
                overlay,
                display,
                name,
                ..
            } = &board.screens[slot];
            let windows = windows.remove(name).unwrap_or_default();
            let last = last
                .as_ref()
                .and_then(|last| last.on(&captured.monitor).ok());
            let pixels = pixels_of(&captured.frame);
            overlay.set_display(display_target(*display));
            overlay.set_placement(Some(OverlayPlacement::FullScreen));
            overlay.update({
                let (board, config) = (Arc::clone(&board), Arc::clone(config));
                move |state, tx| {
                    tx.instant();
                    let decide = {
                        let board = Arc::clone(&board);
                        Arc::new(move |action| board.decide(action, slot))
                    };
                    state.load_capture(
                        captured.monitor,
                        captured.frame,
                        pixels,
                        windows,
                        &config,
                        Some(decide),
                    );
                    state.last_region_hint = last;
                    connect(state, &board, slot, &config);
                    if let Some(session) = state.session.as_mut() {
                        session.share_history(board.timeline.clone(), slot);
                        if let Some(tools) = tools {
                            session.use_tools(tools);
                        }
                        if let Some(chosen) = chosen.filter(|_| slot == 0) {
                            session.open_with(chosen);
                            state.follow_session();
                        }
                    }
                }
            });
            overlay.show();
            if slot == 0 {
                overlay.request_keys()
            } else {
                overlay.release_keys()
            }
            // Kept for as long as nothing gets there, which must not keep the next capture waiting.
            let board = Arc::downgrade(&board);
            overlay.after_presented(move |_, outcome, _| {
                if let Some(board) = board.upgrade().filter(|_| outcome.is_presented()) {
                    let screen = &board.screens[slot];
                    screen.seen.store(true, Ordering::SeqCst);
                    let _ = board.tell.send(Shown::Seen);
                    if let Some(cover) = &*lock(&board.cover) {
                        cover.lift(screen.display);
                    }
                }
            });
        }
        // One may have gone since they were photographed, when nobody was there to be told.
        self.leave_what_is_gone();
        background({
            let (board, config) = (Arc::downgrade(&board), Arc::clone(config));
            move || look_for_helpers(&board, &config)
        });
        Showing {
            told,
            board: Arc::downgrade(&board),
        }
    }
}

/// Frozen screens on their way to being seen.
pub struct Showing {
    told: Receiver<Shown>,
    board: Weak<Board>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Shown {
    Seen,
    /// Someone decided before there was anything to see.
    Closed,
    /// Nothing got to any screen, and nothing will. This is why.
    Never(String),
}

impl Showing {
    pub fn wait(self, limit: Duration) -> Shown {
        const EVERY: Duration = Duration::from_millis(250);
        /// By now what failed the time before has been tried again.
        const TRIED: Duration = Duration::from_secs(1);
        let began = Instant::now();
        loop {
            match self.told.recv_timeout(EVERY) {
                Ok(shown) => return shown,
                Err(RecvTimeoutError::Disconnected) => return Shown::Closed,
                Err(RecvTimeoutError::Timeout) => {}
            }
            let Some(board) = self.board.upgrade() else {
                return Shown::Closed;
            };
            // Rune tells of a surface that cannot be had only the first time.
            let failed = began.elapsed() > TRIED
                && board
                    .screens
                    .iter()
                    .all(|screen| screen.overlay.failure().is_some());
            if failed || began.elapsed() > limit {
                let why = board.failure();
                return if board.close() {
                    Shown::Never(why)
                } else {
                    Shown::Closed
                };
            }
        }
    }
}

/// What to do with the decision taken on the screen of that name, and the name for the file when
/// one was chosen.
pub type Finish = Box<dyn Fn(SessionAction, Option<PathBuf>, &str) + Send + Sync>;

/// How long the frozen screens may take to be gone before a dialog is shown all the same.
const LEAVE_LIMIT: Duration = Duration::from_secs(1);

const NOBODY: usize = usize::MAX;

/// A frozen screen.
struct Screen {
    overlay: Overlay,
    display: i64,
    name: String,
    /// What the overlay draws has got to it.
    seen: AtomicBool,
    has_keys: AtomicBool,
    /// Something is drawn there, or being typed.
    is_worked_on: AtomicBool,
    /// Unplugged, or impossible to draw on.
    lost: AtomicBool,
    again: Again,
}

/// The screens of one capture and what they have to agree on.
struct Board {
    screens: Vec<Screen>,
    /// The screen under the pointer.
    active: AtomicUsize,
    /// The screen holding the selection, or `NOBODY`.
    chosen: AtomicUsize,
    /// The screen on which something is being dragged, or `NOBODY`.
    held: AtomicUsize,
    /// The screen that has the keyboard, or has asked for it. What is typed goes on to the one it
    /// is meant for.
    typed_at: AtomicUsize,
    /// Whether the one that had the keyboard before still asks for it, too.
    is_moving: AtomicBool,
    /// Who gets the keyboard again when they are gone.
    typed_before: KeyboardOwner,
    /// Shift, Alt and the others that are held, as far as anybody was told.
    mods: Mutex<Mods>,
    /// The screen on which the tools are as they were chosen last, or `NOBODY` while they are on
    /// their way to another one.
    tools_at: AtomicUsize,
    /// What was done on them, in the order it was done.
    timeline: Timeline,
    finished: AtomicBool,
    /// Whether they are out of the way for a while. Held while they are hidden or shown.
    aside: Mutex<bool>,
    /// Pictures that were asked for and are read, until the screen that waits for them takes them.
    pasted: Mutex<Option<Pasted>>,
    config: Arc<Config>,
    asks: bool,
    finish: Finish,
    tell: Sender<Shown>,
    /// What is over the screens until the overlays get to them.
    cover: Mutex<Option<Cover>>,
    clipboard: Clipboard,
    /// Kept for as long as they are over the screens.
    covered: Mutex<Option<Screens>>,
    sweeper: Sweeper,
    /// Given back once every screen is gone.
    _turn: Holding,
}

type Pasted = (Stop, Vec<Result<Arc<CaptureFrame>, String>>);

impl Board {
    fn others(&self, slot: usize) -> impl Iterator<Item = &Overlay> {
        self.screens
            .iter()
            .enumerate()
            .filter(move |(at, _)| *at != slot)
            .map(|(_, screen)| &screen.overlay)
    }

    fn is_lost(&self, slot: usize) -> bool {
        self.screens[slot].lost.load(Ordering::SeqCst)
    }

    /// The first screen that is still there.
    fn first_left(&self) -> Option<usize> {
        (0..self.screens.len()).find(|slot| !self.is_lost(*slot))
    }

    /// The screen that is worked on: the one with the selection, or else the one under the pointer.
    fn used(&self) -> usize {
        match self.chosen.load(Ordering::SeqCst) {
            NOBODY => self.active.load(Ordering::SeqCst),
            chosen => chosen,
        }
    }

    /// The screen that what is typed is meant for: the one on which something is being dragged, or
    /// else the one that is worked on.
    fn typed_for(&self) -> usize {
        match self.held.load(Ordering::SeqCst) {
            NOBODY => self.used(),
            held => held,
        }
    }

    /// Somebody decided on the screen at `slot`. What is worked on may be on another one.
    fn decide(self: &Arc<Self>, action: SessionAction, slot: usize) {
        let used = self.used();
        if used == slot || self.is_lost(used) {
            self.finish(action, slot);
            return;
        }
        match action {
            // Leaving, where there is nothing to leave, is a step back where there is.
            SessionAction::Cancel => {
                if self.held.load(Ordering::SeqCst) == NOBODY {
                    self.screens[used].overlay.update(|state, tx| {
                        tx.instant();
                        state.step_back(true);
                    });
                }
            }
            // A colour is taken besides what was chosen.
            SessionAction::CopyHex(hex) if self.chosen.load(Ordering::SeqCst) != NOBODY => {
                self.screens[slot].overlay.update(move |state, tx| {
                    tx.instant();
                    if let Some(color) = Rgba8::from_hex(&hex) {
                        state.copy_this_color(color);
                    }
                });
            }
            action => self.finish(action, slot),
        }
    }

    fn finish(self: &Arc<Self>, action: SessionAction, slot: usize) {
        match action {
            SessionAction::SaveAs(document) if self.asks => self.save_as(document, slot),
            action => self.finish_with(action, None, slot),
        }
    }

    fn finish_with(self: &Arc<Self>, action: SessionAction, path: Option<PathBuf>, slot: usize) {
        if self.config.capture.remember_tools && !self.finished.load(Ordering::SeqCst) {
            self.keep_tools(slot);
        }
        if self.close() {
            let _ = self.tell.send(Shown::Closed);
            (self.finish)(action, path, &self.screens[slot].name);
        }
    }

    /// Ask for the name of the file, with the screens out of the way of the dialog. Without one
    /// they come back as they were.
    fn save_as(self: &Arc<Self>, document: Document, slot: usize) {
        let mut aside = lock(&self.aside);
        if self.finished.load(Ordering::SeqCst) || *aside {
            return;
        }
        *aside = true;
        let (tell, gone) = mpsc::channel::<()>();
        for Screen { overlay, .. } in &self.screens {
            overlay.release_keys();
            overlay.hide();
            let tell = tell.clone();
            overlay.after_hidden(move |_, _| drop(tell));
        }
        drop((aside, tell));
        let board = Arc::clone(self);
        background(move || {
            // It ends when the last one that could tell something is gone.
            let _ = gone.recv_timeout(LEAVE_LIMIT);
            *lock(&board.covered) = None;
            board.sweeper.rest();
            let usual = document
                .export_format
                .unwrap_or(board.config.general.format);
            let is_open = || !board.finished.load(Ordering::SeqCst);
            match ask_where(&board.config, usual, is_open) {
                Ok(Some(path)) => {
                    board.finish_with(SessionAction::SaveAs(document), Some(path), slot);
                }
                Ok(None) => board.come_back(slot, None),
                Err(why) => board.come_back(slot, Some((document, why))),
            }
        });
    }

    /// Show the screens again: no name was chosen, or nobody could be asked for one, which is what
    /// `failed` tells.
    fn come_back(self: &Arc<Self>, slot: usize, failed: Option<(Document, String)>) {
        // Whoever covers them by now has to share them with this.
        let covered = Screens::cover(&veil_ipc::socket_path());
        *lock(&self.covered) = covered;
        self.sweeper.go_on();
        let mut aside = lock(&self.aside);
        if self.finished.load(Ordering::SeqCst) {
            return;
        }
        *aside = false;
        let Some(left) = self.first_left() else {
            drop(aside);
            // They are all gone, and there is nothing to choose on.
            let action = failed.map_or(SessionAction::Cancel, |(document, _)| {
                SessionAction::SavePng(document)
            });
            self.finish_with(action, None, slot);
            return;
        };
        if let Some((_, why)) = failed {
            let seen = if self.is_lost(slot) { left } else { slot };
            self.screens[seen].overlay.update(move |state, tx| {
                tx.instant();
                let trouble = format!("Could not ask for a name: {why}. Save still works");
                state.trouble = Some(trouble);
            });
        }
        for at in (0..self.screens.len()).filter(|at| !self.is_lost(*at)) {
            self.show(at);
        }
    }

    /// Show the screen at `slot` once more, with the keyboard if that is where it was.
    fn show(&self, slot: usize) {
        let overlay = &self.screens[slot].overlay;
        overlay.show();
        if self.typed_at.load(Ordering::SeqCst) == slot {
            overlay.request_keys();
        } else {
            overlay.release_keys();
        }
    }

    /// The next capture begins with the tools as they are on the screen at `slot`, and waits until
    /// they are written down.
    fn keep_tools(self: &Arc<Self>, slot: usize) {
        let board = Arc::clone(self);
        self.screens[slot].overlay.update_if(move |state, _| {
            if let Some(session) = &state.session {
                let tools = LastTools::new(&board.config, session.tool_choices());
                background(move || {
                    tools.save();
                    drop(board);
                });
            }
            false
        });
    }

    /// Why nothing can be seen.
    fn failure(&self) -> String {
        let told = self
            .screens
            .iter()
            .find_map(|screen| screen.overlay.failure());
        told.unwrap_or_else(|| "the compositor did not show them".into())
    }

    /// Take every screen away. `false` when that was done already.
    fn close(self: &Arc<Self>) -> bool {
        let _still = lock(&self.aside);
        if self.finished.swap(true, Ordering::SeqCst) {
            return false;
        }
        *lock(&self.cover) = None;
        self.typed_before.give_it_back();
        for Screen { overlay, .. } in &self.screens {
            overlay.release_keys();
            overlay.hide();
            overlay.update(|state, _| state.clear());
            // The next capture has to wait until the compositor has taken this one away.
            let board = Arc::clone(self);
            overlay.after_hidden(move |_, _| drop(board));
        }
        true
    }

    /// What the screen at `slot` was drawn on is gone. What was done there is worth another try.
    fn fail(self: &Arc<Self>, slot: usize) {
        if !self.screens[slot].seen.load(Ordering::SeqCst) {
            self.lose(slot);
            return;
        }
        // Whatever took it may have taken the others, which find out only when they are drawn.
        for other in self.others(slot) {
            other.after_presented(|_, _, _| {});
        }
        let board = Arc::clone(self);
        background(move || {
            let screen = &board.screens[slot];
            let wanted = || {
                !board.finished.load(Ordering::SeqCst)
                    && !board.is_lost(slot)
                    && !*lock(&board.aside)
            };
            let show = || board.show(slot);
            if !screen.again.show(&screen.overlay, show, wanted) {
                board.lose(slot);
            }
        });
    }

    /// The screen at `slot` cannot be seen any more. The capture goes on over the others, and ends
    /// when there are none.
    fn lose(self: &Arc<Self>, slot: usize) {
        if self.screens[slot].lost.swap(true, Ordering::SeqCst) {
            return;
        }
        let Some(left) = self.first_left() else {
            self.end_without_screens(slot);
            return;
        };
        self.hold(slot, false);
        let _ = self
            .chosen
            .compare_exchange(slot, NOBODY, Ordering::SeqCst, Ordering::Relaxed);
        let _ = self
            .active
            .compare_exchange(slot, left, Ordering::SeqCst, Ordering::Relaxed);
        if self.typed_at.load(Ordering::SeqCst) == slot {
            self.type_at(left);
        }
        self.bring_tools();
        self.hand_modifiers();
    }

    /// The screen at `slot` was the last one.
    fn end_without_screens(self: &Arc<Self>, slot: usize) {
        // Whoever is asked for a name needs none of them. `come_back` sees to the rest.
        if *lock(&self.aside) {
            return;
        }
        let was_seen = |screen: &Screen| screen.seen.load(Ordering::SeqCst);
        if self.screens.iter().any(was_seen) {
            self.finish(SessionAction::Cancel, slot);
            return;
        }
        let why = self.failure();
        if self.close() {
            let _ = self.tell.send(Shown::Never(why));
        }
    }

    /// Move the keyboard to the screen at `slot`. Never while a button is held: Hyprland lets go
    /// of it then, and that would end what is being dragged.
    fn type_at(self: &Arc<Self>, slot: usize) {
        if self.typed_at.swap(slot, Ordering::SeqCst) == slot {
            return;
        }
        self.is_moving.store(true, Ordering::SeqCst);
        self.screens[slot].overlay.request_keys();
        if self.screens[slot].has_keys.load(Ordering::SeqCst) {
            self.settle(slot);
        }
    }

    /// Have the others let go of the keyboard, but only once it stays at `slot`: with nobody asking
    /// for it in between, a key would go to a window underneath. Hyprland gives it back to the
    /// screen under the pointer when that one asks for it as well. Then it stays there.
    fn settle(self: &Arc<Self>, slot: usize) {
        const STAYS: Duration = Duration::from_millis(60);
        let board = Arc::downgrade(self);
        background(move || {
            thread::sleep(STAYS);
            let Some(board) = board.upgrade() else {
                return;
            };
            let aside = lock(&board.aside);
            if *aside
                || board.finished.load(Ordering::SeqCst)
                || board.typed_at.load(Ordering::SeqCst) != slot
            {
                return;
            }
            let has_keys = |screen: &Screen| screen.has_keys.load(Ordering::SeqCst);
            if let Some(there) = board.screens.iter().position(has_keys) {
                board.typed_at.store(there, Ordering::SeqCst);
                board.is_moving.store(false, Ordering::SeqCst);
                for other in board.others(there) {
                    other.release_keys();
                }
            }
        });
    }

    /// The keyboard has come to the screen at `slot`, or gone from it.
    fn keys_at(self: &Arc<Self>, slot: usize, came: bool) {
        self.screens[slot].has_keys.store(came, Ordering::SeqCst);
        if self.typed_at.load(Ordering::SeqCst) != slot {
            return;
        }
        if came {
            if self.is_moving.load(Ordering::SeqCst) {
                self.settle(slot);
            }
            return;
        }
        // Nobody will tell what is let go from now on. But a drag ends as it began.
        *lock(&self.mods) = Mods::NONE;
        if self.held.load(Ordering::SeqCst) == NOBODY {
            self.hand_modifiers();
        }
    }

    /// Have the modifiers that are held count on the screen that keys are meant for, and on no
    /// other: they may be let go when the pointer is somewhere else.
    fn hand_modifiers(&self) {
        let (held, typed_for) = (*lock(&self.mods), self.typed_for());
        for (slot, screen) in self.screens.iter().enumerate() {
            let mods = if slot == typed_for { held } else { Mods::NONE };
            screen.overlay.update_if(move |state, tx| {
                let is_seen = state.hold_modifiers(mods);
                if is_seen {
                    tx.instant();
                }
                is_seen
            });
        }
    }

    /// The tools, the magnifier and the card with the keys go along to the screen that is worked on
    /// now.
    fn bring_tools(self: &Arc<Self>) {
        let from = self.tools_at.load(Ordering::SeqCst);
        // Those that are on their way see for themselves where to go on to.
        if from == NOBODY || from == self.used() {
            return;
        }
        let board = Arc::clone(self);
        self.screens[from].overlay.update(move |state, tx| {
            let to = board.used();
            let still_here = to != from
                && board
                    .tools_at
                    .compare_exchange(from, NOBODY, Ordering::SeqCst, Ordering::Relaxed)
                    .is_ok();
            let Some(carried) = still_here.then(|| state.leave()).flatten() else {
                return;
            };
            tx.instant();
            let next = Arc::clone(&board);
            board.screens[to].overlay.update(move |state, tx| {
                tx.instant();
                state.arrive(carried);
                next.tools_at.store(to, Ordering::SeqCst);
                next.bring_tools();
                next.bring_pasted();
            });
        });
    }

    /// Give the pictures that were read to the screen that waits for them, which goes on to the one
    /// that is worked on like the tools do.
    fn bring_pasted(self: &Arc<Self>) {
        let at = self.tools_at.load(Ordering::SeqCst);
        // Otherwise they are on their way, and this is done again once they are there.
        let Some(screen) = self.screens.get(at) else {
            return;
        };
        let board = Arc::clone(self);
        screen.overlay.update_if(move |state, tx| {
            if !state.pasting.is_open() {
                return false;
            }
            let pasted = lock(&board.pasted).take();
            let came = pasted.is_some();
            if let Some((asked, images)) = pasted {
                tx.instant();
                state.receive_paste(&asked, images);
            }
            came
        });
    }

    /// The colour asked for on the screen at `slot` is under the pointer, on another one.
    fn copy_far_color(self: &Arc<Self>, slot: usize) {
        let there = self.active.load(Ordering::SeqCst);
        if there == slot {
            return;
        }
        let board = Arc::clone(self);
        self.screens[there].overlay.update_if(move |state, _| {
            if let Some(color) = state.color_under_pointer() {
                board.screens[slot].overlay.update(move |state, tx| {
                    tx.instant();
                    state.copy_this_color(color);
                });
            }
            false
        });
    }

    /// A drag began or ended on a screen. What is still being typed on another one is taken first:
    /// what is done here comes after it, and so do the keys. Returns whether something is drawn on
    /// another one.
    fn hold(&self, slot: usize, held: bool) -> bool {
        let (from, to) = if held { (NOBODY, slot) } else { (slot, NOBODY) };
        let _ = self
            .held
            .compare_exchange(from, to, Ordering::SeqCst, Ordering::Relaxed);
        for other in self.others(slot).filter(|_| held) {
            other.update_if(|state, tx| {
                let typing = state.is_typing();
                if typing {
                    tx.instant();
                    tx.blur();
                    state.take_typed();
                    state.follow_session();
                }
                typing
            });
        }
        self.hand_modifiers();
        self.screens.iter().enumerate().any(|(at, screen)| {
            at != slot && screen.is_worked_on.load(Ordering::SeqCst) && !self.is_lost(at)
        })
    }

    /// The pointer went to another screen.
    fn point_at(self: &Arc<Self>, slot: usize) {
        if self.active.swap(slot, Ordering::SeqCst) == slot {
            return;
        }
        if self.chosen.load(Ordering::SeqCst) == slot {
            self.type_at(slot);
        }
        for other in self.others(slot) {
            other.update(|state, tx| {
                if let Some(session) = state
                    .session
                    .as_mut()
                    .filter(|session| session.crop.is_none())
                {
                    tx.instant();
                    session.cursor = None;
                }
            });
        }
        self.bring_tools();
        self.hand_modifiers();
    }

    /// Only one screen has a region: choosing on one puts away the others'. Undo brings it back.
    fn choose(self: &Arc<Self>, slot: usize, has_region: bool, is_worked_on: bool) {
        let screen = &self.screens[slot];
        screen.is_worked_on.store(is_worked_on, Ordering::SeqCst);
        if !has_region {
            let had_it =
                self.chosen
                    .compare_exchange(slot, NOBODY, Ordering::SeqCst, Ordering::Relaxed);
            if had_it.is_ok() {
                self.bring_tools();
                self.hand_modifiers();
            }
            return;
        }
        if self.chosen.swap(slot, Ordering::SeqCst) == slot {
            return;
        }
        for other in self.others(slot) {
            other.update(|state, tx| {
                if state.give_way() {
                    tx.instant();
                }
            });
        }
        // There is text to type there.
        self.type_at(slot);
        self.bring_tools();
        self.hand_modifiers();
    }

    /// Go a step back, or forward again, on the screens where it was done. What was done on a screen
    /// that is gone cannot be seen any more, so the next step is taken with it.
    fn travel(&self, way: Travel) -> bool {
        while let Some(step) = self.timeline.travel(way) {
            let mut seen = false;
            for slot in step {
                seen |= !self.is_lost(slot);
                self.screens[slot].overlay.update(move |state, tx| {
                    tx.instant();
                    state.change(|session| {
                        session.cancel_drag();
                        session.travel(way)
                    });
                });
            }
            if seen {
                return true;
            }
        }
        false
    }

    /// Hand a key that went down or up to the screen it is meant for. `false` when that is the one
    /// that got it.
    fn redirect(&self, slot: usize, event: &KeyEvent, down: bool) -> bool {
        *lock(&self.mods) = event.mods;
        let target = self.typed_for();
        let Some(screen) = self.screens.get(target).filter(|_| target != slot) else {
            return false;
        };
        let event = event.clone();
        screen.overlay.update(move |state, tx| {
            if down {
                overlay::on_key_direct(state, &event, tx);
            } else {
                overlay::on_key_up_direct(state, &event);
            }
        });
        true
    }
}

/// Give `state` its links to the other screens and to everything that has to happen off the UI
/// thread.
fn connect(state: &mut OverlayState, board: &Arc<Board>, slot: usize, config: &Arc<Config>) {
    let screen = &board.screens[slot].overlay;
    let clipboard = board.clipboard.clone();
    let link = || Arc::clone(board);
    let board = link();
    state.on_lost = Some(Arc::new(move || board.fail(slot)));
    let board = link();
    state.on_focus = Some(Arc::new(move || board.point_at(slot)));
    let board = link();
    state.on_keys = Some(Arc::new(move |came| board.keys_at(slot, came)));
    let board = link();
    state.on_modifiers = Some(Arc::new(move |held| *lock(&board.mods) = held));
    let board = link();
    state.on_far_color = Some(Arc::new(move || board.copy_far_color(slot)));
    let board = link();
    state.on_selection_change = Some(Arc::new(move |has_region, is_worked_on| {
        board.choose(slot, has_region, is_worked_on);
    }));
    let board = link();
    state.on_hold = Some(Arc::new(move |held| board.hold(slot, held)));
    let board = link();
    state.on_travel = Some(Arc::new(move |way| board.travel(way)));
    let board = link();
    state.on_key_redirect = Some(Arc::new(move |event, down| {
        board.redirect(slot, event, down)
    }));

    state.on_drawn = Some(Arc::new({
        let screen = screen.clone();
        move || {
            screen.update_if(|state, tx| {
                tx.instant();
                state.receive_drawn();
                state.session.is_some()
            });
        }
    }));
    state.on_find_codes = Some(Arc::new({
        let (screen, search) = (screen.clone(), Arc::new(Mutex::new(CodeSearch::default())));
        move |document, stop| {
            let (screen, search) = (screen.clone(), Arc::clone(&search));
            background(move || {
                // A held arrow key makes many regions, and only the last one matters.
                let mut search = lock(&search);
                if stop.is_called_off() {
                    return;
                }
                let codes = search.look_through(&document);
                screen.update_if(move |state, tx| {
                    tx.instant();
                    state.receive_codes(&stop, &codes)
                });
            });
        }
    }));
    state.on_ocr_inline = Some(Arc::new({
        let (screen, config) = (screen.clone(), Arc::clone(config));
        move |document, stop| {
            let (screen, config) = (screen.clone(), Arc::clone(&config));
            background(move || {
                let read = overlay::read_text_in(&document, &config.ocr, &stop);
                screen.update(move |state, tx| {
                    tx.instant();
                    state.receive_ocr_result(&stop, read);
                });
            });
        }
    }));
    let board = link();
    state.on_paste_image = Some(Arc::new(move |from, stop| {
        // A clipboard or a disk may take longer than the capture is there.
        let board = Arc::downgrade(&board);
        background(move || {
            let images = match &from {
                PasteFrom::Clipboard => vec![images::from_clipboard(&stop)],
                PasteFrom::Files(paths) => images::from_files(paths, &stop),
            };
            if let Some(board) = board.upgrade() {
                *lock(&board.pasted) = Some((stop, images));
                board.bring_pasted();
            }
        });
    }));
    state.on_copy_text_keep_open = Some(Arc::new({
        let screen = screen.clone();
        move |text| {
            let (screen, clipboard) = (screen.clone(), clipboard.clone());
            background(move || {
                let copied = clipboard.copy_text(&text);
                screen.update(move |state, tx| {
                    tx.instant();
                    state.receive_copied(copied);
                });
            });
        }
    }));
    state.on_ditox_list = Some(Arc::new({
        let screen = screen.clone();
        move |stop| {
            let screen = screen.clone();
            background(move || {
                let list = overlay::list_ditox_images(20);
                screen.update(move |state, tx| {
                    tx.instant();
                    state.receive_ditox_list(&stop, list);
                });
            });
        }
    }));
    state.on_ditox_pick = Some(Arc::new({
        let screen = screen.clone();
        move |id, stop| {
            let screen = screen.clone();
            background(move || {
                let picked = overlay::fetch_ditox_image(id);
                screen.update(move |state, tx| {
                    tx.instant();
                    state.receive_ditox_image(&stop, picked);
                });
            });
        }
    }));
    state.on_open_url = Some(Arc::new(|url| {
        background(move || {
            if let Err(err) = veil_platform::open_url(&url) {
                veil_platform::complain!("{err}");
            }
        });
    }));
}

/// Find out which other programs are there to work with. Looking takes longer than showing the
/// screens may.
fn look_for_helpers(board: &Weak<Board>, config: &Config) {
    let ditox_installed = ditox_bridge::is_installed();
    let ditox_available = config.ditox.enabled && ditox_bridge::is_running();
    let Some(board) = board.upgrade() else { return };
    for screen in &board.screens {
        screen.overlay.update_if(move |state, tx| {
            let found = (ditox_installed, ditox_available);
            if state.session.is_none() || (state.ditox_installed, state.ditox_available) == found {
                return false;
            }
            tx.instant();
            (state.ditox_installed, state.ditox_available) = found;
            true
        });
    }
}

fn spec() -> OverlaySpec<OverlayState> {
    let options = OverlayOptions {
        placement: Some(OverlayPlacement::FullScreen),
        level: OverlayLevel::AboveOverlays,
        keys: KeyPolicy::Exclusive,
        input: OverlayInput::All,
        ..Default::default()
    };
    OverlaySpec::new(OVERLAY_NAMESPACE, (1280.0, 720.0), overlay::view)
        .options(options)
        .on_key(overlay::on_key)
        .on_availability(|state, availability, _| {
            // Its surface failed, or the compositor closed it.
            if availability == Availability::Unavailable
                && let Some(lost) = state.on_lost.clone()
            {
                lost();
            }
        })
        .modifier_keys()
        .release_gpu_when_hidden()
}
