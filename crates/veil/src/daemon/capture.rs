//! Taking captures: over frozen screens for someone to choose from, or at once.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Sender};
use std::thread;
use std::time::{Duration, Instant};

use veil_core::{
    CaptureFrame, Config, Document, MonitorGeometry, MonitorTransform, OnRelease, PhysicalRect,
    PinTarget, RectF, SessionAction,
};
use veil_ipc::{CaptureRequest, CaptureTarget, CaptureTimes, Request, Response, Screens};
use veil_platform::programs::Stop;
use veil_platform::{Capture, CoverStyle, MonitorCapture, Which};

use super::actions::{self, Done};
use super::live::{Area, Before};
use super::notices::{Clear, Sweeper};
use super::outcome;
use super::pins::Spot;
use super::recording::Recording;
use super::screens::{Covering, Shown};
use super::{Daemon, Holding, Notice, after, background, lock};
use crate::clipboard::Clipboard;
use crate::last_region::LastRegion;
use crate::overlay::OVERLAY_NAMESPACE;

/// How long the frozen screens may take to be seen before giving up on them.
const SHOW_LIMIT: Duration = Duration::from_secs(10);
/// How long the overlay may take to leave the screen before something else needs it clear.
pub const LEAVE_LIMIT: Duration = Duration::from_secs(2);
/// How long whoever ran `veil` without a daemon waits for Ditox to know the text in the capture.
const INDEXING_PATIENCE: Duration = Duration::from_secs(30);

/// Whoever waits for a capture to be over.
type Tell = Sender<Response>;

impl Daemon {
    /// Freeze the screens for a region to be chosen, after `request`'s delay. It answers once that
    /// is on its way, or once it is over when `request` waits for it.
    pub fn choose_region(self: &Arc<Self>, request: CaptureRequest) -> Result<Response, String> {
        self.live.check_free()?;
        let Some(turn) = self.next_turn() else {
            return Ok(self.already_open(request.is_own));
        };
        let wait = request.wait;
        let (tell, told) = mpsc::channel();
        let (daemon, work) = (Arc::clone(self), self.work());
        background(move || {
            if daemon.count_down(delay(&request), Before::Choosing) {
                daemon.freeze(request, turn, &tell);
            } else {
                let _ = tell.send(Response::Cancelled);
            }
            drop(work);
        });
        if !wait {
            return Ok(Response::Accepted);
        }
        Ok(told.recv().unwrap_or(Response::Cancelled))
    }

    fn freeze(self: &Arc<Self>, request: CaptureRequest, turn: Holding, tell: &Tell) {
        let began = Instant::now();
        // Takes longer than reading the screens, which does not need it.
        rune::warm_gpu(rune::wgpu::Features::empty());
        let mut config = Config::clone(&self.config.get());
        config.capture.on_release = request.on_release.unwrap_or(config.capture.on_release);
        let (capture, screens, clear) = match self.read_to_cover(&config) {
            Ok(Some(read)) => read,
            Ok(None) => {
                let _ = tell.send(self.already_open(request.is_own));
                return;
            }
            Err(why) => {
                let _ = tell.send(self.failed(request.is_own, "Capture failed", why));
                return;
            }
        };
        let read_ms = began.elapsed().as_millis() as u32;
        let count = capture.screens.len();
        let covering = Covering {
            turn,
            screens,
            sweeper: Sweeper::new(clear),
        };
        if self.present(capture, None, config, request, covering, tell) {
            *lock(&self.last_capture) = Some(CaptureTimes {
                screens: count,
                read_ms,
                shown_ms: began.elapsed().as_millis() as u32,
            });
        }
    }

