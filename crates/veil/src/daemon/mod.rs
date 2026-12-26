//! Veil while it runs: one Rune loop without a window of its own, every surface Veil draws, and
//! all the work that has no place on the UI thread.
//!
//! `veil daemon` stays until told to stop. Without it, a command runs the same code for as long as
//! something is on screen or under way.

mod actions;
mod after;
mod again;
mod capture;
mod config;
mod corner;
mod dialog;
mod holders;
mod images;
mod live;
mod notices;
mod outcome;
mod pins;
mod recording;
mod requests;
mod screens;
#[cfg(target_os = "windows")]
mod shortcuts;
mod tray;
mod upload;
mod windows;

use std::fmt::Display as Printed;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Once, PoisonError, Weak};
use std::thread;
use std::time::{Duration, Instant};

use rune::tray::Tray;
use rune::{
    App, AppHandle, AppSpec, DiagnosticCode, Display, DisplayTarget, NativeDisplayId, OverlayHandle,
};
use veil_core::Config;
use veil_ipc::{CaptureTimes, Request, Response, Running, Server, StatusReport};
use veil_platform::console;
use veil_platform::programs::Stop;

use crate::clipboard::Clipboard;
use crate::settings::{self, SETTINGS_LEAST_SIZE, SETTINGS_SIZE, SettingsState};
use crate::toast::ToastState;
use crate::{startup, theme};

use self::capture::LEAVE_LIMIT;
use self::config::ConfigStore;
use self::corner::Corner;
use self::holders::{Held, Holders};
use self::live::{Before, Live};
use self::notices::{Cleared, Notice};
use self::pins::PinBoard;
use self::screens::ScreenPool;

pub use self::actions::{hand_on, name_of};
pub use self::capture::capture_and_leave;
pub use self::windows::{open_settings, open_trimmer};

/// How long the loop may be busy with one thing before it counts as stuck.
const STALL_LIMIT: Duration = Duration::from_secs(15);

/// Everything a running Veil has.
pub struct Daemon {
    app: AppHandle<SettingsState>,
    config: ConfigStore,
    clipboard: Clipboard,
    screens: ScreenPool,
    pins: PinBoard,
    toast: OverlayHandle<ToastState>,
    corner: Mutex<Corner>,
    /// The screens are clear for other processes, from the one that asked first on.
    aside: Mutex<Vec<(Instant, Cleared)>>,
    live: Live,
    tray: Mutex<Option<Tray>>,
    /// When a click on the icon last ended something.
    ended_with_a_click: Mutex<Option<Instant>>,
    /// Held by the one capture that can be open at a time.
    turn: Arc<Holders>,
    /// Held by the countdowns to captures that need nobody to choose.
    counted: Arc<Holders>,
    /// Held by whatever has to be finished before leaving.
    under_way: Arc<Holders>,
    leaving: AtomicBool,
    finished_up: Once,
    /// Ends what was not finished in time for leaving, and what has not been worth waiting for.
    last_call: Stop,
    /// Held while the text in a copy is read for Ditox.
    indexing: Mutex<()>,
    /// What it runs for, or `None` when it is resident.
    errand: Option<Weak<Errand>>,
    /// Whether somebody waits for what comes out of that errand.
    is_awaited: bool,
    /// Whether what happens is told on screen. Otherwise it is only told to whoever ran `veil`.
    speaks: bool,
    /// Whether the standard output is for a picture, and nothing else can be written there.
    is_piped: bool,
    failure: Mutex<Option<String>>,
    /// Where the other `veil` commands find it.
    place: Mutex<Option<Running>>,
    started: Instant,
    last_capture: Mutex<Option<CaptureTimes>>,
    last_saved: Mutex<Option<PathBuf>>,
    #[cfg(target_os = "windows")]
    shortcuts: shortcuts::Shortcuts,
}

/// How a Veil goes about what it is there for. See the fields of [`Daemon`].
struct Manner {
    is_awaited: bool,
    speaks: bool,
    is_piped: bool,
}

impl Manner {
    const RESIDENT: Self = Self {
        is_awaited: false,
        speaks: true,
        is_piped: false,
    };
}

/// The configuration as it is on disk, with what is wrong in it told on the terminal.
pub fn config() -> Arc<Config> {
    let store = ConfigStore::open(veil_core::config::config_path());
    for problem in store.problems() {
        veil_platform::complain!("config.toml: {problem}");
    }
    store.get()
}

