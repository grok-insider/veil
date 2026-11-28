//! Compact floating top-center HUD pill (`veil-hud`) shared by:
//! - Live Video / GIF recording (elapsed timer, format/audio badges, Stop button).
//! - Live vertical Scrolling Capture (stitched dimensions, frame count, Done / Cancel).

use std::sync::Arc;
use std::time::Duration;

use rune::{Color, Cursor, Cx, El, Key, KeyEvent, Tx, el, icon, row, text};
use veil_core::{AudioMode, RecordKind, RectF};

use crate::theme;

pub const HUD_NAMESPACE: &str = "veil-hud";
pub const FRAME_NAMESPACE: &str = "veil-frame";
pub const HUD_SIZE: (f32, f32) = (360.0, 38.0);

pub type HudCallback = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum HudMode {
    #[default]
    Hidden,
    Recording {
        kind: RecordKind,
        audio: AudioMode,
        elapsed_secs: u64,
    },
    Scrolling {
        width: u32,
        height: u32,
        frames: usize,
    },
}

#[derive(Default)]
pub struct HudState {
    pub mode: HudMode,
    pub dark: Option<bool>,
    pub on_stop: Option<HudCallback>,
    pub on_cancel: Option<HudCallback>,
    pub on_tick: Option<Arc<dyn Fn() -> Option<HudMode> + Send + Sync>>,
}

impl HudState {
    pub fn show_recording(
        &mut self,
        kind: RecordKind,
        audio: AudioMode,
        on_stop: HudCallback,
        on_tick: Arc<dyn Fn() -> Option<HudMode> + Send + Sync>,
    ) {
        self.mode = HudMode::Recording {
            kind,
            audio,
            elapsed_secs: 0,
        };
        self.on_stop = Some(on_stop);
        self.on_cancel = None;
        self.on_tick = Some(on_tick);
    }

    pub fn show_scrolling(
        &mut self,
        width: u32,
        height: u32,
        on_done: HudCallback,
        on_cancel: HudCallback,
        on_tick: Arc<dyn Fn() -> Option<HudMode> + Send + Sync>,
    ) {
        self.mode = HudMode::Scrolling {
            width,
            height,
            frames: 1,
        };
        self.on_stop = Some(on_done);
        self.on_cancel = Some(on_cancel);
        self.on_tick = Some(on_tick);
    }

    pub fn clear(&mut self) {
        self.mode = HudMode::Hidden;
        self.on_stop = None;
        self.on_cancel = None;
        self.on_tick = None;
    }
}

pub fn poll(state: &mut HudState, _dt: f64, tx: &mut Tx) -> bool {
    if state.mode == HudMode::Hidden {
        return false;
    }
    let mut changed = false;
    if let Some(tick) = &state.on_tick
        && let Some(updated) = tick()
        && updated != state.mode
    {
        state.mode = updated;
        changed = true;
    }
    if state.mode != HudMode::Hidden {
        tx.wake_after(Duration::from_millis(250));
    }
    changed
}

pub fn on_key(state: &mut HudState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    tx.instant();
    match &ev.key {
        Key::Enter => {
            if let Some(cb) = state.on_stop.clone() {
                cb();
                return true;
            }
            false
        }
        Key::Escape => {
            if let Some(cb) = state.on_cancel.clone().or_else(|| state.on_stop.clone()) {
                cb();
                return true;
            }
            false
        }
        _ => false,
    }
}

pub fn view(state: &HudState, cx: &mut Cx<HudState>) -> El {
    let dark = state.dark.unwrap_or_else(|| cx.system_dark());
    let p = theme::palette(dark);

    let inner = match &state.mode {
        HudMode::Hidden => return el().key("hud-empty").size(1.0, 1.0),
        HudMode::Recording {
            kind,
            audio,
            elapsed_secs,
        } => {
            let mins = elapsed_secs / 60;
            let secs = elapsed_secs % 60;
            let timer = format!("{mins:02}:{secs:02}");
            let badge = if *kind == RecordKind::Gif {
                "GIF".to_string()
            } else {
                format!("{} · {}", kind.label(), audio.label())
            };
            row()
                .key("hud-rec")
                .w_full()
                .h_full()
                .px(12.0)
                .gap(8.0)
                .center_y()
                .radius(theme::RADIUS_BAR)
                .fill(p.surface)
                .border(1.0, p.danger)
                .child(el().size(8.0, 8.0).radius(4.0).fill(p.danger))
                .child(text(timer).font(theme::MONO_READOUT).color(p.ink))
                .child(text(badge).font(theme::MONO_READOUT).color(p.ink_muted).grow(1.0))
                .child(
                    row()
                        .key("hud-stop")
                        .role("button")
                        .label("Stop recording")
                        .h(24.0)
                        .px(9.0)
                        .gap(5.0)
                        .center()
                        .radius(theme::RADIUS_CONTROL)
                        .fill(p.danger)
                        .cursor(Cursor::Pointer)
                        .on_press(|s: &mut HudState| {
                            if let Some(cb) = s.on_stop.clone() {
                                cb();
                            }
                        })
                        .child(
                            icon(&theme::ICON_STOP, 11.0).color(Color {
                                r: 1.0,
                                g: 1.0,
                                b: 1.0,
                                a: 1.0,
                            }),
                        )
                        .child(text("Stop").font(theme::LABEL).color(Color {
                            r: 1.0,
                            g: 1.0,
                            b: 1.0,
                            a: 1.0,
                        })),
                )
        }
        HudMode::Scrolling {
            width,
            height,
            frames,
        } => {
            let readout = format!("{width} × {height} · {frames}f");
            row()
                .key("hud-scroll")
                .w_full()
                .h_full()
                .px(12.0)
                .gap(8.0)
                .center_y()
                .radius(theme::RADIUS_BAR)
                .fill(p.surface)
                .border(1.0, p.stormlight)
                .child(el().size(8.0, 8.0).radius(4.0).fill(p.stormlight))
                .child(text("Scroll").font(theme::LABEL).color(p.stormlight))
                .child(text(readout).font(theme::MONO_READOUT).color(p.ink).grow(1.0))
                .child(
                    row()
                        .key("hud-scroll-done")
                        .role("button")
                        .h(24.0)
                        .px(9.0)
                        .center()
                        .radius(theme::RADIUS_CONTROL)
                        .fill(p.stormlight)
                        .cursor(Cursor::Pointer)
                        .on_press(|s: &mut HudState| {
                            if let Some(cb) = s.on_stop.clone() {
                                cb();
                            }
                        })
                        .child(text("Done").font(theme::LABEL).color(p.on_stormlight)),
                )
                .child(
                    row()
                        .key("hud-scroll-cancel")
                        .role("button")
                        .size(24.0, 24.0)
                        .center()
                        .radius(theme::RADIUS_CONTROL)
                        .fill(p.well)
                        .hover(p.raised)
                        .cursor(Cursor::Pointer)
                        .on_press(|s: &mut HudState| {
                            if let Some(cb) = s.on_cancel.clone() {
                                cb();
                            }
                        })
                        .child(icon(&theme::ICON_CLOSE, 12.0).color(p.ink_muted)),
                )
        }
    };

    let mut card = inner;
    for sh in p.floating() {
        card = card.box_shadow(sh);
    }
    card
}

