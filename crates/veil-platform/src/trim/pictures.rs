//! The pictures of a clip, to be shown.

use std::ffi::{OsStr, OsString};
use std::mem;

use veil_core::CaptureFrame;
use veil_core::frame::RgbaBuf;
use veil_core::trim::{Container, MediaInfo, Piece, TrimSession};

use super::TrimError;
use super::cut::{ITS_OWN_TIMES, aim_at, input, pictures};
use crate::ffmpeg::{CAREFUL, LIMIT, words};
use crate::programs::{Run, RunError, Stop};

/// The picture that is there at `ms`, no bigger than `most`.
pub fn picture_at(
    session: &TrimSession,
    ms: u64,
    most: (u32, u32),
    stop: &Stop,
) -> Result<CaptureFrame, TrimError> {
    let length = 1.0 / session.media.fps;
    let end = session.media.duration_ms as f64 / 1000.0;
    let start = session.moment(ms).min(end - length).max(0.0);
    let args = piece_args(session, Piece { start, length }, session.media.fps);
    let mut shown = None;
    let run = Run::new("ffmpeg").args(args).args(words("-frames:v 1"));
    let size = size_within(&session.media, most);
    decode(run.unless(stop), size, |picture| shown = Some(picture))?;
    shown.ok_or(TrimError::NoPicture)
}

/// Has ffmpeg give `rate` pictures a second of `piece`, but for their size.
pub(super) fn piece_args(session: &TrimSession, piece: Piece, rate: f64) -> Vec<OsString> {
    let mut args = vec![ITS_OWN_TIMES.into()];
    args.extend(input(session, piece.start));
    let graph = format!("{}[shown]", pictures(&session.media, 0, piece, rate));
    args.extend(["-filter_complex".into(), graph.into()]);
    args.extend(["-map", "[shown]"].map(OsString::from));
    args
}

/// `count` pictures from all over the clip, each big enough to fill a place of size `place`. They
/// are told as they are found, with their number.
pub fn filmstrip(
    session: &TrimSession,
    count: usize,
    place: (u32, u32),
    stop: &Stop,
    mut on_picture: impl FnMut(usize, CaptureFrame),
) -> Result<(), TrimError> {
    let media = &session.media;
    let slot = media.duration_ms as f64 / 1000.0 / count as f64;
    let middle = |n: usize| (n as f64 + 0.5) * slot;
    let size = size(media, place, f64::max);
    let whole = |n| {
        let pictures = session.pictures()?;
        let whole = pictures.whole_near((middle(n) * 1000.0) as u64)?;
        ((whole - middle(n)).abs() <= slot / 2.0).then_some(whole)
    };
    let all_whole: Option<Vec<_>> = (0..count).map(whole).collect();
    match all_whole {
        // Each is found and shown at once, however long the clip.
        Some(all) if media.container != Container::Gif => {
            for (n, whole) in all.into_iter().enumerate() {
                let run = Run::new("ffmpeg")
                    .args(words("-skip_frame nokey -threads 1 -noaccurate_seek -ss"))
                    .arg(format!("{:.6}", aim_at(media, whole)))
                    .args([OsStr::new("-i"), media.path.as_os_str()])
                    .args(words("-map 0:V:0 -frames:v 1"));
                decode(run.unless(stop), size, |picture| on_picture(n, picture))?;
            }
        }
        _ => {
            let whole = Piece {
                start: 0.0,
                length: slot * count as f64,
            };
            // It takes what is there in the middle of each.
            let args = piece_args(session, whole, 1.0 / slot);
            let run = Run::new("ffmpeg").args(args).args(words("-frames:v"));
            let mut n = 0;
            let run = run.arg(count.to_string()).limit(LIMIT).unless(stop);
            decode(run, size, |picture| {
                on_picture(n, picture);
                n += 1;
            })?;
        }
    }
    Ok(())
}

/// The biggest a picture of the clip can be shown within `most`, and never bigger than it is.
pub(super) fn size_within(media: &MediaInfo, most: (u32, u32)) -> (u32, u32) {
    size(media, most, f64::min)
}

