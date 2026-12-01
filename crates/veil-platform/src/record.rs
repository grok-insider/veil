//! Hexagonal video & GIF screen recording adapter.
//!
//! - Linux/Wayland: `wf-recorder` (`zwlr-screencopy-v1` + PipeWire audio) + 2-pass `ffmpeg` GIF.
//! - Windows: `ffmpeg` (`gdigrab` virtual-desktop region + H.264 `yuv420p`) + 2-pass `ffmpeg` GIF,
//!   stopped gracefully by writing `'q\n'` to `ffmpeg` stdin so the MP4 `moov` atom finalizes cleanly.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use veil_core::{AudioMode, LogicalRect, PhysicalRect, RecordKind};

use crate::PlatformError;

static REC_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug)]
pub struct RecordSpec {
    /// Physical crop inside the monitor.
    pub rect: PhysicalRect,
    /// Global desktop logical rect of the target monitor (used to build `-g "X,Y WxH"` on Wayland).
    pub monitor_logical: LogicalRect,
    /// Monitor scale factor (`>= 1.0`).
    pub monitor_scale: f32,
    pub monitor_name: String,
    pub kind: RecordKind,
    pub audio: AudioMode,
    pub fps: u32,
    pub gif_fps: u32,
    pub output_path: PathBuf,
}

impl RecordSpec {
    /// Compute the even-aligned global Wayland geometry string `"X,Y WxH"` required by
    /// H.264 (`yuv420p`) and `wf-recorder -g`, clamped strictly inside `monitor_logical`
    /// so crops touching a monitor border never spill onto an adjacent display.
    fn aligned_logical_rect(&self) -> (i32, i32, u32, u32) {
        let s = self.monitor_scale.max(1.0);
        let mon_w = self.monitor_logical.width.max(2);
        let mon_h = self.monitor_logical.height.max(2);
        let lx = ((self.rect.x as f32 / s).round() as i32).clamp(0, (mon_w - 2) as i32) as u32;
        let ly = ((self.rect.y as f32 / s).round() as i32).clamp(0, (mon_h - 2) as i32) as u32;
        let max_w = (mon_w - lx).max(2);
        let max_h = (mon_h - ly).max(2);
        let lw = ((self.rect.width as f32 / s).round().max(2.0) as u32).min(max_w);
        let lh = ((self.rect.height as f32 / s).round().max(2.0) as u32).min(max_h);
        let x = self.monitor_logical.x + lx as i32;
        let y = self.monitor_logical.y + ly as i32;
        // H.264 yuv420p requires even width and height >= 2.
        let w = (lw & !1).max(2);
        let h = (lh & !1).max(2);
        (x, y, w, h)
    }

    pub fn geometry_arg(&self) -> String {
        let (x, y, w, h) = self.aligned_logical_rect();
        format!("{x},{y} {w}x{h}")
    }

    /// Region argument for `gpu-screen-recorder -w region -region WxH+X+Y` (KDE Plasma 6 / COSMIC).
    #[cfg(not(target_os = "windows"))]
    pub fn gsr_region_arg(&self) -> String {
        let (x, y, w, h) = self.aligned_logical_rect();
        format!("{w}x{h}+{x}+{y}")
    }

    /// Compute even-aligned physical virtual-desktop `(offset_x, offset_y, width, height)`
    /// for Windows `ffmpeg -f gdigrab`.
    pub fn windows_physical_rect(&self, mon_phys_x: i32, mon_phys_y: i32) -> (i32, i32, u32, u32) {
        let x = mon_phys_x + self.rect.x as i32;
        let y = mon_phys_y + self.rect.y as i32;
        let w = (self.rect.width & !1).max(2);
        let h = (self.rect.height & !1).max(2);
        (x, y, w, h)
    }
}

/// Live screen recording handle. Call [`ActiveRecording::stop`] to gracefully stop
/// capture, finalize MP4/audio muxing or 2-pass GIF conversion, and obtain the saved path.
pub struct ActiveRecording {
    spec: RecordSpec,
    video_child: Child,
    mic_child: Option<Child>,
    raw_video_path: PathBuf,
    raw_mic_path: Option<PathBuf>,
    started_at: Instant,
    stopped: bool,
}

