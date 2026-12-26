//! Recording a screen or a part of it, from the countdown until the file is where it goes.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::Local;
use veil_core::{AudioMode, CaptureEvent, LogicalRect, MonitorGeometry, RecordKind, RectF};
use veil_export::{claim_name, give_back_name};
use veil_ipc::{RecordTarget, RecordingReport, Response};
use veil_platform::programs::Stop;
use veil_platform::record::{
    ActiveRecording, Finished, LOOK_EVERY, Raw, RecordError, RecordSpec, Trouble, left_behind,
};

use super::actions::name_of;
use super::after::Captured;
use super::live::{Area, Before, Counting, NotBegun, Now, Place};
use super::outcome::{Outcome, Teller};
use super::tray::Doing;
use super::{Daemon, Notice, background, lock, windows};
use crate::clipboard::Watch;
use crate::last_region::LastRegion;
use crate::record_hud::{self, FrameKind, HudMode};

/// What is asked of a recording.
pub struct Recording {
    pub kind: RecordKind,
    pub audio: AudioMode,
    pub fps: Option<u32>,
    pub output: Option<PathBuf>,
    /// Over what the configuration says.
    pub countdown: Option<Duration>,
    /// Asked for by the very command this process was started for.
    pub is_own: bool,
}

/// A recording under way.
pub struct Take {
    recording: ActiveRecording,
    area: Area,
    began: SystemTime,
    is_own: bool,
    teller: Teller,
}

/// A recording that is being turned into its file.
pub struct Saving {
    stop: Stop,
    /// How much of it is done, in percent.
    done: AtomicU32,
    kind: RecordKind,
    is_own: bool,
    /// Knows whether something was copied since it ended. `None` when an earlier Veil recorded it,
    /// and nobody waits for it any more.
    since: Option<Watch>,
}

impl Saving {
    pub fn give_up(&self) {
        self.stop.call_off();
    }

    /// How far it is, for the bar.
    fn mode(&self) -> HudMode {
        HudMode::Saving {
            kind: self.kind,
            percent: self.done.load(Ordering::Relaxed),
        }
    }
}

/// The kind of recording that a file of that name holds.
pub fn kind_named(path: &Path) -> Option<RecordKind> {
    let extension = path.extension()?;
    [RecordKind::Video, RecordKind::Gif]
        .into_iter()
        .find(|kind| extension.eq_ignore_ascii_case(kind.extension()))
}

impl Area {
    /// What `target` is now.
    pub fn of(target: &RecordTarget) -> Result<Self, String> {
        match target {
            RecordTarget::Screen => Self::screen_in_use(),
            RecordTarget::Named(name) => Self::named(name, &veil_platform::monitors()),
            RecordTarget::Region(wanted) => Self::at(*wanted, &veil_platform::monitors()),
            RecordTarget::Last => {
                let last = LastRegion::load()
                    .ok_or("no region to repeat yet: capture one first with `veil capture`")?;
                let monitors = veil_platform::monitors();
                monitor_named(&last.screen, &monitors)
                    .and_then(|monitor| Ok(Self::part(monitor, last.on(monitor)?)))
                    .map_err(|err| format!("the last region cannot be repeated: {err}"))
            }
        }
    }

    fn named(name: &str, monitors: &[MonitorGeometry]) -> Result<Self, String> {
        monitor_named(name, monitors).map(Self::whole)
    }

    /// The part of the desktop that is at `wanted`, which has to be on one screen.
    fn at(wanted: LogicalRect, monitors: &[MonitorGeometry]) -> Result<Self, String> {
        let on = |monitor: &MonitorGeometry| {
            let screen = monitor.logical;
            let common = |at: i32, size: u32, from: i32, most: u32| {
                let (at, from) = (i64::from(at), i64::from(from));
                let start = at.max(from);
                let end = (at + i64::from(size)).min(from + i64::from(most));
                (end > start).then(|| ((start - from) as f32, (end - start) as f32))
            };
            let (x, width) = common(wanted.x, wanted.width, screen.x, screen.width)?;
            let (y, height) = common(wanted.y, wanted.height, screen.y, screen.height)?;
            Some(monitor.logical_to_physical(RectF::new(x, y, width, height)))
        };
        let mut parts = monitors
            .iter()
            .filter_map(|monitor| Some(Self::part(monitor, on(monitor)?)))
            .filter(|area| !area.rect.is_empty());
        match (parts.next(), parts.next()) {
            (Some(area), None) => Ok(area),
            (Some(one), Some(other)) => Err(format!(
                "the region is on both {} and {}, and only one screen can be recorded at a time",
                one.monitor_name, other.monitor_name
            )),
            _ => Err("there is no screen where the region is".into()),
        }
    }
}

