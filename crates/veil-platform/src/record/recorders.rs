//! The programs that record a screen on Linux, and what each has to be told.

use std::collections::HashMap;
use std::fs::{self, File};
use std::path::Path;
use std::process::Command;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, SystemTime};

use veil_core::AudioMode;

use super::pace::Pace;
use super::{
    Begun, COLOURS, READY, Raw, RecordError, RecordSpec, Repaint, begin as begin_with, lock, sound,
};
use crate::ocr::find_in_path;

/// In the order they are tried.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Recorder {
    /// wf-recorder.
    Wf,
    /// wl-screenrec.
    Wl,
    /// gpu-screen-recorder.
    Gpu,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Encoder {
    /// AMD and Intel.
    Vaapi,
    /// NVIDIA.
    Nvenc,
    Software,
}

/// The best encoder that works with a recorder on a monitor, once that has been found out. There are
/// cards that cannot do it for one that is turned.
static WORKS: LazyLock<Mutex<HashMap<(Recorder, String), Encoder>>> = LazyLock::new(Mutex::default);

/// Have the first recorder that can do it record `spec` into `raw`, with the best encoder that it
/// can do it with.
pub(super) fn begin(
    spec: &RecordSpec,
    raw: &Raw,
    repaint: Repaint<'_>,
) -> Result<Begun, RecordError> {
    /// For the graphics driver to compile what Veil draws with. It does that once, and on a busy
    /// computer it takes a while.
    const COMPILED_WITHIN: Duration = Duration::from_secs(30);
    let possible = Recorder::possible();
    let is_there = |recorder: &&Recorder| find_in_path(recorder.program());
    let mut there = possible.iter().filter(is_there).peekable();
    if there.peek().is_some() {
        // Not before the screen can be made to change. A recorder gets its first picture at once,
        // and as long as it has no other it has nothing, however long that takes.
        let _ = repaint().recv_timeout(COMPILED_WITHIN);
    }
    let mut why_not = None;
    for recorder in there {
        let own_sound = if recorder.takes_sound() {
            spec.sound()
        } else {
            AudioMode::None
        };
        let (sound, mut silent) = if recorder.takes_sound() {
            (None, None)
        } else {
            match sound::record(spec.sound(), raw.sound()) {
                Ok(sound) => (sound, None),
                Err(err) => (None, Some(err.to_string())),
            }
        };
        let begin = |encoder, sound| {
            let file = raw.picture();
            let command = recorder.command(spec, encoder, sound, file);
            let given = recorder.is_given_its_file().then(|| File::create_new(file));
            let begun = begin_with(command, file, given.transpose()?, repaint);
            if begun.is_err() {
                // For whatever is tried next.
                let _ = fs::remove_file(file);
            }
            begun
        };
        let mut failed = None;
        let this = (*recorder, spec.monitor_name.clone());
        let known = lock(&WORKS).get(&this).copied();
        let encoders = recorder.encoders(spec.may_go_on_a_card(), known);
        for &encoder in &encoders {
            let mut begun = begin(encoder, own_sound);
            if let (Err(err), true) = (&begun, own_sound != AudioMode::None) {
                // It may have been the sound.
                silent = Some(err.to_string());
                begun = begin(encoder, AudioMode::None);
            }
            match begun {
                Ok(picture) => {
                    if encoders.len() > 1 {
                        lock(&WORKS).insert(this, encoder);
                    }
                    let first_picture = picture.when_said(recorder.first_words());
                    return Ok(Begun {
                        first_picture: first_picture.unwrap_or_else(SystemTime::now),
                        picture,
                        sound,
                        silent,
                        pace: recorder.is_given_its_file().then(Pace::new),
                    });
                }
                Err(err) => failed = Some(err),
            }
        }
        // What the best of them has to say about the plainest encoder is worth the most.
        why_not = why_not.or(failed);
    }
    Err(why_not.unwrap_or_else(|| {
        let names: Vec<_> = possible.iter().map(|recorder| recorder.program()).collect();
        RecordError::NoRecorder(names.join(" or "))
    }))
}

impl Recorder {
    /// Those that have a way to this compositor's screens.
    fn possible() -> Vec<Self> {
        let (over_wayland, over_older_protocol) = crate::wayland::others_can_capture();
        let mut possible = Vec::new();
        if over_older_protocol {
            possible.push(Self::Wf);
        }
        if over_wayland {
            possible.push(Self::Wl);
        }
        possible.push(Self::Gpu);
        possible
    }

