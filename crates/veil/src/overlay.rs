//! Fullscreen capture overlay view & input controller in Rune.
//!
//! Draws the frozen RGBA monitor frame untouched inside the crop rectangle,
//! a 4-quad neutral veil strictly outside the crop, a 1 px Stormlight border,
//! 8 resize handles, a tabular mono `W x H` dimension badge, a pixel-perfect
//! 11x11 magnifying loupe, and the contextual floating action bar.

use std::sync::Arc;

use rune::{
    Color, Cursor, Cx, El, Icon, Key, KeyEvent, Phase, Pixels, SurfaceFit, Tx, col, el, icon, row,
    text,
};
use veil_core::geometry::{
    Handle, Pt, RectF, place_dimension_badge, place_loupe, place_toolbar,
};
use veil_core::pixel::build_loupe_rgba;
use veil_core::{CaptureFrame, Config, MonitorGeometry, SelectionPhase, SelectionSession, SessionAction};

use crate::theme::{self, Palette};

pub const OVERLAY_NAMESPACE: &str = "veil-overlay";

/// Loupe geometry (11x11 cells * 12 px = 132x132 image + 44 px footer).
const LOUPE_CELL_PX: u32 = 12;
const LOUPE_IMG_PT: f32 = 132.0;
const LOUPE_PAD: f32 = 6.0;
const LOUPE_W: f32 = LOUPE_IMG_PT + LOUPE_PAD * 2.0;
const LOUPE_H: f32 = LOUPE_IMG_PT + LOUPE_PAD * 2.0 + 44.0;

/// Approximate Phase 0 action bar dimensions for edge-flip placement.
const BAR_W: f32 = 322.0;
const BAR_H: f32 = 38.0;
const BADGE_W: f32 = 104.0;
const BADGE_H: f32 = 24.0;
const HANDLE_SIZE: f32 = 7.0;

pub type ActionCallback = Arc<dyn Fn(Arc<CaptureFrame>, SessionAction) + Send + Sync>;

pub struct OverlayState {
    pub session: Option<SelectionSession>,
    pub screen_pixels: Pixels,
    pub loupe_pixels: Pixels,
    last_loupe_px: Option<(u32, u32)>,
    pub veil_opacity: f32,
    pub loupe_enabled: bool,
    pub dark: Option<bool>,
    pub on_action: Option<ActionCallback>,
    /// Last action emitted (observed by headless `Runtime` tests).
    pub last_action: Option<SessionAction>,
}

impl Default for OverlayState {
    fn default() -> Self {
        Self {
            session: None,
            screen_pixels: Pixels::new(),
            loupe_pixels: Pixels::new(),
            last_loupe_px: None,
            veil_opacity: 0.48,
            loupe_enabled: true,
            dark: None,
            on_action: None,
            last_action: None,
        }
    }
}

impl OverlayState {
    pub fn load_capture(
        &mut self,
        monitor: MonitorGeometry,
        frame: Arc<CaptureFrame>,
        config: &Config,
        on_action: Option<ActionCallback>,
    ) {
        self.screen_pixels
            .set(frame.width, frame.height, frame.rgba.clone());
        self.veil_opacity = config.appearance.veil_opacity;
        self.loupe_enabled = config.capture.loupe_enabled;
        self.dark = match config.appearance.theme {
            veil_core::ThemeMode::System => None,
            veil_core::ThemeMode::Dark => Some(true),
            veil_core::ThemeMode::Light => Some(false),
        };
        self.session = Some(SelectionSession::new(monitor, frame, config));
        self.last_loupe_px = None;
        self.last_action = None;
        self.on_action = on_action;
    }

    pub fn clear(&mut self) {
        self.session = None;
        self.last_loupe_px = None;
        self.on_action = None;
        self.screen_pixels = Pixels::new();
        self.loupe_pixels = Pixels::new();
    }

    pub fn refresh_loupe(&mut self) {
        if !self.loupe_enabled {
            return;
        }
        let Some(session) = &self.session else {
            return;
        };
        let Some((px, py, _)) = session.cursor_pixel() else {
            return;
        };
        if self.last_loupe_px == Some((px, py)) {
            return;
        }
        let (lw, lh, rgba) = build_loupe_rgba(&session.frame, px as i32, py as i32, LOUPE_CELL_PX);
        self.loupe_pixels.set(lw, lh, rgba);
        self.last_loupe_px = Some((px, py));
    }

