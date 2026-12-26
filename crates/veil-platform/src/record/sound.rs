//! The sound of a recording. A program that only does this never loses the step, however busy the
//! one that encodes the picture is, and cannot take the picture with it when there is no sound.

use std::path::Path;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use veil_core::AudioMode;

use crate::companion::Companion;
use crate::ffmpeg;
use crate::programs::RunError;

/// Whatever is heard at the time.
const OUT: &str = "@DEFAULT_MONITOR@";
const MICROPHONE: &str = "@DEFAULT_SOURCE@";

/// Record it into the Matroska file `into`, whose times are those of the clock. `None` when none
/// is wanted.
pub(super) fn record(mode: AudioMode, into: &Path) -> Result<Option<Companion>, RunError> {
    let sources: &[&str] = match mode {
        AudioMode::None => return Ok(None),
        AudioMode::System => &[OUT],
        AudioMode::Mic => &[MICROPHONE],
        AudioMode::Both => &[OUT, MICROPHONE],
    };
    let mut command = Command::new("ffmpeg");
    command.args(["-nostdin", "-y", "-v", "error", "-copyts"]);
    for source in sources {
        // A twentieth of a second at a time. Servers would keep back up to two, and what they
        // still had at the end would be lost.
        command.args(["-f", "pulse", "-fragment_size", "9600", "-name", "Veil"]);
        command.args(["-i", source]);
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let steady = steady(now.unwrap_or_default().as_micros() * 48 / 1000);
    if sources.len() > 1 {
        // As loud as each of them alone, short of too loud.
        let mixed = format!(
            "[0:a]{steady}[one];[1:a]{steady}[other];\
             [one][other]amix=inputs=2:normalize=0,alimiter=level=0"
        );
        command.args(["-filter_complex", &mixed]);
    } else {
        command.args(["-af", &steady]);
    }
    command.args(ffmpeg::sound("a").split(' '));
    // Not much is lost if it is killed.
    command.args(["-cluster_time_limit", "1000", "-flush_packets", "1"]);
    command.arg(into);
    Companion::start(command).map(Some)
}

/// The filter for a source that begins with the sample `first` of the clock. There is silence for
/// whatever is missing, so that all of them begin at the same moment and what comes after a gap is
/// not early. For a night that the computer slept through that would be gigabytes, all at once: a
/// gap of more than ten minutes is left out.
fn steady(first: u128) -> String {
    format!(
        "asetpts='st(0,ld(0)+if(gt(PTS-PREV_INPTS,600*SR),PTS-PREV_INPTS-S));PTS-ld(0)',\
         aresample=async=1:first_pts={first}"
    )
}

/// Why there is no sound any more.
pub(super) fn why_it_ended(sound: &Companion) -> String {
    let said = sound.last_words().unwrap_or_default();
    // What ffmpeg makes of these two tells nothing to anyone.
    if said.contains("No such process") {
        "no sound server is running".into()
    } else if said.contains("Generic error in an external library") {
        "the sound server is gone".into()
    } else if said.is_empty() {
        "ffmpeg ended by itself".into()
    } else {
        said
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::time::Duration;

    use super::*;
    use crate::ffmpeg::samples::{Folder, probed};
    use crate::programs::Stop;

    #[test]
    fn no_sound_is_wanted() {
        let path = Path::new("/nowhere/sound.mka");
        assert!(record(AudioMode::None, path).unwrap().is_none());
    }

    #[test]
    fn there_is_no_silence_for_a_night_of_sleep() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        // It misses three seconds, and later it sleeps for an hour.
        let missed = "3*SR*gte(T,2)+3600*SR*gte(T,4)";
        let clip = "-f lavfi -i sine=r=48000:samples_per_frame=2400:d=6 -c:a pcm_s16le -af";
        let slept = folder.made("slept.mka", &format!("{clip} asetpts='PTS+{missed}'"));
        let (steady, heard) = (steady(0), folder.file("heard.wav"));
        let args = [
            OsStr::new("-i"),
            slept.as_os_str(),
            OsStr::new("-af"),
            OsStr::new(&steady),
            heard.as_os_str(),
        ];
        ffmpeg::run(args, &Stop::default(), |_| {}).unwrap();
        assert_eq!(probed(&heard, "format=duration"), "9.000000");
    }

    #[test]
    fn why_there_is_none_is_told_in_plain_words() {
        let ended = |words: &str| {
            let mut command = Command::new("sh");
            command.args(["-c", r#"echo "$1""#, "ffmpeg", words]);
            let sound = Companion::start(command).unwrap();
            assert!(sound.wait(Duration::from_secs(10)));
            sound.wait_until_heard();
            why_it_ended(&sound)
        };
        assert_eq!(
            ended("[in#0 @ 0x55] Error opening input: No such process"),
            "no sound server is running"
        );
        assert_eq!(
            ended(
                "[in#0/pulse @ 0x55] Error during demuxing: Generic error in an external library"
            ),
            "the sound server is gone"
        );
        assert_eq!(
            ended("Unknown input format: 'pulse'"),
            "Unknown input format: 'pulse'"
        );
        assert_eq!(ended(""), "ffmpeg ended by itself");
    }
}