/// The same for what must not be done with any other: an error when nobody can tell what it says.
#[cfg(target_os = "linux")]
pub fn certain_config() -> Result<Arc<Config>, String> {
    let store = ConfigStore::open(veil_core::config::config_path());
    match store.unknown() {
        Some(reason) => Err(format!("config.toml: {reason}")),
        None => Ok(config()),
    }
}

/// Run until told to stop, answering the other `veil` commands at `server`.
pub fn run_resident(server: Server) -> Result<(), String> {
    let (app, daemon) = Daemon::new(windowless(), None, Manner::RESIDENT);
    tray::show(&daemon);
    // On Windows Veil has to take them. Anywhere else they may have changed since it was here.
    #[cfg(target_os = "windows")]
    daemon.change_shortcuts(true);
    #[cfg(not(target_os = "windows"))]
    background({
        let daemon = Arc::clone(&daemon);
        move || daemon.change_shortcuts(false)
    });
    daemon.listen(server)?;
    daemon.report_config_problems();
    background(veil_platform::private_file::remove_leftovers);
    #[cfg(target_os = "linux")]
    crate::warm_up::start();
    daemon.save_left_behind();
    daemon.run(app)
}

/// Do what `request` asks and leave once nothing is left of it on screen. While it lasts, the
/// other `veil` commands find this process at `server` as they would find the resident one.
pub fn run_once(request: Request, server: Option<Server>) -> Result<(), String> {
    let app = windowless();
    let errand = Arc::new(Errand(app.handle()));
    let manner = Manner {
        is_awaited: request.wants_result(),
        // Someone at a terminal, or waiting for a file, is told there and wants the prompt back.
        speaks: !console::is_read() && !waits_for_a_file(&request),
        is_piped: matches!(&request, Request::Capture(request) if request.stdout),
    };
    let (app, daemon) = Daemon::new(app, Some(Arc::downgrade(&errand)), manner);
    if let Some(server) = server {
        daemon.listen(server)?;
    }
    background({
        let daemon = Arc::clone(&daemon);
        move || {
            let work = daemon.work();
            let wants_result = request.wants_result();
            if matches!(request, Request::Record(_)) {
                daemon.save_left_behind();
            }
            match daemon.answer(until_done(request), true) {
                Response::Saved { path } => daemon.print(path.display()),
                Response::Error { message } => daemon.fail(true, &message),
                Response::Cancelled if wants_result => daemon.fail(true, "cancelled"),
                Response::Closing => daemon.fail(true, "it was told to stop before it began"),
                _ => {}
            }
            drop((work, errand));
        }
    });
    daemon.run(app)?;
    lock(&daemon.failure).take().map_or(Ok(()), Err)
}

fn waits_for_a_file(request: &Request) -> bool {
    match request {
        Request::Capture(request) => request.has_place(),
        Request::ScrollCapture { output_path, .. } => output_path.is_some(),
        Request::Record(request) => request.output_path.is_some(),
        _ => false,
    }
}

/// `request`, answered once everything is done.
fn until_done(mut request: Request) -> Request {
    match &mut request {
        Request::Capture(request) => request.wait = true,
        Request::Record(request) => request.wait = true,
        Request::ScrollCapture { wait, .. } => *wait = true,
        _ => {}
    }
    request
}

/// How long the threads that serve the clipboard wait for more once nothing in it is ours.
const CLIPBOARD_REST: Duration = Duration::from_secs(5);

/// A Rune loop with every surface still to come. The one window it can open is the settings.
fn windowless() -> App<SettingsState> {
    settings_app()
        .windowless()
        .keep_running()
        .release_gpu_when_closed()
        .stall_watchdog(STALL_LIMIT)
        .clipboard_keep_alive(Some(CLIPBOARD_REST))
}

fn settings_app() -> App<SettingsState> {
    let spec = AppSpec {
        fonts: theme::FONTS,
        families: theme::FAMILIES,
        min_size: Some(SETTINGS_LEAST_SIZE),
        on_key: Some(settings::on_key),
        ..AppSpec::new(
            "Veil Settings",
            SETTINGS_SIZE,
            SettingsState::default,
            settings::view,
        )
    };
    App::new(spec)
        .float_on_open()
        .on_close_request(settings::on_close_request)
        .on_close(settings::on_close)
}

