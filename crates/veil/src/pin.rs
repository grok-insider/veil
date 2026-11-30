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
use veil_core::{CaptureFrame, flip_horizontal, flip_vertical, rotate_90_cw};

use crate::theme;

pub const PIN_NAMESPACE: &str = "veil-pin";
pub const MIN_ZOOM: f32 = 0.5;
pub const MAX_ZOOM: f32 = 4.0;
pub const MIN_OPACITY: f32 = 0.2;
pub const MAX_OPACITY: f32 = 1.0;

pub type PinPlaceCallback = Arc<dyn Fn(f32, f32, f32, f32) + Send + Sync>;
pub type PinCopyCallback = Arc<dyn Fn(Arc<CaptureFrame>) + Send + Sync>;
pub type PinCloseCallback = Arc<dyn Fn() + Send + Sync>;
pub type PinCursorCallback = Arc<dyn Fn() -> Option<(f32, f32)> + Send + Sync>;
pub type PinClickThroughCallback = Arc<dyn Fn(bool) + Send + Sync>;

#[derive(Clone, Copy, Debug)]
struct DragSession {
    origin_x: f32,
    origin_y: f32,
    /// Global cursor position at drag start when the compositor exposes it (Hyprland IPC).
    /// Using global cursor deltas avoids feedback oscillation when a Wayland layer surface
    /// moves underneath its own surface-local pointer stream.
    global_down: Option<(f32, f32)>,
    /// Fallback surface-local grab offset when no global cursor query is available.
    local_grab: (f32, f32),
}

pub struct PinState {
    pub frame: Option<Arc<CaptureFrame>>,
    pub pixels: Pixels,
    pub base_w: f32,
    pub base_h: f32,
    pub x: f32,
    pub y: f32,
    pub zoom: f32,
    pub opacity: f32,
    pub click_through: bool,
    pub hovered: bool,
    pub dark: Option<bool>,
    drag: Option<DragSession>,
    last_sent_placement: Option<(i32, i32, i32, i32)>,
    pub on_place: Option<PinPlaceCallback>,
    pub on_copy: Option<PinCopyCallback>,
    pub on_close: Option<PinCloseCallback>,
    pub on_cursor: Option<PinCursorCallback>,
    pub on_click_through: Option<PinClickThroughCallback>,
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
            click_through: false,
            hovered: false,
            dark: None,
            drag: None,
            last_sent_placement: None,
            on_place: None,
            on_copy: None,
            on_close: None,
            on_cursor: None,
            on_click_through: None,
            copied_count: 0,
            closed: false,
        }
    }
}

impl PinState {
    #[allow(clippy::too_many_arguments)]
    pub fn load(
        &mut self,
        frame: Arc<CaptureFrame>,
        pos: (f32, f32),
        scale: f32,
        on_place: Option<PinPlaceCallback>,
        on_copy: Option<PinCopyCallback>,
        on_close: Option<PinCloseCallback>,
        on_cursor: Option<PinCursorCallback>,
    ) {
        let s = scale.max(1.0);
        self.base_w = (frame.width as f32 / s).clamp(48.0, 1400.0);
        self.base_h = (frame.height as f32 / s).clamp(48.0, 900.0);
        self.x = pos.0;
        self.y = pos.1;
        self.zoom = 1.0;
        self.opacity = 1.0;
        self.click_through = false;
        self.hovered = false;
        self.drag = None;
        self.last_sent_placement = None;
        self.copied_count = 0;
        self.closed = false;
        self.pixels
            .set(frame.width, frame.height, frame.rgba.clone());
        self.frame = Some(frame);
        self.on_place = on_place;
        self.on_copy = on_copy;
        self.on_close = on_close;
        self.on_cursor = on_cursor;
        self.on_click_through = None;
    }

    pub fn set_click_through_callback(&mut self, cb: PinClickThroughCallback) {
        self.on_click_through = Some(cb);
    }