impl Drop for ActiveRecording {
    fn drop(&mut self) {
        if !self.stopped {
            graceful_stop(&mut self.video_child);
            if let Some(ref mut mic) = self.mic_child {
                graceful_stop(mic);
            }
            wait_with_timeout(&mut self.video_child, Duration::from_secs(2));
            if let Some(mut mic) = self.mic_child.take() {
                wait_with_timeout(&mut mic, Duration::from_secs(2));
            }
        }
    }
}

impl ActiveRecording {
    pub fn start(spec: RecordSpec) -> Result<Self, PlatformError> {
        if let Some(parent) = spec.output_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent)
                .map_err(|e| PlatformError::Record(format!("failed creating dir: {e}")))?;
        }

        #[cfg(target_os = "windows")]
        {
            Self::start_windows(spec)
        }
        #[cfg(not(target_os = "windows"))]
        {
            Self::start_linux(spec)
        }
    }

    #[cfg(not(target_os = "windows"))]
    fn start_linux(spec: RecordSpec) -> Result<Self, PlatformError> {
        let effective_audio = if spec.kind == RecordKind::Gif {
            AudioMode::None
        } else {
            spec.audio
        };

        let seq = REC_SEQ.fetch_add(1, Ordering::Relaxed);
        let needs_postprocess =
            spec.kind == RecordKind::Gif || effective_audio == AudioMode::Both;
        let raw_video_path = if needs_postprocess {
            std::env::temp_dir().join(format!("veil-rec-{}-{seq}.mp4", std::process::id()))
        } else {
            spec.output_path.clone()
        };
        let _ = fs::remove_file(&raw_video_path);

        let geo = spec.geometry_arg();
        let fps = if spec.kind == RecordKind::Gif {
            spec.gif_fps.clamp(5, 30)
        } else {
            spec.fps.clamp(10, 120)
        };

        let wlr_ok = crate::wayland::supports_wlr_screencopy();
        let video_child = if wlr_ok {
            // wlroots compositors (Hyprland, Sway, Niri, River, Wayfire, LabWC):
            // prefer `wf-recorder`, fall back to `wl-screenrec`, then `gpu-screen-recorder`.
            spawn_wf_recorder(&spec, &geo, fps, effective_audio, &raw_video_path)
                .or_else(|_| spawn_wl_screenrec(&spec, &geo, fps, effective_audio, &raw_video_path))
                .or_else(|_| {
                    spawn_gpu_screen_recorder(&spec, fps, effective_audio, &raw_video_path)
                })
                .map_err(|_| {
                    PlatformError::Record(
                        "no Wayland recorder found (install wf-recorder, wl-screenrec, or gpu-screen-recorder)".into(),
                    )
                })?
        } else {
            // Non-wlr compositors (KDE Plasma 6, COSMIC): use PipeWire/portal `gpu-screen-recorder`.
            spawn_gpu_screen_recorder(&spec, fps, effective_audio, &raw_video_path).map_err(
                |e| {
                    PlatformError::Record(format!(
                        "KDE Plasma / COSMIC screen recording requires `gpu-screen-recorder` (install gpu-screen-recorder): {e}"
                    ))
                },
            )?
        };

        let (mic_child, raw_mic_path) = if effective_audio == AudioMode::Both {
            let mic_path =
                std::env::temp_dir().join(format!("veil-rec-mic-{}-{seq}.m4a", std::process::id()));
            let _ = fs::remove_file(&mic_path);
            let child = Command::new("ffmpeg")
                .args([
                    "-y",
                    "-f",
                    "pulse",
                    "-i",
                    "@DEFAULT_SOURCE@",
                    "-c:a",
                    "aac",
                    "-b:a",
                    "128k",
                ])
                .arg(&mic_path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .ok();
            if child.is_some() {
                (child, Some(mic_path))
            } else {
                (None, None)
            }
        } else {
            (None, None)
        };

        Ok(Self {
            spec,
            video_child,
            mic_child,
            raw_video_path,
            raw_mic_path,
            started_at: Instant::now(),
            stopped: false,
        })
    }

    #[cfg(target_os = "windows")]
    fn start_windows(spec: RecordSpec) -> Result<Self, PlatformError> {
        let seq = REC_SEQ.fetch_add(1, Ordering::Relaxed);
        let raw_video_path = if spec.kind == RecordKind::Gif {
            std::env::temp_dir().join(format!("veil-rec-{}-{seq}.mp4", std::process::id()))
        } else {
            spec.output_path.clone()
        };
        let _ = fs::remove_file(&raw_video_path);

        let (mon_x, mon_y) = crate::windows::monitor_physical_origin(&spec.monitor_name)
            .unwrap_or((spec.monitor_logical.x, spec.monitor_logical.y));
        let (ox, oy, w, h) = spec.windows_physical_rect(mon_x, mon_y);
        let fps = if spec.kind == RecordKind::Gif {
            spec.gif_fps.clamp(5, 30)
        } else {
            spec.fps.clamp(10, 120)
        };

        let mut cmd = Command::new("ffmpeg");
        crate::hide_console(&mut cmd);
        cmd.args([
            "-y",
            "-f",
            "gdigrab",
            "-framerate",
            &fps.to_string(),
            "-offset_x",
            &ox.to_string(),
            "-offset_y",
            &oy.to_string(),
            "-video_size",
            &format!("{w}x{h}"),
            "-i",
            "desktop",
            "-c:v",
            "libx264",
            "-preset",
            "veryfast",
            "-crf",
            "20",
            "-pix_fmt",
            "yuv420p",
            "-movflags",
            "+faststart",
        ])
        .arg(&raw_video_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

        let video_child = cmd.spawn().map_err(|e| {
            PlatformError::Record(format!(
                "failed to start ffmpeg (ensure ffmpeg.exe is on PATH): {e}"
            ))
        })?;

        Ok(Self {
            spec,
            video_child,
            mic_child: None,
            raw_video_path,
            raw_mic_path: None,
            started_at: Instant::now(),
            stopped: false,
        })
    }

    pub fn elapsed(&self) -> Duration {
        self.started_at.elapsed()
    }

    pub fn kind(&self) -> RecordKind {
        self.spec.kind
    }

    pub fn audio(&self) -> AudioMode {
        self.spec.audio
    }

    /// Gracefully stop recording, finalize MP4/audio mix or 2-pass GIF,
    /// and return the final output path.
    pub fn stop(mut self) -> Result<PathBuf, PlatformError> {
        self.stopped = true;
        graceful_stop(&mut self.video_child);
        if let Some(ref mut mic) = self.mic_child {
            graceful_stop(mic);
        }
        wait_with_timeout(&mut self.video_child, Duration::from_secs(6));
        if let Some(mut mic) = self.mic_child.take() {
            wait_with_timeout(&mut mic, Duration::from_secs(4));
        }

        if !self.raw_video_path.exists() {
            return Err(PlatformError::Record(
                "recording produced no output file (recorder exited early)".into(),
            ));
        }

        match self.spec.kind {
            RecordKind::Gif => {
                convert_mp4_to_gif(
                    &self.raw_video_path,
                    &self.spec.output_path,
                    self.spec.gif_fps.clamp(5, 30),
                )?;
                let _ = fs::remove_file(&self.raw_video_path);
                Ok(self.spec.output_path.clone())
            }
            RecordKind::Video => {
                if let Some(mic_path) = &self.raw_mic_path {
                    if mic_path.exists() && fs::metadata(mic_path).is_ok_and(|m| m.len() > 256) {
                        let mixed = mux_system_and_mic(
                            &self.raw_video_path,
                            mic_path,
                            &self.spec.output_path,
                        );
                        let _ = fs::remove_file(mic_path);
                        match mixed {
                            Ok(()) => {
                                let _ = fs::remove_file(&self.raw_video_path);
                                return Ok(self.spec.output_path.clone());
                            }
                            Err(_) => {
                                move_file(&self.raw_video_path, &self.spec.output_path)?;
                                return Ok(self.spec.output_path.clone());
                            }
                        }
                    }
                    let _ = fs::remove_file(mic_path);
                    move_file(&self.raw_video_path, &self.spec.output_path)?;
                }
                Ok(self.spec.output_path.clone())
            }
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn spawn_wf_recorder(
    spec: &RecordSpec,
    geo: &str,
    fps: u32,
    audio: AudioMode,
    raw_video_path: &Path,
) -> std::io::Result<Child> {
    let mut cmd = Command::new("wf-recorder");
    if !spec.monitor_name.is_empty() {
        cmd.arg("-o").arg(&spec.monitor_name);
    }
    cmd.arg("-g")
        .arg(geo)
        .arg("-r")
        .arg(fps.to_string())
        .arg("-c")
        .arg("libx264")
        .arg("-p")
        .arg("preset=veryfast")
        .arg("-p")
        .arg("crf=20")
        .arg("-x")
        .arg("yuv420p")
        .arg("-f")
        .arg(raw_video_path)
        .arg("-y")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    match audio {
        AudioMode::None => {}
        AudioMode::System | AudioMode::Both => {
            cmd.arg("-a@DEFAULT_MONITOR@");
        }
        AudioMode::Mic => {
            cmd.arg("-a@DEFAULT_SOURCE@");
        }
    }
    cmd.spawn()
}

#[cfg(not(target_os = "windows"))]
fn spawn_wl_screenrec(
    spec: &RecordSpec,
    geo: &str,
    fps: u32,
    audio: AudioMode,
    raw_video_path: &Path,
) -> std::io::Result<Child> {
    let mut cmd = Command::new("wl-screenrec");
    if !spec.monitor_name.is_empty() {
        cmd.arg("-o").arg(&spec.monitor_name);
    }
    cmd.arg("-g")
        .arg(geo)
        .arg("--max-fps")
        .arg(fps.to_string())
        .arg("-f")
        .arg(raw_video_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    match audio {
        AudioMode::None => {}
        AudioMode::System | AudioMode::Both => {
            cmd.arg("--audio").arg("--audio-device").arg("@DEFAULT_MONITOR@");
        }
        AudioMode::Mic => {
            cmd.arg("--audio").arg("--audio-device").arg("@DEFAULT_SOURCE@");
        }
    }
    cmd.spawn()
}

#[cfg(not(target_os = "windows"))]
fn spawn_gpu_screen_recorder(
    spec: &RecordSpec,
    fps: u32,
    audio: AudioMode,
    raw_video_path: &Path,
) -> std::io::Result<Child> {
    let mut cmd = Command::new("gpu-screen-recorder");
    cmd.arg("-w")
        .arg("region")
        .arg("-region")
        .arg(spec.gsr_region_arg())
        .arg("-f")
        .arg(fps.to_string())
        .arg("-o")
        .arg(raw_video_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    match audio {
        AudioMode::None => {}
        AudioMode::System | AudioMode::Both => {
            cmd.arg("-a").arg("default_output");
        }
        AudioMode::Mic => {
            cmd.arg("-a").arg("default_input");
        }
    }
    cmd.spawn()
}

fn move_file(from: &Path, to: &Path) -> Result<(), PlatformError> {
    if fs::rename(from, to).is_ok() {
        return Ok(());
    }
    #[cfg(target_os = "windows")]
    if to.exists() {
        let _ = fs::remove_file(to);
        if fs::rename(from, to).is_ok() {
            return Ok(());
        }
    }
    fs::copy(from, to).map_err(|e| {
        PlatformError::Record(format!(
            "failed moving recording to {}: {e}",
            to.display()
        ))
    })?;
    let _ = fs::remove_file(from);
    Ok(())
}

fn graceful_stop(child: &mut Child) {
    #[cfg(target_os = "windows")]
    {
        use std::io::Write;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(b"q\n");
            let _ = stdin.flush();
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let pid = child.id();
        // SAFETY: `pid` is a valid child process id owned by `ActiveRecording`.
        #[allow(unsafe_code)]
        unsafe {
            let _ = libc::kill(pid as libc::pid_t, libc::SIGINT);
        }
    }
}

fn wait_with_timeout(child: &mut Child, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(25));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return;
            }
        }
    }
}

/// Convert recorded MP4 into a sharp, compact animated GIF using FFmpeg 2-pass
/// Bayer-dithered palette generation (`split + palettegen + paletteuse`).
pub fn convert_mp4_to_gif(input_mp4: &Path, output_gif: &Path, fps: u32) -> Result<(), PlatformError> {
    let filter = format!(
        "fps={fps},split[s0][s1];[s0]palettegen=stats_mode=diff[p];[s1][p]paletteuse=dither=bayer:bayer_scale=3"
    );
    let mut cmd = Command::new("ffmpeg");
    crate::hide_console(&mut cmd);
    let out = cmd
        .arg("-y")
        .arg("-i")
        .arg(input_mp4)
        .arg("-vf")
        .arg(&filter)
        .arg("-loop")
        .arg("0")
        .arg(output_gif)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| PlatformError::Record(format!("failed running ffmpeg for GIF: {e}")))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(PlatformError::Record(format!(
            "ffmpeg GIF encode failed: {}",
            err.lines().last().unwrap_or("unknown error")
        )));
    }
    Ok(())
}

