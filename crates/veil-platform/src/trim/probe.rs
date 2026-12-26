//! What is in a clip.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use serde::Deserialize;
use veil_core::RecordKind;
use veil_core::trim::{Container, MediaInfo, Picture, Pictures};

use super::TrimError;
use crate::programs::{Run, RunError, Stop, split_lines};

/// What ffprobe is asked, and what it answers.
const WANTED: &str = "stream=codec_type,codec_name,width,height,pix_fmt,sample_aspect_ratio,\
                      r_frame_rate,avg_frame_rate,duration,has_b_frames\
                      :stream_disposition=attached_pic:stream_tags=DURATION\
                      :stream_side_data=rotation\
                      :format=format_name,start_time,duration:format_tags=major_brand";

#[derive(Deserialize)]
struct Told {
    #[serde(default)]
    streams: Vec<Stream>,
    format: Format,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Format {
    format_name: String,
    start_time: String,
    duration: String,
    tags: HashMap<String, String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Stream {
    codec_type: String,
    codec_name: String,
    width: u32,
    height: u32,
    pix_fmt: String,
    /// How wide its pixels are for their height.
    sample_aspect_ratio: String,
    r_frame_rate: String,
    avg_frame_rate: String,
    duration: String,
    /// How many pictures are stored later than they would have to be to be shown in order.
    has_b_frames: u32,
    disposition: Disposition,
    tags: HashMap<String, String>,
    side_data_list: Vec<SideData>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Disposition {
    attached_pic: u8,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct SideData {
    /// In degrees.
    rotation: f64,
}

/// What is in the clip at `path`. One that does not tell how long it is has to be read for that,
/// which takes a moment when it is long.
pub fn probe(path: &Path, stop: &Stop) -> Result<MediaInfo, TrimError> {
    // A name that begins with a dash is an option for ffmpeg, and one with a colon an address.
    let path = std::path::absolute(path)?;
    let told = Run::new("ffprobe")
        .args(["-v", "error", "-of", "json", "-show_entries", WANTED])
        .arg(&path)
        .unless(stop)
        .output()?;
    let Told { streams, format } =
        serde_json::from_slice(&told).map_err(|err| RunError::Failed {
            program: "ffprobe".into(),
            code: None,
            reason: err.to_string(),
        })?;
    let picture = streams
        .iter()
        // The cover of a song is not a clip.
        .find(|stream| stream.codec_type == "video" && stream.disposition.attached_pic == 0)
        .ok_or(TrimError::NoPicture)?;
    let (width, height) = picture.size().ok_or(TrimError::NoPicture)?;
    let container = container(&path, &format);
    let kind = if container == Container::Gif {
        RecordKind::Gif
    } else {
        RecordKind::Video
    };
    let of_kind = |kind: &'static str| {
        let of_kind = move |stream: &&Stream| stream.codec_type == kind;
        streams.iter().filter(of_kind)
    };
    let mut media = MediaInfo {
        kind,
        container,
        codec: picture.codec_name.clone(),
        begins: micros(&format.start_time).unwrap_or(0) as f64 / 1e6,
        duration_ms: 0,
        width,
        height,
        fps: picture.fps(),
        is_reordered: streams.iter().any(|stream| stream.has_b_frames > 0),
        is_rgb: ["gbr", "rgb", "bgr", "argb", "abgr", "0rgb", "0bgr", "pal8"]
            .iter()
            .any(|start| picture.pix_fmt.starts_with(start)),
        audio: of_kind("audio")
            .map(|stream| stream.codec_name.clone())
            .collect(),
        has_subtitles: of_kind("subtitle").next().is_some(),
        path,
    };
    let in_tags = || picture.tags.get("DURATION").and_then(|time| clock(time));
    let duration = seconds(&picture.duration)
        .or_else(in_tags)
        .or_else(|| seconds(&format.duration));
    media.duration_ms = match duration {
        Some(duration) => duration.as_millis() as u64,
        None => index(&media, stop)?.duration_ms(),
    };
    Ok(media)
}

/// Find every picture of a clip, for which all of it is read, but nothing decoded.
pub fn index(media: &MediaInfo, stop: &Stop) -> Result<Pictures, TrimError> {
    /// A clip of many hours on a slow disk.
    const LIMIT: Duration = Duration::from_secs(10 * 60);
    const ENTRIES: &str = "packet=pts_time,dts_time,duration_time,flags";
    let (mut pictures, mut line) = (Vec::new(), Vec::new());
    let begins = (media.begins * 1e6).round() as i64;
    // Where a picture is that does not tell: after all the others.
    let mut next = begins;
    let mut hear = |line: &str| {
        let fields: Vec<_> = line.split(',').collect();
        let [shown, decoded, lasts, flags, ..] = fields[..] else {
            return;
        };
        let at = micros(shown).or_else(|| micros(decoded)).unwrap_or(next);
        let lasts = micros(lasts).unwrap_or(0).max(0);
        next = at.saturating_add(lasts);
        // Some are only there for others to be made out of them.
        if !flags.contains('D') {
            pictures.push(Picture {
                at: at.saturating_sub(begins).max(0) as u64,
                lasts: lasts as u64,
                is_whole: flags.contains('K'),
            });
        }
    };
    Run::new("ffprobe")
        .args(["-v", "error", "-select_streams", "V:0", "-of", "csv=p=0"])
        .args(["-show_entries", ENTRIES])
        .arg(&media.path)
        .limit(LIMIT)
        .unless(stop)
        .each_piece(|piece| split_lines(&mut line, piece, &mut hear))
        .output()?;
    Pictures::new(pictures).ok_or(TrimError::NoPicture)
}

impl Stream {
    /// As it is shown. ffmpeg gives none to pictures that are too big for it.
    fn size(&self) -> Option<(u32, u32)> {
        if self.width == 0 || self.height == 0 {
            return None;
        }
        let wide = ratio(&self.sample_aspect_ratio, ':').unwrap_or(1.0);
        let shown = ((f64::from(self.width) * wide).round() as u32).max(1);
        let turned = self.side_data_list.iter().map(|data| data.rotation);
        let is_on_its_side = turned.sum::<f64>().rem_euclid(180.0).round() == 90.0;
        Some(if is_on_its_side {
            (self.height, shown)
        } else {
            (shown, self.height)
        })
    }

    /// Pictures in a second, as far as the header knows.
    fn fps(&self) -> f64 {
        let sane = |fps: &f64| (0.1..=1000.0).contains(fps);
        let average = ratio(&self.avg_frame_rate, '/').filter(sane);
        // The rate that all of its times fit in, which is not always that of its pictures.
        let base = ratio(&self.r_frame_rate, '/').filter(sane);
        match (base, average) {
            (Some(base), Some(average)) if (base / average - 1.0).abs() < 0.01 => base,
            (base, average) => average.or(base).unwrap_or(30.0),
        }
    }
}

fn container(path: &Path, format: &Format) -> Container {
    let brand = format.tags.get("major_brand").map_or("", String::as_str);
    let is_webm = || {
        let extension = path.extension().unwrap_or_default();
        extension.eq_ignore_ascii_case("webm")
    };
    match format.format_name.split(',').next().unwrap_or_default() {
        "gif" => Container::Gif,
        "mov" if brand.trim() == "qt" => Container::Mov,
        "mov" => Container::Mp4,
        "matroska" if is_webm() => Container::WebM,
        "matroska" => Container::Matroska,
        _ => Container::Other,
    }
}

/// `60000/1001` or `4:3`.
fn ratio(text: &str, between: char) -> Option<f64> {
    let (one, other) = text.split_once(between)?;
    let ratio = one.parse::<f64>().ok()? / other.parse::<f64>().ok()?;
    (ratio.is_finite() && ratio > 0.0).then_some(ratio)
}

/// A number of seconds that a clip could go on for.
fn seconds(text: &str) -> Option<Duration> {
    const A_YEAR: Duration = Duration::from_secs(365 * 24 * 60 * 60);
    let duration = Duration::try_from_secs_f64(text.parse().ok()?).ok()?;
    (!duration.is_zero() && duration < A_YEAR).then_some(duration)
}

/// `00:01:02.500000000`
fn clock(text: &str) -> Option<Duration> {
    let mut parts = text.split(':').map(str::parse::<f64>);
    let (hours, minutes, rest) = (parts.next()?, parts.next()?, parts.next()?);
    let all = hours.ok()? * 3600.0 + minutes.ok()? * 60.0 + rest.ok()?;
    seconds(&all.to_string())
}

fn micros(seconds: &str) -> Option<i64> {
    let seconds: f64 = seconds.parse().ok()?;
    seconds
        .is_finite()
        .then_some((seconds * 1e6).round() as i64)
}

#[cfg(test)]
mod tests {
    use super::super::samples::{CLICKS, ENCODED, PICTURES, opened};
    use super::*;
    use crate::ffmpeg::samples::Folder;
    use crate::ffmpeg::words;

    /// What `probe` finds in what ffmpeg makes with these arguments.
    fn found(folder: &Folder, name: &str, args: &str) -> Result<MediaInfo, TrimError> {
        probe(&folder.made(name, args), &Stop::default())
    }

    #[test]
    fn every_kind_of_clip_is_known_for_what_it_is() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let h264 = format!("{PICTURES} {CLICKS} {ENCODED}");
        let small = "-f lavfi -i testsrc2=s=64x48:r=25:d=2";
        let cases = [
            ("a.mp4", h264.clone(), Container::Mp4, "h264", 8_000),
            ("a.mov", h264.clone(), Container::Mov, "h264", 8_000),
            ("a.mkv", h264.clone(), Container::Matroska, "h264", 8_000),
            ("a.ts", h264, Container::Other, "h264", 8_000),
            (
                "a.webm",
                format!("{small} -c:v libvpx -deadline realtime"),
                Container::WebM,
                "vp8",
                2_000,
            ),
            (
                "p.mov",
                format!("{small} -c:v prores_ks"),
                Container::Mov,
                "prores",
                2_000,
            ),
            ("a.gif", small.into(), Container::Gif, "gif", 2_000),
        ];
        for (name, args, container, codec, length) in cases {
            let media = found(&folder, name, &args).unwrap();
            assert_eq!(
                (media.container, media.codec.as_str()),
                (container, codec),
                "{name}"
            );
            assert!(
                media.duration_ms.abs_diff(length) <= 100,
                "{name}: {media:?}"
            );
            assert_eq!((media.width, media.height), (64, 48), "{name}");
            assert_eq!(media.fps, 25.0, "{name}");
            assert_eq!(media.is_rgb, name == "a.gif", "{name}");
            let is_reordered = codec == "h264" && container != Container::Gif;
            assert_eq!(media.is_reordered, is_reordered, "{name}");
            let sound = media.audio == ["aac"];
            assert_eq!(sound, length == 8_000, "{name}");
        }
    }

    #[test]
    fn a_clip_that_does_not_tell_its_length_is_read_for_it() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        // As a browser records them: nothing can be filled in once it is over.
        let live = "-c:v libvpx -deadline realtime -f webm -live 1";
        let webm = found(&folder, "live.webm", &format!("{PICTURES} {live}")).unwrap();
        assert!((7_900..=8_100).contains(&webm.duration_ms), "{webm:?}");
        let raw = format!("{PICTURES} -c:v libx264 -preset ultrafast");
        let raw = found(&folder, "raw.h264", &raw).unwrap();
        assert!((7_900..=8_100).contains(&raw.duration_ms), "{raw:?}");
    }

    #[test]
    fn a_turned_clip_has_the_size_it_is_shown_at() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let clip = folder.clip("a.mp4");
        for (degrees, size) in [(90, (48, 64)), (180, (64, 48)), (270, (48, 64))] {
            let turned = folder.file(&format!("{degrees}.mp4"));
            let args = format!("-v error -display_rotation {degrees} -i");
            let run = Run::new("ffmpeg").args(words(&args)).arg(&clip);
            run.args(["-c", "copy"]).arg(&turned).output().unwrap();
            let media = probe(&turned, &Stop::default()).unwrap();
            assert_eq!((media.width, media.height), size, "{degrees}");
        }
        // Pixels twice as wide as they are high.
        let wide = format!("{PICTURES} -vf setsar=2 -c:v libx264 -preset ultrafast");
        let media = found(&folder, "wide.mp4", &wide).unwrap();
        assert_eq!((media.width, media.height), (128, 48));
    }