    pub fn emit(&mut self, action: SessionAction) {
        self.last_action = Some(action.clone());
        if let (Some(cb), Some(session)) = (self.on_action.clone(), &self.session) {
            cb(session.frame.clone(), action);
        }
    }
}

fn cursor_for(state: &OverlayState) -> Cursor {
    let Some(session) = &state.session else {
        return Cursor::Crosshair;
    };
    match session.phase {
        SelectionPhase::Adjusting { handle, .. } => handle_cursor(handle),
        SelectionPhase::Selected => session
            .hovered_handle()
            .map(handle_cursor)
            .unwrap_or(Cursor::Crosshair),
        SelectionPhase::Idle | SelectionPhase::DraggingNew { .. } => Cursor::Crosshair,
    }
}

fn handle_cursor(handle: Handle) -> Cursor {
    match handle {
        Handle::Move => Cursor::Move,
        Handle::East | Handle::West => Cursor::ResizeColumn,
        Handle::North | Handle::South => Cursor::ResizeRow,
        Handle::NorthWest | Handle::NorthEast | Handle::SouthEast | Handle::SouthWest => {
            Cursor::Crosshair
        }
    }
}

pub fn view(state: &OverlayState, cx: &mut Cx<OverlayState>) -> El {
    let dark = state.dark.unwrap_or_else(|| cx.system_dark());
    let p = theme::palette(dark);

    let Some(session) = &state.session else {
        return el().key("veil-empty").w_full().h_full();
    };

    let (vw, vh) = session.view_size();
    let veil = theme::veil_color(state.veil_opacity);

    let mut root = el()
        .key("veil-root")
        .w_full()
        .h_full()
        .cursor(cursor_for(state))
        .on_pointer_move_local(|s: &mut OverlayState, ev, tx| {
            tx.instant();
            if let Some(session) = &mut s.session {
                session.on_pointer_move(Pt::new(ev.x, ev.y));
            }
            s.refresh_loupe();
        })
        .on_drag(|s: &mut OverlayState, d, tx| {
            tx.instant();
            let pt = Pt::new(d.x, d.y);
            if let Some(session) = &mut s.session {
                match d.phase {
                    Phase::Down => session.on_drag_down(pt),
                    Phase::Move => session.on_drag_move(pt),
                    Phase::Up => session.on_drag_up(pt, d.cancelled()),
                }
            }
            s.refresh_loupe();
        })
        .on_double_press(|s: &mut OverlayState| {
            if let Some(session) = &mut s.session {
                session.select_fullscreen();
            }
        })
        .on_secondary_press(|s: &mut OverlayState, _, tx| {
            tx.instant();
            let action = s.session.as_mut().and_then(SelectionSession::on_escape);
            if let Some(act) = action {
                s.emit(act);
            }
        })
        .child(
            el().key("frozen-screen")
                .w_full()
                .h_full()
                .pixels_fit(&state.screen_pixels, SurfaceFit::Fill),
        );

    // Veil layer: 4 exterior quads around `crop` so pixels inside crop are 100% untouched.
    if let Some(crop) = session.crop.filter(|c| !c.is_empty()) {
        root = add_veil_cutout(root, crop, vw, vh, veil);
        root = add_crop_chrome(root, crop, session, p);
        if session.phase == SelectionPhase::Selected {
            root = root.child(action_bar(crop, vw, vh, p));
        }
    } else {
        root = root.child(
            el().key("veil-full")
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .fill(veil),
        );
    }

    // Magnifying loupe during Idle or active drag/resize.
    let show_loupe = state.loupe_enabled
        && session.cursor.is_some()
        && !matches!(session.phase, SelectionPhase::Selected);
    if show_loupe
        && let (Some(cursor), Some((px, py, rgba))) = (session.cursor, session.cursor_pixel())
    {
        let anchor = place_loupe(cursor, LOUPE_W, LOUPE_H, vw, vh);
        root = root.child(loupe_card(anchor.x, anchor.y, px, py, rgba, &state.loupe_pixels, p));
    }

    root
}

