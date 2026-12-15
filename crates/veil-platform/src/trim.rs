//! Video & GIF trimming backend: media probing (`ffprobe` + native GIF),
//! fast single-pass filmstrip generation, frame-accurate raw RGBA preview decoding,
//! bounded live playback streaming, and atomic FFmpeg export (stream-copy / H.264 / Bayer GIF).

use std::fs::{self, File};
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};

use image::AnimationDecoder;
use image::codecs::gif::GifDecoder;
use image::imageops::{FilterType, resize as imageops_resize};
use thiserror::Error;
use veil_core::{CaptureFrame, MediaInfo, TrimMediaKind, TrimQualityMode, TrimRange};

use crate::PlatformError;
use crate::ocr::find_in_path;

static TRIM_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Error)]
pub enum TrimError {
    #[error("required binary `{0}` was not found on PATH")]
    MissingTool(&'static str),
    #[error("media probe failed: {0}")]
    Probe(String),
    #[error("frame decode failed: {0}")]
    Decode(String),
    #[error("trim export failed: {0}")]
    Export(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

impl From<TrimError> for PlatformError {
    fn from(err: TrimError) -> Self {
        PlatformError::Record(err.to_string())
    }
}

#[derive(Clone, Debug)]
pub struct DecodedGif {
    pub width: u32,
    pub height: u32,
    pub frames: Vec<(u64, Arc<CaptureFrame>)>,
    pub total_duration_ms: u64,
}

impl DecodedGif {
    pub fn frame_at(&self, ms: u64) -> Option<Arc<CaptureFrame>> {
        if self.frames.is_empty() {
            return None;
        }
        let idx = self
            .frames
            .partition_point(|(end_ms, _)| *end_ms <= ms)
            .min(self.frames.len() - 1);
        Some(Arc::clone(&self.frames[idx].1))
    }
}

pub fn decode_gif(path: &Path) -> Result<DecodedGif, TrimError> {
    let file = File::open(path)?;
    let decoder = GifDecoder::new(BufReader::new(file))
        .map_err(|e| TrimError::Decode(format!("GIF open failed: {e}")))?;
    let raw_frames = decoder
        .into_frames()
        .collect_frames()
        .map_err(|e| TrimError::Decode(format!("GIF decode failed: {e}")))?;
    if raw_frames.is_empty() {
        return Err(TrimError::Decode("GIF contains zero frames".into()));
    }
    let mut frames = Vec::with_capacity(raw_frames.len());
    let mut elapsed_ms = 0u64;
    let mut width = 0u32;
    let mut height = 0u32;
    for f in raw_frames {
        let (num, den) = f.delay().numer_denom_ms();
        let delay_ms = if num == 0 {
            100
        } else {
            ((f64::from(num) / f64::from(den.max(1))).round() as u64).max(16)
        };
        let buf = f.into_buffer();
        width = buf.width();
        height = buf.height();
        let cap = CaptureFrame::new(width, height, buf.into_raw())
            .map_err(|e| TrimError::Decode(e.to_string()))?;
        elapsed_ms = elapsed_ms.saturating_add(delay_ms);
        frames.push((elapsed_ms, Arc::new(cap)));
    }
    Ok(DecodedGif {
        width,
        height,
        frames,
        total_duration_ms: elapsed_ms.max(100),
    })
}

fn is_gif_path(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("gif"))
}

pub fn probe_media(path: &Path) -> Result<MediaInfo, TrimError> {
    let meta = fs::metadata(path)?;
    if !meta.is_file() {
        return Err(TrimError::Probe(format!("{} is not a file", path.display())));
    }
    let file_size_bytes = meta.len();

    if is_gif_path(path) {
        let gif = decode_gif(path)?;
        let fps = if gif.total_duration_ms > 0 {
            (gif.frames.len() as f64 * 1000.0) / gif.total_duration_ms as f64
        } else {
            15.0
        };
        return Ok(MediaInfo {
            path: path.to_path_buf(),
            kind: TrimMediaKind::Gif,
            duration_ms: gif.total_duration_ms,
            width: gif.width,
            height: gif.height,
            fps,
            frame_count: gif.frames.len(),
            has_audio: false,
            codec: "gif".into(),
            file_size_bytes,
        });
    }

    if !find_in_path("ffprobe") {
        return Err(TrimError::MissingTool("ffprobe"));
    }
    let mut cmd = Command::new("ffprobe");
    crate::hide_console(&mut cmd);
    let output = cmd
        .args([
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
        ])
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(TrimError::Probe(stderr.trim().to_string()));
    }
    let root: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|e| TrimError::Probe(format!("invalid ffprobe JSON: {e}")))?;