    /// Read every screen, for it to be covered with what it shows. `None` when somebody covers them.
    fn read_to_cover(
        self: &Arc<Self>,
        config: &Config,
    ) -> Result<Option<(Capture, Screens, Clear)>, String> {
        // It may have begun while this was counting down.
        self.live.check_free()?;
        let Some(_aside) = self.clear_other_veil(true)? else {
            return Ok(None);
        };
        let cleared = self.clear_screens();
        let Some(screens) = Screens::cover(&veil_ipc::socket_path()) else {
            return Ok(None);
        };
        let capture = veil_platform::capture(
            config.capture.include_cursor,
            config.capture.window_snap,
            CoverStyle {
                namespace: OVERLAY_NAMESPACE,
                opacity: config.appearance.veil_opacity,
            },
        );
        let capture = capture.map_err(|err| err.to_string())?;
        Ok(Some((capture, screens, cleared.but_the_corner())))
    }

    /// Do `read`, which reads the screens. `None` when they are covered, by this Veil or by another
    /// one.
    pub(super) fn read_screens<T>(&self, read: impl FnOnce() -> T) -> Option<T> {
        let is_covered = || self.screens.is_covering();
        let _screens = Screens::read(&veil_ipc::socket_path())?;
        // Where nothing can be locked, they may be covered in the meantime.
        let read = (!is_covered()).then(read)?;
        (!is_covered()).then_some(read)
    }

    /// The frozen screens say so by themselves, but nobody may know of a dialog behind the windows.
    pub fn already_open(self: &Arc<Self>, is_own: bool) -> Response {
        if self.screens.is_asking() {
            let what = "The last capture has no name yet";
            let how = "choose one in the dialog, or cancel it";
            return self.failed(is_own, what, how.into());
        }
        Response::Error {
            message: ALREADY_OPEN.into(),
        }
    }

    /// The daemon may run besides this process, with something of its own on screen. It leaves the
    /// screens to be read, and to be covered if this `covers` them. `None` when somebody is choosing
    /// there.
    fn clear_other_veil(&self, covers: bool) -> Result<Option<Aside>, String> {
        if self.can_be_reached() {
            return Ok(Some(Aside { was_asked: false }));
        }
        have_daemon_step_aside(covers)
    }

    /// Open `image` to be annotated. It answers once it is on its way, or once it is done when this
    /// process was started for it.
    pub fn edit(
        self: &Arc<Self>,
        image: Arc<CaptureFrame>,
        is_own: bool,
    ) -> Result<Response, String> {
        self.live.check_free()?;
        let Some(turn) = self.next_turn() else {
            return Ok(self.already_open(is_own));
        };
        let Some(screens) = Screens::cover(&veil_ipc::socket_path()) else {
            return Ok(self.already_open(is_own));
        };
        let covering = Covering {
            turn,
            screens,
            sweeper: Sweeper::new(self.clear_corner()),
        };
        rune::warm_gpu(rune::wgpu::Features::empty());
        let monitors = veil_platform::monitors();
        let in_use = monitors
            .iter()
            .find(|monitor| monitor.focused)
            .or(monitors.first());
        let screen = on_a_desk(image, in_use.ok_or("no screen was found")?);
        let all = whole(&screen);
        let capture = Capture {
            screens: vec![screen],
            ..Capture::default()
        };
        let (daemon, config) = (Arc::clone(self), Config::clone(&self.config.get()));
        let request = CaptureRequest {
            is_own,
            wait: is_own,
            ..CaptureRequest::default()
        };
        let (tell, told) = mpsc::channel();
        let work = self.work();
        background(move || {
            daemon.present(capture, Some(all), config, request, covering, &tell);
            drop(work);
        });
        if !is_own {
            return Ok(Response::Accepted);
        }
        Ok(told.recv().unwrap_or(Response::Cancelled))
    }

