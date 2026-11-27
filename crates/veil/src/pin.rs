//! Floating always-on-top pin overlay (`Ctrl+P` or `veil pin <file.png>`).
//!
//! - Drag anywhere to move smoothly across the monitor (`set_placement`).
//! - Mouse wheel zooms (50% – 400%); `Alt + wheel` adjusts opacity (20% – 100%).
//! - Double-click or `Ctrl+C` copies the pinned PNG to the clipboard.
//! - `Esc` or right-click closes the pin.

use std::sync::Arc;

use rune::{
    Cursor, Cx, El, Key, KeyEvent, Phase, Pixels, SurfaceFit, Tx, WheelEvent, el, icon, row, text,
};
use veil_core::CaptureFrame;

use crate::theme;

pub const PIN_NAMESPACE: &str = "veil-pin";
pub const MIN_ZOOM: f32 = 0.5;
pub const MAX_ZOOM: f32 = 4.0;
pub const MIN_OPACITY: f32 = 0.2;
pub const MAX_OPACITY: f32 = 1.0;

pub type PinPlaceCallback = Arc<dyn Fn(f32, f32, f32, f32) + Send + Sync>;
pub type PinCopyCallback = Arc<dyn Fn(Arc<CaptureFrame>) + Send + Sync>;
pub type PinCloseCallback = Arc<dyn Fn() + Send + Sync>;

pub struct PinState {
    pub frame: Option<Arc<CaptureFrame>>,
    pub pixels: Pixels,
    pub base_w: f32,
    pub base_h: f32,
    pub x: f32,
    pub y: f32,
    pub zoom: f32,
    pub opacity: f32,
    pub hovered: bool,
    pub dark: Option<bool>,
    drag_origin: Option<(f32, f32)>,
    pub on_place: Option<PinPlaceCallback>,
    pub on_copy: Option<PinCopyCallback>,
    pub on_close: Option<PinCloseCallback>,
    /// Observed by headless `Runtime` tests.
    pub copied_count: u32,
    pub closed: bool,
}

impl Default for PinState {
    fn default() -> Self {
        Self {
            frame: None,
            pixels: Pixels::new(),
            base_w: 320.0,
            base_h: 200.0,
            x: 120.0,
            y: 120.0,
            zoom: 1.0,
            opacity: 1.0,
            hovered: false,
            dark: None,
            drag_origin: None,
            on_place: None,
            on_copy: None,
            on_close: None,
            copied_count: 0,
            closed: false,
        }
    }
}

impl PinState {
    pub fn load(
        &mut self,
        frame: Arc<CaptureFrame>,
        pos: (f32, f32),
        scale: f32,
        on_place: Option<PinPlaceCallback>,
        on_copy: Option<PinCopyCallback>,
        on_close: Option<PinCloseCallback>,
    ) {
        let s = scale.max(1.0);
        self.base_w = (frame.width as f32 / s).clamp(48.0, 1400.0);
        self.base_h = (frame.height as f32 / s).clamp(48.0, 900.0);
        self.x = pos.0;
        self.y = pos.1;
        self.zoom = 1.0;
        self.opacity = 1.0;
        self.hovered = false;
        self.drag_origin = None;
        self.copied_count = 0;
        self.closed = false;
        self.pixels
            .set(frame.width, frame.height, frame.rgba.clone());
        self.frame = Some(frame);
        self.on_place = on_place;
        self.on_copy = on_copy;
        self.on_close = on_close;
    }

    pub fn clear(&mut self) {
        self.frame = None;
        self.pixels = Pixels::new();
        self.on_place = None;
        self.on_copy = None;
        self.on_close = None;
    }

    pub fn current_size(&self) -> (f32, f32) {
        (
            (self.base_w * self.zoom).round().max(48.0),
            (self.base_h * self.zoom).round().max(48.0),
        )
    }

    fn apply_placement(&self) {
        if let Some(cb) = &self.on_place {
            let (w, h) = self.current_size();
            cb(self.x, self.y, w, h);
        }
    }

    pub fn adjust_zoom(&mut self, delta: f32) {
        let old = self.current_size();
        self.zoom = (self.zoom * (1.0 + delta)).clamp(MIN_ZOOM, MAX_ZOOM);
        let new = self.current_size();
        self.x += (old.0 - new.0) * 0.5;
        self.y += (old.1 - new.1) * 0.5;
        self.apply_placement();
    }

    pub fn adjust_opacity(&mut self, delta: f32) {
        self.opacity = (self.opacity + delta).clamp(MIN_OPACITY, MAX_OPACITY);
    }

    pub fn trigger_copy(&mut self) {
        self.copied_count += 1;
        if let (Some(cb), Some(frame)) = (&self.on_copy, &self.frame) {
            cb(frame.clone());
        }
    }

    pub fn trigger_close(&mut self) {
        self.closed = true;
        if let Some(cb) = &self.on_close {
            cb();
        }
    }
}

