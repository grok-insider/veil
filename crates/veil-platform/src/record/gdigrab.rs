//! Recording a screen on Windows, which ffmpeg does by itself.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::{Begun, COLOURS, Raw, RecordError, RecordSpec, Repaint, begin as begin_with, sound};

/// On an NVIDIA card. Those of the others are not used.
const NVENC: &str = "-c:v h264_nvenc -preset p4 -rc vbr -cq 23 -b:v 0";

/// Whether that has been tried and does not work.
static NVENC_FAILS: AtomicBool = AtomicBool::new(false);

pub(super) fn begin(
    spec: &RecordSpec,
    raw: &Raw,
    repaint: Repaint<'_>,
) -> Result<Begun, RecordError> {
    let (sound, silent) = match sound::record(spec.sound(), raw.sound()) {
        Ok(sound) => (sound, None),
        Err(why) => (None, Some(why)),
    };
    let begin = |encoder: &str| {
        let command = command(spec, encoder, raw.picture());
        begin_with(command, raw.picture(), None, repaint)
    };
    let may_go_on_a_card = spec.may_go_on_a_card() && nvidia_driver().exists();
    let is_worth_a_try = may_go_on_a_card && !NVENC_FAILS.load(Ordering::Relaxed);
    let picture = match is_worth_a_try.then(|| begin(NVENC)) {
        Some(Ok(picture)) => picture,
        tried => {
            if tried.is_some() {
                NVENC_FAILS.store(true, Ordering::Relaxed);
                let _ = fs::remove_file(raw.picture());
            }
            begin(&format!("-c:v libx264 -preset {} -crf 20", spec.preset()))?
        }
    };
    let first_picture = picture.line_with(FIRST_PICTURE).as_deref().and_then(moment);
    Ok(Begun {
        first_picture: first_picture.unwrap_or_else(SystemTime::now),
        picture,
        sound,
        silent,
    })
}

/// What ffmpeg needs for an NVIDIA card to encode anything.
fn nvidia_driver() -> PathBuf {
    let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    Path::new(&windows).join(r"System32\nvEncodeAPI64.dll")
}

/// How to have it record `spec` with `encoder` into the Matroska file `into`.
fn command(spec: &RecordSpec, encoder: &str, into: &Path) -> Command {
    let origin = crate::windows::monitor_physical_origin(&spec.monitor_name);
    let (left, top) = origin.unwrap_or((spec.monitor_logical.x, spec.monitor_logical.y));
    let (x, y) = (left + spec.rect.x as i32, top + spec.rect.y as i32);
    let (width, height) = spec.size();
    let fps = spec.frame_rate().to_string();
    let mut command = Command::new("ffmpeg");
    command.args(["-y", "-hide_banner", "-nostats", "-f", "gdigrab"]);
    command.args(["-framerate", &fps]);
    command.args(["-offset_x", &x.to_string(), "-offset_y", &y.to_string()]);
    command.args(["-video_size", &format!("{width}x{height}")]);
    command.args(["-i", "desktop"]);
    command.args(["-vf", &format!("scale={COLOURS},format=yuv420p")]);
    command.args(encoder.split(' '));
    // Only where there is a whole picture can a video be cut without encoding it again.
    command.args(["-g", &(spec.frame_rate() * 2).to_string()]);
    command.args(["-color_range", "tv", "-colorspace", "bt709"]);
    command.args(["-color_primaries", "bt709", "-color_trc", "bt709"]);
    // It is killed when Veil is. Without these it would leave nothing of a screen that is quiet.
    command.args(["-cluster_time_limit", "1000", "-flush_packets", "1"]);
    command.arg(into);
    command
}

/// What ffmpeg says before the moment of the first picture, in seconds of the clock.
const FIRST_PICTURE: &str = "Duration: N/A, start: ";

fn moment(line: &str) -> Option<SystemTime> {
    let (_, start) = line.split_once(FIRST_PICTURE)?;
    let seconds = start.split(',').next()?.parse().ok()?;
    UNIX_EPOCH.checked_add(Duration::try_from_secs_f64(seconds).ok()?)
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::thread;
    use std::time::Instant;

    use veil_core::{AudioMode, LogicalRect, PhysicalRect, RecordEncoder, RecordKind, RectF};

    use super::super::written::last_picture;
    use super::*;
    use crate::ffmpeg::samples::Folder;

    #[test]
    fn the_moment_of_the_first_picture_is_read() {
        let line = "  Duration: N/A, start: 1798225876.463900, bitrate: 115212 kb/s";
        let since = moment(line).unwrap().duration_since(UNIX_EPOCH).unwrap();
        assert_eq!(since.as_millis(), 1_798_225_876_463);
        assert_eq!(moment("  Duration: N/A, start: N/A, bitrate: N/A"), None);
    }

    #[test]
    #[ignore = "records the screen"]
    fn not_much_is_lost_when_the_recorder_is_killed() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let spec = RecordSpec {
            monitor_name: crate::monitors().remove(0).name,
            monitor_logical: LogicalRect::default(),
            logical_rect: RectF::default(),
            rect: PhysicalRect::new(0, 0, 320, 256),
            kind: RecordKind::Video,
            audio: AudioMode::None,
            encoder: RecordEncoder::Auto,
            fps: 30,
            output_path: folder.file("a.mp4"),
        };
        let raw = Raw::new(&spec);
        let begun = begin(&spec, &raw, &|| mpsc::channel().1).unwrap();
        let last = || last_picture(raw.picture(), Duration::ZERO);
        let until = Instant::now() + Duration::from_secs(30);
        while last() < Some(Duration::from_secs(1)) && Instant::now() < until {
            thread::sleep(Duration::from_millis(100));
        }
        begun.picture.kill();
        let last = last();
        raw.discard();
        assert!(last >= Some(Duration::from_secs(1)), "{last:?}");
    }
}
