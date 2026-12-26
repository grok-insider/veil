//! What recording and trimming both have ffmpeg do: turn clips into others, telling how far it is,
//! and make sure that what came of it can be played.

use std::ffi::{OsStr, OsString};
use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use crate::programs::{Run, RunError, Stop};

/// A long clip takes its time. This only ends what is stuck for good.
pub(crate) const LIMIT: Duration = Duration::from_secs(24 * 60 * 60);

/// How to scale pictures and turn them into RGB without losing any of their colours.
pub(crate) const CAREFUL: &str = "bicubic+accurate_rnd+full_chroma_int";

/// How to encode the sound that `which` stands for, such as `a` or `a:1`. The coder has to be told:
/// the one that ffmpeg 9.1 takes by itself never ends with some sounds.
pub(crate) fn sound(which: &str) -> String {
    format!("-c:{which} aac -aac_coder:{which} twoloop -b:{which} 192k")
}

/// Told how far something is, from 0 to 1.
pub type Progress<'a> = &'a mut dyn FnMut(f32);

/// What came of a run, or has come of it so far.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Made {
    pub frames: u64,
    /// Means nothing when the times of a clip are left as they are.
    pub length: Duration,
}

/// Run ffmpeg with `args`, which tells `on_news` twice a second how far it is.
pub(crate) fn run(
    args: impl IntoIterator<Item = impl AsRef<OsStr>>,
    stop: &Stop,
    mut on_news: impl FnMut(Made),
) -> Result<Made, RunError> {
    let mut made = Made::default();
    Run::new("ffmpeg")
        .args(["-nostdin", "-y", "-v", "error", "-progress", "pipe:1"])
        .args(args)
        .limit(LIMIT)
        .unless(stop)
        .each_line(|line| {
            let Some((name, value)) = line.split_once('=') else {
                return;
            };
            match (name, value.trim().parse::<u64>()) {
                ("frame", Ok(frames)) => made.frames = frames,
                ("out_time_us", Ok(at)) => made.length = Duration::from_micros(at),
                ("progress", _) => on_news(made),
                _ => {}
            }
        })
        .output()?;
    Ok(made)
}

/// How much of `all` has been `done`, from 0 to 1.
pub(crate) fn part(done: f64, all: f64) -> f32 {
    if all > 0.0 {
        (done / all).clamp(0.0, 1.0) as f32
    } else {
        0.0
    }
}

/// Arguments with no blanks in them, written as they would be on a command line.
pub(crate) fn words(line: &str) -> impl Iterator<Item = &OsStr> {
    line.split_whitespace().map(OsStr::new)
}

/// Make the GIF at `output` of what `graph` makes of `count` inputs and calls `[clip]`, which should
/// be this many pictures. `inputs` is what stands for them on ffmpeg's command line.
///
/// The best 256 colours are found in one run and used in another. In a single one, every frame
/// would have to stay in memory until the last one has been seen. Left to itself, ffmpeg turns video
/// into RGB in a hurry, and all of it comes out a little darker.
pub(crate) fn make_gif(
    inputs: &[OsString],
    count: usize,
    graph: &str,
    pictures: f64,
    output: &Path,
    stop: &Stop,
    progress: Progress<'_>,
) -> Result<Made, RunError> {
    let palette = Temporary(palette_of(output));
    let clips = || inputs.iter().map(OsString::as_os_str);
    let graph = format!("sws_flags={CAREFUL};{graph}");
    // The first output is thrown away. It is there to tell how far it is. All of every picture has
    // to count: with only what changes, the colours of what appears and stays are not found.
    let find =
        format!("{graph};[clip]split[look][count];[look]palettegen=stats_mode=full[colours]");
    run(
        clips()
            .chain([OsStr::new("-filter_complex"), OsStr::new(&find)])
            .chain(words("-map [count] -f null - -map [colours]"))
            .chain(words("-frames:v 1 -update 1"))
            .chain([palette.0.as_os_str()]),
        stop,
        |made| progress(part(made.frames as f64, pictures) * 0.4),
    )?;
    let draw = format!("{graph};[clip][{count}:v]paletteuse=dither=bayer:bayer_scale=3[gif]");
    run(
        clips()
            .chain([OsStr::new("-i"), palette.0.as_os_str()])
            .chain([OsStr::new("-filter_complex"), OsStr::new(&draw)])
            .chain(words("-map [gif] -loop 0 -f gif"))
            .chain([output.as_os_str()]),
        stop,
        |made| progress(0.4 + part(made.frames as f64, pictures) * 0.6),
    )
}

/// Where the colours of the GIF at `output` are while it is made, which has a name of its own.
pub(crate) fn palette_of(output: &Path) -> PathBuf {
    output.with_extension("png")
}

/// Make sure that the first picture of the clip at `path` can be shown, and the last ones.
pub(crate) fn check(path: &Path, stop: &Stop) -> Result<(), RunError> {
    for from in ["-i", "-sseof -1 -i"] {
        let shown = run(
            words(from)
                .chain([path.as_os_str()])
                .chain(words("-map 0:v:0 -frames:v 1 -f null -")),
            stop,
            |_| {},
        )?;
        if shown.frames == 0 {
            return Err(RunError::Failed {
                program: "ffmpeg".into(),
                code: None,
                reason: "there is no picture in it".into(),
            });
        }
    }
    Ok(())
}

