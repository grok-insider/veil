//! Clips that tell which part of them there is: every picture shows its own number, and there is a
//! click at every second.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use veil_core::CaptureFrame;
use veil_core::trim::TrimSession;

use super::{index, probe};
use crate::ffmpeg::samples::{Folder, probed};
use crate::ffmpeg::words;
use crate::programs::{Run, Stop};

/// 25 pictures a second for eight seconds. The left half is as bright as the twenties in their
/// number, and the right one as what is left of it.
pub const PICTURES: &str = "-f lavfi -i color=black:s=64x48:r=25:d=8,\
    geq=lum='20+10*if(lt(X,32),floor(N/20),mod(N,20))':cb=128:cr=128";
pub const CLICKS: &str =
    "-f lavfi -i aevalsrc='if(lt(mod(t,1),0.05),0.5*sin(2*PI*1000*t),0)':s=48000:d=8";
/// With a whole picture every two seconds, and others that are stored later than they are shown.
pub const ENCODED: &str = "-c:v libx264 -preset ultrafast -bf 2 -g 50 -c:a aac";
/// For a GIF, which otherwise gets a handful of colours that belong to no picture.
pub const GRAY: &str = "-pix_fmt gray";
/// Nothing moves from 2 to 5 seconds, and no picture was written for that.
pub const STANDS_STILL: &str = "-vf select='not(between(t,2.001,4.999))' -fps_mode passthrough";

impl Folder {
    /// The clip of above in a file of this name.
    pub fn clip(&self, name: &str) -> PathBuf {
        self.made(name, &format!("{PICTURES} {CLICKS} {ENCODED}"))
    }

    /// The same without anything written where it stands still.
    pub fn still_clip(&self, name: &str) -> PathBuf {
        self.made(
            name,
            &format!("{PICTURES} {CLICKS} {STANDS_STILL} {ENCODED}"),
        )
    }
}

/// With everything known about the clip at `path`.
pub fn opened(path: &Path) -> TrimSession {
    let stop = Stop::default();
    let media = probe(path, &stop).unwrap();
    let pictures = index(&media, &stop).unwrap();
    let mut session = TrimSession::new(media);
    session.learn(Arc::new(pictures));
    session
}

fn number(left: f64, right: f64) -> u32 {
    let tens = |bright: f64| ((bright - 20.0) / 10.0).round().max(0.0) as u32;
    tens(left) * 20 + tens(right)
}

/// The number that a picture shows.
pub fn shown(picture: &CaptureFrame) -> u32 {
    let bright = |x: u32| {
        let red = picture.sample(x, picture.height / 2).r;
        // From what a screen shows to what a video has.
        16.0 + f64::from(red) * 219.0 / 255.0
    };
    number(bright(picture.width / 4), bright(picture.width * 3 / 4))
}

/// The number that every picture of a clip shows.
pub fn numbers(path: &Path) -> Vec<u32> {
    let halves = Run::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(path)
        .args(words("-map 0:V:0 -fps_mode passthrough -vf"))
        .arg("format=yuv420p,extractplanes=y,scale=2:1:flags=area")
        .args(words("-f rawvideo pipe:1"))
        .output()
        .unwrap();
    let (halves, _) = halves.as_chunks();
    halves
        .iter()
        .map(|&[left, right]| number(left.into(), right.into()))
        .collect()
}

/// When there is a click in a sound track, in seconds.
pub fn clicks(path: &Path, track: usize) -> Vec<f64> {
    /// Of silence between two of them, in samples.
    const APART: usize = 4_000;
    let sound = Run::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(path)
        .args(["-map", &format!("0:a:{track}")])
        .args(words(
            "-af aresample=async=1:first_pts=0 -ac 1 -ar 8000 -f s16le pipe:1",
        ))
        .output()
        .unwrap();
    let (mut clicks, mut last) = (Vec::new(), None);
    for (n, &sample) in sound.as_chunks().0.iter().enumerate() {
        if i16::from_le_bytes(sample).unsigned_abs() > 3_000 {
            if last.is_none_or(|last| n - last > APART) {
                clicks.push(n as f64 / 8_000.0);
            }
            last = Some(n);
        }
    }
    clicks
}

/// How long the pictures of a clip are there, and its sound, in seconds.
pub fn lengths(path: &Path) -> Vec<f64> {
    let told = probed(path, "stream=duration");
    told.lines().map(|length| length.parse().unwrap()).collect()
}

/// Whether they are the same, but for the time that a picture is there.
pub fn are_near(some: &[f64], others: &[f64]) -> bool {
    let near = |(one, other): (&f64, &f64)| (one - other).abs() < 0.04;
    some.len() == others.len() && some.iter().zip(others).all(near)
}