    /// Show `capture` and wait until it can be seen. `false` when it never was.
    fn present(
        self: &Arc<Self>,
        capture: Capture,
        chosen: Option<PhysicalRect>,
        config: Config,
        request: CaptureRequest,
        covering: Covering,
        tell: &Tell,
    ) -> bool {
        let config = Arc::new(config);
        let (asks, is_own) = (!request.has_place(), request.is_own);
        // An image being edited is not a place on any screen.
        let screens = chosen.is_none().then(|| capture.screens.iter());
        let monitors: Vec<_> = screens
            .into_iter()
            .flatten()
            .map(|screen| screen.monitor.clone())
            .collect();
        let finish = Box::new({
            let (daemon, config, tell) = (Arc::clone(self), Arc::clone(&config), tell.clone());
            move |action: SessionAction, path: Option<PathBuf>, name: &str| {
                let monitor = monitors.iter().find(|monitor| monitor.name == name);
                let region = monitor.and_then(|on| LastRegion::new(on, chosen_in(&action)?));
                let mut request = request.clone();
                request.output_path = path.or(request.output_path);
                daemon.finish(action, region, &config, &request, &tell);
            }
        });
        let showing = self
            .screens
            .show(capture, chosen, &config, covering, asks, finish);
        if self.leaving.load(Ordering::SeqCst) {
            // Too late to be cancelled with everything else.
            self.screens.cancel();
        }
        match showing.wait(SHOW_LIMIT) {
            Shown::Seen => true,
            Shown::Closed => false,
            Shown::Never(why) => {
                let message = format!("the frozen screens could not be shown: {why}");
                // Neither can a notice.
                self.alarm(is_own, "Capture failed", &message);
                let _ = tell.send(Response::Error { message });
                false
            }
        }
    }

    /// Do what was decided on the frozen screens, off the UI thread.
    fn finish(
        self: &Arc<Self>,
        action: SessionAction,
        region: Option<LastRegion>,
        config: &Arc<Config>,
        request: &CaptureRequest,
        tell: &Tell,
    ) {
        let (config, request, tell) = (Arc::clone(config), request.clone(), tell.clone());
        self.work_on(move |daemon| {
            if let Some(region) = region {
                region.save();
            }
            let _ = tell.send(match action {
                SessionAction::Cancel => Response::Cancelled,
                action => daemon.carry_out(action, &config, &request),
            });
        });
    }

    /// Do `action`, tell how it went and answer the same. Whoever is left without what was asked
    /// for, because somebody chose something else, is told what became of it.
    fn carry_out(
        self: &Arc<Self>,
        action: SessionAction,
        config: &Arc<Config>,
        request: &CaptureRequest,
    ) -> Response {
        let is_own = request.is_own;
        match action {
            SessionAction::StartRecording {
                rect,
                logical_rect,
                monitor_name,
                monitor_display_id,
                monitor_logical,
                kind,
                audio,
                ..
            } => {
                let area = Area {
                    rect,
                    logical_rect,
                    monitor_name,
                    monitor_display_id,
                    monitor_logical,
                };
                let wanted = Recording {
                    kind,
                    audio,
                    fps: None,
                    // The name that was given is for a picture.
                    output: None,
                    countdown: None,
                    is_own,
                };
                // Or its first frames would show the overlay leaving.
                self.turn.wait_until_none(LEAVE_LIMIT);
                match self.record(area, wanted) {
                    Ok(begun) => match outcome::answer(begun, request.wait) {
                        Response::Saved { path } if request.has_place() => {
                            instead(format!("it was recorded instead: {}", path.display()))
                        }
                        answer => answer,
                    },
                    Err(why) => self.failed(is_own, "Recording failed", why),
                }
            }
            SessionAction::StartScrolling {
                rect,
                logical_rect,
                monitor_name,
                monitor_display_id,
                monitor_logical,
                ..
            } => {
                let area = Area {
                    rect,
                    logical_rect,
                    monitor_name,
                    monitor_display_id,
                    monitor_logical,
                };
                self.turn.wait_until_none(LEAVE_LIMIT);
                match self.scroll(area, request.clone()) {
                    Ok(begun) => outcome::answer(begun, request.wait),
                    Err(why) => self.failed(is_own, "Scrolling capture failed", why),
                }
            }
            SessionAction::Pin(target) => self.pin_targets(vec![target], request),
            SessionAction::PinMultiple(targets) => self.pin_targets(targets, request),
            SessionAction::Upload(document) => match self.upload(&document, config, is_own) {
                Ok(link) if request.wants_file() => {
                    instead(format!("it was uploaded instead: {link}"))
                }
                Ok(link) => {
                    if is_own {
                        self.print(&link);
                    }
                    Response::Accepted
                }
                Err(answer) => answer,
            },
            action => {
                let copied = match &action {
                    SessionAction::CopyHex(_) => "only a color was copied",
                    SessionAction::CopyQr(_) => "only the code was copied",
                    _ if request.has_place() => "",
                    _ => "it was copied instead",
                };
                let done = self.export(action, config, request);
                match self.report(done, config, is_own) {
                    Response::Accepted if request.wants_file() && !copied.is_empty() => {
                        instead(copied)
                    }
                    answer => answer,
                }
            }
        }
    }