    fn program(self) -> &'static str {
        match self {
            Self::Wf => "wf-recorder",
            Self::Wl => "wl-screenrec",
            Self::Gpu => "gpu-screen-recorder",
        }
    }

    /// The encoders worth trying with it, best first: those of a graphics card only when it may go
    /// `on_card`. `known` is the best that works.
    fn encoders(self, on_card: bool, known: Option<Encoder>) -> Vec<Encoder> {
        match (known, self) {
            _ if !on_card => vec![Encoder::Software],
            // It picks one by itself, and goes without when there is none.
            (_, Self::Gpu) => vec![Encoder::Vaapi],
            (Some(Encoder::Software), _) => vec![Encoder::Software],
            (Some(encoder), _) => vec![encoder, Encoder::Software],
            (None, Self::Wf) => possible(&graphics_drivers()),
            (None, Self::Wl) => vec![Encoder::Vaapi, Encoder::Software],
        }
    }

    /// Whether it records the sound as well. Those that do not are better left without it: they
    /// lose the step when they are busy.
    fn takes_sound(self) -> bool {
        self == Self::Gpu
    }

    /// Whether it finds the file open as its input. ffmpeg keeps back a quarter of a megabyte of a
    /// file that it opens itself, which can be minutes. Into anything else it writes as it goes, so
    /// that the file tells how far it is and not much is lost when it is killed.
    fn is_given_its_file(self) -> bool {
        self == Self::Wf
    }

    /// What it says when it gets the first picture.
    fn first_words(self) -> &'static str {
        match self {
            Self::Wf => "Setting codec option",
            Self::Wl | Self::Gpu => READY,
        }
    }

    /// How to have it record `spec` into the Matroska file `into`, unless it is given that.
    fn command(
        self,
        spec: &RecordSpec,
        encoder: Encoder,
        sound: AudioMode,
        into: &Path,
    ) -> Command {
        let mut command = Command::new(self.program());
        // What it says may be shown to someone, and not on a terminal.
        command.env("NO_COLOR", "1");
        let fps = spec.frame_rate().to_string();
        // Only where there is a whole picture can a video be cut without encoding it again.
        let between_whole_pictures = (spec.frame_rate() * 2).to_string();
        let (x, y, width, height) = region(spec);
        match self {
            Self::Wf => {
                command.args(["-y", "-o", &spec.monitor_name, "-r", &fps]);
                if !is_whole_monitor(spec) {
                    command.args(["-g", &format!("{x},{y} {width}x{height}")]);
                }
                let (codec, options) = match encoder {
                    Encoder::Vaapi => ("h264_vaapi", vec!["qp=23".to_string()]),
                    Encoder::Nvenc => {
                        let options = ["preset=p4", "rc=vbr", "cq=23", "b=0"];
                        ("h264_nvenc", options.map(Into::into).into())
                    }
                    Encoder::Software => (
                        "libx264",
                        vec![format!("preset={}", spec.preset()), "crf=20".into()],
                    ),
                };
                command.args(["-c", codec]);
                if encoder == Encoder::Vaapi {
                    command.args(["-F", &format!("scale_vaapi=format=nv12:{COLOURS}")]);
                } else {
                    // One that could take RGB would get that, and make other colours of it.
                    command.args(["-x", "yuv420p", "-F", &format!("scale={COLOURS}")]);
                }
                command.args(["-p", &format!("g={between_whole_pictures}")]);
                let colours = ["color_range=tv", "colorspace=bt709"];
                let more = ["color_primaries=bt709", "color_trc=bt709"];
                let colours = colours.into_iter().chain(more).map(String::from);
                for option in options.into_iter().chain(colours) {
                    command.args(["-p", &option]);
                }
                command.args(["-m", "matroska", "-f", "pipe:0"]);
            }
            Self::Wl => {
                // It does not take both.
                if is_whole_monitor(spec) {
                    command.args(["-o", &spec.monitor_name]);
                } else {
                    command.args(["-g", &format!("{x},{y} {width}x{height}")]);
                }
                command.args(["-v", "--codec", "avc", "--max-fps", &fps]);
                command.args(["--gop-size", &between_whole_pictures]);
                if encoder == Encoder::Software {
                    let options = format!("preset={},crf=20", spec.preset());
                    command.args(["--no-hw", "--ffmpeg-encoder-options", &options]);
                } else {
                    command.args(["--ffmpeg-encoder-options", "rc_mode=CQP,qp=23"]);
                }
                command.arg("-f").arg(into);
            }
            Self::Gpu => {
                command.args(["-w", "region", "-region"]);
                command.arg(format!("{width}x{height}+{x}+{y}"));
                command.args(["-c", "mkv", "-k", "h264", "-cr", "limited"]);
                command.args(["-f", &fps, "-fm", "cfr", "-keyint", "2"]);
                command.args(["-fallback-cpu-encoding", "yes"]);
                if encoder == Encoder::Software {
                    command.args(["-encoder", "cpu"]);
                }
                let sound = match sound {
                    AudioMode::None => None,
                    AudioMode::System => Some("default_output"),
                    AudioMode::Mic => Some("default_input"),
                    AudioMode::Both => Some("default_output|default_input"),
                };
                if let Some(sound) = sound {
                    command.args(["-ac", "aac", "-a", sound]);
                }
                command.arg("-o").arg(into);
            }
        }
        command
    }
}

