//! Fast, lightweight Video & GIF Trimmer window (`veil-trim`) in Fabrials UI 0.12.
//! Supports In/Out range trim, middle cut-out spans, frame-by-frame stepping, live loop
//! preview, MP4 fast stream-copy / H.264 re-encode, MP4 -> Bayer GIF conversion, and drag-drop.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rune::{
    Color, Cursor, Cx, El, Key, KeyEvent, Phase, Pixels, SurfaceFit, Tx, Waker, col, el, icon,
    row, spacer, text,
};
use veil_core::{
    CaptureFrame, MediaInfo, TrimExportFormat, TrimMediaKind, TrimQualityMode, TrimSession,
};
use veil_platform::trim::{
    DecodedGif, TrimExportSpec, VideoPlaybackStream, decode_preview_frame, export_trim,
    extract_filmstrip, probe_media,
};

use crate::theme::{self, Palette};

pub const TRIM_NAMESPACE: &str = "veil-trim";
pub const TRIM_SIZE: (f32, f32) = (880.0, 580.0);

const STAGE_MAX_W: u32 = 840;
const STAGE_MAX_H: u32 = 340;
const FILMSTRIP_COUNT: usize = 12;
const FILMSTRIP_H: u32 = 46;
const TIMELINE_H: f32 = 54.0;

pub type TrimExportedCallback = Arc<dyn Fn(PathBuf, TrimMediaKind) + Send + Sync>;

enum WorkerMsg {
    Probed {
        job_id: u64,
        res: Result<(MediaInfo, Option<Arc<DecodedGif>>), String>,
    },
    FilmstripReady {
        job_id: u64,
        thumbs: Vec<Arc<CaptureFrame>>,
    },
    PreviewReady {
        job_id: u64,
        ms: u64,
        frame: Arc<CaptureFrame>,
    },
    ExportDone {
        job_id: u64,
        res: Result<PathBuf, String>,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum TimelineDrag {
    #[default]
    None,
    InHandle,
    OutHandle,
    CutStart {
        id: u64,
    },
    CutEnd {
        id: u64,
    },
    CutMove {
        id: u64,
        grab_offset_ms: u64,
    },
    Playhead,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum TimelineHover {
    #[default]
    None,
    InHandle,
    OutHandle,
    CutStart(u64),
    CutEnd(u64),
    CutMove(u64),
    Scrub,
}

fn hit_test_timeline(sess: &TrimSession, x: f32, track_w: f32) -> TimelineHover {
    let dur = sess.media.duration_ms.max(1);
    let in_px = TrimSession::ms_to_frac(sess.in_ms, dur) * track_w;
    let out_px = TrimSession::ms_to_frac(sess.out_ms, dur) * track_w;
    let d_in = (x - in_px).abs();
    let d_out = (x - out_px).abs();
    if d_in <= 10.0 && (d_in <= d_out || d_out > 10.0) {
        return TimelineHover::InHandle;
    }
    if d_out <= 10.0 {
        return TimelineHover::OutHandle;
    }
    for cut in &sess.cuts {
        let cx0 = TrimSession::ms_to_frac(cut.start_ms, dur) * track_w;
        let cx1 = TrimSession::ms_to_frac(cut.end_ms, dur) * track_w;
        if x >= cx0 - 6.0 && x <= cx1 + 6.0 {
            let width_px = (cx1 - cx0).max(1.0);
            let inner_tol = (width_px * 0.28).clamp(2.5, 7.0);
            let near_left = x <= cx0 + inner_tol;
            let near_right = x >= cx1 - inner_tol;
            if near_left && near_right {
                return if (x - cx0).abs() <= (x - cx1).abs() {
                    TimelineHover::CutStart(cut.id)
                } else {
                    TimelineHover::CutEnd(cut.id)
                };
            }
            if near_left {
                return TimelineHover::CutStart(cut.id);
            }
            if near_right {
                return TimelineHover::CutEnd(cut.id);
            }
            return TimelineHover::CutMove(cut.id);
        }
    }
    TimelineHover::Scrub
}

pub struct TrimState {
    pub session: Option<TrimSession>,
    pub loading: bool,
    pub exporting: bool,
    pub error: Option<String>,
    pub status: Option<String>,
    pub dark: Option<bool>,
    pub preview_pixels: Pixels,
    pub preview_dims: (u32, u32),
    pub filmstrip: Vec<Pixels>,
    pub decoded_gif: Option<Arc<DecodedGif>>,
    pub on_exported: Option<TrimExportedCallback>,
    job_id: u64,
    scrub_seq: u64,
    rendered_preview_ms: Option<u64>,
    pending_scrub: Option<(u64, Instant)>,
    drag_mode: TimelineDrag,
    hover_zone: TimelineHover,
    last_poll_t: Option<f64>,
    stream: Option<VideoPlaybackStream>,
    waker: Option<Waker>,
    pending_open: Option<PathBuf>,
    tx: Sender<WorkerMsg>,
    rx: Arc<Mutex<Receiver<WorkerMsg>>>,
}

impl Default for TrimState {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            session: None,
            loading: false,
            exporting: false,
            error: None,
            status: None,
            dark: None,
            preview_pixels: Pixels::new(),
            preview_dims: (0, 0),
            filmstrip: Vec::new(),
            decoded_gif: None,
            on_exported: None,
            job_id: 0,
            scrub_seq: 0,
            rendered_preview_ms: None,
            pending_scrub: None,
            drag_mode: TimelineDrag::None,
            hover_zone: TimelineHover::None,
            last_poll_t: None,
            stream: None,
            waker: None,
            pending_open: None,
            tx,
            rx: Arc::new(Mutex::new(rx)),
        }
    }
}

impl TrimState {
    pub fn open_file(&mut self, path: PathBuf) {
        self.stop_stream();
        if self.waker.is_none() {
            self.loading = true;
            self.error = None;
            self.status = Some(format!(
                "Loading {}…",
                path.file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("media")
            ));
            self.pending_open = Some(path);
            return;
        }
        self.pending_open = None;
        self.job_id += 1;
        let job_id = self.job_id;
        self.session = None;
        self.loading = true;
        self.exporting = false;
        self.error = None;
        self.status = Some(format!("Loading {}…", path.file_name().and_then(|s| s.to_str()).unwrap_or("media")));
        self.preview_pixels = Pixels::new();
        self.preview_dims = (0, 0);
        self.filmstrip.clear();
        self.decoded_gif = None;
        self.pending_scrub = None;
        self.rendered_preview_ms = None;

        let tx = self.tx.clone();
        let waker = self.waker.clone();
        let _ = std::thread::Builder::new()
            .name("veil-trim-probe".into())
            .spawn(move || {
                let probed = probe_media(&path).map_err(|e| e.to_string());
                match probed {
                    Ok(media) => {
                        let gif_opt = if media.kind == TrimMediaKind::Gif {
                            veil_platform::trim::decode_gif(&path).ok().map(Arc::new)
                        } else {
                            None
                        };
                        let _ = tx.send(WorkerMsg::Probed {
                            job_id,
                            res: Ok((media.clone(), gif_opt.clone())),
                        });
                        if let Some(w) = &waker {
                            w();
                        }

                        if let Some(gif) = &gif_opt {
                            if let Some(first) = gif.frame_at(0) {
                                let _ = tx.send(WorkerMsg::PreviewReady {
                                    job_id,
                                    ms: 0,
                                    frame: first,
                                });
                            }
                            let thumbs = veil_platform::trim::extract_filmstrip_from_gif(
                                gif,
                                &media,
                                FILMSTRIP_COUNT,
                                FILMSTRIP_H,
                            );
                            let _ = tx.send(WorkerMsg::FilmstripReady { job_id, thumbs });
                        } else {
                            if let Ok(first) =
                                decode_preview_frame(&path, &media, 0, STAGE_MAX_W, STAGE_MAX_H)
                            {
                                let _ = tx.send(WorkerMsg::PreviewReady {
                                    job_id,
                                    ms: 0,
                                    frame: first,
                                });
                                if let Some(w) = &waker {
                                    w();
                                }
                            }
                            if let Ok(thumbs) =
                                extract_filmstrip(&path, &media, FILMSTRIP_COUNT, FILMSTRIP_H)
                            {
                                let _ = tx.send(WorkerMsg::FilmstripReady { job_id, thumbs });
                            }
                        }
                        if let Some(w) = &waker {
                            w();
                        }
                    }
                    Err(err) => {
                        let _ = tx.send(WorkerMsg::Probed {
                            job_id,
                            res: Err(err),
                        });
                        if let Some(w) = &waker {
                            w();
                        }
                    }
                }
            });
    }

