//! Whether the recorder keeps up. When it does not, the pictures it has taken wait in a queue and
//! others are left out, and what is in the queue is gone when it is told to stop.

use std::path::Path;
use std::time::{Duration, Instant};

use super::LOOK_EVERY;
use super::written::Written;
use crate::companion::Companion;

/// Of a recorder that writes down what it has encoded as it goes.
pub(super) struct Pace {
    written: Written,
    /// When it was last looked at, and how long it had been kept waiting by then.
    seen: (Instant, Duration),
    is_kept_waiting: bool,
    late_since: Option<Instant>,
}

impl Pace {
    pub fn new() -> Self {
        Self {
            written: Written::default(),
            seen: (Instant::now(), Duration::ZERO),
            is_kept_waiting: false,
            late_since: None,
        }
    }

    /// See how `recorder` gets on with `file`, and tell whether it is behind. The screen last
    /// changed `changed` into the recording, which is of `fps` pictures a second.
    pub fn look(&mut self, recorder: &Companion, file: &Path, changed: Duration, fps: u32) -> bool {
        /// Everything is held up for a moment now and then. Twice in a row is another matter.
        const FOR_A_WHILE: Duration = Duration::from_millis(400);
        let (before, had_waited) = self.seen;
        let (now, waited) = (Instant::now(), recorder.kept_waiting());
        self.seen = (now, waited);
        // At any moment some thread of it was.
        self.is_kept_waiting = waited.saturating_sub(had_waited) >= now - before;
        let _ = self.written.read_on(file);
        let newest = self.written.newest.unwrap_or_default();
        let is_late = changed.saturating_sub(newest) > usual(fps);
        self.late_since = is_late.then(|| self.late_since.unwrap_or(now));
        self.late_since
            .is_some_and(|since| now - since > FOR_A_WHILE)
    }

    /// Whether what was on the screen at `moment` may still be in the queue.
    pub fn may_lack(&self, moment: Duration) -> bool {
        (self.is_kept_waiting || self.late_since.is_some())
            && self.written.newest.is_none_or(|newest| newest < moment)
    }
}

/// How old the newest picture in the file can be when all is well.
fn usual(fps: u32) -> Duration {
    /// They are written a second at a time at most.
    const TOGETHER: Duration = Duration::from_secs(1);
    /// Encoders work on this many at once.
    const PICTURES: u32 = 20;
    /// On a computer that has other things to do as well.
    const SLACK: Duration = Duration::from_millis(500);
    // Each of them lasts until the next one, and is encoded when that is there.
    LOOK_EVERY + TOGETHER + Duration::from_secs(1) * PICTURES / fps + SLACK
}

#[cfg(test)]
mod tests {
    use std::process::Command;
    use std::thread;

    use super::*;
    use crate::ffmpeg::samples::Folder;

    #[test]
    fn a_file_is_always_a_little_behind() {
        // The most that was seen while all was well, for the most part with NVENC.
        for (fps, behind) in [(120, 0.96), (60, 0.97), (30, 1.46), (15, 1.82), (10, 2.39)] {
            assert!(usual(fps) > Duration::from_secs_f64(behind + 0.9), "{fps}");
        }
    }

    #[test]
    fn a_recorder_is_behind_while_what_it_writes_is_old() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let clip = "-f lavfi -i testsrc2=s=160x120:r=25:d=2 -c:v libx264 -preset ultrafast";
        let two_seconds = folder.made("a.mkv", clip);
        let mut command = Command::new("sleep");
        command.arg("60");
        let recorder = Companion::start(command).unwrap();
        let mut pace = Pace::new();
        let second = Duration::from_secs(1);
        // What has only just begun has done little but wait on a busy computer.
        thread::sleep(LOOK_EVERY);
        assert!(!pace.look(&recorder, &two_seconds, second * 4, 25));
        assert!(!pace.may_lack(second * 3));
        // It may be on its way.
        assert!(!pace.look(&recorder, &two_seconds, second * 6, 25));
        assert!(pace.may_lack(second * 3) && !pace.may_lack(second));
        thread::sleep(LOOK_EVERY);
        assert!(pace.look(&recorder, &two_seconds, second * 6, 25));
        assert!(!pace.look(&recorder, &two_seconds, second * 3, 25));
    }
}
