//! What was recorded, until the result has been made out of it.

use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};
use veil_core::RecordKind;

use super::written::last_picture;
use super::{RecordError, RecordSpec, Trouble};
use crate::ffmpeg::{self, Made, Progress, Temporary, beside, part, put, words};
use crate::folders::cache_folder;
use crate::programs::{Run, RunError, Stop};

/// The files that a recording leaves and what has to be known to make the result out of them. It
/// is noted on disk until that is done, for another Veil to do it if this one is gone.
#[derive(Clone, Debug)]
pub struct Raw {
    facts: Facts,
    note: Option<Arc<Note>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Facts {
    picture: PathBuf,
    /// There may be no such file.
    sound: PathBuf,
    output: PathBuf,
    is_gif: bool,
    fps: u32,
    first_picture: Option<SystemTime>,
    length: Duration,
    /// Why the recorder ended, if nobody told it to.
    ended_early: Option<String>,
    /// Why there were no pictures any more when it was stopped.
    #[serde(default)]
    dark: Option<String>,
    /// Why there is no sound, or not until the end.
    silent: Option<String>,
    /// Whether pictures may have been left out.
    #[serde(default)]
    may_have_gaps: bool,
}

/// The result, which has been seen to play.
#[derive(Debug)]
pub struct Finished {
    pub path: PathBuf,
    /// The worst of what is wrong with it.
    pub trouble: Option<Trouble>,
}

impl Raw {
    pub(super) fn new(spec: &RecordSpec) -> Self {
        let picture = beside(&spec.output_path, "mkv");
        let facts = Facts {
            sound: picture.with_extension("mka"),
            output: spec.output_path.clone(),
            is_gif: spec.kind == RecordKind::Gif,
            fps: spec.frame_rate(),
            first_picture: None,
            length: Duration::ZERO,
            ended_early: None,
            dark: None,
            silent: None,
            may_have_gaps: false,
            picture,
        };
        Self {
            // Not being able to is no reason not to record.
            note: Note::new(&notes_folder(), &facts).map(Arc::new).ok(),
            facts,
        }
    }

    pub(super) fn picture(&self) -> &Path {
        &self.facts.picture
    }

    pub(super) fn sound(&self) -> &Path {
        &self.facts.sound
    }

    /// The file it is going to be.
    pub fn output(&self) -> &Path {
        &self.facts.output
    }

    /// Have it be this one instead.
    pub fn goes_to(&mut self, output: PathBuf) {
        self.facts.output = output;
        self.write_down();
    }

    pub fn kind(&self) -> RecordKind {
        if self.facts.is_gif {
            RecordKind::Gif
        } else {
            RecordKind::Video
        }
    }

    pub(super) fn began(&mut self, first_picture: SystemTime) {
        self.facts.first_picture = Some(first_picture);
        self.write_down();
    }

    pub(super) fn ended(
        &mut self,
        length: Duration,
        ended_early: Option<String>,
        silent: Option<String>,
    ) {
        self.facts.length = length;
        self.facts.ended_early = ended_early;
        self.facts.silent = silent;
        self.write_down();
    }

    pub(super) fn went_dark(&mut self, reason: String) {
        self.facts.dark = Some(reason);
        self.write_down();
    }

    #[cfg(target_os = "linux")]
    pub(super) fn may_have_gaps(&mut self) {
        self.facts.may_have_gaps = true;
        self.write_down();
    }

    fn write_down(&self) {
        if let Some(note) = &self.note {
            let _ = note.write(&self.facts);
        }
    }

    /// Make the result out of it. Everything stays as it was when that fails.
    pub fn finish(&self, stop: &Stop, progress: Progress<'_>) -> Result<Finished, RecordError> {
        let facts = &self.facts;
        let made = Temporary(self.unfinished());
        let sound_offset = self.sound_offset();
        let done = match self.kind() {
            RecordKind::Video => self.to_mp4(&made.0, sound_offset, stop, progress),
            RecordKind::Gif => self.to_gif(&made.0, stop, progress),
        };
        let is_empty = match &done {
            Ok(done) => done.frames == 0,
            Err(RunError::Failed { .. }) => self.last_picture().is_none(),
            Err(_) => false,
        };
        if is_empty {
            let ended = facts.ended_early.clone().map(RecordError::Ended);
            return Err(ended.unwrap_or(RecordError::Nothing));
        }
        let done = done?;
        ffmpeg::check(&made.0, stop)?;
        put(&made.0, &facts.output)?;
        self.discard();
        Ok(Finished {
            path: facts.output.clone(),
            trouble: self.trouble(done.length, sound_offset.is_some()),
        })
    }