    pub fn load_mock(
        &mut self,
        media: MediaInfo,
        preview: Arc<CaptureFrame>,
        thumbs: Vec<Arc<CaptureFrame>>,
        configure: impl FnOnce(&mut TrimSession),
    ) {
        self.stop_stream();
        self.job_id += 1;
        let mut sess = TrimSession::new(media);
        configure(&mut sess);
        self.loading = false;
        self.exporting = false;
        self.error = None;
        self.status = None;
        self.decoded_gif = None;
        self.set_preview_frame(&preview, sess.playhead_ms);
        self.filmstrip = thumbs
            .into_iter()
            .map(|t| {
                let px = Pixels::new();
                px.set(t.width, t.height, t.rgba.clone());
                px
            })
            .collect();
        self.session = Some(sess);
    }

    fn set_preview_frame(&mut self, frame: &CaptureFrame, ms: u64) {
        self.preview_pixels
            .set(frame.width, frame.height, frame.rgba.clone());
        self.preview_dims = (frame.width, frame.height);
        self.rendered_preview_ms = Some(ms);
    }

    fn stop_stream(&mut self) {
        if let Some(mut st) = self.stream.take() {
            st.stop();
        }
    }

    fn toggle_play(&mut self) {
        let start_args = {
            let Some(sess) = &mut self.session else {
                return;
            };
            if sess.playing {
                sess.playing = false;
                None
            } else {
                if sess.playhead_ms >= sess.out_ms || sess.playhead_ms < sess.in_ms {
                    sess.set_playhead(sess.in_ms);
                }
                sess.playing = true;
                if sess.media.kind == TrimMediaKind::Video && self.decoded_gif.is_none() {
                    Some((sess.media.path.clone(), sess.media.clone(), sess.playhead_ms))
                } else {
                    None
                }
            }
        };
        self.stop_stream();
        if let Some((path, media, ms)) = start_args
            && let Ok(st) = VideoPlaybackStream::start(&path, &media, ms, STAGE_MAX_W, STAGE_MAX_H)
        {
            self.stream = Some(st);
        }
    }

    fn pause_and_request_preview(&mut self, immediate: bool) {
        self.stop_stream();
        let Some(sess) = &mut self.session else {
            return;
        };
        sess.playing = false;
        let ms = sess.playhead_ms;
        if let Some(gif) = &self.decoded_gif
            && let Some(frame) = gif.frame_at(ms)
        {
            self.set_preview_frame(&frame, ms);
            return;
        }
        if immediate {
            self.pending_scrub = None;
            self.spawn_scrub_decode(ms);
        } else {
            self.pending_scrub = Some((ms, Instant::now() + Duration::from_millis(45)));
        }
    }

    fn spawn_scrub_decode(&mut self, ms: u64) {
        let Some(sess) = &self.session else {
            return;
        };
        if sess.media.kind != TrimMediaKind::Video {
            return;
        }
        self.scrub_seq += 1;
        let my_job = self.job_id;
        let path = sess.media.path.clone();
        let media = sess.media.clone();
        let tx = self.tx.clone();
        let waker = self.waker.clone();
        let _ = std::thread::Builder::new()
            .name("veil-trim-scrub".into())
            .spawn(move || {
                if let Ok(frame) = decode_preview_frame(&path, &media, ms, STAGE_MAX_W, STAGE_MAX_H) {
                    let _ = tx.send(WorkerMsg::PreviewReady {
                        job_id: my_job,
                        ms,
                        frame,
                    });
                    if let Some(w) = &waker {
                        w();
                    }
                }
            });
    }