fn add_veil_cutout(mut root: El, crop: RectF, vw: f32, vh: f32, veil: Color) -> El {
    let top_h = crop.y.max(0.0);
    let bot_y = crop.bottom().clamp(0.0, vh);
    let bot_h = (vh - bot_y).max(0.0);
    let left_w = crop.x.max(0.0);
    let right_x = crop.right().clamp(0.0, vw);
    let right_w = (vw - right_x).max(0.0);

    if top_h > 0.0 {
        root = root.child(
            el().key("veil-top")
                .pin(Some(0.0), Some(0.0), None, None)
                .size(vw, top_h)
                .fill(veil),
        );
    }
    if bot_h > 0.0 {
        root = root.child(
            el().key("veil-bottom")
                .pin(Some(0.0), Some(bot_y), None, None)
                .size(vw, bot_h)
                .fill(veil),
        );
    }
    if left_w > 0.0 && crop.h > 0.0 {
        root = root.child(
            el().key("veil-left")
                .pin(Some(0.0), Some(crop.y), None, None)
                .size(left_w, crop.h)
                .fill(veil),
        );
    }
    if right_w > 0.0 && crop.h > 0.0 {
        root = root.child(
            el().key("veil-right")
                .pin(Some(right_x), Some(crop.y), None, None)
                .size(right_w, crop.h)
                .fill(veil),
        );
    }
    root
}

fn floating_shadow(mut elem: El, p: Palette) -> El {
    for s in p.floating() {
        elem = elem.box_shadow(s);
    }
    elem
}

fn add_crop_chrome(mut root: El, crop: RectF, session: &SelectionSession, p: Palette) -> El {
    // Crisp 1 px Stormlight selection frame.
    root = root.child(
        el().key("crop-frame")
            .pin(Some(crop.x), Some(crop.y), None, None)
            .size(crop.w.max(1.0), crop.h.max(1.0))
            .border(1.0, p.stormlight),
    );

    // 8 architectural handles when selected or adjusting.
    if matches!(
        session.phase,
        SelectionPhase::Selected | SelectionPhase::Adjusting { .. }
    ) {
        let half = HANDLE_SIZE * 0.5;
        for (i, handle) in Handle::PERIMETER.iter().enumerate() {
            let c = handle.center(crop);
            root = root.child(
                el().key(format!("handle-{i}"))
                    .pin(Some(c.x - half), Some(c.y - half), None, None)
                    .size(HANDLE_SIZE, HANDLE_SIZE)
                    .radius(1.5)
                    .fill(p.surface)
                    .border(1.0, p.stormlight),
            );
        }
    }

    // Tabular mono physical `W x H` dimension badge.
    let phys = session.monitor.logical_to_physical(crop);
    let (vw, vh) = session.view_size();
    let badge_pos = place_dimension_badge(crop, BADGE_W, BADGE_H, vw, vh);
    let label = format!("{} × {}", phys.width.max(1), phys.height.max(1));
    root = root.child(floating_shadow(
        row()
            .key("dim-badge")
            .pin(Some(badge_pos.x), Some(badge_pos.y), None, None)
            .h(BADGE_H)
            .px(8.0)
            .center()
            .radius(theme::RADIUS_CONTROL)
            .fill(p.surface)
            .border(1.0, p.border)
            .child(text(label).font(theme::MONO_READOUT).color(p.ink)),
        p,
    ));

    root
}

fn keycap(label: &'static str, p: Palette) -> El {
    row()
        .h(16.0)
        .px(4.0)
        .center()
        .radius(theme::RADIUS_KEYCAP)
        .fill(p.well)
        .border(1.0, p.border)
        .child(text(label).font(theme::KEYCAP).color(p.ink_muted))
}

fn bar_button(
    key: &'static str,
    ic: &'static Icon,
    label: &'static str,
    hint: &'static str,
    primary: bool,
    p: Palette,
    on_press: impl Fn(&mut OverlayState, &mut Tx) + 'static,
) -> El {
    let bg = if primary { p.stormlight } else { p.surface };
    let hover = if primary { p.stormlight } else { p.raised };
    let fg = if primary { p.on_stormlight } else { p.ink };
    let mut btn = row()
        .key(key)
        .role("button")
        .label(label)
        .h(28.0)
        .px(8.0)
        .gap(6.0)
        .center()
        .radius(theme::RADIUS_CONTROL)
        .fill(bg)
        .hover(hover)
        .cursor(Cursor::Pointer)
        .on_press_tx(on_press)
        .child(icon(ic, 14.0).color(fg))
        .child(text(label).font(theme::LABEL).color(fg));

    if !primary {
        btn = btn.child(keycap(hint, p));
    } else {
        btn = btn.child(
            row()
                .h(16.0)
                .px(4.0)
                .center()
                .radius(theme::RADIUS_KEYCAP)
                .fill(Color {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.18,
                })
                .child(text(hint).font(theme::KEYCAP).color(fg)),
        );
    }
    btn
}