/// Mix system audio inside `video_mp4` with separate `mic_audio` without re-encoding video.
fn mux_system_and_mic(
    video_mp4: &Path,
    mic_audio: &Path,
    output_mp4: &Path,
) -> Result<(), PlatformError> {
    let out = Command::new("ffmpeg")
        .arg("-y")
        .arg("-i")
        .arg(video_mp4)
        .arg("-i")
        .arg(mic_audio)
        .args([
            "-filter_complex",
            "[0:a][1:a]amix=inputs=2:duration=shortest:dropout_transition=2[aout]",
            "-map",
            "0:v:0",
            "-map",
            "[aout]",
            "-c:v",
            "copy",
            "-c:a",
            "aac",
            "-b:a",
            "160k",
        ])
        .arg(output_mp4)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| PlatformError::Record(format!("failed running ffmpeg audio mix: {e}")))?;
    if !out.status.success() {
        return Err(PlatformError::Record("ffmpeg audio mix failed".into()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_geometry_aligns_to_even_dimensions_with_monitor_offset() {
        let spec = RecordSpec {
            rect: PhysicalRect::new(101, 55, 641, 481),
            monitor_logical: LogicalRect {
                x: 2560,
                y: 0,
                width: 2560,
                height: 1440,
            },
            monitor_scale: 1.0,
            monitor_name: "DP-2".into(),
            kind: RecordKind::Video,
            audio: AudioMode::System,
            fps: 60,
            gif_fps: 15,
            output_path: PathBuf::from("/tmp/out.mp4"),
        };
        assert_eq!(spec.geometry_arg(), "2661,55 640x480");
        assert_eq!(spec.windows_physical_rect(2560, 0), (2661, 55, 640, 480));
    }

    #[test]
    fn record_geometry_clamps_strictly_inside_monitor_bounds() {
        let spec = RecordSpec {
            rect: PhysicalRect::new(2400, 1300, 300, 200),
            monitor_logical: LogicalRect {
                x: 0,
                y: 0,
                width: 2560,
                height: 1440,
            },
            monitor_scale: 1.0,
            monitor_name: "DP-1".into(),
            kind: RecordKind::Video,
            audio: AudioMode::None,
            fps: 60,
            gif_fps: 15,
            output_path: PathBuf::from("/tmp/out.mp4"),
        };
        assert_eq!(spec.geometry_arg(), "2400,1300 160x140");
    }
}