    pub fn start_export(&mut self, replace_original: bool) {
        if self.exporting || self.loading || self.session.is_none() {
            return;
        }
        self.stop_stream();
        let Some(sess) = &mut self.session else {
            return;
        };
        sess.playing = false;
        let out_kind = sess.resolved_output_format();
        let output_path = if replace_original {
            if out_kind == sess.media.kind {
                sess.media.path.clone()
            } else {
                self.error = Some("Format changed. Use Export Trimmed to save a copy.".into());
                return;
            }
        } else {
            sess.default_output_path()
        };
        let spec = TrimExportSpec {
            input_path: sess.media.path.clone(),
            output_path,
            media: sess.media.clone(),
            segments: sess.kept_segments(),
            output_format: out_kind,
            quality: sess.quality,
            mute_audio: sess.mute_audio,
            gif_fps: sess.gif_fps,
            gif_max_width: sess.gif_max_width,
        };
        let job_id = self.job_id;
        self.exporting = true;
        self.error = None;
        self.status = Some(if out_kind == TrimMediaKind::Gif {
            "Exporting Bayer GIF…".into()
        } else {
            "Exporting trimmed video…".into()
        });
        let tx = self.tx.clone();
        let waker = self.waker.clone();
        let _ = std::thread::Builder::new()
            .name("veil-trim-export".into())
            .spawn(move || {
                let res = export_trim(&spec).map_err(|e| e.to_string());
                let _ = tx.send(WorkerMsg::ExportDone { job_id, res });
                if let Some(w) = &waker {
                    w();
                }
            });
    }
}

pub fn setup(state: &mut TrimState, waker: Waker) {
    state.waker = Some(waker);
    if let Some(path) = state.pending_open.take() {
        state.open_file(path);
    }
}

pub fn poll(state: &mut TrimState, t: f64, tx: &mut Tx) -> bool {
    let mut dirty = false;
    let msgs: Vec<WorkerMsg> = if let Ok(rx) = state.rx.lock() {
        rx.try_iter().collect()
    } else {
        Vec::new()
    };

    for msg in msgs {
        match msg {
            WorkerMsg::Probed { job_id, res } if job_id == state.job_id => {
                state.loading = false;
                dirty = true;
                match res {
                    Ok((media, gif)) => {
                        state.decoded_gif = gif;
                        state.error = None;
                        state.status = None;
                        state.session = Some(TrimSession::new(media));
                    }
                    Err(err) => {
                        state.error = Some(err);
                        state.status = None;
                    }
                }
            }
            WorkerMsg::FilmstripReady { job_id, thumbs } if job_id == state.job_id => {
                state.filmstrip = thumbs
                    .into_iter()
                    .map(|f| {
                        let p = Pixels::new();
                        p.set(f.width, f.height, f.rgba.clone());
                        p
                    })
                    .collect();
                dirty = true;
            }
            WorkerMsg::PreviewReady { job_id, ms, frame } if job_id == state.job_id => {
                state.set_preview_frame(&frame, ms);
                dirty = true;
            }
            WorkerMsg::ExportDone { job_id, res } if job_id == state.job_id => {
                state.exporting = false;
                dirty = true;
                match res {
                    Ok(out_path) => {
                        state.error = None;
                        let name = out_path
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("clip");
                        state.status = Some(format!("Saved {name}"));
                        if let Some(cb) = &state.on_exported
                            && let Some(sess) = &state.session
                        {
                            cb(out_path, sess.resolved_output_format());
                        }
                    }
                    Err(err) => {
                        state.error = Some(err);
                        state.status = None;
                    }
                }
            }
            _ => {}
        }
    }

    if let Some((ms, deadline)) = state.pending_scrub {
        let now = Instant::now();
        if now >= deadline {
            state.pending_scrub = None;
            state.spawn_scrub_decode(ms);
        } else {
            tx.wake_after(deadline.saturating_duration_since(now));
        }
    }

    let dt_ms = state
        .last_poll_t
        .map(|prev| ((t - prev).max(0.0) * 1000.0).round() as u64)
        .unwrap_or(16)
        .clamp(1, 100);
    state.last_poll_t = Some(t);

    let mut restart_stream_at: Option<u64> = None;
    let mut need_frame_tick = false;
    if let Some(sess) = &mut state.session
        && sess.playing
    {
        need_frame_tick = true;
        let prev_ms = sess.playhead_ms;
        let next_ms = sess.advance_playback(dt_ms);
        if next_ms != prev_ms {
            dirty = true;
        }
        if !sess.playing {
            state.stop_stream();
            dirty = true;
        } else if let Some(gif) = &state.decoded_gif {
            if let Some(frame) = gif.frame_at(next_ms) {
                state.preview_pixels.set(frame.width, frame.height, frame.rgba.clone());
                state.preview_dims = (frame.width, frame.height);
                state.rendered_preview_ms = Some(next_ms);
            }
        } else if let Some(st) = &state.stream {
            if let Some(pf) = st.try_recv_latest() {
                state.preview_pixels.set(pf.frame.width, pf.frame.height, pf.frame.rgba.clone());
                state.preview_dims = (pf.frame.width, pf.frame.height);
                state.rendered_preview_ms = Some(pf.pts_ms);
                dirty = true;
            }
            if next_ms < prev_ms || next_ms.saturating_sub(prev_ms) > 250 {
                restart_stream_at = Some(next_ms);
            }
        }
    }
    if let Some(ms) = restart_stream_at
        && let Some((path, media)) = state
            .session
            .as_ref()
            .map(|s| (s.media.path.clone(), s.media.clone()))
    {
        state.stop_stream();
        if let Ok(st) =
            VideoPlaybackStream::start(&path, &media, ms, STAGE_MAX_W, STAGE_MAX_H)
        {
            state.stream = Some(st);
        }
    }
    if need_frame_tick {
        tx.wake_after(Duration::from_millis(16));
    }

    dirty
}

pub fn on_key(state: &mut TrimState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    tx.instant();
    match &ev.key {
        Key::Escape => {
            if let Some(sess) = &mut state.session {
                sess.playing = false;
            }
            state.stop_stream();
            tx.close_window();
            true
        }
        Key::Enter => {
            state.start_export(false);
            true
        }
        Key::Command('z') if ev.mods.shift => {
            let changed = state.session.as_mut().is_some_and(TrimSession::redo);
            if changed {
                state.pause_and_request_preview(true);
            }
            changed
        }
        Key::Command('z') => {
            let changed = state.session.as_mut().is_some_and(TrimSession::undo);
            if changed {
                state.pause_and_request_preview(true);
            }
            changed
        }
        Key::Command('y') => {
            let changed = state.session.as_mut().is_some_and(TrimSession::redo);
            if changed {
                state.pause_and_request_preview(true);
            }
            changed
        }
        Key::Left => {
            let step = if ev.mods.shift { -10 } else { -1 };
            if let Some(sess) = &mut state.session {
                sess.step_frames(step);
            }
            state.pause_and_request_preview(true);
            true
        }
        Key::Right => {
            let step = if ev.mods.shift { 10 } else { 1 };
            if let Some(sess) = &mut state.session {
                sess.step_frames(step);
            }
            state.pause_and_request_preview(true);
            true
        }
        Key::Home => {
            if let Some(sess) = &mut state.session {
                let i = sess.in_ms;
                sess.set_playhead(i);
            }
            state.pause_and_request_preview(true);
            true
        }
        Key::End => {
            if let Some(sess) = &mut state.session {
                let o = sess.out_ms;
                sess.set_playhead(o);
            }
            state.pause_and_request_preview(true);
            true
        }
        Key::Delete | Key::Backspace => {
            if let Some(sess) = &mut state.session
                && let Some(id) = sess.selected_cut
            {
                sess.remove_cut(id);
                return true;
            }
            false
        }
        Key::Text(ch) if !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt => match ch.as_str() {
            " " => {
                state.toggle_play();
                true
            }
            "i" | "I" => {
                if let Some(sess) = &mut state.session {
                    let p = sess.playhead_ms;
                    sess.set_in(p);
                }
                true
            }
            "o" | "O" => {
                if let Some(sess) = &mut state.session {
                    let p = sess.playhead_ms;
                    sess.set_out(p);
                }
                true
            }
            "x" | "X" => {
                if let Some(sess) = &mut state.session {
                    sess.add_cut_at_playhead(None);
                }
                true
            }
            "l" | "L" => {
                if let Some(sess) = &mut state.session {
                    sess.looping = !sess.looping;
                }
                true
            }
            "m" | "M" => {
                if let Some(sess) = &mut state.session {
                    sess.mute_audio = !sess.mute_audio;
                }
                true
            }
            _ => false,
        },
        _ => false,
    }
}

fn mini_btn(
    key: impl Into<String>,
    label: impl Into<String>,
    tip: &'static str,
    active: bool,
    disabled: bool,
    p: Palette,
    on_press: impl Fn(&mut TrimState, &mut Tx) + 'static,
) -> El {
    let fg = if disabled {
        p.separator
    } else if active {
        p.stormlight
    } else {
        p.ink
    };
    row()
        .key(key)
        .role("button")
        .help(tip)
        .h(26.0)
        .px(8.0)
        .gap(4.0)
        .center()
        .radius(theme::RADIUS_CONTROL)
        .fill(if active { p.active } else { p.surface })
        .hover(if disabled { p.surface } else { p.raised })
        .border(1.0, if active { p.stormlight } else { p.border })
        .cursor(if disabled {
            Cursor::Default
        } else {
            Cursor::Pointer
        })
        .on_press_tx(on_press)
        .child(text(label).font(theme::LABEL).color(fg))
}

fn icon_btn(
    key: &'static str,
    tip: &'static str,
    ic: &'static rune::Icon,
    active: bool,
    disabled: bool,
    p: Palette,
    on_press: impl Fn(&mut TrimState, &mut Tx) + 'static,
) -> El {
    let fg = if disabled {
        p.separator
    } else if active {
        p.stormlight
    } else {
        p.ink
    };
    row()
        .key(key)
        .role("button")
        .help(tip)
        .size(26.0, 26.0)
        .center()
        .radius(theme::RADIUS_CONTROL)
        .fill(if active { p.active } else { p.surface })
        .hover(if disabled { p.surface } else { p.raised })
        .border(1.0, if active { p.stormlight } else { p.border })
        .cursor(if disabled {
            Cursor::Default
        } else {
            Cursor::Pointer
        })
        .on_press_tx(on_press)
        .child(icon(ic, 13.0).color(fg))
}

pub fn view(state: &TrimState, cx: &mut Cx<TrimState>) -> El {
    let dark = state.dark.unwrap_or_else(|| cx.system_dark());
    let p = theme::palette(dark);

    let Some(sess) = &state.session else {
        let msg = state
            .error
            .as_deref()
            .or(state.status.as_deref())
            .unwrap_or("Drop an MP4, MOV, WebM, or GIF file here to trim");
        return col()
            .key("trim-empty")
            .w_full()
            .h_full()
            .fill(p.page)
            .on_drop_files(|s: &mut TrimState, paths, tx| {
                tx.instant();
                if let Some(first) = paths.first() {
                    s.open_file(first.clone());
                }
            })
            .center()
            .gap(12.0)
            .child(icon(&theme::ICON_TRIM, 28.0).color(p.stormlight))
            .child(text(msg).font(theme::LABEL).color(if state.error.is_some() {
                p.danger
            } else {
                p.ink_muted
            }));
    };

    let media = &sess.media;
    let file_name = media
        .path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("clip");
    let kind_badge = if media.kind == TrimMediaKind::Gif {
        "GIF"
    } else {
        "MP4"
    };
    let meta_str = format!(
        "{}×{} · {:.0} fps · {}",
        media.width,
        media.height,
        media.fps.round().max(1.0),
        TrimSession::format_timecode(media.duration_ms)
    );

    let header = row()
        .key("trim-header")
        .w_full()
        .h(42.0)
        .px(14.0)
        .gap(8.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], p.separator)
        .child(icon(&theme::ICON_TRIM, 15.0).color(p.stormlight))
        .child(text(file_name).font(theme::HEADING).color(p.ink))
        .child(
            row()
                .h(18.0)
                .px(6.0)
                .center()
                .radius(theme::RADIUS_KEYCAP)
                .fill(p.active)
                .child(text(kind_badge).font(theme::KEYCAP).color(p.stormlight)),
        )
        .child(text(meta_str).font(theme::MONO_READOUT).color(p.ink_muted))
        .child(spacer())
        .child(icon_btn(
            "trim-undo",
            "Undo edit (Ctrl+Z)",
            &theme::ICON_UNDO,
            false,
            !sess.can_undo(),
            p,
            |s, tx| {
                tx.instant();
                if let Some(sess) = &mut s.session {
                    sess.undo();
                }
                s.pause_and_request_preview(true);
            },
        ))
        .child(icon_btn(
            "trim-redo",
            "Redo edit (Ctrl+Y)",
            &theme::ICON_REDO,
            false,
            !sess.can_redo(),
            p,
            |s, tx| {
                tx.instant();
                if let Some(sess) = &mut s.session {
                    sess.redo();
                }
                s.pause_and_request_preview(true);
            },
        ))
        .child(icon_btn(
            "trim-reset",
            "Reset In/Out & cuts",
            &theme::ICON_RESET,
            false,
            !sess.has_timeline_edits(),
            p,
            |s, tx| {
                tx.instant();
                if let Some(sess) = &mut s.session {
                    sess.reset();
                }
                s.pause_and_request_preview(true);
            },
        ));