fn action_bar(crop: RectF, vw: f32, vh: f32, p: Palette) -> El {
    let anchor = place_toolbar(crop, BAR_W, BAR_H, vw, vh);
    floating_shadow(
        row()
            .key("action-bar")
            .pin(Some(anchor.x), Some(anchor.y), None, None)
            .h(BAR_H)
            .px(5.0)
            .gap(4.0)
            .center_y()
            .radius(theme::RADIUS_BAR)
            .fill(p.surface)
            .border(1.0, p.border)
            .child(bar_button(
                "btn-copy",
                &theme::ICON_COPY,
                "Copy",
                "Enter",
                true,
                p,
                |s, tx| {
                    tx.instant();
                    if let Some(action) = s.session.as_ref().map(SelectionSession::confirm_copy) {
                        s.emit(action);
                    }
                },
            ))
            .child(bar_button(
                "btn-save",
                &theme::ICON_SAVE,
                "Save",
                "^S",
                false,
                p,
                |s, tx| {
                    tx.instant();
                    if let Some(action) = s.session.as_ref().map(SelectionSession::confirm_save) {
                        s.emit(action);
                    }
                },
            ))
            .child(el().w(1.0).h(18.0).fill(p.separator))
            .child(bar_button(
                "btn-full",
                &theme::ICON_FULLSCREEN,
                "Full",
                "F",
                false,
                p,
                |s, tx| {
                    tx.instant();
                    if let Some(session) = &mut s.session {
                        session.select_fullscreen();
                    }
                },
            ))
            .child(
                row()
                    .key("btn-cancel")
                    .role("button")
                    .label("Cancel")
                    .size(28.0, 28.0)
                    .center()
                    .radius(theme::RADIUS_CONTROL)
                    .fill(p.surface)
                    .hover(p.raised)
                    .cursor(Cursor::Pointer)
                    .on_press_tx(|s: &mut OverlayState, tx| {
                        tx.instant();
                        s.emit(SessionAction::Cancel);
                    })
                    .child(icon(&theme::ICON_CLOSE, 14.0).color(p.ink_muted)),
            ),
        p,
    )
}

fn loupe_card(
    x: f32,
    y: f32,
    px: u32,
    py: u32,
    rgba: veil_core::Rgba8,
    pixels: &Pixels,
    p: Palette,
) -> El {
    let hex = rgba.to_hex();
    let coords = format!("X:{px} Y:{py}");
    floating_shadow(
        col()
            .key("loupe")
            .pin(Some(x), Some(y), None, None)
            .w(LOUPE_W)
            .padding(LOUPE_PAD)
            .gap(6.0)
            .radius(theme::RADIUS_BAR)
            .fill(p.surface)
            .border(1.0, p.border)
            .child(
                el().key("loupe-grid")
                    .size(LOUPE_IMG_PT, LOUPE_IMG_PT)
                    .radius(theme::RADIUS_KEYCAP)
                    .border(1.0, p.border)
                    .pixels_fit(pixels, SurfaceFit::Fill),
            )
            .child(
                col()
                    .gap(2.0)
                    .child(
                        row()
                            .w_full()
                            .gap(6.0)
                            .center_y()
                            .child(
                                el().size(10.0, 10.0)
                                    .radius(2.0)
                                    .fill(theme::rgba8_to_color(rgba))
                                    .border(1.0, p.border),
                            )
                            .child(text(hex).font(theme::MONO_READOUT).color(p.ink).grow(1.0))
                            .child(keycap("C", p)),
                    )
                    .child(text(coords).font(theme::MONO_READOUT).color(p.ink_muted)),
            ),
        p,
    )
}