impl Daemon {
    /// Veil in the loop of `app`, which has to run for anything to be seen.
    fn new(
        mut app: App<SettingsState>,
        errand: Option<Weak<Errand>>,
        Manner {
            is_awaited,
            speaks,
            is_piped,
        }: Manner,
    ) -> (App<SettingsState>, Arc<Self>) {
        let handle = app.handle();
        let clipboard = Clipboard::new(errand.is_none());
        let daemon = Arc::new(Self {
            config: ConfigStore::open(veil_core::config::config_path()),
            screens: ScreenPool::new(handle.clone(), clipboard.clone()),
            clipboard,
            pins: PinBoard::new(handle.clone()),
            toast: app.overlay(notices::spec(), ToastState::default()),
            corner: Mutex::default(),
            aside: Mutex::default(),
            live: Live::new(&mut app),
            tray: Mutex::default(),
            ended_with_a_click: Mutex::default(),
            app: handle,
            turn: Arc::default(),
            counted: Arc::default(),
            under_way: Arc::default(),
            leaving: AtomicBool::new(false),
            finished_up: Once::new(),
            last_call: Stop::default(),
            indexing: Mutex::default(),
            errand,
            is_awaited,
            speaks,
            is_piped,
            failure: Mutex::default(),
            place: Mutex::default(),
            started: Instant::now(),
            last_capture: Mutex::default(),
            last_saved: Mutex::default(),
            #[cfg(target_os = "windows")]
            shortcuts: shortcuts::Shortcuts::default(),
        });
        let app = app.on_displays({
            let daemon = Arc::clone(&daemon);
            move |_, displays| daemon.stay_on(displays)
        });
        (app, daemon)
    }

    fn listen(self: &Arc<Self>, server: Server) -> Result<(), String> {
        let daemon = Arc::clone(self);
        let running = server.start(move |request| daemon.answer(request, false));
        *lock(&self.place) = Some(running.map_err(|err| err.to_string())?);
        Ok(())
    }

    /// Run the loop until it ends, and leave everything in order.
    fn run(self: &Arc<Self>, app: App<SettingsState>) -> Result<(), String> {
        startup::when_told_to_stop({
            let daemon = Arc::clone(self);
            move || daemon.quit()
        });
        self.watch_loop();
        // Otherwise Rune ends the process on its own, and nothing after this happens.
        rune::orderly_exit();
        let ended = app.try_run();
        self.finish_up();
        self.leave_place();
        drop(lock(&self.tray).take());
        ended
    }

    /// Look after the loop. Stuck for good, it would leave the screens frozen.
    fn watch_loop(self: &Arc<Self>) {
        /// Coming back from a long sleep can look like being stuck.
        const SECOND_CHANCE: Duration = Duration::from_secs(3);
        let daemon = Arc::downgrade(self);
        let stuck = Arc::new(AtomicBool::new(false));
        rune::on_diagnostic(move |told| match told.code() {
            DiagnosticCode::UiStalled => {
                stuck.store(true, Ordering::SeqCst);
                let (stuck, what) = (Arc::clone(&stuck), told.message().to_owned());
                background(move || {
                    thread::sleep(SECOND_CHANCE);
                    if stuck.load(Ordering::SeqCst) {
                        veil_platform::complain!("{what}");
                        // Whoever is stuck may hold what an orderly exit needs.
                        std::process::abort();
                    }
                });
            }
            DiagnosticCode::UiResumed => stuck.store(false, Ordering::SeqCst),
            // The loop was busy for a moment, and other programs were given the keyboard so that
            // it did not die with it.
            DiagnosticCode::OverlayKeyboardWatchdogReleased => {
                if let Some(daemon) = daemon.upgrade() {
                    daemon.screens.ask_for_keys();
                }
            }
            _ => {}
        });
    }

    /// Stop what goes on for a while, and wait until everything is where it goes. Whoever comes
    /// second waits for that as well.
    fn finish_up(self: &Arc<Self>) {
        self.finished_up.call_once(|| self.finish_everything());
    }