    let stage = el()
        .key("trim-stage")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .padding(12.0)
        .fill(Color {
            r: 0.035,
            g: 0.04,
            b: 0.05,
            a: 1.0,
        })
        .child(
            el().key("trim-preview")
                .w_full()
                .h_full()
                .pixels_fit(&state.preview_pixels, SurfaceFit::Fit),
        )
        .child(
            row()
                .key("trim-stage-time")
                .pin(None, Some(10.0), Some(14.0), None)
                .h(22.0)
                .px(8.0)
                .center()
                .radius(theme::RADIUS_CONTROL)
                .fill(p.surface.alpha(0.88))
                .border(1.0, p.border)
                .child(
                    text(TrimSession::format_timecode(sess.playhead_ms))
                        .font(theme::MONO_READOUT)
                        .color(p.ink),
                ),
        );

    let mut transport = row()
        .key("trim-transport")
        .w_full()
        .h(38.0)
        .px(14.0)
        .gap(5.0)
        .center_y()
        .border_sides([1.0, 0.0, 0.0, 0.0], p.separator)
        .child(icon_btn(
            "trim-play",
            "Play / Pause (Space)",
            if sess.playing {
                &theme::ICON_PAUSE
            } else {
                &theme::ICON_PLAY
            },
            sess.playing,
            false,
            p,
            |s, tx| {
                tx.instant();
                s.toggle_play();
            },
        ))
        .child(mini_btn(
            "trim-step-back",
            "-1f",
            "Step back 1 frame (Left)",
            false,
            false,
            p,
            |s, tx| {
                tx.instant();
                if let Some(sess) = &mut s.session {
                    sess.step_frames(-1);
                }
                s.pause_and_request_preview(true);
            },
        ))
        .child(mini_btn(
            "trim-step-fwd",
            "+1f",
            "Step forward 1 frame (Right)",
            false,
            false,
            p,
            |s, tx| {
                tx.instant();
                if let Some(sess) = &mut s.session {
                    sess.step_frames(1);
                }
                s.pause_and_request_preview(true);
            },
        ))
        .child(el().w(1.0).h(16.0).fill(p.separator))
        .child(mini_btn(
            "trim-set-in",
            "Set In [I]",
            "Trim start to playhead",
            false,
            false,
            p,
            |s, tx| {
                tx.instant();
                if let Some(sess) = &mut s.session {
                    let pos = sess.playhead_ms;
                    sess.set_in(pos);
                }
            },
        ))
        .child(mini_btn(
            "trim-set-out",
            "Set Out [O]",
            "Trim end to playhead",
            false,
            false,
            p,
            |s, tx| {
                tx.instant();
                if let Some(sess) = &mut s.session {
                    let pos = sess.playhead_ms;
                    sess.set_out(pos);
                }
            },
        ))
        .child(
            row()
                .key("trim-cut-mid")
                .role("button")
                .label("Cut [X]")
                .h(26.0)
                .px(8.0)
                .gap(4.0)
                .center()
                .radius(theme::RADIUS_CONTROL)
                .fill(if !sess.cuts.is_empty() { p.active } else { p.well })
                .hover(p.raised)
                .border(1.0, if !sess.cuts.is_empty() { p.stormlight } else { p.border })
                .cursor(Cursor::Pointer)
                .help("Cut out middle section around playhead")
                .on_press_tx(|s: &mut TrimState, tx| {
                    tx.instant();
                    if let Some(sess) = &mut s.session {
                        sess.add_cut_at_playhead(None);
                    }
                })
                .child(icon(&theme::ICON_SCISSORS, 12.0).color(if !sess.cuts.is_empty() {
                    p.stormlight
                } else {
                    p.ink
                }))
                .child(text("Cut [X]").font(theme::KEYCAP).color(p.ink)),
        )
        .child(icon_btn(
            "trim-loop",
            "Toggle loop preview (L)",
            &theme::ICON_LOOP,
            sess.looping,
            false,
            p,
            |s, tx| {
                tx.instant();
                if let Some(sess) = &mut s.session {
                    sess.looping = !sess.looping;
                }
            },
        ));