fn monitor_named<'a>(
    name: &str,
    monitors: &'a [MonitorGeometry],
) -> Result<&'a MonitorGeometry, String> {
    let named = monitors.iter().find(|monitor| monitor.name == name);
    named.ok_or_else(|| {
        let names: Vec<_> = monitors.iter().map(|monitor| &*monitor.name).collect();
        format!(
            "no screen is called {name:?}: there is {}",
            names.join(", ")
        )
    })
}

impl Take {
    fn mode(&self) -> HudMode {
        HudMode::Recording {
            kind: self.recording.kind(),
            audio: self.recording.audio(),
            elapsed_secs: self.recording.elapsed().as_secs(),
            trouble: self.recording.trouble(),
        }
    }

    fn report(&self) -> RecordingReport {
        let recording = &self.recording;
        let since = self.began.duration_since(UNIX_EPOCH);
        RecordingReport {
            kind: match recording.kind() {
                RecordKind::Video => "video".into(),
                RecordKind::Gif => "gif".into(),
            },
            audio: recording.audio(),
            screen: self.area.monitor_name.clone(),
            region: self.area.rect,
            since: since.unwrap_or_default().as_secs(),
            output_path: recording.output().to_path_buf(),
            problem: recording.trouble().map(|trouble| trouble.to_string()),
        }
    }
}

impl Daemon {
    /// Record `area`, after a countdown if there is one. `None` when that was called off.
    pub fn record(
        self: &Arc<Self>,
        area: Area,
        wanted: Recording,
    ) -> Result<Option<Arc<Outcome>>, String> {
        let teller = Teller::default();
        let outcome = teller.outcome();
        let beginning = self.begin(Now::StartingToRecord(Arc::clone(&outcome)))?;
        // Whoever has stopped it by then waits for the file.
        let told = |why: String| {
            teller.tell(Response::Error {
                message: why.clone(),
            });
            why
        };
        let config = self.config.get();
        let dark = config.appearance.theme.dark();
        let usual = Duration::from_secs(config.record.countdown_secs.into());
        self.live.outline(&area, FrameKind::Recording, dark);
        let counting = Counting::to(self, Before::Recording);
        let place = match self.place_for_bar(
            &area,
            wanted.countdown.unwrap_or(usual),
            (&counting, "Recording in"),
            ["the tray icon stops it", "veil record stops it"],
        ) {
            Ok(place) => place,
            Err(NotBegun::CalledOff) => return Ok(None),
            Err(NotBegun::Because(why)) => return Err(told(why)),
        };
        if !counting.goes_ahead() {
            return Ok(None);
        }

        let kind = wanted.kind;
        let output = wanted.output.unwrap_or_else(|| {
            config.next_record_path(&veil_platform::folders(), Local::now(), kind.extension())
        });
        let output = claim_name(&output).map_err(|err| told(err.to_string()))?;
        let usual_fps = match kind {
            RecordKind::Video => config.record.fps,
            RecordKind::Gif => config.record.gif_fps,
        };
        let spec = RecordSpec {
            monitor_name: area.monitor_name.clone(),
            monitor_logical: area.monitor_logical,
            logical_rect: area.logical_rect,
            rect: area.rect,
            kind,
            audio: wanted.audio,
            encoder: config.record.encoder,
            fps: wanted.fps.unwrap_or(usual_fps),
            output_path: output.clone(),
        };
        let clear = self.clear_corner();
        self.live.begin_to_repaint(area.monitor_display_id);
        let recording = ActiveRecording::start(&spec, &|| self.live.repaint()).map_err(|err| {
            self.live.end_repainting();
            give_back_name(&output);
            told(err.to_string())
        })?;
        // No notice is worth being in the picture.
        let clear = area.has_the_corner().then_some(clear);
        let take = Arc::new(Take {
            recording,
            area,
            began: SystemTime::now(),
            is_own: wanted.is_own,
            teller,
        });
        let is_wanted = beginning.begun(Now::Recording(Arc::clone(&take)));
        self.show_in_tray(Doing::Recording);
        self.show_recording(&take, place);
        let (daemon, stay) = (Arc::clone(self), self.stay());
        background(move || {
            daemon.follow(&take);
            drop((clear, stay));
        });
        if !is_wanted || self.leaving.load(Ordering::SeqCst) {
            // It was stopped before there was anything to stop.
            self.stop_recording();
        }
        Ok(Some(outcome))
    }