    fn finish_everything(self: &Arc<Self>) {
        const LIMIT: Duration = Duration::from_secs(25);
        /// More than enough to end a program that was called off.
        const LAST_LIMIT: Duration = Duration::from_secs(5);
        self.leaving.store(true, Ordering::SeqCst);
        self.live.call_off(None);
        self.screens.cancel();
        self.stop_live();
        if !self.under_way.wait_until_none(LIMIT) {
            // The next Veil makes what is left of a recording into its file.
            self.live.give_up_saving();
        }
        self.last_call.call_off();
        if !self.under_way.wait_until_none(LAST_LIMIT) {
            veil_platform::complain!("something was not finished: a disk or a program is stuck");
        }
        drop(lock(&self.indexing));
        self.clipboard.hand_over();
    }

    /// Leave once what is under way is done. Not on the UI thread.
    fn quit(self: &Arc<Self>) {
        const LOOP_LIMIT: Duration = Duration::from_secs(15);
        self.finish_up();
        self.app.quit();
        // The process ends in the meantime, unless its loop is stuck.
        thread::sleep(LOOP_LIMIT);
        veil_platform::complain!("the window system does not answer");
        // It was told to, so nobody has to start it again.
        std::process::exit(0);
    }

    /// Whether the other `veil` commands find this process. One that does something beside the
    /// daemon has nobody to ask it for anything.
    fn can_be_reached(&self) -> bool {
        self.errand.is_none() || lock(&self.place).is_some()
    }

    /// Stop answering the other `veil` commands, for another process to do it.
    fn leave_place(&self) {
        let running = lock(&self.place).take();
        if let Some(running) = running {
            running.stop();
        }
    }

    /// These are the displays there are now. What was on others comes to one of them, or goes.
    fn stay_on(&self, displays: &[Display]) {
        self.screens.stay_on(displays);
        self.pins.stay_on(displays);
        self.live.stay_on(displays);
    }

    /// Something to hold on to while there is something on screen that is a reason not to leave.
    /// Always empty when resident.
    fn stay(&self) -> Stay {
        self.errand.as_ref().and_then(Weak::upgrade)
    }

    /// Something to hold on to while leaving would lose what is being done.
    fn work(&self) -> Holding {
        Holding(self.under_way.hold(), self.stay())
    }

    /// Do `task` off the UI thread, and do not leave before it is done.
    fn work_on(self: &Arc<Self>, task: impl FnOnce(&Arc<Self>) + Send + 'static) {
        let (daemon, work) = (Arc::clone(self), self.work());
        background(move || {
            task(&daemon);
            startup::trim_heap();
            drop(work);
        });
    }

    /// Write where something went, for whoever ran a command that was answered long ago.
    fn print(&self, place: impl Printed) {
        if self.errand.is_none() {
            return;
        }
        // Windows let go of the terminal while there was something on screen.
        veil_platform::attach_console();
        if self.is_piped {
            veil_platform::complain!("{place}");
        } else {
            veil_platform::say!("{place}");
        }
    }

    fn status(&self) -> StatusReport {
        StatusReport {
            version: env!("CARGO_PKG_VERSION").into(),
            pid: std::process::id(),
            uptime_secs: self.started.elapsed().as_secs(),
            busy: self.turn.any(),
            choosing: self.screens.is_choosing(),
            recording: self.recording(),
            saving: self.is_saving(),
            scrolling: self.live.is_scrolling(),
            overlays: self.screens.len(),
            pins: self.pins.shown(),
            memory_kb: veil_platform::own_memory_kb(),
            last_capture: *lock(&self.last_capture),
            last_saved: lock(&self.last_saved).clone(),
            config_problems: self.problems(),
        }
    }

    /// What is wrong with the settings.
    fn problems(&self) -> Vec<String> {
        #[cfg(target_os = "windows")]
        let shortcuts = self.shortcuts.problems();
        #[cfg(not(target_os = "windows"))]
        let shortcuts = Vec::new();
        [self.config.problems(), shortcuts].concat()
    }

    /// Take notice of a `config.toml` edited since last time.
    fn refresh_config(self: &Arc<Self>) {
        let before = self.config.get();
        if self.config.refresh() {
            self.change_shortcuts(self.config.get().hotkeys != before.hotkeys);
            self.report_config_problems();
        }
    }

    /// `is_choice` when somebody has just chosen them.
    fn change_shortcuts(self: &Arc<Self>, is_choice: bool) {
        match self.sync_shortcuts(is_choice) {
            Ok(None) => {}
            Ok(Some(note)) => {
                veil_platform::complain!("{note}");
                self.show_notice(Notice::error("The shortcuts have changed", note));
            }
            Err(problem) => self.warn(false, "Check the shortcuts", &problem),
        }
    }