    if !sess.cuts.is_empty() {
        for cut in &sess.cuts {
            let cid = cut.id;
            let lbl = format!("Cut {:.1}s ×", cut.duration_ms() as f64 / 1000.0);
            transport = transport.child(
                row()
                    .key(format!("trim-cut-chip-{cid}"))
                    .role("button")
                    .help("Click to remove this cut span")
                    .h(22.0)
                    .px(6.0)
                    .center()
                    .radius(theme::RADIUS_KEYCAP)
                    .fill(p.danger.alpha(0.18))
                    .border(1.0, p.danger)
                    .cursor(Cursor::Pointer)
                    .on_press_tx(move |s: &mut TrimState, tx| {
                        tx.instant();
                        if let Some(sess) = &mut s.session {
                            sess.remove_cut(cid);
                        }
                    })
                    .child(text(lbl).font(theme::KEYCAP).color(p.danger)),
            );
        }
    }

    transport = transport.child(spacer()).child(
        text(format!(
            "In {} · Out {} · Kept {}",
            TrimSession::format_timecode(sess.in_ms),
            TrimSession::format_timecode(sess.out_ms),
            TrimSession::format_timecode(sess.kept_duration_ms()),
        ))
        .font(theme::MONO_READOUT)
        .color(p.ink),
    );

    let track_w = cx
        .window_layout("trim-timeline")
        .map(|r| r[2].max(240.0))
        .unwrap_or(TRIM_SIZE.0 - 28.0);
    let dur = media.duration_ms.max(1);
    let in_frac = TrimSession::ms_to_frac(sess.in_ms, dur);
    let out_frac = TrimSession::ms_to_frac(sess.out_ms, dur);
    let play_frac = TrimSession::ms_to_frac(sess.playhead_ms, dur);
    let in_x = in_frac * track_w;
    let out_x = out_frac * track_w;
    let play_x = play_frac * track_w;

    let mut strip_row = row().w_full().h_full().gap(1.0);
    if state.filmstrip.is_empty() {
        strip_row = strip_row.child(el().w_full().h_full().fill(p.well));
    } else {
        for (i, thumb) in state.filmstrip.iter().enumerate() {
            strip_row = strip_row.child(
                el().key(format!("thumb-{i}"))
                    .grow(1.0)
                    .h_full()
                    .pixels_fit(thumb, SurfaceFit::Fill),
            );
        }
    }

