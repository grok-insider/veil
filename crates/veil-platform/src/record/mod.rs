//! Recording a screen or a part of it, as a video or as a GIF.
//!
//! The recorder writes a Matroska file beside where the result goes. Such a file plays up to where
//! it got, however the recorder ends. The sound goes to one of its own. Once it is over the result
//! is made out of them (`Raw::finish`), without encoding the picture again, and they go away only
//! after the result has been seen to play.

#[cfg(target_os = "windows")]
mod gdigrab;
#[cfg(target_os = "linux")]
mod pace;
mod raw;
#[cfg(target_os = "linux")]
mod recorders;
#[cfg(target_os = "linux")]
mod sound;
#[cfg(any(target_os = "windows", test))]
mod track;
#[cfg(target_os = "windows")]
mod wasapi;
mod written;

use std::fmt;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;
#[cfg(target_os = "linux")]
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use thiserror::Error;
use veil_core::{AudioMode, LogicalRect, PhysicalRect, RecordEncoder, RecordKind, RectF};

#[cfg(target_os = "linux")]
use self::pace::Pace;
#[cfg(target_os = "windows")]
use self::{gdigrab as recorders, wasapi as sound};
use crate::companion::Companion;
use crate::ocr::find_in_path;
use crate::programs::RunError;

pub use self::raw::{Finished, Raw, left_behind};

/// What to record, and how.
#[derive(Clone, Debug)]
pub struct RecordSpec {
    pub monitor_name: String,
    /// Where that monitor is among the others.
    pub monitor_logical: LogicalRect,
    /// The part of it to record, in points from its corner.
    pub logical_rect: RectF,
    /// The same in pixels.
    pub rect: PhysicalRect,
    pub kind: RecordKind,
    pub audio: AudioMode,
    pub encoder: RecordEncoder,
    pub fps: u32,
    /// The file that is to come of it.
    pub output_path: PathBuf,
}

impl RecordSpec {
    fn frame_rate(&self) -> u32 {
        match self.kind {
            RecordKind::Video => self.fps.clamp(10, 120),
            RecordKind::Gif => self.fps.clamp(5, 30),
        }
    }

    /// The sound that can be recorded with it.
    fn sound(&self) -> AudioMode {
        match self.kind {
            RecordKind::Video => self.audio,
            RecordKind::Gif => AudioMode::None,
        }
    }

    /// In pixels. Video needs both to be even.
    fn size(&self) -> (u32, u32) {
        let even = |side: u32| (side & !1).max(2);
        (even(self.rect.width), even(self.rect.height))
    }

    /// Whether to try and have a graphics card encode it.
    fn may_go_on_a_card(&self) -> bool {
        // Many take no more than this and no less than that, and a small picture costs nothing.
        const SIDES: std::ops::RangeInclusive<u32> = 256..=4096;
        let (width, height) = self.size();
        self.encoder == RecordEncoder::Auto && SIDES.contains(&width) && SIDES.contains(&height)
    }

    /// The more there is to encode, the less time there is for each picture.
    fn preset(&self) -> &'static str {
        /// How many pixels there are in a second of this, at 60 pictures.
        const HD: f64 = 1920.0 * 1080.0 * 60.0;
        const QUAD_HD: f64 = 2560.0 * 1440.0 * 60.0;
        let (width, height) = self.size();
        let a_second = f64::from(width) * f64::from(height) * f64::from(self.frame_rate());
        if a_second <= HD {
            "veryfast"
        } else if a_second <= QUAD_HD {
            "superfast"
        } else {
            "ultrafast"
        }
    }
}

/// Makes the screen change, even if there is nothing of that to be seen, and tells once it did. A
/// recorder waits for the next change, and until then it neither begins nor ends.
pub type Repaint<'a> = &'a dyn Fn() -> mpsc::Receiver<()>;

/// How often a recording has to be looked at.
pub const LOOK_EVERY: Duration = Duration::from_millis(500);

/// The pictures are RGB, and video is not. These are the colours every player takes for granted
/// in high definition. Recorders make something paler of them unless told.
const COLOURS: &str = "out_color_matrix=bt709:out_range=tv";

/// Everything built on ffmpeg says this once the encoder works and the file is open.
const READY: &str = "Output #0";