    /// Where the result is until it is whole. It is always the same place, for the next Veil to
    /// find what this one could not take away.
    fn unfinished(&self) -> PathBuf {
        self.picture().with_extension(self.kind().extension())
    }

    fn trouble(&self, length: Duration, has_sound: bool) -> Option<Trouble> {
        /// The recorder and Veil do not begin to count at quite the same moment.
        const SLACK: Duration = Duration::from_secs(1);
        let facts = &self.facts;
        let missing = facts.length.saturating_sub(length);
        if let Some(reason) = &facts.ended_early {
            Some(Trouble::EndedEarly(reason.clone()))
        } else if missing > SLACK {
            Some(match &facts.dark {
                Some(reason) => Trouble::EndedEarly(reason.clone()),
                None => Trouble::Behind(missing),
            })
        } else if let Some(reason) = facts.silent.clone() {
            Some(if has_sound {
                Trouble::SoundEnded(reason)
            } else {
                Trouble::NoSound(reason)
            })
        } else {
            facts
                .may_have_gaps
                .then_some(Trouble::Behind(Duration::ZERO))
        }
    }

    fn to_mp4(
        &self,
        made: &Path,
        sound_offset: Option<f64>,
        stop: &Stop,
        progress: Progress<'_>,
    ) -> Result<Made, RunError> {
        let sound = sound_offset.map(|offset| format!("-itsoffset {offset:.6} -i"));
        let mut args = vec![OsStr::new("-i"), self.picture().as_os_str()];
        if let Some(sound) = &sound {
            args.extend(words(sound).chain([self.sound().as_os_str()]));
            // Without what was heard before the first picture.
            args.extend(words("-map 0:v:0 -map 1:a:0 -copypriorss:a 0"));
        } else {
            args.extend(words("-map 0:v:0 -map 0:a?"));
        }
        // Not every recorder says in the file which colours they are.
        args.extend(words(
            "-c copy -bsf:v h264_metadata=colour_primaries=1:transfer_characteristics=1:\
             matrix_coefficients=1:video_full_range_flag=0 -movflags +faststart -f mp4",
        ));
        // The sound goes on for a moment after the last picture, or for long if that came early.
        let up_to = self.up_to();
        args.extend(words(&up_to));
        args.push(made.as_os_str());
        let length = self.facts.length.as_secs_f64();
        ffmpeg::run(args, stop, |made| {
            progress(part(made.length.as_secs_f64(), length));
        })
    }

    fn to_gif(&self, made: &Path, stop: &Stop, progress: Progress<'_>) -> Result<Made, RunError> {
        let graph = format!(
            "[0:v:0]setparams=range=tv:colorspace=bt709:color_primaries=bt709:color_trc=bt709,\
             fps={}[clip]",
            self.facts.fps
        );
        let up_to = self.up_to();
        let input = words(&up_to).chain([OsStr::new("-i"), self.picture().as_os_str()]);
        let input: Vec<_> = input.map(OsStr::to_os_string).collect();
        let pictures = self.facts.length.as_secs_f64() * f64::from(self.facts.fps);
        ffmpeg::make_gif(&input, 1, &graph, pictures, made, stop, progress)
    }

    /// Has ffmpeg leave out what came after it was stopped, which the recorder needs to get to an
    /// end.
    fn up_to(&self) -> String {
        let a_picture = Duration::from_secs(1) / self.facts.fps.max(1);
        self.last_picture().map_or_else(String::new, |last| {
            format!("-t {:.6}", (last + a_picture).as_secs_f64())
        })
    }