    let timeline_cursor = match state.drag_mode {
        TimelineDrag::InHandle
        | TimelineDrag::OutHandle
        | TimelineDrag::CutStart { .. }
        | TimelineDrag::CutEnd { .. } => Cursor::ResizeColumn,
        TimelineDrag::CutMove { .. } => Cursor::Grabbing,
        TimelineDrag::Playhead => Cursor::ResizeColumn,
        TimelineDrag::None => match state.hover_zone {
            TimelineHover::InHandle
            | TimelineHover::OutHandle
            | TimelineHover::CutStart(_)
            | TimelineHover::CutEnd(_) => Cursor::ResizeColumn,
            TimelineHover::CutMove(_) => Cursor::Grab,
            TimelineHover::Scrub | TimelineHover::None => Cursor::Pointer,
        },
    };

    let mut timeline = el()
        .key("trim-timeline")
        .w_full()
        .h(TIMELINE_H)
        .radius(theme::RADIUS_CONTROL)
        .fill(p.well)
        .border(1.0, p.border)
        .clip_rounded(theme::RADIUS_CONTROL)
        .cursor(timeline_cursor)
        .on_pointer_move_local(|s: &mut TrimState, ev, tx| {
            let next = s
                .session
                .as_ref()
                .map(|sess| hit_test_timeline(sess, ev.x, ev.w.max(1.0)))
                .unwrap_or(TimelineHover::None);
            if next != s.hover_zone {
                s.hover_zone = next;
                tx.instant();
            } else {
                tx.live_only();
            }
        })
        .on_drag(|s: &mut TrimState, d, tx| {
            tx.instant();
            let track_w = d.w.max(1.0);
            let dur = s
                .session
                .as_ref()
                .map(|ss| ss.media.duration_ms.max(1))
                .unwrap_or(1);
            let ms = TrimSession::px_to_ms(d.x, 0.0, track_w, dur);
            match d.phase {
                Phase::Down => {
                    let mut was_cut_drag = false;
                    if let Some(sess) = &mut s.session {
                        match hit_test_timeline(sess, d.x, track_w) {
                            TimelineHover::InHandle => {
                                s.drag_mode = TimelineDrag::InHandle;
                                sess.begin_edit();
                            }
                            TimelineHover::OutHandle => {
                                s.drag_mode = TimelineDrag::OutHandle;
                                sess.begin_edit();
                            }
                            TimelineHover::CutStart(id) => {
                                was_cut_drag = true;
                                s.drag_mode = TimelineDrag::CutStart { id };
                                sess.selected_cut = Some(id);
                                sess.begin_edit();
                            }
                            TimelineHover::CutEnd(id) => {
                                was_cut_drag = true;
                                s.drag_mode = TimelineDrag::CutEnd { id };
                                sess.selected_cut = Some(id);
                                sess.begin_edit();
                            }
                            TimelineHover::CutMove(id) => {
                                was_cut_drag = true;
                                let grab_offset_ms = sess
                                    .cuts
                                    .iter()
                                    .find(|c| c.id == id)
                                    .map(|c| ms.saturating_sub(c.start_ms))
                                    .unwrap_or(0);
                                s.drag_mode = TimelineDrag::CutMove { id, grab_offset_ms };
                                sess.selected_cut = Some(id);
                                sess.begin_edit();
                            }
                            TimelineHover::Scrub | TimelineHover::None => {
                                s.drag_mode = TimelineDrag::Playhead;
                                sess.selected_cut = None;
                                sess.set_playhead(ms);
                            }
                        }
                    }
                    if !was_cut_drag {
                        s.pause_and_request_preview(false);
                    }
                }
                Phase::Move => {
                    if let Some(sess) = &mut s.session {
                        match s.drag_mode {
                            TimelineDrag::InHandle => {
                                sess.set_in_live(ms);
                                let pos = sess.in_ms;
                                sess.set_playhead(pos);
                            }
                            TimelineDrag::OutHandle => {
                                sess.set_out_live(ms);
                                let pos = sess.out_ms;
                                sess.set_playhead(pos);
                            }
                            TimelineDrag::CutStart { id } => {
                                if let Some(pos) = sess.set_cut_start_live(id, ms) {
                                    sess.set_playhead(pos);
                                }
                            }
                            TimelineDrag::CutEnd { id } => {
                                if let Some(pos) = sess.set_cut_end_live(id, ms) {
                                    sess.set_playhead(pos);
                                }
                            }
                            TimelineDrag::CutMove { id, grab_offset_ms } => {
                                let target_start = ms.saturating_sub(grab_offset_ms);
                                if let Some((s_ms, _)) = sess.move_cut_live(id, target_start) {
                                    sess.set_playhead(s_ms);
                                }
                            }
                            TimelineDrag::Playhead | TimelineDrag::None => {
                                sess.set_playhead(ms);
                            }
                        }
                    }
                    s.pause_and_request_preview(false);
                }
                Phase::Up => {
                    let finish_cut = matches!(
                        s.drag_mode,
                        TimelineDrag::CutStart { .. }
                            | TimelineDrag::CutEnd { .. }
                            | TimelineDrag::CutMove { .. }
                    );
                    if finish_cut && let Some(sess) = &mut s.session {
                        sess.finish_cut_edit();
                    }
                    s.drag_mode = TimelineDrag::None;
                    s.pause_and_request_preview(true);
                }
            }
        })
        .child(strip_row);

    if in_x > 1.0 {
        timeline = timeline.child(
            el().key("trim-veil-left")
                .pin(Some(0.0), Some(0.0), None, Some(0.0))
                .w(in_x)
                .fill(Color {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.65,
                }),
        );
    }
    if out_x < track_w - 1.0 {
        timeline = timeline.child(
            el().key("trim-veil-right")
                .pin(Some(out_x), Some(0.0), Some(0.0), Some(0.0))
                .fill(Color {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.65,
                }),
        );
    }

    for cut in &sess.cuts {
        let cx0 = TrimSession::ms_to_frac(cut.start_ms, dur) * track_w;
        let cx1 = TrimSession::ms_to_frac(cut.end_ms, dur) * track_w;
        let cw = (cx1 - cx0).max(4.0);
        let selected = sess.selected_cut == Some(cut.id);
        let mut band = el()
            .key(format!("trim-cut-band-{}", cut.id))
            .pin(Some(cx0), Some(0.0), None, Some(0.0))
            .w(cw)
            .fill(p.danger.alpha(if selected { 0.48 } else { 0.36 }))
            .border(if selected { 1.5 } else { 1.0 }, p.danger)
            .child(
                el().key(format!("trim-cut-l-{}", cut.id))
                    .pin(Some(0.0), Some(0.0), None, Some(0.0))
                    .w(4.0)
                    .fill(p.danger),
            )
            .child(
                el().key(format!("trim-cut-r-{}", cut.id))
                    .pin(None, Some(0.0), Some(0.0), Some(0.0))
                    .w(4.0)
                    .fill(p.danger),
            );
        if cw >= 42.0 {
            let cut_lbl = format!("-{:.1}s", cut.duration_ms() as f64 / 1000.0);
            band = band.child(
                row()
                    .w_full()
                    .h_full()
                    .center()
                    .child(text(cut_lbl).font(theme::KEYCAP).color(p.ink)),
            );
        }
        timeline = timeline.child(band);
    }