/// Put the file at `made` in the place of the one at `to`, whose permissions it gets. All of it is
/// on the disk by then, since what it was made of may go away now.
pub(crate) fn put(made: &Path, to: &Path) -> io::Result<()> {
    /// Windows replaces no file while it is read, and a picture of it may still be on its way.
    const LIMIT: Duration = Duration::from_secs(5);
    OpenOptions::new().write(true).open(made)?.sync_all()?;
    if let Ok(there) = fs::metadata(to) {
        let permissions = there.permissions();
        // Where nobody can set them, as on many shared folders, all files have the same.
        if fs::metadata(made)?.permissions() != permissions {
            fs::set_permissions(made, permissions)?;
        }
    }
    let end = Instant::now() + LIMIT;
    loop {
        let done = fs::rename(made, to);
        let is_read = done
            .as_ref()
            .is_err_and(|err| cfg!(windows) && err.kind() == ErrorKind::PermissionDenied);
        if !is_read || Instant::now() > end {
            return done;
        }
        thread::sleep(Duration::from_millis(50));
    }
}

/// A file with this extension beside `path`, which is hidden and does not exist. Its name is short
/// whatever the length of the other.
pub(crate) fn beside(path: &Path, extension: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    loop {
        let (veil, next) = (std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let free = path.with_file_name(format!(".veil-{veil}-{next}.{extension}"));
        // One that was left behind may be all there is of a recording.
        if free.symlink_metadata().is_err() {
            return free;
        }
    }
}

/// A file that goes away with this, unless it was moved elsewhere before.
pub(crate) struct Temporary(pub PathBuf);

impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Clips for the tests here and next door.
#[cfg(test)]
pub(crate) mod samples {
    use super::*;
    use crate::test_tools;

    /// A folder of its own, which goes away with it.
    pub struct Folder(PathBuf);

    impl Folder {
        pub fn new() -> Self {
            let folder = beside(&std::env::temp_dir().join("x"), "test");
            fs::create_dir(&folder).unwrap();
            Self(folder)
        }

        /// A folder for what ffmpeg makes, where there is an ffmpeg.
        pub fn for_clips() -> Option<Self> {
            test_tools::has(&["ffmpeg", "ffprobe"]).then(Self::new)
        }

        pub fn file(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }

        /// What is in it, but for the hidden files.
        pub fn names(&self) -> Vec<String> {
            let files = fs::read_dir(&self.0).unwrap().flatten();
            let mut names: Vec<_> = files
                .map(|file| file.file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        }

        /// What ffmpeg makes with these arguments.
        pub fn made(&self, name: &str, args: &str) -> PathBuf {
            let path = self.file(name);
            let args = words(args).chain([path.as_os_str()]);
            run(args, &Stop::default(), |_| {}).unwrap();
            path
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// What ffprobe tells about the streams of a clip.
    pub fn probed(path: &Path, what: &str) -> String {
        Run::new("ffprobe")
            .args(["-v", "error", "-of", "csv=p=0", "-show_entries", what])
            .arg(path)
            .text()
            .unwrap()
            .trim()
            // Windows ends its lines with more than that.
            .replace('\r', "")
    }
}

#[cfg(test)]
mod tests {
    use super::samples::{Folder, probed};
    use super::*;

    #[test]
    fn it_is_told_how_far_a_run_is() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let path = folder.file("a.mp4");
        let mut steps = Vec::new();
        let clip = "-f lavfi -i testsrc2=s=320x240:r=25:d=2 -c:v libx264 -preset ultrafast";
        let args = words(clip).chain([path.as_os_str()]);
        let made = run(args, &Stop::default(), |made| steps.push(made)).unwrap();
        let (frames, length) = (50, Duration::from_secs(2));
        assert_eq!(made, Made { frames, length });
        assert_eq!(steps.last(), Some(&made));
        assert!(steps.is_sorted_by_key(|made| made.frames), "{steps:?}");
        check(&path, &Stop::default()).unwrap();
        let stop = Stop::default();
        stop.call_off();
        let err = check(&path, &stop).unwrap_err();
        assert!(matches!(err, RunError::CalledOff(_)), "{err}");
    }

    #[test]
    fn a_clip_becomes_a_gif_of_the_same_length() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let clip = folder.made(
            "a.mp4",
            "-f lavfi -i testsrc2=s=160x120:r=25:d=2 -c:v libx264 -preset ultrafast",
        );
        let gif = folder.file("a.gif");
        let input = ["-i".into(), clip.into_os_string()];
        let mut steps = Vec::new();
        let made = make_gif(
            &input,
            1,
            "[0:v:0]fps=10[clip]",
            20.0,
            &gif,
            &Stop::default(),
            &mut |done| steps.push(done),
        );
        assert_eq!(made.unwrap().frames, 20);
        assert!(steps.is_sorted() && steps.last() == Some(&1.0), "{steps:?}");
        assert!(steps.iter().any(|done| *done > 0.0 && *done <= 0.4));
        assert_eq!(
            probed(&gif, "stream=codec_name,width,duration"),
            "gif,160,2.000000"
        );
        check(&gif, &Stop::default()).unwrap();
        assert_eq!(folder.names(), ["a.gif", "a.mp4"]);
    }

    #[test]
    fn a_gif_has_the_colours_of_its_clip() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let clip = folder.made(
            "a.mp4",
            "-f lavfi -i color=c=#914796:s=64x64:r=10:d=1,format=gbrp,\
             scale=out_color_matrix=bt709:out_range=tv,format=yuv420p -c:v libx264 -qp 1 \
             -color_range tv -colorspace bt709 -color_primaries bt709 -color_trc bt709",
        );
        let gif = folder.file("a.gif");
        let input = ["-i".into(), clip.into_os_string()];
        let stop = Stop::default();
        make_gif(
            &input,
            1,
            "[0:v:0]null[clip]",
            10.0,
            &gif,
            &stop,
            &mut |_| {},
        )
        .unwrap();
        let picture = image::open(&gif).unwrap().to_rgb8();
        let [red, green, blue] = picture.get_pixel(32, 32).0;
        let off = |is: u8, should: u8| is.abs_diff(should);
        assert!(
            off(red, 0x91) <= 1 && off(green, 0x47) <= 1 && off(blue, 0x96) <= 1,
            "{red:x} {green:x} {blue:x}"
        );
    }

    #[test]
    fn what_appears_in_a_gif_and_stays_has_its_colours() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let clip = folder.made(
            "a.mkv",
            "-f lavfi -i color=c=#303030:s=64x64:r=10:d=2,format=gbrp,\
             drawbox=x='mod(t*20,50)':y=2:w=8:h=8:c=white:t=fill,\
             drawbox=x=20:y=20:w=20:h=40:c=#d02020:t=fill:enable='gte(t,1)',\
             drawbox=x=40:y=20:w=20:h=40:c=#3060e0:t=fill:enable='gte(t,1)' -c:v ffv1",
        );
        let gif = folder.file("a.gif");
        let input = ["-i".into(), clip.into_os_string()];
        let graph = "[0:v:0]null[clip]";
        make_gif(&input, 1, graph, 20.0, &gif, &Stop::default(), &mut |_| {}).unwrap();
        let last = folder.made(
            "last.png",
            &format!("-sseof -0.1 -i {} -frames:v 1", gif.display()),
        );
        let picture = image::open(last).unwrap().to_rgb8();
        for (x, y, colour) in [
            (10, 50, [0x30, 0x30, 0x30]),
            (30, 40, [0xd0, 0x20, 0x20]),
            (50, 40, [0x30, 0x60, 0xe0]),
        ] {
            assert_eq!(picture.get_pixel(x, y).0, colour, "at {x} {y}");
        }
    }

    #[test]
    fn what_cannot_be_played_is_noticed() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let clip = folder.made(
            "a.mp4",
            "-f lavfi -i testsrc2=s=160x120:r=25:d=2 -c:v libx264 -preset ultrafast",
        );
        let whole = fs::read(&clip).unwrap();
        let half = folder.file("half.mp4");
        fs::write(&half, &whole[..whole.len() / 2]).unwrap();
        let check = |path: &Path| check(path, &Stop::default());
        let err = check(&half).unwrap_err().to_string();
        assert_eq!(err, "ffmpeg: moov atom not found");
        let sound = folder.made("a.m4a", "-f lavfi -i sine=d=1 -c:a aac");
        assert!(check(&sound).is_err());
        assert!(check(&folder.file("none.mp4")).is_err());
    }

    #[test]
    fn a_file_beside_another_is_new_and_hidden() {
        let folder = Folder::new();
        let long = folder.file(&"x".repeat(250));
        let (one, other) = (beside(&long, "mkv"), beside(&long, "mkv"));
        assert_ne!(one, other);
        assert_eq!(one.parent(), long.parent());
        let name = one.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.starts_with(".veil-") && name.ends_with(".mkv"));
        fs::write(&one, "").unwrap();
        drop(Temporary(one));
        assert!(folder.names().is_empty());
    }

    #[test]
    #[cfg(windows)]
    fn a_file_is_replaced_once_nobody_reads_it() {
        use std::os::windows::fs::OpenOptionsExt;

        let folder = Folder::new();
        let (made, clip) = (folder.file("made"), folder.file("clip"));
        fs::write(&made, "new").unwrap();
        fs::write(&clip, "old").unwrap();
        // Others may read it and write to it, but not take it away. That is how ffmpeg opens it.
        let reader = OpenOptions::new().read(true).share_mode(3).open(&clip);
        assert!(reader.is_ok() && fs::rename(&made, &clip).is_err());
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(300));
            drop(reader);
        });
        put(&made, &clip).unwrap();
        assert_eq!(fs::read(&clip).unwrap(), b"new");
        assert_eq!(folder.names(), ["clip"]);
    }
}