    let streams = root
        .get("streams")
        .and_then(|s| s.as_array())
        .ok_or_else(|| TrimError::Probe("ffprobe returned no streams".into()))?;
    let video = streams
        .iter()
        .find(|s| s.get("codec_type").and_then(|t| t.as_str()) == Some("video"))
        .ok_or_else(|| TrimError::Probe("file has no video stream".into()))?;
    let has_audio = streams
        .iter()
        .any(|s| s.get("codec_type").and_then(|t| t.as_str()) == Some("audio"));

    let width = video
        .get("width")
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as u32;
    let height = video
        .get("height")
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as u32;
    if width == 0 || height == 0 {
        return Err(TrimError::Probe("invalid video dimensions".into()));
    }
    let codec = video
        .get("codec_name")
        .and_then(|c| c.as_str())
        .unwrap_or("video")
        .to_string();
    let fps = video
        .get("avg_frame_rate")
        .and_then(|v| v.as_str())
        .and_then(parse_fraction)
        .filter(|f| *f > 0.0 && *f < 240.0)
        .or_else(|| {
            video
                .get("r_frame_rate")
                .and_then(|v| v.as_str())
                .and_then(parse_fraction)
                .filter(|f| *f > 0.0 && *f < 240.0)
        })
        .unwrap_or(30.0);

    let parse_dur_ms = |val: Option<&serde_json::Value>| -> Option<u64> {
        val.and_then(|v| v.as_str())
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|secs| secs.is_finite() && *secs > 0.0)
            .map(|secs| (secs * 1000.0).round() as u64)
    };
    let mut duration_ms = parse_dur_ms(video.get("duration"))
        .or_else(|| parse_dur_ms(root.get("format").and_then(|f| f.get("duration"))))
        .unwrap_or(0);

    let nb_frames = video
        .get("nb_frames")
        .and_then(|v| v.as_str())
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(0);
    if duration_ms == 0 && nb_frames > 0 && fps > 0.0 {
        duration_ms = ((nb_frames as f64 / fps) * 1000.0).round() as u64;
    }
    duration_ms = duration_ms.max(100);
    let frame_count = if nb_frames > 0 {
        nb_frames
    } else {
        ((duration_ms as f64 / 1000.0) * fps).round().max(1.0) as usize
    };

    Ok(MediaInfo {
        path: path.to_path_buf(),
        kind: TrimMediaKind::Video,
        duration_ms,
        width,
        height,
        fps,
        frame_count,
        has_audio,
        codec,
        file_size_bytes,
    })
}

fn parse_fraction(s: &str) -> Option<f64> {
    if let Some((num_s, den_s)) = s.split_once('/') {
        let num = num_s.parse::<f64>().ok()?;
        let den = den_s.parse::<f64>().ok()?;
        if den > 0.0 {
            Some(num / den)
        } else {
            None
        }
    } else {
        s.parse::<f64>().ok()
    }
}

pub fn fit_even_dims(src_w: u32, src_h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    let sw = f64::from(src_w.max(2));
    let sh = f64::from(src_h.max(2));
    let mw = f64::from(max_w.max(2));
    let mh = f64::from(max_h.max(2));
    let scale = (mw / sw).min(mh / sh).min(1.0);
    let w = (((sw * scale).round() as u32) & !1).clamp(2, max_w.max(2));
    let h = (((sh * scale).round() as u32) & !1).clamp(2, max_h.max(2));
    (w, h)
}

