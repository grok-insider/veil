//! Discreet post-capture toast overlay (`veil-toast`): shows thumbnail, status
//! readout, and quick `Pin` / `Close` buttons, then hides automatically.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rune::{Cursor, Cx, El, Pixels, SurfaceFit, Tx, col, el, icon, row, text};
use veil_core::CaptureFrame;

use crate::theme;

pub const TOAST_NAMESPACE: &str = "veil-toast";
pub const TOAST_SIZE: (f32, f32) = (356.0, 72.0);
const AUTO_HIDE: Duration = Duration::from_secs(4);
const AUTO_HIDE_RECORDING: Duration = Duration::from_secs(7);

pub type ToastPinCallback = Arc<dyn Fn(Arc<CaptureFrame>) + Send + Sync>;
pub type ToastTrimCallback = Arc<dyn Fn(PathBuf) + Send + Sync>;
pub type ToastHideCallback = Arc<dyn Fn() + Send + Sync>;

pub struct ToastState {
    pub title: String,
    pub subtitle: String,
    pub frame: Option<Arc<CaptureFrame>>,
    pub thumb: Pixels,
    pub trim_path: Option<PathBuf>,
    pub is_error: bool,
    pub dark: Option<bool>,
    pub expires_at: Option<Instant>,
    pub on_pin: Option<ToastPinCallback>,
    pub on_trim: Option<ToastTrimCallback>,
    pub on_hide: Option<ToastHideCallback>,
}

impl Default for ToastState {
    fn default() -> Self {
        Self {
            title: String::new(),
            subtitle: String::new(),
            frame: None,
            thumb: Pixels::new(),
            trim_path: None,
            is_error: false,
            dark: None,
            expires_at: None,
            on_pin: None,
            on_trim: None,
            on_hide: None,
        }
    }
}

impl ToastState {
    pub fn show_capture(
        &mut self,
        title: impl Into<String>,
        subtitle: impl Into<String>,
        frame: Option<Arc<CaptureFrame>>,
        is_error: bool,
        on_pin: Option<ToastPinCallback>,
        on_hide: Option<ToastHideCallback>,
    ) {
        self.title = title.into();
        self.subtitle = subtitle.into();
        self.is_error = is_error;
        self.trim_path = None;
        self.on_pin = on_pin;
        self.on_trim = None;
        self.on_hide = on_hide;
        self.expires_at = Some(Instant::now() + AUTO_HIDE);
        if let Some(ref f) = frame {
            let (tw, th, rgba) = downsample_thumb(f, 104, 104);
            self.thumb.set(tw, th, rgba);
        } else {
            self.thumb = Pixels::new();
        }
        self.frame = frame;
    }

    pub fn set_trim(&mut self, path: PathBuf, on_trim: ToastTrimCallback) {
        self.trim_path = Some(path);
        self.on_trim = Some(on_trim);
        self.expires_at = Some(Instant::now() + AUTO_HIDE_RECORDING);
    }

    pub fn clear(&mut self) {
        let had_frame = self.frame.take().is_some();
        self.thumb = Pixels::new();
        self.trim_path = None;
        self.expires_at = None;
        self.on_pin = None;
        self.on_trim = None;
        self.on_hide = None;
        if had_frame {
            crate::startup::trim_heap();
        }
    }
}

fn downsample_thumb(frame: &CaptureFrame, max_w: u32, max_h: u32) -> (u32, u32, Vec<u8>) {
    let scale = (max_w as f32 / frame.width.max(1) as f32)
        .min(max_h as f32 / frame.height.max(1) as f32)
        .min(1.0);
    let tw = ((frame.width as f32 * scale).round() as u32).max(1);
    let th = ((frame.height as f32 * scale).round() as u32).max(1);
    let mut out = vec![0u8; (tw * th * 4) as usize];
    for y in 0..th {
        let sy = ((y as u64 * frame.height as u64) / th as u64) as u32;
        for x in 0..tw {
            let sx = ((x as u64 * frame.width as u64) / tw as u64) as u32;
            let px = frame.sample(sx, sy);
            let idx = (y as usize * tw as usize + x as usize) * 4;
            out[idx..idx + 4].copy_from_slice(&[px.r, px.g, px.b, 255]);
        }
    }
    (tw, th, out)
}