#[derive(Debug, Error)]
pub enum RecordError {
    #[error("install {0} to record the screen")]
    NoRecorder(String),
    #[error("it was stopped before there was anything in it")]
    Nothing,
    /// The recorder ended by itself and left nothing, for this reason.
    #[error("the recorder ended before there was anything in it: {0}")]
    Ended(String),
    #[error("{0} did not begin to record")]
    NeverBegan(String),
    #[error(transparent)]
    Program(#[from] RunError),
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// What is wrong with a recording, while it goes on or with what came of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// The recorder ended without being told to, for this reason.
    EndedEarly(String),
    /// The computer could not keep up. This much is missing at the end. When that is nothing, some
    /// pictures may be missing before.
    Behind(Duration),
    /// There should be sound.
    NoSound(String),
    /// There is no sound any more.
    SoundEnded(String),
}

impl fmt::Display for Trouble {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EndedEarly(reason) => write!(f, "it ended by itself: {reason}"),
            Self::Behind(Duration::ZERO) => {
                f.write_str("this computer could not keep up, and some pictures may be missing")
            }
            Self::Behind(missing) => write!(
                f,
                "this computer could not keep up, and the last {} s are missing",
                missing.as_secs().max(1)
            ),
            Self::NoSound(reason) => write!(f, "it has no sound: {reason}"),
            Self::SoundEnded(reason) => write!(f, "the sound ends early: {reason}"),
        }
    }
}

/// A recording under way.
pub struct ActiveRecording {
    monitor_name: String,
    kind: RecordKind,
    audio: AudioMode,
    fps: u32,
    picture: Companion,
    /// What records the sound, unless the other one does.
    sound: Option<Companion>,
    silent: Option<String>,
    raw: Raw,
    began: Instant,
    /// The same by the clock that goes on while the computer sleeps.
    #[cfg(target_os = "linux")]
    began_since_boot: Duration,
    /// Unless there is no telling from the file.
    #[cfg(target_os = "linux")]
    pace: Option<Mutex<Pace>>,
    /// When the recorder was last found to be behind.
    #[cfg(target_os = "linux")]
    behind: Mutex<Option<Instant>>,
}

/// What has just begun to record.
struct Begun {
    picture: Companion,
    sound: Option<Companion>,
    /// Why there is no sound, if there should be.
    silent: Option<String>,
    /// When the first picture was taken.
    first_picture: SystemTime,
    #[cfg(target_os = "linux")]
    pace: Option<Pace>,
}

impl ActiveRecording {
    /// Begin to record. It takes a moment, and when it returns the recorder is at work.
    pub fn start(spec: &RecordSpec, repaint: Repaint<'_>) -> Result<Self, RecordError> {
        // The result is made with it. Better to find out now that it is not there.
        if !find_in_path("ffmpeg") {
            return Err(RunError::Missing("ffmpeg".into()).into());
        }
        let mut raw = Raw::new(spec);
        let begun = match recorders::begin(spec, &raw, repaint) {
            Ok(begun) => begun,
            Err(err) => {
                raw.discard();
                return Err(err);
            }
        };
        raw.began(begun.first_picture);
        let so_far = begun.first_picture.elapsed().unwrap_or_default();
        let now = Instant::now();
        Ok(Self {
            monitor_name: spec.monitor_name.clone(),
            kind: spec.kind,
            audio: spec.sound(),
            fps: spec.frame_rate(),
            picture: begun.picture,
            sound: begun.sound,
            silent: begun.silent,
            raw,
            began: now.checked_sub(so_far).unwrap_or(now),
            #[cfg(target_os = "linux")]
            began_since_boot: since_boot().saturating_sub(so_far),
            #[cfg(target_os = "linux")]
            pace: begun.pace.map(Mutex::new),
            #[cfg(target_os = "linux")]
            behind: Mutex::default(),
        })
    }

    pub fn elapsed(&self) -> Duration {
        self.began.elapsed()
    }

    pub fn kind(&self) -> RecordKind {
        self.kind
    }

    /// The sound that was asked for. See `trouble` for whether there is any.
    pub fn audio(&self) -> AudioMode {
        self.audio
    }

    /// The file it is going to be.
    pub fn output(&self) -> &Path {
        self.raw.output()
    }

    /// Whether it is over without having been told to end.
    pub fn has_ended(&self) -> bool {
        // When it wakes up nobody thinks of the recording any more, and the screen is locked.
        #[cfg(target_os = "linux")]
        if self.has_slept() {
            return true;
        }
        self.picture.has_ended()
    }

    /// Wait until that is so, but for `limit` at most.
    pub fn wait(&self, limit: Duration) -> bool {
        self.picture.wait(limit);
        self.has_ended()
    }

    #[cfg(target_os = "linux")]
    fn has_slept(&self) -> bool {
        /// Two clocks are never read at the same moment.
        const SLACK: Duration = Duration::from_secs(2);
        let passed = since_boot().saturating_sub(self.began_since_boot);
        passed > self.elapsed() + SLACK
    }

    pub fn trouble(&self) -> Option<Trouble> {
        if let Some(reason) = self.why_silent() {
            return Some(Trouble::NoSound(reason));
        }
        #[cfg(target_os = "linux")]
        {
            /// It is not to come and go all the time.
            const LATELY: Duration = Duration::from_secs(3);
            if lock(&self.behind).is_some_and(|behind| behind.elapsed() < LATELY) {
                return Some(Trouble::Behind(Duration::ZERO));
            }
        }
        None
    }