    /// How long after the first picture the sound begins, in seconds. `None` when there is none.
    fn sound_offset(&self) -> Option<f64> {
        let first_picture = self.facts.first_picture?;
        if !self.sound().exists() {
            return None;
        }
        // Its times are those of the clock.
        let start = Run::new("ffprobe")
            .args(["-v", "error", "-show_entries", "format=start_time"])
            .args(["-of", "csv=p=0"])
            .arg(self.sound())
            .text()
            .ok()?;
        let start: f64 = start.trim().parse().ok()?;
        let first_picture = first_picture.duration_since(SystemTime::UNIX_EPOCH).ok()?;
        Some(start - first_picture.as_secs_f64())
    }

    fn last_picture(&self) -> Option<Duration> {
        last_picture(self.picture(), self.facts.length)
    }

    /// The files that have something in them.
    pub fn files(&self) -> impl Iterator<Item = &Path> {
        [self.picture(), self.sound()]
            .into_iter()
            .filter(|file| fs::metadata(file).is_ok_and(|file| file.len() > 0))
    }

    /// Throw away what is left of it.
    pub fn discard(&self) {
        let _ = fs::remove_file(self.picture());
        let _ = fs::remove_file(self.sound());
        let unfinished = self.unfinished();
        let _ = fs::remove_file(ffmpeg::palette_of(&unfinished));
        let _ = fs::remove_file(unfinished);
        if let Some(note) = &self.note {
            let _ = fs::remove_file(&note.path);
        }
    }
}

/// The recordings that another Veil left without a result, because it was killed or had to leave.
/// When that was only a moment ago, it waits for the recorder to end.
pub fn left_behind() -> Vec<Raw> {
    left_behind_in(&notes_folder())
}

fn left_behind_in(folder: &Path) -> Vec<Raw> {
    let notes = fs::read_dir(folder).into_iter().flatten().flatten();
    notes
        .filter_map(|note| Note::left_behind(note.path()))
        .filter_map(|(note, mut facts)| {
            settle(&facts.picture);
            if facts.length.is_zero() {
                facts.ended_early = Some("Veil was closed".into());
            }
            let raw = Raw {
                facts,
                note: Some(Arc::new(note)),
            };
            if raw.files().next().is_none() {
                raw.discard();
                // An empty file kept the name of the result.
                if fs::metadata(raw.output()).is_ok_and(|file| file.len() == 0) {
                    let _ = fs::remove_file(raw.output());
                }
                return None;
            }
            Some(raw)
        })
        .collect()
}

/// Wait until nobody writes to `file` any more.
fn settle(file: &Path) {
    const STILL: Duration = Duration::from_secs(1);
    const LIMIT: Duration = Duration::from_secs(10);
    let until = Instant::now() + LIMIT;
    while Instant::now() < until {
        let changed = fs::metadata(file).and_then(|file| file.modified());
        match changed.map(|changed| changed.elapsed()) {
            Ok(Ok(ago)) if ago < STILL => thread::sleep(STILL - ago),
            _ => return,
        }
    }
}

fn notes_folder() -> PathBuf {
    cache_folder().join("recordings")
}

/// Where the facts of a recording are. It stays locked for as long as there is a Veil that sees
/// to it.
#[derive(Debug)]
struct Note {
    file: File,
    path: PathBuf,
}

impl Note {
    fn new(folder: &Path, facts: &Facts) -> io::Result<Self> {
        fs::create_dir_all(folder)?;
        // As unlike any other as the name of what it is about.
        let name = facts.picture.with_extension("json");
        let path = folder.join(name.file_name().unwrap_or_default());
        let mut options = File::options();
        let file = options
            .write(true)
            .create(true)
            .truncate(true)
            .open(&path)?;
        let note = Self { file, path };
        note.file.try_lock()?;
        note.write(facts)?;
        Ok(note)
    }

    fn write(&self, facts: &Facts) -> io::Result<()> {
        let text = serde_json::to_vec(facts)?;
        let mut file = &self.file;
        file.set_len(0)?;
        file.rewind()?;
        file.write_all(&text)
    }