/// Where what is recorded is among all the screens, in whole points. Both sides are even, as video
/// needs, and none of it is on another screen.
fn region(spec: &RecordSpec) -> (i32, i32, u32, u32) {
    let (screen, part) = (spec.monitor_logical, spec.logical_rect);
    let side = |at: f32, size: f32, most: u32| {
        let at = (at.round().max(0.0) as u32).min(most.saturating_sub(2));
        let size = (size.round().max(0.0) as u32).min(most.saturating_sub(at));
        (at as i32, (size & !1).max(2))
    };
    let (x, width) = side(part.x, part.w, screen.width);
    let (y, height) = side(part.y, part.h, screen.height);
    (screen.x + x, screen.y + y, width, height)
}

fn is_whole_monitor(spec: &RecordSpec) -> bool {
    let (screen, part) = (spec.monitor_logical, spec.logical_rect);
    part.x < 0.5
        && part.y < 0.5
        && part.right() > screen.width as f32 - 0.5
        && part.bottom() > screen.height as f32 - 0.5
}

/// Those that could work with these graphics drivers, best first.
fn possible(drivers: &[String]) -> Vec<Encoder> {
    let is_nvidia = |driver: &String| driver == "nvidia";
    let mut possible = Vec::new();
    // The screen is drawn by the other card in most laptops that have two, and it has the picture.
    if !drivers.iter().all(is_nvidia) {
        possible.push(Encoder::Vaapi);
    }
    if drivers.iter().any(is_nvidia) {
        possible.push(Encoder::Nvenc);
    }
    possible.push(Encoder::Software);
    possible
}

fn graphics_drivers() -> Vec<String> {
    let cards = std::fs::read_dir("/sys/class/drm").into_iter().flatten();
    cards
        .flatten()
        .filter(|card| card.file_name().to_string_lossy().starts_with("renderD"))
        .filter_map(|card| std::fs::read_link(card.path().join("device/driver")).ok())
        .filter_map(|driver| Some(driver.file_name()?.to_string_lossy().into_owned()))
        .collect()
}

#[cfg(test)]
mod tests {
    use veil_core::{LogicalRect, PhysicalRect, RecordEncoder, RecordKind, RectF};

    use super::*;

    /// A part of the second of two screens.
    fn spec(part: RectF) -> RecordSpec {
        RecordSpec {
            monitor_name: "DP-2".into(),
            monitor_logical: LogicalRect {
                x: 2560,
                y: 0,
                width: 2560,
                height: 1440,
            },
            logical_rect: part,
            rect: PhysicalRect::new(0, 0, part.w as u32, part.h as u32),
            kind: RecordKind::Video,
            audio: AudioMode::System,
            encoder: RecordEncoder::Auto,
            fps: 60,
            output_path: "/v/out.mp4".into(),
        }
    }

    fn told(recorder: Recorder, spec: &RecordSpec, encoder: Encoder, sound: AudioMode) -> String {
        let command = recorder.command(spec, encoder, sound, Path::new("/v/.raw.mkv"));
        let args: Vec<_> = command
            .get_args()
            .map(|arg| arg.to_string_lossy())
            .collect();
        args.join(" ")
    }

    #[test]
    fn a_region_stays_on_its_screen_and_has_even_sides() {
        let of = |x, y, w, h| region(&spec(RectF::new(x, y, w, h)));
        assert_eq!(of(101.0, 55.0, 641.0, 481.0), (2661, 55, 640, 480));
        assert_eq!(of(2400.0, 1300.0, 300.0, 200.0), (4960, 1300, 160, 140));
        assert_eq!(of(-3.0, 0.4, 100.6, 0.0), (2560, 0, 100, 2));
        assert_eq!(of(9999.0, 9999.0, 50.0, 50.0), (5118, 1438, 2, 2));
    }