pub fn poll(state: &mut ToastState, _t: f64, tx: &mut Tx) -> bool {
    if let Some(deadline) = state.expires_at {
        let now = Instant::now();
        if now >= deadline {
            state.expires_at = None;
            if let Some(cb) = state.on_hide.clone() {
                cb();
            }
            return true;
        }
        tx.wake_after(deadline.saturating_duration_since(now));
    }
    false
}

pub fn view(state: &ToastState, cx: &mut Cx<ToastState>) -> El {
    let dark = state.dark.unwrap_or_else(|| cx.system_dark());
    let p = theme::palette(dark);
    let accent = if state.is_error {
        p.danger
    } else {
        p.stormlight
    };

    let mut card = row()
        .key("toast-card")
        .w_full()
        .h_full()
        .px(10.0)
        .py(8.0)
        .gap(10.0)
        .center_y()
        .radius(theme::RADIUS_BAR)
        .fill(p.surface)
        .border(1.0, p.border);

    for sh in p.floating() {
        card = card.box_shadow(sh);
    }

    if state.frame.is_some() {
        card = card.child(
            el().key("toast-thumb")
                .size(52.0, 52.0)
                .radius(theme::RADIUS_CONTROL)
                .fill(p.well)
                .border(1.0, p.border)
                .pixels_fit(&state.thumb, SurfaceFit::Fit),
        );
    } else {
        card = card.child(
            el().size(6.0, 6.0)
                .radius(1.0)
                .fill(accent),
        );
    }

    card = card.child(
        col()
            .grow(1.0)
            .gap(2.0)
            .child(text(&state.title).font(theme::LABEL).color(p.ink))
            .child(
                text(&state.subtitle)
                    .font(theme::MONO_READOUT)
                    .color(p.ink_muted),
            ),
    );

    if state.trim_path.is_some() {
        card = card.child(
            row()
                .key("toast-trim")
                .role("button")
                .label("Trim")
                .h(26.0)
                .px(8.0)
                .gap(4.0)
                .center()
                .radius(theme::RADIUS_CONTROL)
                .fill(p.active)
                .hover(p.raised)
                .border(1.0, p.stormlight)
                .cursor(Cursor::Pointer)
                .on_press_tx(|s: &mut ToastState, tx| {
                    tx.instant();
                    if let (Some(cb), Some(path)) = (s.on_trim.clone(), s.trim_path.clone()) {
                        cb(path);
                    }
                    if let Some(hide) = s.on_hide.clone() {
                        hide();
                    }
                })
                .child(icon(&theme::ICON_TRIM, 12.0).color(p.stormlight))
                .child(text("Trim").font(theme::LABEL).color(p.stormlight)),
        );
    }

    if state.frame.is_some() {
        card = card.child(
            row()
                .key("toast-pin")
                .role("button")
                .label("Pin")
                .h(26.0)
                .px(8.0)
                .gap(4.0)
                .center()
                .radius(theme::RADIUS_CONTROL)
                .fill(p.well)
                .hover(p.raised)
                .border(1.0, p.border)
                .cursor(Cursor::Pointer)
                .on_press_tx(|s: &mut ToastState, tx| {
                    tx.instant();
                    if let (Some(cb), Some(frame)) = (s.on_pin.clone(), s.frame.clone()) {
                        cb(frame);
                    }
                    if let Some(hide) = s.on_hide.clone() {
                        hide();
                    }
                })
                .child(icon(&theme::ICON_PIN, 12.0).color(p.ink))
                .child(text("Pin").font(theme::LABEL).color(p.ink)),
        );
    }

    card.child(
        row()
            .key("toast-close")
            .role("button")
            .label("Dismiss")
            .size(24.0, 24.0)
            .center()
            .radius(theme::RADIUS_CONTROL)
            .fill(p.surface)
            .hover(p.raised)
            .cursor(Cursor::Pointer)
            .on_press_tx(|s: &mut ToastState, tx| {
                tx.instant();
                if let Some(hide) = s.on_hide.clone() {
                    hide();
                }
            })
            .child(icon(&theme::ICON_CLOSE, 13.0).color(p.ink_muted)),
    )
}