    fn why_silent(&self) -> Option<String> {
        if let Some(sound) = self.sound.as_ref().filter(|sound| sound.has_ended()) {
            return Some(sound::why_it_ended(sound));
        }
        self.silent.clone()
    }

    /// Why there are no pictures of the screen.
    fn why_dark(&self) -> String {
        format!("{} is off, locked or gone", self.monitor_name)
    }

    /// Why it is over without having been told to end.
    fn why_it_ended(&self) -> String {
        /// The last words of wf-recorder then.
        const DARK: &str = "Failed to copy frame too many times";
        #[cfg(target_os = "linux")]
        if self.has_slept() {
            return "the computer went to sleep".into();
        }
        // The recorder has nothing to say about most of these, and ends as if all was well.
        #[cfg(target_os = "linux")]
        if is_full(self.raw.picture()) {
            return "there is no room left on the disk".into();
        }
        if self.picture.when_said(DARK).is_some() {
            return self.why_dark();
        }
        let monitors = crate::monitors();
        let is_there = |name: &str| monitors.iter().any(|monitor| monitor.name == name);
        if !monitors.is_empty() && !is_there(&self.monitor_name) {
            return format!("{} is gone", self.monitor_name);
        }
        self.picture.reason()
    }

    /// Have what was on the screen until now written down, and see whether the recorder keeps up,
    /// for `trouble` to tell. It waits for the screen and reads the disk.
    pub fn look(&self, repaint: Repaint<'_>) {
        let has_changed = repaint().recv_timeout(LOOK_EVERY).is_ok();
        // On Windows there is no telling, and ffmpeg loses nothing that it has.
        #[cfg(target_os = "linux")]
        if let (true, Some(pace)) = (has_changed, &self.pace) {
            let (file, now) = (self.raw.picture(), self.elapsed());
            let is_behind = lock(pace).look(&self.picture, file, now, self.fps);
            if is_behind {
                *lock(&self.behind) = Some(Instant::now());
            }
        }
        #[cfg(target_os = "windows")]
        let _ = has_changed;
    }

    /// Have a recorder that may be behind go on until it has encoded what was on the screen at
    /// `moment`. What comes after that is left out of the result.
    #[cfg(target_os = "linux")]
    fn catch_up(&self, pace: &Mutex<Pace>, moment: Duration, repaint: Repaint<'_>) {
        const LIMIT: Duration = Duration::from_secs(10);
        const LOOK_AGAIN: Duration = Duration::from_millis(100);
        let until = Instant::now() + LIMIT;
        loop {
            self.look(repaint);
            let may_lack = lock(pace).may_lack(moment);
            if !may_lack || Instant::now() > until || self.wait(LOOK_AGAIN) {
                return;
            }
        }
    }

    /// Stop, and leave what was recorded for the result to be made of it. `repaint` is the one it
    /// began with.
    pub fn stop(&self, repaint: Repaint<'_>) -> Raw {
        const LIMIT: Duration = Duration::from_secs(10);
        const REPAINT_EVERY: Duration = Duration::from_millis(200);
        /// For the last pictures to be taken. They never are when the screen is off.
        const LAST_PICTURES: Duration = Duration::from_secs(2);
        /// Some recorders crash when they are to end before anything came out of the encoder.
        const SOMETHING: Duration = Duration::from_millis(500);
        // No two pictures are taken within the time that one is shown.
        let picture = Duration::from_secs(1) / self.fps + Duration::from_millis(20);
        let mut raw = self.raw.clone();
        let ended_early = self.has_ended().then(|| self.why_it_ended());
        let length = self.elapsed();
        raw.ended(length, ended_early, self.why_silent());
        // The last picture lasts until the next one, so there has to be one of this moment and
        // another after it.
        let until = Instant::now() + LAST_PICTURES;
        let mut pictures = 0;
        while !self.has_ended()
            && (pictures < 2 || self.elapsed() < SOMETHING)
            && Instant::now() < until
        {
            let left = until.saturating_duration_since(Instant::now());
            pictures += u32::from(repaint().recv_timeout(left).is_ok());
            self.wait(picture);
        }
        if pictures == 0 && !self.has_ended() {
            raw.went_dark(self.why_dark());
        }
        #[cfg(target_os = "linux")]
        if let Some(pace) = &self.pace {
            if pictures >= 2 {
                self.catch_up(pace, length, repaint);
            }
            if lock(&self.behind).is_some() {
                raw.may_have_gaps();
            }
        }
        self.picture.ask_to_stop();
        if let Some(sound) = &self.sound {
            sound.ask_to_stop();
        }
        let until = Instant::now() + LIMIT;
        while !self.picture.wait(REPAINT_EVERY) && Instant::now() < until {
            repaint();
        }
        self.picture.kill();
        if let Some(sound) = &self.sound
            && !sound.wait(LIMIT)
        {
            sound.kill();
        }
        raw
    }
}