    fn pin_targets(
        self: &Arc<Self>,
        targets: Vec<PinTarget>,
        request: &CaptureRequest,
    ) -> Response {
        let is_own = request.is_own;
        for target in targets {
            let image = match actions::render(&target.doc) {
                Ok(image) => image,
                Err(why) => return self.failed(is_own, "Could not pin", why),
            };
            let spot = Spot {
                display: target.monitor_display_id,
                screen: target.screen,
                at: Some(target.logical_pos),
                scale: target.scale,
            };
            self.pin_at(image, spot, true, is_own);
        }
        if request.wants_result() {
            return instead("it was pinned instead");
        }
        Response::Accepted
    }

    pub(super) fn export(
        &self,
        action: SessionAction,
        config: &Config,
        request: &CaptureRequest,
    ) -> Result<Option<Done>, String> {
        let leaving = Some(&self.last_call);
        actions::perform(action, config, request, &self.clipboard, leaving)
    }

    /// Tell on screen how an export went, and answer the same.
    pub(super) fn report(
        self: &Arc<Self>,
        done: Result<Option<Done>, String>,
        config: &Arc<Config>,
        is_own: bool,
    ) -> Response {
        let done = match done {
            Ok(Some(done)) => done,
            Ok(None) => return Response::Accepted,
            Err(reason) => return self.failed(is_own, "Capture failed", reason),
        };
        if let Some(path) = &done.saved {
            *lock(&self.last_saved) = Some(path.clone());
        }
        let notice = match (&done.problem, &done.ended_early) {
            (Some(problem), _) => {
                self.fail(is_own, problem);
                Notice::error(&done.title, &done.detail)
            }
            (None, Some(why)) => {
                let went = format!("{why}. {}: {}", done.title, done.detail);
                Notice::error("Scrolling capture ended early", went)
            }
            (None, None) => Notice::new(&done.title, &done.detail),
        };
        let answer = match (&done.problem, &done.saved) {
            (Some(problem), _) => Response::Error {
                message: problem.clone(),
            },
            (None, Some(path)) => Response::Saved { path: path.clone() },
            (None, None) => Response::Accepted,
        };
        let config = Arc::clone(config);
        self.work_on(move |daemon| {
            daemon.show_notice(notice.image(done.image.clone()).own(is_own));
            if let Some((event, captured)) = done.captured() {
                daemon.after_capture(&config, event, captured, done.since.clone(), is_own);
            }
            daemon.index(done, config);
        });
        answer
    }

    /// Give Ditox the text in what was copied. It takes a while, so it is left as soon as something
    /// else is copied.
    fn index(self: &Arc<Self>, mut done: Done, config: Arc<Config>) {
        if !done.has_text_for_ditox(&config) {
            return;
        }
        let since = done.since.take();
        let since = since.unwrap_or_else(|| self.clipboard.watch(Some(&self.last_call)));
        let (daemon, stay) = (Arc::clone(self), self.stay());
        let stop = match stay {
            Some(_) => since.newer().part_for(INDEXING_PATIENCE),
            None => since.newer().clone(),
        };
        background(move || {
            veil_platform::give_way();
            let one_at_a_time = lock(&daemon.indexing);
            if since.is_newest() {
                done.index(&config, &stop);
            }
            drop(one_at_a_time);
            drop(stay);
        });
    }