    pub fn clear(&mut self) {
        let had_frame = self.frame.take().is_some();
        self.pixels = Pixels::new();
        self.click_through = false;
        self.drag = None;
        if had_frame {
            crate::startup::trim_heap();
        }
        self.last_sent_placement = None;
        self.on_place = None;
        self.on_copy = None;
        self.on_close = None;
        self.on_cursor = None;
        self.on_click_through = None;
    }

    pub fn rotate_cw(&mut self) {
        let Some(frame) = &self.frame else {
            return;
        };
        let rotated = Arc::new(rotate_90_cw(frame));
        std::mem::swap(&mut self.base_w, &mut self.base_h);
        let _ = self
            .pixels
            .replace(rotated.width, rotated.height, rotated.rgba.clone());
        self.frame = Some(rotated);
        self.apply_placement();
    }

    pub fn flip_h(&mut self) {
        let Some(frame) = &self.frame else {
            return;
        };
        let flipped = Arc::new(flip_horizontal(frame));
        let _ = self
            .pixels
            .replace(flipped.width, flipped.height, flipped.rgba.clone());
        self.frame = Some(flipped);
    }

    pub fn flip_v(&mut self) {
        let Some(frame) = &self.frame else {
            return;
        };
        let flipped = Arc::new(flip_vertical(frame));
        let _ = self
            .pixels
            .replace(flipped.width, flipped.height, flipped.rgba.clone());
        self.frame = Some(flipped);
    }

    pub fn set_click_through(&mut self, enabled: bool) {
        self.click_through = enabled;
        self.opacity = if enabled { 0.45 } else { 1.0 };
        self.hovered = false;
        if let Some(cb) = &self.on_click_through {
            cb(enabled);
        }
    }

    pub fn current_size(&self) -> (f32, f32) {
        (
            (self.base_w * self.zoom).round().max(48.0),
            (self.base_h * self.zoom).round().max(48.0),
        )
    }

    fn apply_placement(&mut self) {
        let (w, h) = self.current_size();
        let key = (
            self.x.round() as i32,
            self.y.round() as i32,
            w.round() as i32,
            h.round() as i32,
        );
        if self.last_sent_placement == Some(key) {
            return;
        }
        self.last_sent_placement = Some(key);
        if let Some(cb) = &self.on_place {
            cb(key.0 as f32, key.1 as f32, key.2 as f32, key.3 as f32);
        }
    }

    fn query_cursor(&self) -> Option<(f32, f32)> {
        self.on_cursor.as_ref().and_then(|cb| cb())
    }

    pub fn begin_drag(&mut self, local_x: f32, local_y: f32) {
        self.drag = Some(DragSession {
            origin_x: self.x,
            origin_y: self.y,
            global_down: self.query_cursor(),
            local_grab: (local_x, local_y),
        });
    }

    pub fn move_drag(&mut self, local_x: f32, local_y: f32, dx: f32, dy: f32) {
        let Some(session) = self.drag else {
            return;
        };
        if let (Some((down_gx, down_gy)), Some((cur_gx, cur_gy))) =
            (session.global_down, self.query_cursor())
        {
            self.x = (session.origin_x + (cur_gx - down_gx)).max(0.0);
            self.y = (session.origin_y + (cur_gy - down_gy)).max(0.0);
        } else if self.on_place.is_some() {
            // Wayland layer-surface fallback without global pointer query: move by the
            // pointer's offset relative to the grab point in the current surface frame.
            self.x = (self.x + (local_x - session.local_grab.0)).max(0.0);
            self.y = (self.y + (local_y - session.local_grab.1)).max(0.0);
        } else {
            self.x = (session.origin_x + dx).max(0.0);
            self.y = (session.origin_y + dy).max(0.0);
        }
        self.apply_placement();
    }

