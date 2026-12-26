//! Making a new file of what is kept of a clip.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::Path;

use veil_core::RecordKind;
use veil_core::trim::{Container, Plan, TrimQualityMode, TrimSession};

use super::TrimError;
use super::cut::{ITS_OWN_TIMES, Kept, aim_at};
use crate::ffmpeg::{self, CAREFUL, Made, Progress, Temporary, beside, make_gif, part, put, words};
use crate::programs::{RunError, Stop};

/// Make what is kept of the clip into the file at `to`, the way `plan` has it. There has to be a
/// file already: an empty one that keeps its name, or the clip itself. It is replaced, and keeps
/// its permissions, only once the new one has been seen to play. `progress` gets to 1 right before
/// that, when it is time to stop reading the clip.
pub fn export(
    session: &TrimSession,
    plan: Plan,
    to: &Path,
    stop: &Stop,
    progress: Progress<'_>,
) -> Result<(), TrimError> {
    // A link goes on leading to it.
    let to = fs::canonicalize(to)?;
    let made = Temporary(beside(&to, "tmp"));
    let job = Job {
        session,
        plan,
        length: session.pieces().iter().map(|piece| piece.length).sum(),
        to: &made.0,
        stop,
    };
    let done = match (session.output, plan.quality) {
        (RecordKind::Gif, _) => job.gif(progress),
        (RecordKind::Video, TrimQualityMode::FastCopy) => job.copy(progress),
        (RecordKind::Video, TrimQualityMode::Accurate) => job.encode(progress),
    }?;
    if done.frames == 0 {
        return Err(TrimError::NoPicture);
    }
    ffmpeg::check(&made.0, stop)?;
    progress(1.0);
    put(&made.0, &to)?;
    Ok(())
}

struct Job<'a> {
    session: &'a TrimSession,
    plan: Plan,
    /// How long it is going to be, in seconds.
    length: f64,
    to: &'a Path,
    stop: &'a Stop,
}