/// Visual accent for the live click-through capture zone outline (`veil-frame`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FrameKind {
    #[default]
    Recording,
    Scrolling,
}

/// Click-through fullscreen frame overlay showing the exact region being recorded or
/// scroll-captured. Draws strictly OUTSIDE `rect` (2 px outward) so the border itself
/// is never captured inside the recorded MP4/GIF or stitched screenshot.
#[derive(Default)]
pub struct FrameState {
    pub rect: Option<RectF>,
    pub kind: FrameKind,
    pub dark: Option<bool>,
}

impl FrameState {
    pub fn show(&mut self, rect: RectF, kind: FrameKind) {
        self.rect = Some(rect);
        self.kind = kind;
    }

    pub fn clear(&mut self) {
        self.rect = None;
    }
}

pub fn frame_view(state: &FrameState, cx: &mut Cx<FrameState>) -> El {
    let Some(r) = state.rect.filter(|r| !r.is_empty()) else {
        return el().key("frame-empty").w_full().h_full();
    };
    let dark = state.dark.unwrap_or_else(|| cx.system_dark());
    let p = theme::palette(dark);
    let accent = match state.kind {
        FrameKind::Recording => p.danger,
        FrameKind::Scrolling => p.stormlight,
    };

    // Place the 2 px border strictly OUTSIDE `(r.x, r.y, r.w, r.h)` so `wf-recorder -g`
    // and scrolling `crop_frame` record clean pixels with zero border contamination.
    let pad = 2.0f32;
    let bx = (r.x - pad).max(0.0);
    let by = (r.y - pad).max(0.0);
    let bw = (r.right() + pad - bx).max(4.0);
    let bh = (r.bottom() + pad - by).max(4.0);

    // Subtle corner L-brackets outside the border for instant visibility on any wallpaper.
    let tick = 12.0f32.min(bw * 0.25).min(bh * 0.25);
    let thick = 2.5f32;
    let outer_x = (bx - thick).max(0.0);
    let outer_y = (by - thick).max(0.0);
    let right_x = bx + bw;
    let bottom_y = by + bh;

    el().key("frame-root")
        .w_full()
        .h_full()
        .child(
            el().key("frame-border")
                .pin(Some(bx), Some(by), None, None)
                .size(bw, bh)
                .border(pad, accent),
        )
        // Top-left bracket
        .child(
            el().key("frame-tl-h")
                .pin(Some(outer_x), Some(outer_y), None, None)
                .size(tick + thick, thick)
                .fill(accent),
        )
        .child(
            el().key("frame-tl-v")
                .pin(Some(outer_x), Some(outer_y), None, None)
                .size(thick, tick + thick)
                .fill(accent),
        )
        // Top-right bracket
        .child(
            el().key("frame-tr-h")
                .pin(Some((right_x - tick).max(0.0)), Some(outer_y), None, None)
                .size(tick + thick, thick)
                .fill(accent),
        )
        .child(
            el().key("frame-tr-v")
                .pin(Some(right_x), Some(outer_y), None, None)
                .size(thick, tick + thick)
                .fill(accent),
        )
        // Bottom-left bracket
        .child(
            el().key("frame-bl-h")
                .pin(Some(outer_x), Some(bottom_y), None, None)
                .size(tick + thick, thick)
                .fill(accent),
        )
        .child(
            el().key("frame-bl-v")
                .pin(Some(outer_x), Some((bottom_y - tick).max(0.0)), None, None)
                .size(thick, tick + thick)
                .fill(accent),
        )
        // Bottom-right bracket
        .child(
            el().key("frame-br-h")
                .pin(Some((right_x - tick).max(0.0)), Some(bottom_y), None, None)
                .size(tick + thick, thick)
                .fill(accent),
        )
        .child(
            el().key("frame-br-v")
                .pin(Some(right_x), Some((bottom_y - tick).max(0.0)), None, None)
                .size(thick, tick + thick)
                .fill(accent),
        )
}