    /// Take a capture that needs nobody to choose, and answer once it is where it goes.
    pub fn capture_now(self: &Arc<Self>, request: &CaptureRequest) -> Result<Response, String> {
        let wait = delay(request);
        if !wait.is_zero() && self.live.call_off(Some(Before::Capture)) {
            self.counted.wait_until_none(LEAVE_LIMIT);
        }
        let counted = self.counted.hold();
        let is_due = self.count_down(wait, Before::Capture);
        drop(counted);
        if !is_due {
            return Ok(Response::Cancelled);
        }
        let config = self.config.get();
        let Some(aside) = self.clear_other_veil(false)? else {
            return Ok(self.already_open(request.is_own));
        };
        let cleared = self.clear_screens();
        let taken = self.read_screens(|| take(&config, request));
        drop((cleared, aside));
        let Some(taken) = taken else {
            return Ok(self.already_open(request.is_own));
        };
        let done = self.export(exporting(taken?, request), &config, request);
        Ok(self.report(done, &config, request.is_own))
    }
}

pub const ALREADY_OPEN: &str = "a capture is already open";

/// The answer to whoever is left without what was asked for: this is what became of it.
fn instead(what: impl Into<String>) -> Response {
    Response::Error {
        message: what.into(),
    }
}

/// The daemon has nothing of its own on the screens for as long as this is around, or for as long
/// as it takes to read them.
struct Aside {
    was_asked: bool,
}

impl Drop for Aside {
    fn drop(&mut self) {
        const PATIENCE: Duration = Duration::from_millis(500);
        if self.was_asked {
            let _ = veil_ipc::send(&veil_ipc::socket_path(), &Request::StepBack, PATIENCE);
        }
    }
}

/// Have what the daemon has on screen leave it, for this process to take a picture. `None` while
/// somebody is choosing there. Fails when this `covers` the screens and they are being scrolled. A
/// daemon of before does not know what it is asked, and goes on.
fn have_daemon_step_aside(covers: bool) -> Result<Option<Aside>, String> {
    const PATIENCE: Duration = Duration::from_secs(4);
    let answer = veil_ipc::send(&veil_ipc::socket_path(), &Request::StepAside, PATIENCE);
    let Ok(Response::Status(daemon)) = answer else {
        return Ok(Some(Aside { was_asked: false }));
    };
    let aside = Aside { was_asked: true };
    if covers && daemon.scrolling {
        return Err("a scrolling capture is under way".into());
    }
    Ok((!daemon.choosing).then_some(aside))
}

/// Take `request` in this very process, without anything on screen, and write where it was saved.
pub fn capture_and_leave(request: &CaptureRequest) -> Result<(), String> {
    let config = super::config();
    if let Some(path) = &request.output_path {
        actions::format_of(path, config.general.format)?;
    }
    thread::sleep(delay(request));
    let aside = have_daemon_step_aside(false)?.ok_or(ALREADY_OPEN)?;
    let screens = Screens::read(&veil_ipc::socket_path()).ok_or(ALREADY_OPEN)?;
    let document = take(&config, request)?;
    drop((screens, aside));
    let clipboard = Clipboard::new(false);
    let action = exporting(document, request);
    let watching = after::watches(&config.after_capture).then(Stop::default);
    let done = actions::perform(action, &config, request, &clipboard, watching.as_ref())?;
    let Some(done) = done else { return Ok(()) };
    if let Some(path) = &done.saved {
        if request.stdout {
            veil_platform::complain!("saved as {}", path.display());
        } else {
            veil_platform::say!("{}", path.display());
        }
    }
    let ran = after::run_and_wait(&config, &done, &clipboard);
    let problem = done.problem.clone();
    if done.since.as_ref().is_none_or(|since| since.is_newest()) {
        let stop = done
            .since
            .as_ref()
            .map(|since| since.newer().clone())
            .unwrap_or_default();
        done.index(&config, &stop.part_for(INDEXING_PATIENCE));
    }
    problem.map_or(ran, Err)
}