/// How big a picture of the clip is when one of its sides, which `choose` tells by how much they
/// have to be scaled, is that of `wanted`.
fn size(media: &MediaInfo, wanted: (u32, u32), choose: fn(f64, f64) -> f64) -> (u32, u32) {
    let (width, height) = (f64::from(media.width), f64::from(media.height));
    let scale = choose(f64::from(wanted.0) / width, f64::from(wanted.1) / height);
    let scaled = |side: f64| ((side * scale.min(1.0)).round() as u32).max(1);
    (scaled(width), scaled(height))
}

/// Hear every picture that comes out of `run`, scaled to `size`.
pub(super) fn decode(
    run: Run<'_>,
    size: (u32, u32),
    mut on_picture: impl FnMut(CaptureFrame),
) -> Result<(), RunError> {
    let (width, height) = size;
    let length = width as usize * height as usize * 4;
    let (mut picture, mut filled) = (RgbaBuf::zeroed(length), 0);
    run.args(["-nostdin", "-v", "error", "-an", "-sws_flags", CAREFUL])
        .args(["-s", &format!("{width}x{height}")])
        .args(words("-pix_fmt rgba -f rawvideo pipe:1"))
        .each_piece(|mut piece| {
            while !piece.is_empty() {
                let (more, rest) = piece.split_at(piece.len().min(length - filled));
                picture[filled..][..more.len()].copy_from_slice(more);
                filled += more.len();
                piece = rest;
                if filled == length {
                    filled = 0;
                    let whole = mem::replace(&mut picture, RgbaBuf::zeroed(length));
                    if let Ok(whole) = CaptureFrame::new(width, height, whole) {
                        on_picture(whole);
                    }
                }
            }
        })
        .output()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::samples::{ENCODED, GRAY, PICTURES, opened, shown};
    use super::*;
    use crate::ffmpeg::samples::Folder;

    const ALL: (u32, u32) = (1_000, 1_000);

    /// The number of the picture that is there at each of these moments.
    fn at(session: &TrimSession, moments: &[u64]) -> Vec<u32> {
        let look = |ms: &u64| {
            let picture = picture_at(session, *ms, ALL, &Stop::default())
                .unwrap_or_else(|err| panic!("{} at {ms}: {err}", session.media.path.display()));
            assert_eq!((picture.width, picture.height), (64, 48));
            shown(&picture)
        };
        moments.iter().map(look).collect()
    }

    #[test]
    fn the_picture_that_is_there_is_shown() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        folder.clip("a.mp4");
        folder.clip("a.mkv");
        folder.clip("a.ts");
        folder.made("a.gif", &format!("{PICTURES} {GRAY}"));
        for name in ["a.mp4", "a.mkv", "a.ts", "a.gif"] {
            let session = opened(&folder.file(name));
            // The sound of this one begins a little earlier than its pictures.
            let later = if name == "a.ts" { 22 } else { 0 };
            let moments = [0, 39, 40, 1_990, 2_000, 4_321, 7_960, 7_999, 8_000, 60_000];
            let numbers = [0, 0, 1, 49, 50, 108, 199, 199, 199, 199];
            assert_eq!(
                at(&session, &moments.map(|ms| ms + later)),
                numbers,
                "{name}"
            );
        }
        // The last one that came is there for as long as nothing moves.
        for name in ["still.mp4", "still.mkv"] {
            let session = opened(&folder.still_clip(name));
            let numbers = at(&session, &[1_999, 2_000, 3_000, 4_960, 5_000, 5_050]);
            assert_eq!(numbers, [49, 50, 50, 50, 125, 126], "{name}");
        }
    }

    #[test]
    fn a_picture_is_shown_before_everything_is_known() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let media = super::super::probe(&folder.clip("a.mp4"), &Stop::default()).unwrap();
        let session = TrimSession::new(media);
        assert_eq!(at(&session, &[0, 4_321, 8_000]), [0, 108, 199]);
    }

    #[test]
    fn a_picture_is_no_bigger_than_asked_for_or_than_it_is() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let session = opened(&folder.clip("a.mp4"));
        let size = |most| {
            let picture = picture_at(&session, 0, most, &Stop::default()).unwrap();
            (picture.width, picture.height)
        };
        assert_eq!(size((32, 48)), (32, 24));
        assert_eq!(size((500, 12)), (16, 12));
        assert_eq!(size((500, 500)), (64, 48));
        let mut media = session.media;
        (media.width, media.height) = (10_000, 2);
        assert_eq!(size_within(&media, (100, 100)), (100, 1));
    }

    #[test]
    fn a_turned_clip_is_shown_upright() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let clip = folder.clip("a.mp4");
        let turned = folder.file("turned.mp4");
        let run = Run::new("ffmpeg").args(words("-v error -display_rotation 90 -i"));
        let run = run.arg(clip).args(["-c", "copy"]).arg(&turned);
        run.output().unwrap();
        let session = opened(&turned);
        let picture = picture_at(&session, 4_000, ALL, &Stop::default()).unwrap();
        assert_eq!((picture.width, picture.height), (48, 64));
        // What was on the right is at the top now: 100 is five twenties and nothing left.
        let (top, bottom) = (picture.sample(24, 16).r, picture.sample(24, 48).r);
        assert!(top < bottom, "{top} {bottom}");
    }

    #[test]
    fn a_filmstrip_shows_the_clip_from_one_end_to_the_other() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let ramp = |whole| {
            format!(
                "-f lavfi -i color=black:s=64x48:r=1:d=600,geq=lum='16+200*T/600':cb=128:cr=128 \
                 -c:v libx264 -preset ultrafast -bf 2 -g {whole}"
            )
        };
        let bright = |path: &std::path::Path| {
            let mut strip = Vec::new();
            filmstrip(
                &opened(path),
                12,
                (20, 24),
                &Stop::default(),
                |n, picture| {
                    assert_eq!((n, picture.width, picture.height), (strip.len(), 32, 24));
                    strip.push(f64::from(picture.sample(16, 12).r) * 219.0 / 255.0 + 16.0);
                },
            )
            .unwrap();
            strip
        };
        // With a whole picture near each of them, and with hardly any.
        for (name, whole) in [("whole.mkv", 25), ("few.mp4", 600)] {
            let strip = bright(&folder.made(name, &ramp(whole)));
            assert_eq!(strip.len(), 12, "{name}");
            for (n, bright) in strip.iter().enumerate() {
                let should = 16.0 + 200.0 * (n as f64 + 0.5) / 12.0;
                assert!((bright - should).abs() < 5.0, "{name}: {strip:?}");
            }
        }
    }

    #[test]
    fn a_filmstrip_of_few_pictures_is_whole_as_well() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let few = |name: &str| {
            format!(
                "{PICTURES} -frames:v 3 {}",
                if name == "a.gif" { GRAY } else { ENCODED }
            )
        };
        for name in ["a.gif", "a.mp4"] {
            let session = opened(&folder.made(name, &few(name)));
            let mut strip = Vec::new();
            filmstrip(&session, 6, (64, 48), &Stop::default(), |_, picture| {
                strip.push(shown(&picture));
            })
            .unwrap();
            assert_eq!(strip, [0, 0, 1, 1, 2, 2], "{name}");
        }
    }

    #[test]
    fn it_can_be_called_off() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let session = opened(&folder.clip("a.mp4"));
        let stop = Stop::default();
        stop.call_off();
        let err = picture_at(&session, 0, ALL, &stop).unwrap_err();
        assert!(
            matches!(err, TrimError::Program(RunError::CalledOff(_))),
            "{err}"
        );
        let mut seen = 0;
        let err = filmstrip(&session, 4, (64, 48), &stop, |_, _| seen += 1).unwrap_err();
        assert!(
            matches!(err, TrimError::Program(RunError::CalledOff(_))),
            "{err}"
        );
        assert_eq!(seen, 0);
    }
}