    timeline = timeline
        .child(
            el().key("trim-active-span")
                .pin(Some(in_x), Some(0.0), None, Some(0.0))
                .w((out_x - in_x).max(4.0))
                .border(2.0, p.stormlight),
        )
        .child(
            el().key("trim-handle-in")
                .pin(Some((in_x - 4.0).max(0.0)), Some(0.0), None, Some(0.0))
                .w(8.0)
                .radius(2.0)
                .fill(p.stormlight),
        )
        .child(
            el().key("trim-handle-out")
                .pin(
                    Some((out_x - 4.0).min(track_w - 8.0)),
                    Some(0.0),
                    None,
                    Some(0.0),
                )
                .w(8.0)
                .radius(2.0)
                .fill(p.stormlight),
        )
        .child(
            el().key("trim-playhead")
                .pin(
                    Some(play_x.clamp(0.0, track_w - 2.0)),
                    Some(0.0),
                    None,
                    Some(0.0),
                )
                .w(2.0)
                .fill(Color {
                    r: 0.98,
                    g: 0.98,
                    b: 0.99,
                    a: 0.96,
                }),
        );

    let timeline_box = row()
        .w_full()
        .px(14.0)
        .py(8.0)
        .center()
        .child(timeline);

    let out_fmt = sess.resolved_output_format();
    let mut footer = row()
        .key("trim-footer")
        .w_full()
        .h(48.0)
        .px(14.0)
        .gap(6.0)
        .center_y()
        .border_sides([1.0, 0.0, 0.0, 0.0], p.separator)
        .child(mini_btn(
            "trim-fmt-mp4",
            "MP4",
            "Export trimmed clip as MP4 video",
            out_fmt == TrimMediaKind::Video,
            false,
            p,
            |s, tx| {
                tx.instant();
                if let Some(sess) = &mut s.session {
                    sess.set_export_format(TrimExportFormat::Mp4);
                }
            },
        ))
        .child(mini_btn(
            "trim-fmt-gif",
            "GIF",
            "Export trimmed clip as 2-pass palette GIF",
            out_fmt == TrimMediaKind::Gif,
            false,
            p,
            |s, tx| {
                tx.instant();
                if let Some(sess) = &mut s.session {
                    sess.set_export_format(TrimExportFormat::Gif);
                }
            },
        ))
        .child(el().w(1.0).h(16.0).fill(p.separator));

    if out_fmt == TrimMediaKind::Video {
        let copy_ok = sess.cuts.is_empty() && media.kind == TrimMediaKind::Video;
        footer = footer
            .child(mini_btn(
                "trim-qual-copy",
                "Fast Copy",
                "Instant stream-copy trim with zero re-encode (keyframe aligned)",
                sess.quality == TrimQualityMode::FastCopy && copy_ok,
                !copy_ok,
                p,
                move |s, tx| {
                    tx.instant();
                    if copy_ok && let Some(sess) = &mut s.session {
                        sess.quality = TrimQualityMode::FastCopy;
                    }
                },
            ))
            .child(mini_btn(
                "trim-qual-acc",
                "Accurate",
                "Frame-accurate H.264 re-encode (required when cutting middle spans)",
                sess.quality == TrimQualityMode::Accurate || !copy_ok,
                false,
                p,
                |s, tx| {
                    tx.instant();
                    if let Some(sess) = &mut s.session {
                        sess.quality = TrimQualityMode::Accurate;
                    }
                },
            ))
            .child(icon_btn(
                "trim-mute",
                "Mute audio track (M)",
                if sess.mute_audio {
                    &theme::ICON_VOLUME_OFF
                } else {
                    &theme::ICON_VOLUME
                },
                sess.mute_audio,
                !media.has_audio,
                p,
                |s, tx| {
                    tx.instant();
                    if let Some(sess) = &mut s.session {
                        sess.mute_audio = !sess.mute_audio;
                    }
                },
            ));
    } else {
        for fps in [10u32, 15, 24] {
            footer = footer.child(mini_btn(
                format!("trim-gif-fps-{fps}"),
                format!("{fps}fps"),
                "GIF frame rate",
                sess.gif_fps == fps,
                false,
                p,
                move |s, tx| {
                    tx.instant();
                    if let Some(sess) = &mut s.session {
                        sess.set_gif_fps(fps);
                    }
                },
            ));
        }
        for (mw, lbl) in [(0u32, "Orig W"), (720, "720px"), (480, "480px")] {
            footer = footer.child(mini_btn(
                format!("trim-gif-w-{mw}"),
                lbl,
                "Maximum GIF width",
                sess.gif_max_width == mw,
                false,
                p,
                move |s, tx| {
                    tx.instant();
                    if let Some(sess) = &mut s.session {
                        sess.set_gif_max_width(mw);
                    }
                },
            ));
        }
    }

    let status_lbl = state
        .error
        .as_deref()
        .or(state.status.as_deref())
        .unwrap_or("");
    let status_color = if state.error.is_some() {
        p.danger
    } else {
        p.ink_muted
    };

    footer = footer
        .child(spacer())
        .child(text(status_lbl).font(theme::MONO_READOUT).color(status_color))
        .child(mini_btn(
            "trim-replace",
            "Replace",
            "Overwrite original file atomically",
            false,
            state.exporting,
            p,
            |s, tx| {
                tx.instant();
                s.start_export(true);
            },
        ))
        .child(
            row()
                .key("trim-export")
                .role("button")
                .label("Export Trimmed")
                .help("Save new trimmed copy (-trimmed)")
                .h(28.0)
                .px(12.0)
                .gap(5.0)
                .center()
                .radius(theme::RADIUS_CONTROL)
                .fill(p.stormlight)
                .cursor(Cursor::Pointer)
                .on_press_tx(|s: &mut TrimState, tx| {
                    tx.instant();
                    s.start_export(false);
                })
                .child(icon(&theme::ICON_SAVE, 13.0).color(p.on_stormlight))
                .child(
                    text(if state.exporting {
                        "Exporting…"
                    } else {
                        "Export Trimmed"
                    })
                    .font(theme::LABEL)
                    .color(p.on_stormlight),
                ),
        );