fn delay(request: &CaptureRequest) -> Duration {
    const MOST: Duration = Duration::from_secs(3600);
    Duration::from_millis(request.delay_ms).min(MOST)
}

/// What there is to do with `document`, which nobody has decided on.
pub fn exporting(document: Document, request: &CaptureRequest) -> SessionAction {
    let to_file = request.output_path.is_some() || request.on_release == Some(OnRelease::Save);
    if to_file && !request.is_printed() {
        SessionAction::SavePng(document)
    } else {
        SessionAction::CopyPng(document)
    }
}

/// Read the screen in use, the active window or the last region, as `request` says.
fn take(config: &Config, request: &CaptureRequest) -> Result<Document, String> {
    let cursor = config.capture.include_cursor;
    let (screen, rect) = match request.target {
        CaptureTarget::Region | CaptureTarget::Screen => {
            let screen = one(cursor, Which::InUse)?;
            let whole = whole(&screen);
            (screen, whole)
        }
        CaptureTarget::Last => {
            let last = LastRegion::load()
                .ok_or("no region to repeat yet: capture one first with `veil capture`")?;
            let screen = one(cursor, Which::Named(&last.screen))
                .map_err(|err| format!("the last region cannot be repeated: {err}"))?;
            let rect = last
                .on(&screen.monitor)
                .map_err(|why| format!("the last region cannot be repeated: {why}"))?;
            (screen, rect)
        }
        CaptureTarget::Window => {
            veil_platform::capture_active_window(cursor).map_err(|err| err.to_string())?
        }
    };
    let rect = rect.clamped_to(screen.frame.width, screen.frame.height);
    if rect.is_empty() {
        return Err(format!("nothing of it is on {} now", screen.monitor.name));
    }
    let mut document = Document::new(screen.frame, rect);
    document.clean_frame = config.appearance.clean_frame;
    document.clean_frame_style = config.appearance.clean_frame_style();
    document.export_scale = config.general.export_scale;
    document.source_scale = screen.monitor.source_scale();
    let (across, down) = screen.monitor.scale_xy();
    document.px_per_pt = (across + down) * 0.5;
    Ok(document)
}

fn one(cursor: bool, which: Which<'_>) -> Result<MonitorCapture, String> {
    let screens = veil_platform::capture_outputs(cursor, which).map_err(|err| err.to_string())?;
    screens
        .into_iter()
        .next()
        .ok_or_else(|| "no screen was found".into())
}

fn whole(screen: &MonitorCapture) -> PhysicalRect {
    PhysicalRect::new(0, 0, screen.frame.width, screen.frame.height)
}

/// The part of the screen that `action` is about, for it to be captured again.
fn chosen_in(action: &SessionAction) -> Option<PhysicalRect> {
    match action {
        SessionAction::CopyPng(document)
        | SessionAction::SavePng(document)
        | SessionAction::SaveAs(document)
        | SessionAction::Upload(document) => Some(document.crop),
        SessionAction::Pin(target) => Some(target.doc.crop),
        SessionAction::StartRecording { rect, .. } | SessionAction::StartScrolling { rect, .. } => {
            Some(*rect)
        }
        SessionAction::PinMultiple(_)
        | SessionAction::CopyQr(_)
        | SessionAction::CopyHex(_)
        | SessionAction::Cancel => None,
    }
}