    fn show_recording(self: &Arc<Self>, take: &Arc<Take>, place: Option<Place>) {
        let on_stop = self.when_pressed(|daemon| {
            daemon.stop_recording();
        });
        let on_tick: record_hud::HudTick = Arc::new({
            let take = Arc::clone(take);
            move || Some(take.mode())
        });
        let (mode, dark) = (take.mode(), self.config.get().appearance.theme.dark());
        self.live.show_bar(place, dark, move |bar| {
            bar.show_recording(mode, on_stop, on_tick);
        });
    }

    /// Stay with `take` until the recorder ends, which it may do by itself.
    fn follow(self: &Arc<Self>, take: &Arc<Take>) {
        while !take.recording.wait(LOOK_EVERY) {
            take.recording.look(&|| self.live.repaint());
        }
        self.end_recording(Some(take));
    }

    /// What is being recorded.
    pub fn recording(&self) -> Option<RecordingReport> {
        match &*lock(&self.live.now) {
            Now::Recording(take) => Some(take.report()),
            _ => None,
        }
    }

    /// Whether some recording is over and its file is not there yet.
    pub fn is_saving(&self) -> bool {
        let is_ending = matches!(*lock(&self.live.now), Now::Recalled(_) | Now::Stopping);
        is_ending || !lock(&self.live.saving).is_empty()
    }

    /// Finish the recording under way. `None` when there is none.
    pub fn stop_recording(self: &Arc<Self>) -> Option<Arc<Outcome>> {
        self.end_recording(None)
    }

    /// End the recording under way, or only this one.
    fn end_recording(self: &Arc<Self>, only: Option<&Arc<Take>>) -> Option<Arc<Outcome>> {
        let take = {
            let mut now = lock(&self.live.now);
            match &*now {
                Now::Recording(take) if only.is_none_or(|only| Arc::ptr_eq(only, take)) => {
                    let take = Arc::clone(take);
                    *now = Now::Stopping;
                    take
                }
                Now::StartingToRecord(outcome) if only.is_none() => {
                    // It ends as soon as it has begun.
                    let outcome = Arc::clone(outcome);
                    *now = Now::Recalled(Arc::clone(&outcome));
                    return Some(outcome);
                }
                Now::Recalled(outcome) if only.is_none() => return Some(Arc::clone(outcome)),
                _ => return None,
            }
        };
        self.live.clear_outline();
        self.show_in_tray(Doing::Nothing);
        let outcome = take.teller.outcome();
        let saving = Arc::new(Saving {
            stop: Stop::default(),
            done: AtomicU32::new(0),
            kind: take.recording.kind(),
            is_own: take.is_own,
            since: Some(self.clipboard.watch(Some(&self.last_call))),
        });
        let has_bar = self.live.has_bar();
        if has_bar {
            self.show_saving(None, &saving);
        }
        self.work_on(move |daemon| {
            let raw = take.recording.stop(&|| daemon.live.repaint());
            daemon.live.end_repainting();
            *lock(&daemon.live.now) = Now::Saving(Arc::clone(&saving));
            if !has_bar {
                // It is not in the picture any more. The screen may be another display by now.
                let monitors = veil_platform::monitors();
                let here = monitor_named(&take.area.monitor_name, &monitors);
                let display = here.map_or(0, |monitor| monitor.display_id);
                daemon.show_saving(Some(Place::top_of(display)), &saving);
            }
            take.teller.tell(daemon.save_recording(&raw, &saving));
        });
        Some(outcome)
    }

    fn show_saving(self: &Arc<Self>, at: Option<Place>, saving: &Arc<Saving>) {
        let on_cancel = self.when_pressed({
            let saving = Arc::clone(saving);
            move |_| saving.give_up()
        });
        let dark = self.config.get().appearance.theme.dark();
        let saving = Arc::clone(saving);
        self.live.show_bar(at, dark, move |bar| {
            let mode = saving.mode();
            bar.show_until_called_off(mode, on_cancel, Arc::new(move || Some(saving.mode())));
        });
    }

    /// Whatever had the bar is over, and the last recording may still be on its way to its file.
    pub(super) fn go_on_showing_saving(self: &Arc<Self>) {
        let mut now = lock(&self.live.now);
        let saving = {
            let saving = lock(&self.live.saving);
            saving
                .iter()
                .rfind(|saving| saving.since.is_some())
                .cloned()
        };
        if let (Now::Nothing, Some(saving)) = (&*now, saving) {
            self.show_saving(Some(Place::top_of(0)), &saving);
            *now = Now::Saving(saving);
        }
    }