pub fn view(state: &PinState, cx: &mut Cx<PinState>) -> El {
    let dark = state.dark.unwrap_or_else(|| cx.system_dark());
    let p = theme::palette(dark);

    let mut card = el()
        .key("pin-root")
        .w_full()
        .h_full()
        .opacity(state.opacity)
        .radius(theme::RADIUS_CONTROL)
        .border(1.0, p.border)
        .cursor(Cursor::Grab)
        .on_hover_change(|s: &mut PinState, inside, tx| {
            tx.instant();
            s.hovered = inside;
        })
        .on_drag(|s: &mut PinState, d, tx| {
            tx.instant();
            match d.phase {
                Phase::Down => s.drag_origin = Some((s.x, s.y)),
                Phase::Move => {
                    if let Some((ox, oy)) = s.drag_origin {
                        s.x = (ox + d.dx).max(0.0);
                        s.y = (oy + d.dy).max(0.0);
                        s.apply_placement();
                    }
                }
                Phase::Up => {
                    if d.cancelled()
                        && let Some((ox, oy)) = s.drag_origin
                    {
                        s.x = ox;
                        s.y = oy;
                        s.apply_placement();
                    }
                    s.drag_origin = None;
                }
            }
        })
        .on_wheel(|s: &mut PinState, ev: WheelEvent, tx| {
            tx.instant();
            let dir = if ev.dy < 0.0 { 1.0 } else { -1.0 };
            if ev.mods.alt {
                s.adjust_opacity(dir * 0.08);
            } else {
                s.adjust_zoom(dir * 0.10);
            }
            true
        })
        .on_double_press(|s: &mut PinState| {
            s.trigger_copy();
        })
        .on_secondary_press(|s: &mut PinState, _, tx| {
            tx.instant();
            s.trigger_close();
        })
        .child(
            el().key("pin-image")
                .w_full()
                .h_full()
                .pixels_fit(&state.pixels, SurfaceFit::Fill),
        );

    for sh in p.floating() {
        card = card.box_shadow(sh);
    }

    if state.hovered || (state.zoom - 1.0).abs() > 0.01 || state.opacity < 0.99 {
        let hud = format!(
            "{}% · {}%",
            (state.zoom * 100.0).round() as u32,
            (state.opacity * 100.0).round() as u32
        );
        card = card.child(
            row()
                .key("pin-hud")
                .pin(Some(6.0), Some(6.0), None, None)
                .h(22.0)
                .px(6.0)
                .gap(6.0)
                .center_y()
                .radius(theme::RADIUS_CONTROL)
                .fill(p.surface)
                .border(1.0, p.border)
                .child(text(hud).font(theme::MONO_READOUT).color(p.ink))
                .child(
                    row()
                        .key("pin-copy")
                        .role("button")
                        .size(16.0, 16.0)
                        .center()
                        .cursor(Cursor::Pointer)
                        .on_press(|s: &mut PinState| s.trigger_copy())
                        .child(icon(&theme::ICON_COPY, 11.0).color(p.ink_muted)),
                )
                .child(
                    row()
                        .key("pin-close")
                        .role("button")
                        .size(16.0, 16.0)
                        .center()
                        .cursor(Cursor::Pointer)
                        .on_press(|s: &mut PinState| s.trigger_close())
                        .child(icon(&theme::ICON_CLOSE, 11.0).color(p.ink_muted)),
                ),
        );
    }

    card
}

pub fn on_key(state: &mut PinState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    tx.instant();
    match &ev.key {
        Key::Escape => {
            state.trigger_close();
            true
        }
        Key::Command('c') => {
            state.trigger_copy();
            true
        }
        Key::Text(ch) if ch == "+" || ch == "=" => {
            state.adjust_zoom(0.15);
            true
        }
        Key::Text(ch) if ch == "-" => {
            state.adjust_zoom(-0.15);
            true
        }
        Key::Text(ch) if ch == "0" => {
            state.zoom = 1.0;
            state.opacity = 1.0;
            state.apply_placement();
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use rune::{Env, Mods, Runtime};

    use super::*;

    #[test]
    fn pin_zoom_opacity_copy_and_close_work_headless() {
        let mut st = PinState::default();
        let frame = Arc::new(CaptureFrame::new(320, 200, vec![40u8; 320 * 200 * 4]).unwrap());
        st.load(frame, (100.0, 100.0), 1.0, None, None, None);
        let mut rt = Runtime::new(
            st,
            view,
            (320.0, 200.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        rt.on_key = Some(on_key);
        rt.frame(0.0);

        rt.state.adjust_zoom(0.25);
        assert!((rt.state.zoom - 1.25).abs() < 1e-3);

        rt.state.adjust_opacity(-0.3);
        assert!((rt.state.opacity - 0.7).abs() < 1e-3);

        rt.key(KeyEvent {
            key: Key::Command('c'),
            mods: Mods {
                cmd: true,
                ctrl: true,
                ..Mods::default()
            },
        });
        rt.frame(0.0);
        assert_eq!(rt.state.copied_count, 1);

        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert!(rt.state.closed);
    }
}