pub fn on_key(state: &mut OverlayState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(session) = &mut state.session else {
        return false;
    };
    tx.instant();
    let step = if ev.mods.shift { 10.0 } else { 1.0 };
    match &ev.key {
        Key::Escape => {
            if let Some(action) = session.on_escape() {
                state.emit(action);
            }
            true
        }
        Key::Enter => {
            let action = session.confirm_copy();
            state.emit(action);
            true
        }
        Key::Command('c') => {
            let action = session.confirm_copy();
            state.emit(action);
            true
        }
        Key::Command('s') => {
            let action = session.confirm_save();
            state.emit(action);
            true
        }
        Key::Left => session.nudge(-step, 0.0),
        Key::Right => session.nudge(step, 0.0),
        Key::Up => session.nudge(0.0, -step),
        Key::Down => session.nudge(0.0, step),
        Key::Text(ch) if !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt => match ch.as_str() {
            "f" | "F" => {
                session.select_fullscreen();
                true
            }
            "c" | "C" => {
                if let Some(action) = session.pick_hex_under_cursor() {
                    state.emit(action);
                    true
                } else {
                    false
                }
            }
            _ => false,
        },
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use rune::{Env, Mods, Runtime};
    use veil_core::{LogicalRect, MonitorTransform, PhysicalRect};

    use super::*;
    use crate::fixture;

    fn make_runtime() -> Runtime<OverlayState> {
        let mut state = OverlayState::default();
        let frame = Arc::new(fixture::synthetic_desktop(1280, 720));
        let monitor = MonitorGeometry {
            wayland_name: 1,
            name: "DP-1".into(),
            logical: LogicalRect {
                x: 0,
                y: 0,
                width: 1280,
                height: 720,
            },
            physical_width: 1280,
            physical_height: 720,
            scale: 1.0,
            transform: MonitorTransform::Normal,
            focused: true,
        };
        state.load_capture(monitor, frame, &Config::default(), None);
        let mut rt = Runtime::new(
            state,
            view,
            (1280.0, 720.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        rt.on_key = Some(on_key);
        rt.frame(0.0);
        rt
    }

    #[test]
    fn headless_drag_nudge_two_step_escape_and_confirm_copy() {
        let mut rt = make_runtime();
        assert!(rt.find("veil-full").is_some());

        // Drag region from (120, 100) to (520, 340) -> 400x240
        rt.pointer_move(120.0, 100.0);
        rt.frame(0.0);
        assert!(rt.find("loupe").is_some(), "loupe visible while hovering idle");

        rt.pointer_down(120.0, 100.0);
        rt.pointer_move(520.0, 340.0);
        rt.pointer_up(520.0, 340.0);
        rt.frame(0.0);

        assert!(rt.find("action-bar").is_some(), "action bar appears after drag");
        assert!(rt.find("dim-badge").is_some(), "dimension badge appears");
        assert_eq!(
            rt.state.session.as_ref().unwrap().physical_crop(),
            Some(PhysicalRect::new(120, 100, 400, 240))
        );

        // Shift+Right nudges by +10 px
        rt.key(KeyEvent {
            key: Key::Right,
            mods: Mods {
                shift: true,
                ..Mods::default()
            },
        });
        rt.frame(0.0);
        assert_eq!(
            rt.state.session.as_ref().unwrap().physical_crop(),
            Some(PhysicalRect::new(130, 100, 400, 240))
        );

        // Enter emits CopyPng
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert_eq!(
            rt.state.last_action,
            Some(SessionAction::CopyPng(PhysicalRect::new(130, 100, 400, 240)))
        );

        // 1st Escape clears selection (does NOT emit Cancel)
        rt.state.last_action = None;
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert_eq!(rt.state.last_action, None);
        assert!(rt.find("action-bar").is_none());

        // 2nd Escape emits Cancel
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert_eq!(rt.state.last_action, Some(SessionAction::Cancel));
    }

    #[test]
    fn headless_copy_hex_and_fullscreen_shortcut() {
        let mut rt = make_runtime();
        rt.pointer_move(200.0, 150.0);
        rt.frame(0.0);
        rt.key(KeyEvent {
            key: Key::Text("c".into()),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert!(matches!(rt.state.last_action, Some(SessionAction::CopyHex(ref h)) if h.starts_with('#')));

        rt.state.last_action = None;
        rt.key(KeyEvent {
            key: Key::Text("f".into()),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert_eq!(
            rt.state.session.as_ref().unwrap().physical_crop(),
            Some(PhysicalRect::new(0, 0, 1280, 720))
        );
    }
}