    /// The one at `path`, if nobody sees to it.
    fn left_behind(path: PathBuf) -> Option<(Self, Facts)> {
        let mut file = File::options().read(true).write(true).open(&path).ok()?;
        file.try_lock().ok()?;
        match serde_json::from_reader(&mut file) {
            Ok(facts) => Some((Self { file, path }, facts)),
            Err(_) => {
                let _ = fs::remove_file(&path);
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "linux")]
    use {
        super::super::{ActiveRecording, pace::Pace, since_boot},
        crate::companion::Companion,
        std::process::Command,
        std::sync::{Mutex, mpsc},
        veil_core::AudioMode,
    };

    use super::*;
    use crate::ffmpeg::samples::{Folder, probed};

    /// When the sound of `recorded` begins.
    const CLOCK: u64 = 1_766_650_000;

    /// Two seconds of picture, with sound from half a second before it to a second after.
    fn recorded(folder: &Folder, output: &str) -> Raw {
        let output = folder.file(output);
        let facts = Facts {
            picture: folder.made(
                ".raw.mkv",
                "-f lavfi -i testsrc2=s=320x240:r=25:d=2 -c:v libx264 -preset ultrafast -g 50",
            ),
            sound: folder.made(
                ".raw.mka",
                &format!("-copyts -f lavfi -i sine=d=3.5,asetpts=PTS+{CLOCK}/TB -c:a aac -copyts"),
            ),
            is_gif: output
                .extension()
                .is_some_and(|extension| extension == "gif"),
            output,
            fps: 25,
            first_picture: Some(SystemTime::UNIX_EPOCH + Duration::from_millis(CLOCK * 1000 + 500)),
            length: Duration::from_secs(2),
            ended_early: None,
            dark: None,
            silent: None,
            may_have_gaps: false,
        };
        fs::write(&facts.output, "").unwrap();
        Raw { facts, note: None }
    }

    fn finish(raw: &Raw) -> Result<Finished, RecordError> {
        raw.finish(&Stop::default(), &mut |_| {})
    }

    /// One that began five seconds ago.
    #[cfg(target_os = "linux")]
    fn under_way(raw: &Raw, recorder: &[&str]) -> ActiveRecording {
        let mut command = Command::new(recorder[0]);
        command.args(&recorder[1..]);
        ActiveRecording {
            monitor_name: "DP-1".into(),
            kind: RecordKind::Video,
            audio: AudioMode::None,
            fps: 25,
            picture: Companion::start(command).unwrap(),
            sound: None,
            silent: None,
            raw: raw.clone(),
            began: Instant::now().checked_sub(Duration::from_secs(5)).unwrap(),
            began_since_boot: since_boot() - Duration::from_secs(5),
            pace: Some(Mutex::new(Pace::new())),
            behind: Mutex::default(),
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_screen_that_is_dark_is_no_fault_of_the_computer() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let raw = recorded(&folder, "a.mp4");
        let words = "echo 'Failed to copy frame too many times, exiting!'";
        let ended = under_way(&raw, &["sh", "-c", words]);
        assert!(ended.wait(Duration::from_secs(10)));
        ended.picture.wait_until_heard();
        let waiting = under_way(&raw, &["sleep", "60"]);
        for recording in [ended, waiting] {
            let changes = Mutex::new(Vec::new());
            let never = || {
                let (changed, has_changed) = mpsc::channel();
                changes.lock().unwrap().push(changed);
                has_changed
            };
            let raw = recording.stop(&never);
            assert_eq!(
                raw.trouble(Duration::from_secs(2), false),
                Some(Trouble::EndedEarly("DP-1 is off, locked or gone".into()))
            );
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_recording_ends_when_the_computer_sleeps() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let raw = recorded(&folder, "a.mp4");
        let ends = "trap 'sleep 0.5; echo well; exit' INT; echo ready; while :; do sleep 0.1; done";
        let mut recording = under_way(&raw, &["sh", "-c", ends]);
        while recording.picture.when_said("ready").is_none() {
            assert!(!recording.has_ended());
            recording.picture.wait_for_news(Duration::from_millis(100));
        }
        recording.began_since_boot -= Duration::from_secs(10);
        assert!(recording.wait(Duration::ZERO));
        let raw = recording.stop(&|| mpsc::channel().1);
        assert_eq!(
            raw.trouble(Duration::from_secs(2), false),
            Some(Trouble::EndedEarly("the computer went to sleep".into()))
        );
        // It was given the time that it takes to get to an end.
        recording.picture.wait_until_heard();
        assert!(recording.picture.when_said("well").is_some());
    }

    /// What it has not encoded yet is gone when it is told to stop.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_recorder_that_is_behind_is_waited_for() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let raw = recorded(&folder, "a.mp4");
        let clip = "-f lavfi -i testsrc2=s=320x240:r=25:d=8 -c:v libx264 -preset ultrafast -g 25";
        let whole = fs::read(folder.made("whole.mkv", clip)).unwrap();
        fs::write(raw.picture(), &whole[..whole.len() / 8]).unwrap();
        let recording = under_way(&raw, &["sleep", "60"]);
        let moment = recording.elapsed();
        let stopped = thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(Duration::from_secs(1));
                if !recording.has_ended() {
                    fs::write(raw.picture(), &whole).unwrap();
                }
            });
            recording.stop(&|| {
                let (changed, has_changed) = mpsc::channel();
                changed.send(()).unwrap();
                has_changed
            })
        });
        let last = last_picture(raw.picture(), Duration::ZERO).unwrap();
        assert!(last > moment, "it ends at {last:?}, and not at {moment:?}");
        assert!(stopped.facts.may_have_gaps);
    }

    #[test]
    fn a_recording_becomes_a_video_with_its_sound() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let raw = recorded(&folder, "a.mp4");
        let finished = finish(&raw).unwrap();
        assert_eq!(
            (finished.path, finished.trouble),
            (folder.file("a.mp4"), None)
        );
        assert_eq!(folder.names(), ["a.mp4"]);
        let picture = "stream=codec_name,color_range,color_space,color_transfer,color_primaries";
        let told = probed(&folder.file("a.mp4"), picture);
        assert_eq!(told.lines().next().unwrap(), "h264,tv,bt709,bt709,bt709");
        let lengths = probed(&folder.file("a.mp4"), "stream=start_time,duration");
        let lengths: Vec<f64> = lengths
            .split(['\n', ','])
            .map(|number| number.trim().parse().unwrap())
            .collect();
        for (length, expected) in lengths.iter().zip([0.0, 2.0, 0.0, 2.0]) {
            assert!((length - expected).abs() < 0.03, "{lengths:?}");
        }
    }

    #[test]
    fn what_came_after_it_was_stopped_is_left_out() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        for (name, lasts) in [("a.mp4", "1.240000"), ("a.gif", "1.240000")] {
            let mut raw = recorded(&folder, name);
            raw.facts.length = Duration::from_millis(1190);
            let finished = finish(&raw).unwrap();
            assert_eq!(finished.trouble, None);
            let told = probed(&finished.path, "stream=duration");
            assert_eq!(told.lines().next(), Some(lasts), "{name}");
        }
    }

    #[test]
    fn a_recording_without_sound_is_still_one() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let mut raw = recorded(&folder, "a.mp4");
        fs::write(raw.sound(), "").unwrap();
        raw.facts.silent = Some("no such device".into());
        let finished = finish(&raw).unwrap();
        assert_eq!(
            finished.trouble,
            Some(Trouble::NoSound("no such device".into()))
        );
        assert_eq!(probed(&finished.path, "stream=codec_name"), "h264");
        assert_eq!(folder.names(), ["a.mp4"]);
    }

    #[test]
    fn a_recording_becomes_a_gif() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let finished = finish(&recorded(&folder, "a.gif")).unwrap();
        assert_eq!(finished.trouble, None);
        assert_eq!(
            probed(&finished.path, "stream=codec_name,duration"),
            "gif,2.000000"
        );
        assert_eq!(folder.names(), ["a.gif"]);
    }

    #[test]
    fn nothing_is_lost_when_there_is_no_result() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let raw = recorded(&folder, "a.mp4");
        let called_off = Stop::default();
        called_off.call_off();
        assert!(raw.finish(&called_off, &mut |_| {}).is_err());
        assert_eq!(folder.names(), [".raw.mka", ".raw.mkv", "a.mp4"]);
        assert_eq!(fs::metadata(raw.output()).unwrap().len(), 0);
        assert_eq!(raw.files().count(), 2);
        finish(&raw).unwrap();
    }

    #[test]
    fn a_recording_with_no_picture_is_nothing() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let raw = recorded(&folder, "a.mp4");
        let whole = fs::read(raw.picture()).unwrap();
        for length in [0, 300, 560] {
            fs::write(raw.picture(), &whole[..length]).unwrap();
            let err = finish(&raw).unwrap_err();
            assert!(matches!(err, RecordError::Nothing), "{length}: {err}");
        }
    }

    #[test]
    fn why_a_recorder_left_nothing_is_told() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let mut raw = recorded(&folder, "a.mp4");
        fs::write(raw.picture(), "").unwrap();
        raw.facts.ended_early = Some("signal: 9 (SIGKILL)".into());
        let err = finish(&raw).unwrap_err();
        assert!(matches!(err, RecordError::Ended(_)), "{err}");
        assert!(err.to_string().contains("SIGKILL"), "{err}");
    }

    /// A Veil that was killed while it made the result had no time to take that away.
    #[test]
    fn what_was_being_made_goes_with_the_recording() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let raw = recorded(&folder, "a.gif");
        for left in [".raw.gif", ".raw.png"] {
            fs::write(folder.file(left), "not a clip").unwrap();
        }
        finish(&raw).unwrap();
        assert_eq!(folder.names(), ["a.gif"]);

        let raw = recorded(&folder, "b.gif");
        for left in [".raw.gif", ".raw.png"] {
            fs::write(folder.file(left), "not a clip").unwrap();
        }
        raw.discard();
        assert_eq!(folder.names(), ["a.gif", "b.gif"]);
    }

    #[test]
    fn what_is_wrong_with_it_is_told() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let mut raw = recorded(&folder, "a.mp4");
        let seconds = |seconds| Duration::from_secs_f64(seconds);
        // As much in a long one as in a short one.
        for length in [3600.0, 2.0] {
            raw.facts.length = seconds(length);
            assert_eq!(raw.trouble(seconds(length - 0.9), true), None);
            assert_eq!(
                raw.trouble(seconds(length - 1.5), true),
                Some(Trouble::Behind(seconds(1.5)))
            );
        }
        raw.facts.may_have_gaps = true;
        let trouble = raw.trouble(seconds(2.0), true).unwrap();
        assert_eq!(
            trouble.to_string(),
            "this computer could not keep up, and some pictures may be missing"
        );
        raw.facts.silent = Some("gone".into());
        assert_eq!(
            raw.trouble(seconds(2.0), true),
            Some(Trouble::SoundEnded("gone".into()))
        );
        raw.facts.ended_early = Some("disk full".into());
        assert_eq!(
            raw.trouble(seconds(2.0), true),
            Some(Trouble::EndedEarly("disk full".into()))
        );
    }

    #[test]
    fn what_a_veil_leaves_behind_is_found_by_the_next() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let notes = Folder::new();
        let notes = notes.file("notes");
        let mut raw = recorded(&folder, "a.mp4");
        raw.facts.length = Duration::ZERO;
        raw.note = Some(Arc::new(Note::new(&notes, &raw.facts).unwrap()));
        fs::write(notes.join("broken.json"), "{").unwrap();
        // While there is a Veil that sees to it, it is not left behind.
        assert!(left_behind_in(&notes).is_empty());
        assert_eq!(fs::read_dir(&notes).unwrap().count(), 1);
        drop(raw);
        let found = left_behind_in(&notes);
        assert_eq!(found.len(), 1);
        let finished = finish(&found[0]).unwrap();
        assert_eq!(
            finished.trouble,
            Some(Trouble::EndedEarly("Veil was closed".into()))
        );
        assert_eq!(folder.names(), ["a.mp4"]);
        drop(found);
        assert!(left_behind_in(&notes).is_empty());
        assert_eq!(fs::read_dir(&notes).unwrap().count(), 0);
    }

    #[test]
    fn a_note_about_files_that_are_gone_goes_too() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let notes = Folder::new();
        let notes = notes.file("notes");
        let raw = recorded(&folder, "a.mp4");
        drop(Note::new(&notes, &raw.facts).unwrap());
        fs::remove_file(raw.picture()).unwrap();
        fs::remove_file(raw.sound()).unwrap();
        assert!(left_behind_in(&notes).is_empty());
        assert_eq!(fs::read_dir(&notes).unwrap().count(), 0);
        assert!(folder.names().is_empty());
    }
}