    /// Make the file out of `raw`, tell how that went and answer the same.
    fn save_recording(self: &Arc<Self>, raw: &Raw, saving: &Arc<Saving>) -> Response {
        lock(&self.live.saving).push(Arc::clone(saving));
        let finished = raw.finish(&saving.stop, &mut |done| {
            let percent = (done * 100.0) as u32;
            saving.done.store(percent, Ordering::Relaxed);
        });
        lock(&self.live.saving).retain(|other| !Arc::ptr_eq(other, saving));
        {
            let mut now = lock(&self.live.now);
            if matches!(&*now, Now::Saving(shown) if Arc::ptr_eq(shown, saving)) {
                self.live.clear();
                *now = Now::Nothing;
            }
        }
        // One from before may take longer.
        self.go_on_showing_saving();
        let (label, is_own) = (raw.kind().label(), saving.is_own);
        match finished {
            Ok(finished) => {
                let path = finished.path.clone();
                self.saved(label, finished, saving);
                Response::Saved { path }
            }
            Err(err @ (RecordError::Nothing | RecordError::Ended(_))) => {
                raw.discard();
                give_back_name(raw.output());
                self.failed(is_own, "Nothing was recorded", err.to_string())
            }
            Err(_) if saving.stop.is_called_off() && self.leaving.load(Ordering::SeqCst) => {
                // The next Veil goes on with it.
                give_back_name(raw.output());
                let kept = "What was recorded is kept, and the daemon or the next `veil record` \
                            goes on with it";
                Response::Error {
                    message: format!("the {label} is not made yet. {kept}"),
                }
            }
            Err(err) => {
                give_back_name(raw.output());
                let kept = match keep(raw) {
                    Ok(name) => format!("What was recorded is in {name}"),
                    Err(err) => format!("What was recorded could not be moved: {err}"),
                };
                if !saving.stop.is_called_off() {
                    let what = format!("No {label} could be made");
                    return self.failed(is_own, &what, format!("{kept}. {err}"));
                }
                let message = format!("no {label} was made. {kept}");
                self.fail(is_own, &message);
                self.show_notice(Notice::new(format!("No {label} was made"), kept).own(is_own));
                Response::Error { message }
            }
        }
    }

    /// Hand the recording to whoever has just made it, unless that was long ago.
    fn saved(self: &Arc<Self>, label: &str, finished: Finished, saving: &Saving) {
        let (path, is_own) = (&finished.path, saving.is_own);
        *lock(&self.last_saved) = Some(path.clone());
        let config = self.config.get();
        let since = {
            let _turn = self.clipboard.turn();
            if saving.since.as_ref().is_some_and(Watch::is_newest) {
                let _ = self.clipboard.copy_file(path);
                None
            } else {
                saving.since.clone()
            }
        };
        let recorded = Captured::File(path.clone());
        self.after_capture(&config, CaptureEvent::Record, recorded, since, is_own);
        let is_opened = saving.since.is_some()
            && finished.trouble.is_none()
            && self.config.get().record.open_trim_after_record
            && !self.leaving.load(Ordering::SeqCst);
        if !is_opened {
            self.tell_saved(label, finished, is_own);
        } else if let Err(err) = windows::start_trimmer(Some(path)) {
            self.warn(is_own, "Could not open the trimmer", &err);
        }
    }

    fn tell_saved(
        self: &Arc<Self>,
        label: &str,
        Finished { path, trouble }: Finished,
        is_own: bool,
    ) {
        let name = name_of(&path);
        let notice = match trouble {
            None => Notice::new(format!("Saved {label}"), name),
            Some(trouble) => {
                // There is a file all the same, so nothing failed.
                veil_platform::complain!("{name}: {trouble}");
                let (title, reason) = match trouble {
                    Trouble::EndedEarly(reason) => ("Recording ended early".into(), reason),
                    Trouble::NoSound(reason) => (format!("Saved {label} without sound"), reason),
                    Trouble::Behind(Duration::ZERO) => (
                        format!("Saved {label}, maybe not all of it"),
                        trouble.to_string(),
                    ),
                    Trouble::SoundEnded(_) | Trouble::Behind(_) => {
                        (format!("Saved {label}, not all of it"), trouble.to_string())
                    }
                };
                Notice::error(title, reason)
            }
        };
        self.show_notice(notice.recording(path).own(is_own));
    }