fn filmstrip_dims(media: &MediaInfo, thumb_h: u32) -> (u32, u32) {
    let th = (thumb_h.clamp(16, 240) & !1).max(16);
    let raw_w = (f64::from(media.width.max(2)) * f64::from(th) / f64::from(media.height.max(2)))
        .round() as u32;
    let tw = (raw_w & !1).clamp(20, 240);
    (tw, th)
}

pub fn extract_filmstrip_from_gif(
    gif: &DecodedGif,
    media: &MediaInfo,
    count: usize,
    thumb_h: u32,
) -> Vec<Arc<CaptureFrame>> {
    let count = count.clamp(1, 24);
    let (tw, th) = filmstrip_dims(media, thumb_h);
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let frac = if count == 1 {
            0.0
        } else {
            i as f64 / (count - 1) as f64
        };
        let ms = (f64::from(gif.total_duration_ms.saturating_sub(1) as u32) * frac).round() as u64;
        if let Some(src) = gif.frame_at(ms)
            && let Some(img) = image::RgbaImage::from_raw(src.width, src.height, src.rgba.clone())
        {
            let scaled = imageops_resize(&img, tw, th, FilterType::Triangle);
            if let Ok(frame) = CaptureFrame::new(tw, th, scaled.into_raw()) {
                out.push(Arc::new(frame));
            }
        }
    }
    out
}