    fn report_config_problems(self: &Arc<Self>) {
        let problems = self.config.problems();
        for problem in &problems {
            veil_platform::complain!("config.toml: {problem}");
        }
        if let Some(told) = in_short(&problems) {
            self.show_notice(Notice::error("Check config.toml", told));
        }
    }

    /// Have the shortcuts be those of the configuration. When nobody has just chosen them, this only
    /// tries once more to have those that another program had.
    #[cfg(target_os = "windows")]
    fn sync_shortcuts(self: &Arc<Self>, is_choice: bool) -> Result<Option<String>, String> {
        if !is_choice && self.shortcuts.problems().is_empty() {
            return Ok(None);
        }
        let problems = self.shortcuts.take(self, &self.config.get().hotkeys);
        match in_short(&problems) {
            Some(problems) if is_choice => {
                Err(format!("not every shortcut can be had. {problems}"))
            }
            _ => Ok(None),
        }
    }

    /// Have the shortcuts be those of the configuration, where `veil setup` has written them.
    #[cfg(not(target_os = "windows"))]
    fn sync_shortcuts(self: &Arc<Self>, is_choice: bool) -> Result<Option<String>, String> {
        if self.config.unknown().is_some() {
            return Ok(None);
        }
        crate::setup::sync(&self.config.get().hotkeys, is_choice)
    }

    /// Do without the shortcuts, or have them again.
    #[cfg(target_os = "windows")]
    fn rest_shortcuts(self: &Arc<Self>, is_resting: bool) {
        if is_resting {
            self.shortcuts.let_go();
        } else {
            // What is wrong with them was told when they were taken before.
            self.shortcuts.take(self, &self.config.get().hotkeys);
        }
    }

    /// The compositor has them, and gives them to a window that asks.
    #[cfg(not(target_os = "windows"))]
    fn rest_shortcuts(self: &Arc<Self>, _: bool) {}

    /// Say that something went wrong, and answer it.
    fn failed(self: &Arc<Self>, is_own: bool, what: &str, message: String) -> Response {
        self.warn(is_own, what, &message);
        Response::Error { message }
    }

    /// The turn to cover the screens, or `None` when a capture is open. Whoever asks again does not
    /// want to go on waiting for the one before.
    fn next_turn(&self) -> Option<Holding> {
        if self.live.call_off(Some(Before::Choosing)) || self.screens.is_leaving() {
            self.turn.wait_until_none(LEAVE_LIMIT);
        }
        let turn = self.turn.hold_alone()?;
        Some(Holding(turn, self.stay()))
    }
}

/// What a Veil that is not resident runs for. It ends when the last holder is done.
struct Errand(AppHandle<SettingsState>);

type Stay = Option<Arc<Errand>>;

impl Drop for Errand {
    fn drop(&mut self) {
        self.0.quit();
    }
}

/// A place among those who hold something, and a reason not to leave, until dropped.
struct Holding(
    #[expect(dead_code, reason = "held, not read")] Held,
    #[expect(dead_code, reason = "held, not read")] Stay,
);

/// The first of some problems, and how many others there are.
fn in_short(problems: &[String]) -> Option<String> {
    match problems {
        [] => None,
        [problem] => Some(problem.clone()),
        [problem, others @ ..] => Some(format!("{problem} (and {} more)", others.len())),
    }
}

/// Run `work` off the UI thread.
fn background(work: impl FnOnce() + Send + 'static) {
    if let Err(err) = thread::Builder::new().spawn(work) {
        veil_platform::complain!("could not start a thread: {err}");
    }
}

/// A panic elsewhere is no reason to stop working.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The number Veil knows a display by, or 0 when it has none.
fn display_id(display: &Display) -> i64 {
    match display.native_id() {
        Some(NativeDisplayId::Wayland(id)) => i64::from(id),
        Some(NativeDisplayId::Windows(id)) => id as i64,
        _ => 0,
    }
}

fn display_target(display_id: i64) -> DisplayTarget {
    if display_id == 0 {
        return DisplayTarget::Primary;
    }
    #[cfg(target_os = "windows")]
    let native = NativeDisplayId::Windows(display_id as isize);
    #[cfg(not(target_os = "windows"))]
    let native = NativeDisplayId::Wayland(display_id as u32);
    DisplayTarget::Native(native)
}