    /// Finish the recordings of a Veil that did not get to it.
    pub fn save_left_behind(self: &Arc<Self>) {
        self.work_on(|daemon| {
            for mut raw in left_behind() {
                // It may still be kept, or have been given back and taken since.
                give_back_name(raw.output());
                match claim_name(raw.output()) {
                    Ok(output) => {
                        raw.goes_to(output);
                        let saving = Saving {
                            stop: Stop::default(),
                            done: AtomicU32::new(0),
                            kind: raw.kind(),
                            is_own: false,
                            since: None,
                        };
                        daemon.save_recording(&raw, &Arc::new(saving));
                    }
                    Err(err) => {
                        let what = "A recording could not be saved";
                        daemon.warn(false, what, &err.to_string());
                    }
                }
            }
        });
    }
}

/// Give what was recorded a name that can be seen, and tell it.
fn keep(raw: &Raw) -> Result<String, String> {
    let mut names = Vec::new();
    for file in raw.files() {
        let extension = file.extension().unwrap_or_default();
        let name = claim_name(&raw.output().with_extension(extension));
        let name = name.map_err(|err| err.to_string())?;
        fs::rename(file, &name).map_err(|err| err.to_string())?;
        names.push(name_of(&name));
    }
    raw.discard();
    Ok(names.join(" and "))
}

#[cfg(test)]
mod tests {
    use veil_core::{MonitorTransform, PhysicalRect};

    use super::*;

    fn monitor(name: &str, x: i32, scale: f64) -> MonitorGeometry {
        MonitorGeometry {
            display_id: i64::from(x),
            name: name.into(),
            logical: LogicalRect {
                x,
                y: 0,
                width: 1920,
                height: 1080,
            },
            physical_width: (1920.0 * scale) as u32,
            physical_height: (1080.0 * scale) as u32,
            scale,
            transform: MonitorTransform::Normal,
            focused: false,
            picture: None,
        }
    }

    fn wanted(x: i32, y: i32, width: u32, height: u32) -> LogicalRect {
        LogicalRect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn a_region_of_the_desktop_is_a_part_of_one_screen() {
        let screens = [
            monitor("DP-1", 0, 1.0),
            monitor("DP-2", 1920, 2.0),
            monitor("DP-3", -1920, 0.5),
        ];
        let at = |x, y, width, height| {
            Area::at(wanted(x, y, width, height), &screens)
                .map(|area| (area.monitor_name, area.rect, area.logical_rect))
        };
        assert_eq!(
            at(100, 50, 640, 480),
            Ok((
                "DP-1".into(),
                PhysicalRect::new(100, 50, 640, 480),
                RectF::new(100.0, 50.0, 640.0, 480.0)
            ))
        );
        assert_eq!(
            at(2020, 50, 640, 480),
            Ok((
                "DP-2".into(),
                PhysicalRect::new(200, 100, 1280, 960),
                RectF::new(100.0, 50.0, 640.0, 480.0)
            ))
        );
        assert_eq!(
            at(-1920, 0, 1920, 1080),
            Ok((
                "DP-3".into(),
                PhysicalRect::new(0, 0, 960, 540),
                RectF::new(0.0, 0.0, 1920.0, 1080.0)
            ))
        );
        // What is off the screen is left out.
        assert_eq!(
            at(100, 1000, 100, 500).map(|(_, rect, _)| rect),
            Ok(PhysicalRect::new(100, 1000, 100, 80))
        );
        assert!(
            at(1900, 0, 100, 100)
                .unwrap_err()
                .contains("both DP-1 and DP-2")
        );
        assert!(at(0, 5000, 100, 100).is_err());
        assert!(at(i32::MAX, i32::MAX, u32::MAX, u32::MAX).is_err());
        assert!(at(10, 10, 0, 0).is_err());
    }

    #[test]
    fn a_screen_is_found_by_its_name() {
        let screens = [monitor("DP-1", 0, 1.0), monitor("HDMI-A-1", 1920, 1.0)];
        let found = Area::named("HDMI-A-1", &screens).unwrap();
        assert_eq!(found.rect, PhysicalRect::new(0, 0, 1920, 1080));
        assert_eq!(
            Area::named("DP-7", &screens).unwrap_err(),
            "no screen is called \"DP-7\": there is DP-1, HDMI-A-1"
        );
    }

    #[test]
    fn only_a_name_that_was_not_used_is_given_back() {
        let folder = std::env::temp_dir().join(format!("veil-names-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let (empty, used) = (folder.join("empty.mp4"), folder.join("used.mp4"));
        fs::write(&empty, "").unwrap();
        fs::write(&used, "x").unwrap();
        for path in [&empty, &used] {
            give_back_name(path);
        }
        assert!(!empty.exists() && used.exists());
        fs::remove_dir_all(&folder).unwrap();
    }
}