    #[test]
    fn a_region_and_a_whole_screen_are_asked_for_in_their_own_way() {
        let part = spec(RectF::new(100.0, 50.0, 640.0, 480.0));
        let whole = spec(RectF::new(0.0, 0.0, 2560.0, 1440.0));
        let told = |recorder, spec| told(recorder, spec, Encoder::Vaapi, AudioMode::None);
        let wf_recorder = told(Recorder::Wf, &part);
        assert!(
            wf_recorder.contains("-o DP-2 -r 60 -g 2660,50 640x480 "),
            "{wf_recorder}"
        );
        assert!(told(Recorder::Wf, &whole).contains("-o DP-2 -r 60 -c "));
        // This one refuses to be told both.
        assert!(told(Recorder::Wl, &part).starts_with("-g 2660,50 640x480 -v "));
        assert!(told(Recorder::Wl, &whole).starts_with("-o DP-2 -v "));
        let gpu = told(Recorder::Gpu, &part);
        assert!(
            gpu.starts_with("-w region -region 640x480+2660+50 "),
            "{gpu}"
        );
    }

    #[test]
    fn every_encoder_gets_the_colours_and_makes_whole_pictures_often() {
        let spec = spec(RectF::new(0.0, 0.0, 640.0, 480.0));
        for encoder in [Encoder::Vaapi, Encoder::Nvenc, Encoder::Software] {
            let told = told(Recorder::Wf, &spec, encoder, AudioMode::None);
            assert!(told.contains(COLOURS), "{told}");
            assert!(
                told.contains("-p color_range=tv -p colorspace=bt709 "),
                "{told}"
            );
            // None of them is left to turn RGB into its own idea of colours.
            assert!(
                told.contains("-x yuv420p ") || told.contains("scale_vaapi=format=nv12:"),
                "{told}"
            );
            assert!(told.contains("-p g=120 "), "{told}");
            assert!(told.ends_with(" -m matroska -f pipe:0"), "{told}");
        }
    }

    #[test]
    fn only_the_recorder_that_is_good_at_it_takes_the_sound() {
        let spec = spec(RectF::new(0.0, 0.0, 640.0, 480.0));
        let both = "-a default_output|default_input ";
        for recorder in [Recorder::Wf, Recorder::Wl, Recorder::Gpu] {
            let with = told(recorder, &spec, Encoder::Vaapi, AudioMode::Both);
            assert_eq!(with.contains(both), recorder.takes_sound(), "{with}");
            let without = told(recorder, &spec, Encoder::Vaapi, AudioMode::None);
            assert!(!without.contains("default_"), "{without}");
        }
    }

    #[test]
    fn the_encoders_are_those_of_the_graphics_cards_that_are_there() {
        let (vaapi, nvenc, software) = (Encoder::Vaapi, Encoder::Nvenc, Encoder::Software);
        let encoders = |on_card| Recorder::Wf.encoders(on_card, Some(nvenc));
        assert_eq!(encoders(true), [nvenc, software]);
        assert_eq!(encoders(false), [software]);
        let possible = |drivers: &[&str]| {
            possible(
                &drivers
                    .iter()
                    .map(|driver| driver.to_string())
                    .collect::<Vec<_>>(),
            )
        };
        assert_eq!(possible(&["amdgpu"]), [vaapi, software]);
        assert_eq!(possible(&["nvidia"]), [nvenc, software]);
        assert_eq!(possible(&["i915", "nvidia"]), [vaapi, nvenc, software]);
        assert_eq!(possible(&[]), [software]);
    }

    #[test]
    fn what_does_not_work_is_not_tried_again() {
        let encoders = |recorder: Recorder, known| recorder.encoders(true, known);
        let (vaapi, software) = (Encoder::Vaapi, Encoder::Software);
        assert_eq!(encoders(Recorder::Wl, None), [vaapi, software]);
        assert_eq!(encoders(Recorder::Wl, Some(software)), [software]);
        assert_eq!(encoders(Recorder::Wf, Some(software)), [software]);
        // A driver can go away as well.
        assert_eq!(encoders(Recorder::Wf, Some(vaapi)), [vaapi, software]);
    }
}