    col()
        .key("trim-root")
        .w_full()
        .h_full()
        .fill(p.surface)
        .on_drop_files(|s: &mut TrimState, paths, tx| {
            tx.instant();
            if let Some(first) = paths.first() {
                s.open_file(first.clone());
            }
        })
        .child(header)
        .child(stage)
        .child(transport)
        .child(timeline_box)
        .child(footer)
}

#[cfg(test)]
mod tests {
    use rune::{Env, Mods, Runtime};
    use veil_core::Rgba8;

    use super::*;

    fn mock_frame(w: u32, h: u32, c: Rgba8) -> Arc<CaptureFrame> {
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..(w * h) {
            rgba.extend_from_slice(&[c.r, c.g, c.b, c.a]);
        }
        Arc::new(CaptureFrame::new(w, h, rgba).unwrap())
    }

    #[test]
    fn trimmer_controls_shortcuts_timeline_and_format_switch_work_headless() {
        let mut state = TrimState::default();
        let media = MediaInfo {
            path: PathBuf::from("/tmp/recording.mp4"),
            kind: TrimMediaKind::Video,
            duration_ms: 8_000,
            width: 1280,
            height: 720,
            fps: 60.0,
            frame_count: 480,
            has_audio: true,
            codec: "h264".into(),
            file_size_bytes: 1_500_000,
        };
        let thumbs = (0..6)
            .map(|i| mock_frame(80, 46, Rgba8::rgb(40 + i * 25, 90, 140)))
            .collect();
        state.load_mock(
            media,
            mock_frame(320, 180, Rgba8::rgb(24, 28, 36)),
            thumbs,
            |s| {
                s.set_playhead(2_000);
            },
        );

        let mut rt = Runtime::new(
            state,
            view,
            TRIM_SIZE,
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        rt.on_key = Some(on_key);
        rt.poll = Some(poll);
        rt.frame(0.0);

        assert!(rt.find("trim-header").is_some());
        assert!(rt.find("trim-timeline").is_some());
        assert!(rt.find("trim-export").is_some());

        // Set In (`I`) at 2000ms, step forward, Set Out (`O`) at ~6000ms, Cut (`X`).
        rt.key(KeyEvent {
            key: Key::Text("i".into()),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        rt.state.session.as_mut().unwrap().set_playhead(6_000);
        rt.key(KeyEvent {
            key: Key::Text("o".into()),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        rt.state.session.as_mut().unwrap().set_playhead(4_000);
        rt.key(KeyEvent {
            key: Key::Text("x".into()),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        let sess = rt.state.session.as_ref().unwrap();
        assert_eq!(sess.in_ms, 2_000);
        assert_eq!(sess.out_ms, 6_000);
        assert_eq!(sess.cuts.len(), 1);
        assert!(rt.find("trim-cut-chip-1").is_some());

        // Undo & Redo.
        rt.key(KeyEvent {
            key: Key::Command('z'),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert!(rt.state.session.as_ref().unwrap().cuts.is_empty());
        rt.key(KeyEvent {
            key: Key::Command('y'),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert_eq!(rt.state.session.as_ref().unwrap().cuts.len(), 1);

        // Drag cut start handle, end handle, and middle body directly on the timeline.
        let (tl_cx, mid_y) = rt.find("trim-timeline").unwrap();
        let tlw = TRIM_SIZE.0 - 28.0;
        let tlx = tl_cx - tlw * 0.5;
        let dur_ms = 8_000u64;
        let c_start_before = rt.state.session.as_ref().unwrap().cuts[0].start_ms;
        let c_end_before = rt.state.session.as_ref().unwrap().cuts[0].end_ms;
        let cx0 = tlx + TrimSession::ms_to_frac(c_start_before, dur_ms) * tlw;
        let cx1 = tlx + TrimSession::ms_to_frac(c_end_before, dur_ms) * tlw;

        // Drag left handle left by 500ms worth of pixels.
        let left_target_x = tlx + TrimSession::ms_to_frac(c_start_before - 500, dur_ms) * tlw;
        rt.pointer_down(cx0, mid_y);
        rt.pointer_move(left_target_x, mid_y);
        rt.pointer_up(left_target_x, mid_y);
        rt.frame(0.0);
        assert!(rt.state.session.as_ref().unwrap().cuts[0].start_ms < c_start_before);

        // Drag right handle right by 500ms worth of pixels.
        let right_target_x = tlx + TrimSession::ms_to_frac(c_end_before + 500, dur_ms) * tlw;
        rt.pointer_down(cx1, mid_y);
        rt.pointer_move(right_target_x, mid_y);
        rt.pointer_up(right_target_x, mid_y);
        rt.frame(0.0);
        assert!(rt.state.session.as_ref().unwrap().cuts[0].end_ms > c_end_before);

        // Drag middle body right while preserving duration.
        let c_now = rt.state.session.as_ref().unwrap().cuts[0];
        let old_dur = c_now.duration_ms();
        let c_mid_x = tlx
            + TrimSession::ms_to_frac((c_now.start_ms + c_now.end_ms) / 2, dur_ms) * tlw;
        let shift_px = TrimSession::ms_to_frac(400, dur_ms) * tlw;
        rt.pointer_down(c_mid_x, mid_y);
        rt.pointer_move(c_mid_x + shift_px, mid_y);
        rt.pointer_up(c_mid_x + shift_px, mid_y);
        rt.frame(0.0);
        let c_moved = rt.state.session.as_ref().unwrap().cuts[0];
        assert!(c_moved.start_ms > c_now.start_ms);
        assert!((c_moved.duration_ms() as i64 - old_dur as i64).abs() <= 30);

        // Switch format to GIF (`trim-fmt-gif`).
        let (gx, gy) = rt.find("trim-fmt-gif").unwrap();
        rt.pointer_down(gx, gy);
        rt.pointer_up(gx, gy);
        rt.frame(0.0);
        assert_eq!(
            rt.state.session.as_ref().unwrap().resolved_output_format(),
            TrimMediaKind::Gif
        );
        assert!(rt.find("trim-gif-fps-15").is_some());

        // Space starts playback cleanly.
        rt.key(KeyEvent {
            key: Key::Text(" ".into()),
            mods: Mods::default(),
        });
        rt.frame(0.05);
        assert!(rt.state.session.as_ref().unwrap().playing);
        assert!(rt.live_only_warnings().is_empty());
    }
}