pub fn extract_filmstrip(
    path: &Path,
    media: &MediaInfo,
    count: usize,
    thumb_h: u32,
) -> Result<Vec<Arc<CaptureFrame>>, TrimError> {
    if media.kind == TrimMediaKind::Gif {
        let gif = decode_gif(path)?;
        return Ok(extract_filmstrip_from_gif(&gif, media, count, thumb_h));
    }
    if !find_in_path("ffmpeg") {
        return Err(TrimError::MissingTool("ffmpeg"));
    }
    let count = count.clamp(1, 24);
    let (tw, th) = filmstrip_dims(media, thumb_h);
    let dur_secs = (media.duration_ms as f64 / 1000.0).max(0.2);
    let sample_fps = (count as f64 / dur_secs).clamp(0.1, 60.0);
    let vf = format!("fps={sample_fps:.4},scale={tw}:{th}:flags=fast_bilinear");

    let mut cmd = Command::new("ffmpeg");
    crate::hide_console(&mut cmd);
    let output = cmd
        .args(["-v", "error", "-i"])
        .arg(path)
        .args(["-vf", &vf, "-frames:v", &count.to_string(), "-f", "rawvideo", "-pix_fmt", "rgba", "pipe:1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()?;

    let frame_bytes = (tw as usize) * (th as usize) * 4;
    let mut thumbs = Vec::with_capacity(count);
    if frame_bytes > 0 {
        for chunk in output.stdout.chunks_exact(frame_bytes) {
            if let Ok(f) = CaptureFrame::new(tw, th, chunk.to_vec()) {
                thumbs.push(Arc::new(f));
            }
        }
    }
    if thumbs.is_empty()
        && let Ok(first) = decode_preview_frame(path, media, 0, tw, th)
    {
        thumbs.push(first);
    }
    Ok(thumbs)
}

pub fn decode_preview_frame(
    path: &Path,
    media: &MediaInfo,
    ms: u64,
    max_w: u32,
    max_h: u32,
) -> Result<Arc<CaptureFrame>, TrimError> {
    if media.kind == TrimMediaKind::Gif {
        let gif = decode_gif(path)?;
        return gif
            .frame_at(ms)
            .ok_or_else(|| TrimError::Decode("GIF has no frames".into()));
    }
    if !find_in_path("ffmpeg") {
        return Err(TrimError::MissingTool("ffmpeg"));
    }
    let (w, h) = fit_even_dims(media.width, media.height, max_w, max_h);
    let frame_bytes = (w as usize) * (h as usize) * 4;
    let max_seek_ms = media
        .duration_ms
        .saturating_sub(media.frame_duration_ms().max(16));
    let target_ms = ms.min(max_seek_ms);

    let run_seek = |seek_ms: u64| -> Result<Vec<u8>, TrimError> {
        let ss = format!("{:.3}", seek_ms as f64 / 1000.0);
        let vf = format!("scale={w}:{h}:flags=bilinear");
        let mut cmd = Command::new("ffmpeg");
        crate::hide_console(&mut cmd);
        let output = cmd
            .args(["-v", "error", "-ss", &ss, "-i"])
            .arg(path)
            .args([
                "-frames:v",
                "1",
                "-vf",
                &vf,
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgba",
                "pipe:1",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()?;
        Ok(output.stdout)
    };

    let mut raw = run_seek(target_ms)?;
    if raw.len() < frame_bytes && target_ms > 0 {
        raw = run_seek(target_ms.saturating_sub(250))?;
    }
    if raw.len() < frame_bytes && target_ms > 0 {
        raw = run_seek(0)?;
    }
    if raw.len() < frame_bytes {
        return Err(TrimError::Decode(format!(
            "expected {frame_bytes} raw RGBA bytes, got {}",
            raw.len()
        )));
    }
    raw.truncate(frame_bytes);
    let frame = CaptureFrame::new(w, h, raw).map_err(|e| TrimError::Decode(e.to_string()))?;
    Ok(Arc::new(frame))
}

#[derive(Clone, Debug)]
pub struct PlaybackFrame {
    pub pts_ms: u64,
    pub frame: Arc<CaptureFrame>,
}

pub struct VideoPlaybackStream {
    stop_flag: Arc<AtomicBool>,
    rx: mpsc::Receiver<PlaybackFrame>,
    handle: Option<JoinHandle<()>>,
}

impl VideoPlaybackStream {
    pub fn start(
        path: &Path,
        media: &MediaInfo,
        start_ms: u64,
        max_w: u32,
        max_h: u32,
    ) -> Result<Self, TrimError> {
        if !find_in_path("ffmpeg") {
            return Err(TrimError::MissingTool("ffmpeg"));
        }
        let (w, h) = fit_even_dims(media.width, media.height, max_w, max_h);
        let frame_bytes = (w as usize) * (h as usize) * 4;
        let play_fps = media.fps.clamp(1.0, 30.0);
        let ss = format!("{:.3}", start_ms as f64 / 1000.0);
        let vf = format!("fps={play_fps:.3},scale={w}:{h}:flags=fast_bilinear");

        let mut cmd = Command::new("ffmpeg");
        crate::hide_console(&mut cmd);
        let mut child: Child = cmd
            .args(["-v", "error", "-ss", &ss, "-i"])
            .arg(path)
            .args(["-vf", &vf, "-f", "rawvideo", "-pix_fmt", "rgba", "pipe:1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;

        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_clone = Arc::clone(&stop_flag);
        let (tx, rx) = mpsc::sync_channel::<PlaybackFrame>(4);

        let handle = thread::Builder::new()
            .name("veil-trim-play".into())
            .spawn(move || {
                if let Some(mut stdout) = child.stdout.take() {
                    let mut buf = vec![0u8; frame_bytes];
                    let mut idx = 0u64;
                    while !stop_clone.load(Ordering::Relaxed) {
                        if read_exact_or_eof(&mut stdout, &mut buf).is_err() {
                            break;
                        }
                        if let Ok(frame) = CaptureFrame::new(w, h, buf.clone()) {
                            let pts_ms = start_ms
                                .saturating_add(((idx as f64 * 1000.0) / play_fps).round() as u64);
                            if tx
                                .send(PlaybackFrame {
                                    pts_ms,
                                    frame: Arc::new(frame),
                                })
                                .is_err()
                            {
                                break;
                            }
                        }
                        idx += 1;
                    }
                }
                let _ = child.kill();
                let _ = child.wait();
            })?;

        Ok(Self {
            stop_flag,
            rx,
            handle: Some(handle),
        })
    }

    pub fn try_recv_latest(&self) -> Option<PlaybackFrame> {
        let mut latest = None;
        while let Ok(frame) = self.rx.try_recv() {
            latest = Some(frame);
        }
        latest
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for VideoPlaybackStream {
    fn drop(&mut self) {
        self.stop();
    }
}

fn read_exact_or_eof<R: Read>(reader: &mut R, mut buf: &mut [u8]) -> Result<(), ()> {
    while !buf.is_empty() {
        match reader.read(buf) {
            Ok(0) => return Err(()),
            Ok(n) => buf = &mut buf[n..],
            Err(ref e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return Err(()),
        }
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub struct TrimExportSpec {
    pub input_path: PathBuf,
    pub output_path: PathBuf,
    pub media: MediaInfo,
    pub segments: Vec<TrimRange>,
    pub output_format: TrimMediaKind,
    pub quality: TrimQualityMode,
    pub mute_audio: bool,
    pub gif_fps: u32,
    pub gif_max_width: u32,
}

fn fmt_secs(ms: u64) -> String {
    format!("{:.3}", ms as f64 / 1000.0)
}

pub fn build_ffmpeg_trim_args(
    spec: &TrimExportSpec,
    tmp_out: &Path,
) -> Result<Vec<String>, TrimError> {
    if spec.segments.is_empty() {
        return Err(TrimError::Export("no kept segments to export".into()));
    }
    let in_str = spec.input_path.to_string_lossy().into_owned();
    let out_str = tmp_out.to_string_lossy().into_owned();
    let mut args = vec!["-y".into(), "-v".into(), "error".into()];

    match spec.output_format {
        TrimMediaKind::Video => {
            let include_audio = spec.media.has_audio && !spec.mute_audio;
            if spec.segments.len() == 1 {
                let seg = spec.segments[0];
                args.extend([
                    "-ss".into(),
                    fmt_secs(seg.start_ms),
                    "-t".into(),
                    fmt_secs(seg.duration_ms().max(50)),
                    "-i".into(),
                    in_str,
                ]);
                if spec.quality == TrimQualityMode::FastCopy
                    && spec.media.kind == TrimMediaKind::Video
                {
                    args.extend(["-c".into(), "copy".into()]);
                    if spec.mute_audio {
                        args.push("-an".into());
                    }
                    args.extend([
                        "-avoid_negative_ts".into(),
                        "make_zero".into(),
                        "-movflags".into(),
                        "+faststart".into(),
                        out_str,
                    ]);
                } else {
                    args.extend([
                        "-vf".into(),
                        "scale=trunc(iw/2)*2:trunc(ih/2)*2".into(),
                        "-c:v".into(),
                        "libx264".into(),
                        "-preset".into(),
                        "veryfast".into(),
                        "-crf".into(),
                        "18".into(),
                        "-pix_fmt".into(),
                        "yuv420p".into(),
                    ]);
                    if include_audio {
                        args.extend(["-c:a".into(), "aac".into(), "-b:a".into(), "192k".into()]);
                    } else {
                        args.push("-an".into());
                    }
                    args.extend(["-movflags".into(), "+faststart".into(), out_str]);
                }
            } else {
                args.extend(["-i".into(), in_str]);
                let mut fc = String::new();
                let mut concat_in = String::new();
                for (i, seg) in spec.segments.iter().enumerate() {
                    let s = fmt_secs(seg.start_ms);
                    let e = fmt_secs(seg.end_ms);
                    fc.push_str(&format!("[0:v]trim=start={s}:end={e},setpts=PTS-STARTPTS[v{i}];"));
                    concat_in.push_str(&format!("[v{i}]"));
                    if include_audio {
                        fc.push_str(&format!(
                            "[0:a]atrim=start={s}:end={e},asetpts=PTS-STARTPTS[a{i}];"
                        ));
                        concat_in.push_str(&format!("[a{i}]"));
                    }
                }
                let n = spec.segments.len();
                if include_audio {
                    fc.push_str(&format!(
                        "{concat_in}concat=n={n}:v=1:a=1[vcat][aout];[vcat]scale=trunc(iw/2)*2:trunc(ih/2)*2[vout]"
                    ));
                    args.extend([
                        "-filter_complex".into(),
                        fc,
                        "-map".into(),
                        "[vout]".into(),
                        "-map".into(),
                        "[aout]".into(),
                        "-c:v".into(),
                        "libx264".into(),
                        "-preset".into(),
                        "veryfast".into(),
                        "-crf".into(),
                        "18".into(),
                        "-pix_fmt".into(),
                        "yuv420p".into(),
                        "-c:a".into(),
                        "aac".into(),
                        "-b:a".into(),
                        "192k".into(),
                    ]);
                } else {
                    fc.push_str(&format!(
                        "{concat_in}concat=n={n}:v=1:a=0[vcat];[vcat]scale=trunc(iw/2)*2:trunc(ih/2)*2[vout]"
                    ));
                    args.extend([
                        "-filter_complex".into(),
                        fc,
                        "-map".into(),
                        "[vout]".into(),
                        "-an".into(),
                        "-c:v".into(),
                        "libx264".into(),
                        "-preset".into(),
                        "veryfast".into(),
                        "-crf".into(),
                        "18".into(),
                        "-pix_fmt".into(),
                        "yuv420p".into(),
                    ]);
                }
                args.extend(["-movflags".into(), "+faststart".into(), out_str]);
            }
        }
        TrimMediaKind::Gif => {
            let gif_fps = spec.gif_fps.clamp(1, 60);
            let scale_clause = if spec.gif_max_width > 0 {
                format!(",scale='min({},iw)':-1:flags=lanczos", spec.gif_max_width)
            } else {
                String::new()
            };
            let fc = if spec.segments.len() == 1 {
                let seg = spec.segments[0];
                args.extend([
                    "-ss".into(),
                    fmt_secs(seg.start_ms),
                    "-t".into(),
                    fmt_secs(seg.duration_ms().max(50)),
                    "-i".into(),
                    in_str,
                ]);
                format!(
                    "[0:v]fps={gif_fps}{scale_clause},split[s0][s1];[s0]palettegen=stats_mode=diff[p];[s1][p]paletteuse=dither=bayer:bayer_scale=3[gout]"
                )
            } else {
                args.extend(["-i".into(), in_str]);
                let mut fc = String::new();
                let mut concat_in = String::new();
                for (i, seg) in spec.segments.iter().enumerate() {
                    let s = fmt_secs(seg.start_ms);
                    let e = fmt_secs(seg.end_ms);
                    fc.push_str(&format!("[0:v]trim=start={s}:end={e},setpts=PTS-STARTPTS[v{i}];"));
                    concat_in.push_str(&format!("[v{i}]"));
                }
                let n = spec.segments.len();
                fc.push_str(&format!(
                    "{concat_in}concat=n={n}:v=1:a=0,fps={gif_fps}{scale_clause},split[s0][s1];[s0]palettegen=stats_mode=diff[p];[s1][p]paletteuse=dither=bayer:bayer_scale=3[gout]"
                ));
                fc
            };
            args.extend([
                "-filter_complex".into(),
                fc,
                "-map".into(),
                "[gout]".into(),
                "-loop".into(),
                "0".into(),
                out_str,
            ]);
        }
    }

    Ok(args)
}

// Publish a complete copy without racing another export or replacing an older edit.
fn publish_copy(tmp: &Path, requested: &Path) -> std::io::Result<PathBuf> {
    let mut dest = requested.to_owned();
    for n in 2..=10_000 {
        match fs::hard_link(tmp, &dest) {
            Ok(()) => return Ok(dest),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                let mut name = requested.file_stem().unwrap_or_default().to_owned();
                name.push(format!("-{n}"));
                if let Some(ext) = requested.extension() {
                    name.push(".");
                    name.push(ext);
                }
                dest = requested.with_file_name(name);
            }
            Err(e) => return Err(e),
        }
    }
    Err(std::io::ErrorKind::AlreadyExists.into())
}

pub fn export_trim(spec: &TrimExportSpec) -> Result<PathBuf, TrimError> {
    if !find_in_path("ffmpeg") {
        return Err(TrimError::MissingTool("ffmpeg"));
    }
    if let Some(parent) = spec.output_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    let ext = MediaInfo::extension_for_kind(spec.output_format);
    let seq = TRIM_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let stem = spec
        .output_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("veil-trim");
    let tmp_name = format!("{stem}.tmp-{}-{seq}.{ext}", std::process::id());
    let tmp_out = spec.output_path.with_file_name(tmp_name);

    let args = build_ffmpeg_trim_args(spec, &tmp_out)?;
    let mut cmd = Command::new("ffmpeg");
    crate::hide_console(&mut cmd);
    let output = cmd
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()?;

    if !output.status.success() {
        let _ = fs::remove_file(&tmp_out);
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(TrimError::Export(format!(
            "ffmpeg exited {}: {}",
            output.status,
            stderr.trim()
        )));
    }
    let meta = fs::metadata(&tmp_out).map_err(|e| {
        let _ = fs::remove_file(&tmp_out);
        TrimError::Export(format!("missing output file: {e}"))
    })?;
    if meta.len() == 0 {
        let _ = fs::remove_file(&tmp_out);
        return Err(TrimError::Export("ffmpeg produced an empty file".into()));
    }

    if spec.output_path != spec.input_path {
        let result = publish_copy(&tmp_out, &spec.output_path);
        let _ = fs::remove_file(&tmp_out);
        return result.map_err(TrimError::Io);
    }
    // A nonempty container can still have no video (e.g. a cut beyond EOF).
    if let Err(err) = probe_media(&tmp_out) {
        let _ = fs::remove_file(&tmp_out);
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp_out, &spec.output_path) {
        let _ = fs::remove_file(&tmp_out);
        return Err(TrimError::Io(err));
    }
    Ok(spec.output_path.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_exports_preserve_previous_edits() {
        let dir = std::env::temp_dir().join(format!("veil-copy-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let tmp = dir.join("new.tmp");
        let dest = dir.join("clip-trimmed.mp4");
        fs::write(&dest, b"previous").unwrap();
        fs::write(&tmp, b"new").unwrap();
        let actual = publish_copy(&tmp, &dest).unwrap();
        assert_eq!(actual, dir.join("clip-trimmed-2.mp4"));
        assert_eq!(fs::read(dest).unwrap(), b"previous");
        assert_eq!(fs::read(actual).unwrap(), b"new");
        fs::remove_dir_all(dir).unwrap();
    }

    fn sample_video_info() -> MediaInfo {
        MediaInfo {
            path: PathBuf::from("/tmp/in.mp4"),
            kind: TrimMediaKind::Video,
            duration_ms: 8_000,
            width: 1280,
            height: 720,
            fps: 60.0,
            frame_count: 480,
            has_audio: true,
            codec: "h264".into(),
            file_size_bytes: 1_000_000,
        }
    }

    #[test]
    fn ffmpeg_trim_arg_builders_cover_copy_multi_cut_and_bayer_gif() {
        let tmp = PathBuf::from("/tmp/out.tmp.mp4");
        let fast = TrimExportSpec {
            input_path: PathBuf::from("/tmp/in.mp4"),
            output_path: PathBuf::from("/tmp/out.mp4"),
            media: sample_video_info(),
            segments: vec![TrimRange {
                start_ms: 1_500,
                end_ms: 5_000,
            }],
            output_format: TrimMediaKind::Video,
            quality: TrimQualityMode::FastCopy,
            mute_audio: true,
            gif_fps: 15,
            gif_max_width: 0,
        };
        let args = build_ffmpeg_trim_args(&fast, &tmp).unwrap();
        assert!(args.windows(2).any(|w| w == ["-ss", "1.500"]));
        assert!(args.windows(2).any(|w| w == ["-t", "3.500"]));
        assert!(args.windows(2).any(|w| w == ["-c", "copy"]));
        assert!(args.contains(&"-an".to_string()));

        let multi = TrimExportSpec {
            segments: vec![
                TrimRange {
                    start_ms: 500,
                    end_ms: 2_000,
                },
                TrimRange {
                    start_ms: 4_000,
                    end_ms: 6_500,
                },
            ],
            quality: TrimQualityMode::Accurate,
            mute_audio: false,
            ..fast.clone()
        };
        let m_args = build_ffmpeg_trim_args(&multi, &tmp).unwrap();
        let fc = m_args
            .iter()
            .find(|a| a.contains("concat=n=2:v=1:a=1"))
            .unwrap();
        assert!(fc.contains("trim=start=0.500:end=2.000"));
        assert!(fc.contains("atrim=start=4.000:end=6.500"));

        let gif_tmp = PathBuf::from("/tmp/out.tmp.gif");
        let gif = TrimExportSpec {
            output_format: TrimMediaKind::Gif,
            gif_fps: 20,
            gif_max_width: 720,
            ..multi
        };
        let g_args = build_ffmpeg_trim_args(&gif, &gif_tmp).unwrap();
        let gfc = g_args
            .iter()
            .find(|a| a.contains("palettegen=stats_mode=diff"))
            .unwrap();
        assert!(gfc.contains("fps=20,scale='min(720,iw)':-1:flags=lanczos"));
        assert!(gfc.contains("dither=bayer:bayer_scale=3"));
    }

    #[test]
    fn probe_filmstrip_preview_and_export_work_on_real_media_if_ffmpeg_available() {
        if !find_in_path("ffmpeg") || !find_in_path("ffprobe") {
            return;
        }
        let dir = std::env::temp_dir().join(format!("veil-trim-test-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let src_mp4 = dir.join("synth.mp4");
        let synth_status = Command::new("ffmpeg")
            .args([
                "-y",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=1.8:size=160x120:rate=15",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
            ])
            .arg(&src_mp4)
            .status()
            .unwrap();
        assert!(synth_status.success(), "ffmpeg synthetic sample generation failed");

        let info = probe_media(&src_mp4).unwrap();
        assert_eq!(info.kind, TrimMediaKind::Video);
        assert_eq!((info.width, info.height), (160, 120));
        assert!(info.duration_ms >= 1_500 && info.duration_ms <= 2_100);

        let thumbs = extract_filmstrip(&src_mp4, &info, 6, 48).unwrap();
        assert!(!thumbs.is_empty());

        let preview = decode_preview_frame(&src_mp4, &info, 500, 320, 240).unwrap();
        assert_eq!((preview.width, preview.height), (160, 120));

        // Multi-cut MP4 export (~1.0s kept from 0.2..0.7 + 1.0..1.5).
        let out_mp4 = dir.join("trimmed.mp4");
        let spec_mp4 = TrimExportSpec {
            input_path: src_mp4.clone(),
            output_path: out_mp4.clone(),
            media: info.clone(),
            segments: vec![
                TrimRange {
                    start_ms: 200,
                    end_ms: 700,
                },
                TrimRange {
                    start_ms: 1_000,
                    end_ms: 1_500,
                },
            ],
            output_format: TrimMediaKind::Video,
            quality: TrimQualityMode::Accurate,
            mute_audio: true,
            gif_fps: 15,
            gif_max_width: 0,
        };
        export_trim(&spec_mp4).unwrap();
        let out_info = probe_media(&out_mp4).unwrap();
        assert!(
            (850..=1_250).contains(&out_info.duration_ms),
            "unexpected trimmed mp4 duration: {}ms",
            out_info.duration_ms
        );

        // GIF export + native GIF probe.
        let out_gif = dir.join("trimmed.gif");
        let spec_gif = TrimExportSpec {
            output_path: out_gif.clone(),
            output_format: TrimMediaKind::Gif,
            gif_fps: 10,
            gif_max_width: 120,
            ..spec_mp4
        };
        export_trim(&spec_gif).unwrap();
        let gif_info = probe_media(&out_gif).unwrap();
        assert_eq!(gif_info.kind, TrimMediaKind::Gif);
        assert_eq!(gif_info.width, 120);
        assert!(gif_info.frame_count >= 5);

        let _ = fs::remove_dir_all(&dir);
    }
}