    pub fn end_drag(&mut self, cancelled: bool) {
        if let Some(session) = self.drag.take()
            && cancelled
        {
            self.x = session.origin_x;
            self.y = session.origin_y;
            self.apply_placement();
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
                Phase::Down => s.begin_drag(d.x, d.y),
                Phase::Move => s.move_drag(d.x, d.y, d.dx, d.dy),
                Phase::Up => s.end_drag(d.cancelled()),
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
                        .key("pin-rotate")
                        .role("button")
                        .label("Rotate 90°")
                        .size(16.0, 16.0)
                        .center()
                        .cursor(Cursor::Pointer)
                        .on_press_tx(|s: &mut PinState, tx| {
                            tx.instant();
                            s.rotate_cw();
                        })
                        .child(icon(&theme::ICON_ROTATE, 11.0).color(p.ink_muted)),
                )
                .child(
                    row()
                        .key("pin-ghost")
                        .role("button")
                        .label("Click-through ghost mode")
                        .size(16.0, 16.0)
                        .center()
                        .cursor(Cursor::Pointer)
                        .on_press_tx(|s: &mut PinState, tx| {
                            tx.instant();
                            s.set_click_through(!s.click_through);
                        })
                        .child(icon(&theme::ICON_GHOST, 11.0).color(if state.click_through {
                            p.stormlight
                        } else {
                            p.ink_muted
                        })),
                )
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
        Key::Command('t') => {
            state.set_click_through(!state.click_through);
            true
        }
        Key::Text(ch) if ch == "r" || ch == "R" => {
            state.rotate_cw();
            true
        }
        Key::Text(ch) if ch == "h" || ch == "H" => {
            state.flip_h();
            true
        }
        Key::Text(ch) if ch == "v" || ch == "V" => {
            state.flip_v();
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
        st.load(frame, (100.0, 100.0), 1.0, None, None, None, None);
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

    #[test]
    fn pin_drag_does_not_oscillate_when_surface_moves_under_pointer() {
        use std::sync::Mutex;

        let global_cursor = Arc::new(Mutex::new((500.0_f32, 300.0_f32)));
        let placements = Arc::new(Mutex::new(Vec::<(f32, f32)>::new()));

        let cur_cb: PinCursorCallback = {
            let gc = global_cursor.clone();
            Arc::new(move || Some(*gc.lock().unwrap()))
        };
        let place_cb: PinPlaceCallback = {
            let pl = placements.clone();
            Arc::new(move |x, y, _, _| pl.lock().unwrap().push((x, y)))
        };

        let mut st = PinState::default();
        let frame = Arc::new(CaptureFrame::new(320, 200, vec![40u8; 320 * 200 * 4]).unwrap());
        st.load(
            frame,
            (140.0, 120.0),
            1.0,
            Some(place_cb),
            None,
            None,
            Some(cur_cb),
        );

        // Grab inside the pin at surface-local (50, 40), global (500, 300).
        st.begin_drag(50.0, 40.0);

        // Move pointer +100 right, +40 down globally.
        *global_cursor.lock().unwrap() = (600.0, 340.0);
        // Frame 1 (compositor has not moved surface yet): surface-local dx = +100.
        st.move_drag(150.0, 80.0, 100.0, 40.0);
        assert_eq!((st.x, st.y), (240.0, 160.0));

        // Frame 2 (compositor moved surface to (240, 160), so surface-local dx drops back to 0!):
        // Pin MUST stay at (240, 160) with zero backward jump and no duplicate placement.
        st.move_drag(50.0, 40.0, 0.0, 0.0);
        assert_eq!((st.x, st.y), (240.0, 160.0));
        assert_eq!(placements.lock().unwrap().as_slice(), &[(240.0, 160.0)]);

        // Move another +30 right globally while surface-local jumps around.
        *global_cursor.lock().unwrap() = (630.0, 340.0);
        st.move_drag(80.0, 40.0, 30.0, 0.0);
        assert_eq!((st.x, st.y), (270.0, 160.0));
        assert_eq!(
            placements.lock().unwrap().as_slice(),
            &[(240.0, 160.0), (270.0, 160.0)]
        );

        st.end_drag(false);
    }
}