impl Job<'_> {
    fn run(&self, args: Vec<OsString>, progress: Progress<'_>) -> Result<Made, RunError> {
        let pictures = self.length * self.session.media.fps;
        ffmpeg::run(args, self.stop, |made| {
            progress(part(made.frames as f64, pictures));
        })
    }

    /// The kind of file it is going to be, as ffmpeg calls it.
    fn format(&self) -> &'static str {
        match self.session.media.container {
            Container::Mov if self.plan.replaces => "mov",
            Container::WebM if self.plan.replaces => "webm",
            Container::Matroska if self.plan.replaces => "matroska",
            _ => "mp4",
        }
    }

    fn sound_tracks(&self) -> usize {
        if self.session.mute_audio {
            0
        } else {
            self.session.media.audio.len()
        }
    }

    /// Everything as it is, from a whole picture on.
    fn copy(&self, progress: Progress<'_>) -> Result<Made, RunError> {
        let session = self.session;
        let media = &session.media;
        let whole = session
            .pictures()
            .and_then(|pictures| pictures.whole_by(self.plan.starts_ms))
            .unwrap_or(0.0);
        let from = media.begins + whole;
        let mut args = vec![OsString::from(ITS_OWN_TIMES)];
        if whole > 0.0 {
            let aim = format!("{:.6}", aim_at(media, whole));
            args.extend(["-noaccurate_seek", "-ss", &aim].map(OsString::from));
        }
        args.extend(["-i".into(), media.path.clone().into()]);
        let pieces = session.pieces();
        let end = pieces.last().map_or(0.0, |last| last.start + last.length);
        let mut options = format!(
            "-to {:.6} -output_ts_offset {:.6} -c copy",
            media.begins + end,
            -from
        );
        if self.format() == "mp4" && !self.plan.replaces {
            options += " -map 0:V:0";
            for (track, codec) in media.audio.iter().take(self.sound_tracks()).enumerate() {
                options += &format!(" -map 0:a:{track}");
                // Not everything that an MP4 can hold is heard by everyone.
                if !["aac", "mp3", "ac3", "eac3", "opus", "flac", "alac"].contains(&codec.as_str())
                {
                    options += &format!(" {}", ffmpeg::sound(&format!("a:{track}")));
                }
            }
        } else if ["matroska", "webm"].contains(&self.format()) {
            options += " -map 0";
        } else {
            options += " -map 0:V:0 -map 0:a? -map 0:s?";
        }
        if self.sound_tracks() == 0 {
            options += " -an";
        } else {
            // What is heard before the first picture is stored after it.
            options += &format!(" -bsf:a noise=drop='lt(pts*tb\\,{from:.6})'");
        }
        if ["mp4", "mov"].contains(&self.format()) {
            options += " -movflags +faststart";
            if media.codec == "hevc" {
                // Apple's programs know it by this name only.
                options += " -tag:v hvc1";
            }
        }
        options += &format!(" -f {}", self.format());
        args.extend(words(&options).map(OsStr::to_os_string));
        args.push(self.to.into());
        self.run(args, progress)
    }

    fn encode(&self, progress: Progress<'_>) -> Result<Made, RunError> {
        let media = &self.session.media;
        let tracks = self.sound_tracks();
        let Kept { inputs, graph, .. } = Kept::of(self.session, media.fps, tracks);
        // Video needs both sides to be even.
        let mut graph =
            format!("sws_flags={CAREFUL};{graph};[kept]crop=trunc(iw/2)*2:trunc(ih/2)*2:0:0");
        if media.is_rgb {
            // What can be seen through is dark in the trimmer, and would be white here.
            graph += ",format=gbrap,premultiply=inplace=1";
            graph += ",scale=out_color_matrix=bt709:out_range=tv";
            graph += ",setparams=color_primaries=bt709:color_trc=bt709";
        }
        graph += ",format=yuv420p[picture]";
        // More threads would take gigabytes for a big clip.
        let mut options =
            "-map [picture] -c:v libx264 -preset veryfast -crf 18 -threads:v 8".to_string();
        // Only at a whole picture can it be cut again without encoding it.
        options += &format!(" -g {}", (media.fps * 2.0).ceil());
        for track in 0..tracks {
            options += &format!(" -map [sound{track}]");
        }
        options += &format!(
            " {} -movflags +faststart -f {}",
            ffmpeg::sound("a"),
            self.format()
        );
        let mut args = vec![ITS_OWN_TIMES.into()];
        args.extend(inputs);
        args.extend(["-filter_complex".into(), graph.into()]);
        args.extend(words(&options).map(OsStr::to_os_string));
        args.push(self.to.into());
        self.run(args, progress)
    }

    fn gif(&self, progress: Progress<'_>) -> Result<Made, RunError> {
        let session = self.session;
        let (width, height) = (session.media.width, session.media.height);
        let wide = session.gif_width();
        let high = (f64::from(height) * f64::from(wide) / f64::from(width))
            .round()
            .max(1.0);
        let kept = Kept::of(session, session.gif_rate(), 0);
        let graph = format!(
            "{};[kept]scale={wide}:{high}:flags=lanczos+accurate_rnd+full_chroma_int,setsar=1[clip]",
            kept.graph
        );
        let mut inputs = vec![ITS_OWN_TIMES.into()];
        inputs.extend(kept.inputs);
        make_gif(
            &inputs,
            kept.count,
            &graph,
            self.length * session.gif_rate(),
            self.to,
            self.stop,
            progress,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::super::samples::{
        CLICKS, ENCODED, GRAY, PICTURES, are_near, clicks, lengths, numbers, opened,
    };
    use super::super::{index, picture_at, probe};
    use super::*;
    use crate::ffmpeg::samples::{Folder, probed};
    use crate::programs::Run;

    const COPY: Option<TrimQualityMode> = Some(TrimQualityMode::FastCopy);
    const ACCURATE: Option<TrimQualityMode> = Some(TrimQualityMode::Accurate);

    /// What comes out of `session`, next to its clip.
    fn exported(session: &TrimSession) -> Result<std::path::PathBuf, TrimError> {
        let to = session.default_output_path();
        fs::File::create(&to)?;
        let mut steps = Vec::new();
        let plan = session.plan(false).unwrap();
        let mut progress = |done| steps.push(done);
        export(session, plan, &to, &Stop::default(), &mut progress)?;
        assert!(steps.is_sorted(), "{steps:?}");
        assert_eq!(steps.pop(), Some(1.0));
        assert!(steps.last().is_some_and(|done| *done > 0.95), "{steps:?}");
        Ok(to)
    }

    fn replaced(session: &TrimSession) -> Result<(), TrimError> {
        let plan = session.plan(true).unwrap();
        let to = session.media.path.clone();
        export(session, plan, &to, &Stop::default(), &mut |_| {})
    }

    /// Two pieces of the clip, with the second one beginning where nothing moves in a still one.
    fn in_two_pieces(path: &Path) -> TrimSession {
        let mut session = opened(path);
        session.set_in(1_200);
        session.set_out(5_600);
        session.add_cut(2_200, 3_400).unwrap();
        session
    }

    #[test]
    fn exactly_what_is_kept_comes_out_and_its_sound_with_it() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        folder.clip("a.mp4");
        folder.clip("a.mkv");
        folder.still_clip("still.mp4");
        folder.still_clip("still.mkv");
        for name in ["a.mp4", "a.mkv", "still.mp4", "still.mkv"] {
            let mut session = in_two_pieces(&folder.file(name));
            let made = exported(&session).unwrap();
            let kept: Vec<u32> = if name.starts_with('a') {
                (30..55).chain(85..140).collect()
            } else {
                let moves = (30..50).chain([50; 5]);
                moves.chain([50; 40]).chain(125..140).collect()
            };
            assert_eq!(numbers(&made), kept, "{name}");
            // The second at 2, and those at 4 and 5 after a second that begins at 3.4.
            let heard = clicks(&made, 0);
            assert!(are_near(&heard, &[0.8, 1.6, 2.6]), "{name}: {heard:?}");
            let long = lengths(&made);
            assert!(are_near(&long, &[3.2, 3.2]), "{name}: {long:?}");
            assert_eq!(
                probed(&made, "stream=codec_name,pix_fmt"),
                "h264,yuv420p\naac",
                "{name}"
            );

            session.output = RecordKind::Gif;
            let made = exported(&session).unwrap();
            assert_eq!(probed(&made, "stream=duration"), "3.200000", "{name}");
            assert_eq!(probed(&made, "packet=pts").lines().count(), 48, "{name}");
        }
    }

    #[test]
    fn sound_that_begins_late_stays_in_step() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let late = format!("{PICTURES} -itsoffset 1.5 {CLICKS} {ENCODED}");
        for name in ["late.mp4", "late.mkv"] {
            // The first click is at 1.5 seconds, and the last at 8.5.
            let mut session = opened(&folder.made(name, &late));
            session.quality = ACCURATE;
            session.set_in(1_000);
            session.set_out(4_000);
            let made = exported(&session).unwrap();
            assert_eq!(numbers(&made), (25..100).collect::<Vec<_>>());
            let heard = clicks(&made, 0);
            assert!(are_near(&heard, &[0.5, 1.5, 2.5]), "{name}: {heard:?}");
            // A piece without any sound does not bring that of the next one forward.
            session.set_in(200);
            session.add_cut(1_000, 2_000).unwrap();
            let made = exported(&session).unwrap();
            let heard = clicks(&made, 0);
            assert!(are_near(&heard, &[1.3, 2.3]), "{name}: {heard:?}");
        }
    }

    #[test]
    fn a_copy_begins_at_a_whole_picture() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        // Whole ones are 1.9666 seconds apart, which no file and no option has exactly.
        let clip = format!(
            "{} {CLICKS} {ENCODED} -g 59",
            PICTURES.replace("r=25:", "r=30:")
        );
        for name in ["a.mp4", "a.mkv", "a.ts"] {
            let mut session = opened(&folder.made(name, &clip));
            assert!(session.media.is_reordered);
            session.quality = COPY;
            for (from, first, clicked) in [
                (1_990, 59, [0.033, 1.033, 2.033]),
                (4_600, 118, [0.067, 1.067, 2.067]),
            ] {
                session.reset();
                session.set_in(from);
                session.set_out(from + 2_500);
                assert_eq!(
                    session.plan(false).unwrap().quality,
                    TrimQualityMode::FastCopy
                );
                let made = exported(&session).unwrap();
                let numbers = numbers(&made);
                assert_eq!(numbers[0], first, "{name}");
                let last = (from as f64 + 2_500.0) * 0.03;
                assert!(
                    (f64::from(*numbers.last().unwrap()) - last).abs() < 4.0,
                    "{name}: {numbers:?}"
                );
                let heard = clicks(&made, 0);
                assert!(are_near(&heard[..3], &clicked), "{name}: {heard:?}");
            }
        }
        // Without being asked for, only when it begins where it should.
        let mut session = opened(&folder.file("a.mp4"));
        session.set_in(1_000);
        session.set_out(4_000);
        let made = exported(&session).unwrap();
        assert_eq!(numbers(&made), (30..120).collect::<Vec<_>>());
    }

    #[test]
    fn other_kinds_of_files_become_an_mp4_that_plays() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let small = "-f lavfi -i testsrc2=s=64x48:r=25:d=2 -f lavfi -i sine=d=2";
        let kinds = [
            (
                "vp8.webm",
                "-c:v libvpx -deadline realtime -c:a libvorbis",
                "h264,64,48\naac",
            ),
            (
                "prores.mov",
                "-c:v prores_ks -c:a pcm_s16le",
                "h264,64,48\naac",
            ),
            (
                "odd.mkv",
                "-vf crop=63:47:0:0:exact=1 -c:v ffv1 -c:a flac",
                "h264,62,46\naac",
            ),
            // What an MP4 can hold is not encoded again, but for sound that few can hear.
            (
                "pcm.mov",
                "-c:v libx264 -preset ultrafast -c:a pcm_s16le",
                "h264,64,48\naac",
            ),
            (
                "small.ts",
                "-c:v libx264 -preset ultrafast -c:a mp2",
                "h264,64,48\naac",
            ),
        ];
        for (name, args, expected) in kinds {
            let mut session = opened(&folder.made(name, &format!("{small} {args}")));
            let made = exported(&session).unwrap();
            assert_eq!(
                probed(&made, "stream=codec_name,width,height"),
                expected,
                "{name}"
            );
            assert!(
                probed(&made, "format=format_name").contains("mov,mp4"),
                "{name}"
            );
            session.mute_audio = true;
            let made = exported(&session).unwrap();
            assert!(
                !probed(&made, "stream=codec_type").contains("audio"),
                "{name}"
            );
        }
    }

    #[test]
    fn a_turned_clip_is_exported_upright() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let clip = folder.clip("a.mp4");
        let turned = folder.file("turned.mp4");
        let run = Run::new("ffmpeg").args(words("-v error -display_rotation 90 -i"));
        let run = run.arg(clip).args(["-c", "copy"]).arg(&turned);
        run.output().unwrap();
        let mut session = opened(&turned);
        for (quality, output) in [
            (COPY, RecordKind::Video),
            (ACCURATE, RecordKind::Video),
            (None, RecordKind::Gif),
        ] {
            (session.quality, session.output) = (quality, output);
            let made = probe(&exported(&session).unwrap(), &Stop::default()).unwrap();
            assert_eq!(
                (made.width, made.height),
                (48, 64),
                "{quality:?} {output:?}"
            );
        }
    }

    #[test]
    fn a_gif_keeps_its_pictures_and_its_speed() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        for (rate, name) in [
            (10_u32, "slow.gif"),
            (50, "quick.gif"),
            (100, "quickest.gif"),
        ] {
            let pictures = PICTURES.replace("r=25:", &format!("r={rate}:"));
            let args = format!("{pictures} {GRAY} -frames:v 20");
            let mut session = opened(&folder.made(name, &args));
            assert_eq!(session.media.fps, f64::from(rate));
            let made = exported(&session).unwrap();
            let all: Vec<_> = (0..20).collect();
            assert_eq!(numbers(&made), all, "{name}");
            let long = |path: &Path| probed(path, "stream=duration");
            assert_eq!(long(&made), long(&session.media.path), "{name}");

            session.set_in(10_000 / u64::from(rate));
            let made = exported(&session).unwrap();
            assert_eq!(numbers(&made), all[10..], "{name}");
            // As a video it is no different.
            session.output = RecordKind::Video;
            let made = exported(&session).unwrap();
            assert_eq!(numbers(&made), all[10..], "{name}");
        }
    }

    #[test]
    fn a_gif_has_its_colours_as_a_video_too() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let half = "-f lavfi -i color=black:s=64x48:r=10:d=1,format=rgba,\
                    geq=r=0x91:g=0x47:b=0x96:a='if(lt(X,32),255,0)' -filter_complex \
                    [0:v]split[a][b];[a]palettegen[p];[b][p]paletteuse";
        let mut session = opened(&folder.made("a.gif", half));
        session.output = RecordKind::Video;
        let made = exported(&session).unwrap();
        let told = probed(
            &made,
            "stream=pix_fmt,color_range,color_space,color_transfer",
        );
        assert_eq!(told, "yuv420p,tv,bt709,bt709");
        let look = picture_at(&opened(&made), 500, (64, 48), &Stop::default()).unwrap();
        for (x, [red, green, blue]) in [(10, [0x91, 0x47, 0x96]), (54, [0; 3])] {
            let is = look.sample(x, 24);
            let off = is.r.abs_diff(red) + is.g.abs_diff(green) + is.b.abs_diff(blue);
            assert!(off <= 4, "{is:?} at {x}");
        }
    }

    #[test]
    fn a_clip_is_replaced_by_one_of_its_kind() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let words = folder.file("words.srt");
        fs::write(&words, "1\n00:00:01,000 --> 00:00:07,000\nOne\n").unwrap();
        let words = words.display();
        let mkv = folder.made(
            "a.mkv",
            &format!(
                "{PICTURES} {CLICKS} {CLICKS} -i {words} -map 0 -map 1 -map 2 -map 3 {ENCODED}"
            ),
        );
        let mut session = opened(&mkv);
        session.set_in(2_000);
        replaced(&session).unwrap();
        assert_eq!(
            probed(&mkv, "format=format_name,nb_streams"),
            "4,\"matroska,webm\""
        );
        assert_eq!(numbers(&mkv), (50..200).collect::<Vec<_>>());
        let starts = probed(&mkv, "stream=start_time");
        for start in starts.lines().take(3) {
            assert!(start.parse::<f64>().unwrap() < 0.05, "{starts}");
        }
        for track in [0, 1] {
            let heard = clicks(&mkv, track);
            assert!(
                are_near(&heard, &[0.0, 1.0, 2.0, 3.0, 4.0, 5.0]),
                "{heard:?}"
            );
        }

        // An MP4 may be encoded again, and one with everything it had is asked for.
        let mp4 = folder.clip("a.mp4");
        let mut session = opened(&mp4);
        session.set_in(1_000);
        replaced(&session).unwrap();
        assert_eq!(numbers(&mp4), (25..200).collect::<Vec<_>>());
        let gif = folder.made("a.gif", &format!("{PICTURES} {GRAY}"));
        let mut session = opened(&gif);
        session.set_out(4_000);
        replaced(&session).unwrap();
        assert_eq!(numbers(&gif), (0..100).collect::<Vec<_>>());
    }

    #[test]
    #[cfg(unix)]
    fn a_replaced_clip_keeps_its_permissions_and_its_links() {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let clip = folder.clip("a.mp4");
        fs::set_permissions(&clip, fs::Permissions::from_mode(0o440)).unwrap();
        let link = folder.file("link.mp4");
        symlink("a.mp4", &link).unwrap();
        let mut session = opened(&link);
        session.set_in(1_000);
        replaced(&session).unwrap();
        assert!(link.is_symlink());
        assert!(!clip.is_symlink());
        assert_eq!(
            fs::metadata(&clip).unwrap().permissions().mode() & 0o777,
            0o440
        );
        assert_eq!(numbers(&clip).len(), 175);
        assert_eq!(folder.names(), ["a.mp4", "link.mp4"]);
    }

    #[test]
    fn what_goes_wrong_leaves_everything_as_it_was() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let clip = folder.clip("a.mp4");
        let before = fs::read(&clip).unwrap();
        let mut session = opened(&clip);
        session.set_in(1_000);
        let plan = session.plan(true).unwrap();
        // Called off as soon as something has been made.
        let stop = Stop::default();
        let err = export(&session, plan, &clip, &stop, &mut |_| stop.call_off()).unwrap_err();
        assert!(
            matches!(err, TrimError::Program(RunError::CalledOff(_))),
            "{err}"
        );
        assert!(fs::read(&clip).unwrap() == before);
        assert_eq!(folder.names(), ["a.mp4"]);

        // Only sound is left of it by now.
        folder.made("a.mp4", &format!("{CLICKS} -c:a aac"));
        let without = fs::read(&clip).unwrap();
        assert!(replaced(&session).is_err());
        session.output = RecordKind::Gif;
        assert!(exported(&session).is_err());
        assert!(fs::read(&clip).unwrap() == without);
        assert_eq!(folder.names(), ["a-trimmed.gif", "a.mp4"]);
    }

    #[test]
    fn any_name_will_do() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let clip = folder.clip("a.mp4");
        let long = format!("{}.mp4", "x".repeat(250));
        let odd = if cfg!(windows) {
            "50%d it's [here], ok.mp4"
        } else {
            "50%d: it's [here], ok?.mp4"
        };
        let names = [OsString::from(long), odd.into()];
        #[cfg(target_os = "linux")]
        let names = names
            .into_iter()
            .chain([std::os::unix::ffi::OsStringExt::from_vec(
                b"caf\xe9.mp4".to_vec(),
            )]);
        for name in names {
            let folder = folder.file("%03d");
            let _ = fs::create_dir(&folder);
            let path = folder.join(&name);
            fs::copy(&clip, &path).unwrap();
            let mut session = opened(&path);
            session.set_in(1_000);
            session.set_out(2_000);
            let of_a_second: Vec<_> = (25..50).collect();
            assert_eq!(
                numbers(&exported(&session).unwrap()),
                of_a_second,
                "{name:?}"
            );
            session.output = RecordKind::Gif;
            exported(&session).unwrap();
            session.output = RecordKind::Video;
            replaced(&session).unwrap();
            assert_eq!(numbers(&path), of_a_second, "{name:?}");
            for file in fs::read_dir(&folder).unwrap() {
                let file = file.unwrap().file_name();
                assert!(!file.as_encoded_bytes().starts_with(b".veil"), "{file:?}");
            }
        }
    }

    #[test]
    fn a_piece_far_into_a_clip_is_there_at_once() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        // Ten minutes, with as few whole pictures as there can be.
        let args =
            "-f lavfi -i testsrc2=s=320x240:r=30:d=600 -c:v libx264 -preset ultrafast -g 300";
        let mut session = opened(&folder.made("long.mp4", args));
        session.set_in(590_000);
        session.set_out(599_000);
        session.add_cut(591_000, 598_000).unwrap();
        let plan = session.plan(false).unwrap();
        let mut frames = 0;
        let kept = Kept::of(&session, 30.0, 0);
        for from in kept.inputs.windows(2).filter(|two| two[0] == "-ss") {
            let from: f64 = from[1].to_str().unwrap().parse().unwrap();
            assert!(from >= 590.0, "it would read from {from}");
            frames += 1;
        }
        assert_eq!((frames, plan.quality), (2, TrimQualityMode::Accurate));
        let made = exported(&session).unwrap();
        let pictures = index(&probe(&made, &Stop::default()).unwrap(), &Stop::default());
        assert_eq!(pictures.unwrap().duration_ms(), 2_000);
    }
}