/// `image` as if it was what `monitor` shows, in the middle of it. One larger than the screen is
/// seen small enough to fit, and keeps every pixel it has.
fn on_a_desk(image: Arc<CaptureFrame>, monitor: &MonitorGeometry) -> MonitorCapture {
    let (across, down) = monitor.scale_xy();
    let (wide, high) = (
        monitor.physical_width as f32,
        monitor.physical_height as f32,
    );
    let (width, height) = (image.width as f32, image.height as f32);
    let shrink = (wide / width).min(high / height).min(1.0);
    // In whole pixels of the screen, or it would be seen blurred.
    let side = |pixels: f32| (pixels * shrink).round().max(1.0);
    let (seen_width, seen_height) = (side(width), side(height));
    let left = ((wide - seen_width) / 2.0).floor().max(0.0);
    let top = ((high - seen_height) / 2.0).floor().max(0.0);
    let picture = RectF::new(
        left / across,
        top / down,
        seen_width / across,
        seen_height / down,
    );
    let monitor = MonitorGeometry {
        physical_width: image.width,
        physical_height: image.height,
        transform: MonitorTransform::Normal,
        focused: true,
        picture: Some(picture),
        ..monitor.clone()
    };
    MonitorCapture {
        monitor,
        frame: image,
    }
}

#[cfg(test)]
mod tests {
    use veil_core::LogicalRect;

    use super::*;

    fn monitor(width: u32, height: u32, scale: f64) -> MonitorGeometry {
        MonitorGeometry {
            display_id: 7,
            name: "DP-1".into(),
            logical: LogicalRect {
                x: 0,
                y: 0,
                width: (f64::from(width) / scale) as u32,
                height: (f64::from(height) / scale) as u32,
            },
            physical_width: width,
            physical_height: height,
            scale,
            transform: MonitorTransform::Rotate90,
            focused: false,
            picture: None,
        }
    }

    /// Where an image of that size is seen, and what is chosen when all of that is.
    fn seen(size: (u32, u32), on: &MonitorGeometry) -> (RectF, PhysicalRect) {
        let image = Arc::new(CaptureFrame::blank(size.0, size.1));
        let screen = on_a_desk(Arc::clone(&image), on);
        assert!(Arc::ptr_eq(&screen.frame, &image));
        assert_eq!(screen.monitor.logical, on.logical);
        let picture = screen.monitor.picture_rect();
        (picture, screen.monitor.logical_to_physical(picture))
    }

    #[test]
    fn an_image_to_edit_is_centred_at_its_own_size() {
        let (picture, chosen) = seen((40, 21), &monitor(100, 80, 1.0));
        assert_eq!(picture, RectF::new(30.0, 29.0, 40.0, 21.0));
        assert_eq!(chosen, PhysicalRect::new(0, 0, 40, 21));

        let (picture, chosen) = seen((40, 20), &monitor(200, 160, 2.0));
        assert_eq!(picture, RectF::new(40.0, 35.0, 20.0, 10.0));
        assert_eq!(chosen, PhysicalRect::new(0, 0, 40, 20));
    }

    #[test]
    fn a_larger_image_is_seen_whole_and_keeps_its_pixels() {
        let (picture, chosen) = seen((400, 50), &monitor(100, 80, 2.0));
        assert_eq!(picture, RectF::new(0.0, 16.5, 50.0, 6.5));
        assert_eq!(chosen, PhysicalRect::new(0, 0, 400, 50));

        let (picture, chosen) = seen((1, 60_000), &monitor(2560, 1440, 1.0));
        assert_eq!(picture, RectF::new(1279.0, 0.0, 1.0, 1440.0));
        assert_eq!(chosen, PhysicalRect::new(0, 0, 1, 60_000));
    }

    #[test]
    fn no_wait_is_longer_than_an_hour() {
        let after = |delay_ms| {
            delay(&CaptureRequest {
                delay_ms,
                ..CaptureRequest::default()
            })
        };
        assert_eq!(after(1500), Duration::from_millis(1500));
        assert_eq!(after(u64::MAX), Duration::from_secs(3600));
    }
}