/// How long ago the computer was started, with what it has slept since.
#[cfg(target_os = "linux")]
fn since_boot() -> Duration {
    use rustix::time::{ClockId, clock_gettime};
    let clock = clock_gettime(ClockId::Boottime);
    clock.try_into().unwrap_or_default()
}

/// Whether there is no room left where `path` is.
#[cfg(target_os = "linux")]
fn is_full(path: &Path) -> bool {
    const NOTHING: u64 = 1 << 20;
    let folder = path.parent().unwrap_or(path);
    rustix::fs::statvfs(folder)
        .is_ok_and(|disk| disk.f_bavail.saturating_mul(disk.f_frsize) < NOTHING)
}

/// Run `command` until it records into `file`, which it is given open or opens itself. What it said
/// until then comes with it.
fn begin(
    command: Command,
    file: &Path,
    given: Option<File>,
    repaint: Repaint<'_>,
) -> Result<Companion, RecordError> {
    /// Some encoders take a second, and this is not a computer with nothing else to do.
    const LIMIT: Duration = Duration::from_secs(10);
    /// Those that say nothing have begun when their file has been there for this long.
    const SETTLED: Duration = Duration::from_secs(1);
    const REPAINT_EVERY: Duration = Duration::from_millis(100);
    let name = command.get_program().to_string_lossy().into_owned();
    let is_given = given.is_some();
    let program = match given {
        Some(file) => Companion::start_with(command, file.into())?,
        None => Companion::start(command)?,
    };
    let until = Instant::now() + LIMIT;
    let mut there_since = None;
    loop {
        if program.has_ended() {
            return Err(RunError::Failed {
                program: name,
                code: None,
                reason: program.reason(),
            }
            .into());
        }
        if let Ok(file) = fs::metadata(file) {
            // Where it was given it was there before.
            if !is_given || file.len() > 0 {
                there_since.get_or_insert_with(Instant::now);
            }
            let has_settled = there_since.is_some_and(|since| since.elapsed() > SETTLED);
            if has_settled || program.when_said(READY).is_some() {
                // Some take the first picture only now.
                repaint();
                return Ok(program);
            }
        }
        if Instant::now() > until {
            program.kill();
            return Err(RecordError::NeverBegan(name));
        }
        repaint();
        program.wait_for_news(REPAINT_EVERY);
    }
}

#[cfg(target_os = "linux")]
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(width: u32, height: u32, fps: u32) -> RecordSpec {
        RecordSpec {
            monitor_name: "DP-1".into(),
            monitor_logical: LogicalRect::default(),
            logical_rect: RectF::default(),
            rect: PhysicalRect::new(0, 0, width, height),
            kind: RecordKind::Video,
            audio: AudioMode::System,
            encoder: RecordEncoder::Auto,
            fps,
            output_path: "/v/out.mp4".into(),
        }
    }

    #[test]
    fn the_more_there_is_to_encode_the_faster_the_preset() {
        assert_eq!(spec(1920, 1080, 60).preset(), "veryfast");
        assert_eq!(spec(2560, 1440, 60).preset(), "superfast");
        assert_eq!(spec(3840, 2160, 60).preset(), "ultrafast");
        assert_eq!(spec(u32::MAX, u32::MAX, u32::MAX).preset(), "ultrafast");
    }

    #[test]
    fn a_graphics_card_is_only_asked_for_what_it_can_do() {
        assert!(spec(1920, 1080, 60).may_go_on_a_card());
        for (width, height) in [(200, 1000), (1000, 100), (5120, 1440)] {
            assert!(!spec(width, height, 60).may_go_on_a_card());
        }
        let software = RecordSpec {
            encoder: RecordEncoder::Software,
            ..spec(1920, 1080, 60)
        };
        assert!(!software.may_go_on_a_card());
    }

    #[test]
    fn what_is_recorded_can_be_a_video() {
        assert_eq!(spec(641, 481, 60).size(), (640, 480));
        assert_eq!(spec(1, 0, 60).size(), (2, 2));
        assert_eq!(spec(100, 100, 0).frame_rate(), 10);
        assert_eq!(spec(100, 100, 500).frame_rate(), 120);
        let gif = RecordSpec {
            kind: RecordKind::Gif,
            ..spec(100, 100, 60)
        };
        assert_eq!((gif.frame_rate(), gif.sound()), (30, AudioMode::None));
    }
}