    #[test]
    fn what_is_no_clip_is_refused() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let refused = |path: &Path| probe(path, &Stop::default()).unwrap_err().to_string();
        let cover = "-f lavfi -i sine=d=1 -f lavfi -i color=red:s=64x64:d=1:r=1 \
                     -map 0 -map 1 -c:v mjpeg -disposition:v attached_pic -c:a libmp3lame";
        let song = folder.made("song.mp3", cover);
        assert_eq!(refused(&song), "there is no picture in it");

        // A GIF of a few bytes can ask for gigabytes.
        let mut huge = b"GIF89a\xff\xff\xff\xff\x80\0\0\0\0\0\xff\xff\xff".to_vec();
        huge.extend(b"\x21\xf9\x04\0\x0a\0\0\0\x2c\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0\x3b");
        let bomb = folder.file("bomb.gif");
        std::fs::write(&bomb, huge).unwrap();
        assert_eq!(refused(&bomb), "there is no picture in it");

        let text = folder.file("text.mp4");
        std::fs::write(&text, "this is no video").unwrap();
        assert!(refused(&text).starts_with("ffprobe: "));
        let gone = refused(&folder.file("gone.mp4"));
        assert!(gone.contains("No such file"), "{gone}");
    }

    #[test]
    fn pictures_are_found_where_they_are() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let clip = folder.clip("a.mp4");
        for name in ["a.mp4", "a.mkv", "a.ts"] {
            let path = folder.file(name);
            if name != "a.mp4" {
                let run = Run::new("ffmpeg").args(["-v", "error", "-i"]).arg(&clip);
                run.args(["-c", "copy"]).arg(&path).output().unwrap();
            }
            let session = opened(&path);
            let pictures = session.pictures().unwrap();
            // The sound of the others may begin a little earlier than their pictures.
            let first = pictures.whole_near(0).unwrap();
            assert!(
                first < 0.03 && (first == 0.0 || name != "a.mp4"),
                "{name}: {first}"
            );
            for (after, whole) in [(0, 0.0), (1_999, 0.0), (2_000, 2.0), (7_999, 6.0)] {
                let found = pictures.whole_by((first * 1000.0).ceil() as u64 + after);
                assert!(
                    (found.unwrap() - first - whole).abs() < 1e-5,
                    "{name} at {after}"
                );
            }
            assert!(session.media.duration_ms.abs_diff(8_000) <= 40, "{name}");
            assert_eq!(session.media.fps, 25.0, "{name}");
        }
        let still = opened(&folder.still_clip("still.mp4"));
        assert_eq!(still.media.fps, 25.0);
        assert!((7_990..=8_010).contains(&still.media.duration_ms));
    }
}
