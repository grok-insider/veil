//! An image that floats over everything else (`Ctrl+P` or `veil pin <file.png>`).
//!
//! - It is dragged anywhere, also to another screen.
//! - The wheel makes it larger or smaller (50% – 400%), and with `Alt` more or less see-through
//!   (20% – 100%).
//! - A double click or `Ctrl+C` copies it.
//! - `Esc` or a right click closes it.

mod drag;
#[cfg(test)]
mod tests;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{SyncSender, TrySendError};

use rune::{
    Color, Cursor, Cx, El, Icon, Key, KeyEvent, Phase, Pixels, SurfaceFit, Tx, WheelEvent, col, el,
    icon, row, text,
};
use veil_core::{CaptureFrame, Pt, RectF, flip_horizontal, flip_vertical, rotate_90_cw};

use self::drag::Drag;

use crate::overlay::us_character;
use crate::picture::pixels_of;
use crate::theme::{self, Palette};
use crate::wheel::notches;

pub const PIN_NAMESPACE: &str = "veil-pin";
pub const MIN_ZOOM: f32 = 0.5;
pub const MAX_ZOOM: f32 = 4.0;
/// How much larger a key makes it, and a notch of the wheel.
const KEY_STEP: f32 = 1.15;
const WHEEL_STEP: f32 = 1.1;
pub const MIN_OPACITY: f32 = 0.2;
pub const MAX_OPACITY: f32 = 1.0;
/// The most there is to be seen of one that lets the pointer through.
const GHOST_OPACITY: f32 = 0.45;
/// The largest a new pin may be, in points.
const LARGEST: (f32, f32) = (1400.0, 900.0);
/// The shortest side a pin may have, for its buttons to be within reach.
const SHORTEST_SIDE: f32 = 48.0;
/// What the window of a pin has around its card: room for the line and the shadow that tell it from
/// what it lies on. A press there is one on the pin.
pub const AROUND: f32 = 8.0;

pub type PinPlaceCallback = Arc<dyn Fn(RectF) + Send + Sync>;
pub type PinCopyCallback = Arc<dyn Fn(Arc<CaptureFrame>) + Send + Sync>;
pub type PinCloseCallback = Arc<dyn Fn() + Send + Sync>;
pub type PinCursorCallback = Arc<dyn Fn() -> Option<PinCursor> + Send + Sync>;

#[derive(Clone, Debug)]
pub struct PinCursor {
    pub moved: SyncSender<()>,
    pub released: Arc<AtomicBool>,
}

impl PinCursor {
    fn ask(&self, last: bool) -> bool {
        if last {
            self.released.store(true, Ordering::Release);
        }
        !matches!(self.moved.try_send(()), Err(TrySendError::Disconnected(_)))
    }
}

pub type PinDroppedCallback = Arc<dyn Fn(Pt, Pt) + Send + Sync>;
pub type PinClickThroughCallback = Arc<dyn Fn(bool) + Send + Sync>;
pub type PinLostCallback = Arc<dyn Fn(Option<Arc<CaptureFrame>>) + Send + Sync>;

/// What a pin asks of whoever put it on screen.
#[derive(Clone, Default)]
pub struct PinLinks {
    /// Have its window there, in points of its screen.
    pub place: Option<PinPlaceCallback>,
    pub copy: Option<PinCopyCallback>,
    pub close: Option<PinCloseCallback>,
    pub cursor: Option<PinCursorCallback>,
    /// It was let go with the pointer at this place, which is not on its screen, and on that spot of
    /// the pin.
    pub dropped: Option<PinDroppedCallback>,
    pub click_through: Option<PinClickThroughCallback>,
    /// This image cannot be shown, or cannot any more.
    pub lost: Option<PinLostCallback>,
}

/// How large a new pin of `image` is, in points, with `scale` of its pixels to a point: as large
/// as it is on its `screen`, or else what fits.
pub fn first_size(image: &CaptureFrame, scale: f32, screen: (f32, f32)) -> (f32, f32) {
    let (width, height) = (image.width as f32 / scale, image.height as f32 / scale);
    let most = (LARGEST.0.min(screen.0), LARGEST.1.min(screen.1));
    let fit = (most.0 / width).min(most.1 / height).min(1.0);
    (width * fit, height * fit)
}

/// The place nearest to `at` where all of a pin of that size is on its screen.
pub fn place_on(at: (f32, f32), size: (f32, f32), screen: (f32, f32)) -> (f32, f32) {
    let along = |at: f32, side: f32, most: f32| at.min(most - side).max(0.0);
    (along(at.0, size.0, screen.0), along(at.1, size.1, screen.1))
}

/// The size on screen of a pin that is `size` at 100 %. Its image is in the middle of what a
/// small one has to spare.
pub fn card_size(size: (f32, f32), zoom: f32) -> (f32, f32) {
    let side = |side: f32| (side * zoom).max(SHORTEST_SIDE);
    (side(size.0), side(size.1))
}

/// The window of a pin that is `at` that place of its screen. It is on whole points, and larger.
pub fn window_around(at: (f32, f32), size: (f32, f32)) -> RectF {
    RectF::new(at.0.round(), at.1.round(), size.0.ceil(), size.1.ceil()).grown(AROUND)
}

fn corner(window: RectF) -> Pt {
    Pt::new(window.x, window.y)
}

pub struct PinState {
    pub frame: Option<Arc<CaptureFrame>>,
    pub pixels: Pixels,
    pub base_w: f32,
    pub base_h: f32,
    pub x: f32,
    pub y: f32,
    /// How large its screen is, in points.
    pub screen: (f32, f32),
    pub zoom: f32,
    /// How much of it there is to be seen, unless it is a ghost.
    opacity: f32,
    pub click_through: bool,
    pub hovered: bool,
    pub dark: Option<bool>,
    drag: Option<Drag>,
    regrab: Option<(Pt, Pt)>,
    /// The window that it was given to be dragged in, until it is given another one.
    room: Option<RectF>,
    /// The window that was asked for last.
    window: Option<RectF>,
    links: PinLinks,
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
            screen: (f32::MAX, f32::MAX),
            zoom: 1.0,
            opacity: 1.0,
            click_through: false,
            hovered: false,
            dark: None,
            drag: None,
            regrab: None,
            room: None,
            window: None,
            links: PinLinks::default(),
            copied_count: 0,
            closed: false,
        }
    }
}

impl PinState {
    /// Show `frame`, which is `pixels` on screen, with its top left corner at `pos`, where its
    /// window is.
    pub fn load(
        &mut self,
        frame: Arc<CaptureFrame>,
        pixels: Pixels,
        size: (f32, f32),
        pos: (f32, f32),
        links: PinLinks,
    ) {
        *self = Self {
            frame: Some(frame),
            pixels,
            base_w: size.0,
            base_h: size.1,
            x: pos.0,
            y: pos.1,
            window: Some(window_around(pos, card_size(size, 1.0))),
            dark: self.dark,
            links,
            ..Self::default()
        };
    }

    pub fn clear(&mut self) {
        let had_frame = self.frame.is_some();
        *self = Self {
            dark: self.dark,
            ..Self::default()
        };
        if had_frame {
            crate::startup::trim_heap();
        }
    }

    /// Tell whoever put it on screen that it cannot be seen.
    pub fn lost(&self) {
        if let Some(lost) = &self.links.lost {
            lost(self.frame.clone());
        }
    }

    /// Its screen is of `size` now. Bring it back into it when that is not what it was. Returns
    /// whether it was not.
    pub fn stay_in(&mut self, size: (f32, f32)) -> bool {
        // Not everybody rounds the points of a screen in the same way.
        const ROUNDED: f32 = 1.5;
        let is_other = |one: f32, other: f32| (one - other).abs() > ROUNDED;
        let changed = is_other(self.screen.0, size.0) || is_other(self.screen.1, size.1);
        if changed {
            self.fit_into(size);
        }
        changed
    }

    /// Bring it whole into a screen of `size`, where it has been moved.
    pub fn fit_into(&mut self, size: (f32, f32)) {
        self.screen = size;
        let (width, height) = self.current_size();
        let fit = (size.0 / width).min(size.1 / height).min(1.0);
        self.zoom = (self.zoom * fit).max(MIN_ZOOM);
        let at = place_on((self.x, self.y), self.current_size(), size);
        self.lie_at(at);
    }

    /// It was taken to another screen, of `size`, to have its corner `at` that place there.
    pub fn arrive(&mut self, size: (f32, f32), at: (f32, f32)) {
        self.screen = size;
        self.lie_at(if cfg!(target_os = "linux") {
            // Nothing of it can be seen on the screen beside that one.
            place_on(at, self.current_size(), size)
        } else {
            at
        });
    }

    /// Have it there, whoever holds it, and wherever its window is.
    fn lie_at(&mut self, at: (f32, f32)) {
        (self.x, self.y) = at;
        self.drag = None;
        self.regrab = None;
        self.window = None;
        self.apply_placement();
    }

    pub fn rotate_cw(&mut self) {
        let Some(frame) = &self.frame else {
            return;
        };
        let rotated = Arc::new(rotate_90_cw(frame));
        std::mem::swap(&mut self.base_w, &mut self.base_h);
        self.pixels = pixels_of(&rotated);
        self.frame = Some(rotated);
        self.apply_placement();
    }

    pub fn flip_h(&mut self) {
        let Some(frame) = &self.frame else {
            return;
        };
        let flipped = Arc::new(flip_horizontal(frame));
        self.pixels = pixels_of(&flipped);
        self.frame = Some(flipped);
    }

    pub fn flip_v(&mut self) {
        let Some(frame) = &self.frame else {
            return;
        };
        let flipped = Arc::new(flip_vertical(frame));
        self.pixels = pixels_of(&flipped);
        self.frame = Some(flipped);
    }

    pub fn set_click_through(&mut self, enabled: bool) {
        self.click_through = enabled;
        self.hovered = false;
        if let Some(cb) = &self.links.click_through {
            cb(enabled);
        }
    }

    pub fn current_size(&self) -> (f32, f32) {
        card_size((self.base_w, self.base_h), self.zoom)
    }

    /// Keep enough of it on its screen to take hold of it. On Wayland nothing of it can be seen on
    /// another one. Elsewhere it is always under the pointer that moves it.
    fn stay_within_reach(&mut self) {
        if !cfg!(target_os = "linux") {
            return;
        }
        let (width, height) = self.current_size();
        let along =
            |at: f32, side: f32, most: f32| at.min(most - SHORTEST_SIDE).max(SHORTEST_SIDE - side);
        self.x = along(self.x, width, self.screen.0);
        self.y = along(self.y, height, self.screen.1);
    }

    fn apply_placement(&mut self) {
        self.stay_within_reach();
        if self.drag.as_ref().is_some_and(|drag| !drag.is_told()) {
            return self.make_room();
        }
        let window = self.small_window();
        let is_as_large = |room: &RectF| drag::is_of_size(*room, (window.w, window.h));
        self.room = self.room.filter(|room| !is_as_large(room));
        self.ask_for(window);
    }

    /// Have a window that it can be moved in, without moving the window.
    fn make_room(&mut self) {
        let small = self.small_window();
        let Some(drag) = self.drag.as_mut().filter(|drag| !drag.has_room()) else {
            return;
        };
        let at = drag.corner();
        // On a screen of a size that nobody knows it only moves once it is let go.
        if let Some(room) = drag::room(RectF::new(at.x, at.y, small.w, small.h), self.screen) {
            drag.give_room(corner(room));
            self.room = Some(room);
            self.ask_for(room);
        }
    }

    fn ask_for(&mut self, window: RectF) {
        if self.window.replace(window) != Some(window)
            && let Some(place) = &self.links.place
        {
            place(window);
        }
    }

    /// Its window when nobody is dragging it.
    fn small_window(&self) -> RectF {
        window_around((self.x, self.y), self.current_size())
    }

    /// Where the window is that is of this `size`.
    fn corner_of(&self, size: (f32, f32)) -> Pt {
        let room = self.room.filter(|room| drag::is_of_size(*room, size));
        corner(room.unwrap_or_else(|| self.small_window()))
    }

    pub fn missed_press(&mut self, kind: rune::WindowPointerKind, at: Pt) -> bool {
        use rune::WindowPointerKind::{Down, Move, Up};
        match kind {
            Down if self.drag.is_none()
                && !self.click_through
                && self.regrab.is_some_and(|(old, _)| old == at) =>
            {
                let window = self.small_window();
                self.begin_drag(at, (window.w, window.h));
                if let Some(drag) = &mut self.drag {
                    drag.recovered = true;
                }
            }
            Move if self.drag.as_ref().is_some_and(|drag| drag.recovered) => self.move_drag(at),
            Up if self.drag.as_ref().is_some_and(|drag| drag.recovered) => self.end_drag(false),
            _ => return false,
        }
        true
    }

    /// It is pressed `at` that place of its window, which is of `size`.
    pub fn begin_drag(&mut self, at: Pt, size: (f32, f32)) {
        let mut corners = vec![self.corner_of(size)];
        let small = corner(self.small_window());
        if corners[0] != small {
            // It was let go a moment ago, and is about to have its small window again.
            corners.push(small);
        }
        let from = Pt::new(self.x, self.y);
        let at = self
            .regrab
            .take()
            .filter(|(old, _)| *old == at)
            .map_or(at, |(_, here)| here);
        self.drag = Some(Drag::begin(from, at, corners));
    }

    /// The pointer that holds it is `at` that place of its window.
    pub fn move_drag(&mut self, at: Pt) {
        let Some(drag) = &mut self.drag else {
            return;
        };
        if drag.cursor.is_none() && !drag.has_room() {
            drag.cursor = self.links.cursor.as_ref().and_then(|start| start());
        }
        if let Some(cursor) = &drag.cursor {
            drag.local = at;
            if !cursor.ask(false) {
                self.finish_drag(false);
            }
            return;
        }
        drag.follow(at);
        self.follow_drag();
    }

    pub fn cursor_at(&mut self, released: &Arc<AtomicBool>, at: Option<Pt>, last: bool) -> bool {
        let Some(drag) = &mut self.drag else {
            return false;
        };
        if !drag
            .cursor
            .as_ref()
            .is_some_and(|c| Arc::ptr_eq(&c.released, released))
            || last != released.load(Ordering::Acquire)
        {
            return false;
        }
        if let Some(at) = at {
            drag.goes_to(at);
        }
        if last {
            self.finish_drag(false);
        } else {
            self.follow_drag();
        }
        true
    }

    fn follow_drag(&mut self) {
        if let Some(place) = self.drag.as_ref().and_then(Drag::place) {
            (self.x, self.y) = (place.x, place.y);
            self.apply_placement();
        }
    }

    pub fn end_drag(&mut self, cancelled: bool) {
        if !cancelled
            && self
                .drag
                .as_ref()
                .and_then(|drag| drag.cursor.as_ref())
                .is_some_and(|cursor| cursor.ask(true))
        {
            return;
        }
        self.finish_drag(cancelled);
    }

    fn finish_drag(&mut self, cancelled: bool) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        let place = if cancelled {
            Some(drag.from())
        } else {
            drag.place()
        };
        if let Some(place) = place {
            (self.x, self.y) = (place.x, place.y);
        }
        self.apply_placement();
        let Pt { x, y } = drag.pointer();
        let is_there = x >= 0.0 && x < self.screen.0 && y >= 0.0 && y < self.screen.1;
        if cfg!(target_os = "linux") && !cancelled && is_there && drag.is_told() && place.is_some()
        {
            let window = self.small_window();
            self.regrab = Some((drag.local, Pt::new(x - window.x, y - window.y)));
        }
        if !cancelled
            && place.is_some()
            && !is_there
            && let Some(dropped) = &self.links.dropped
        {
            dropped(drag.pointer(), drag.hold());
        }
    }

    pub fn zoom_by(&mut self, factor: f32) {
        let old = self.current_size();
        self.zoom = (self.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        let new = self.current_size();
        if let Some(drag) = &mut self.drag {
            let place = drag.grow((new.0 / old.0, new.1 / old.1));
            (self.x, self.y) = (place.x, place.y);
        } else {
            self.x += (old.0 - new.0) * 0.5;
            self.y += (old.1 - new.1) * 0.5;
        }
        self.apply_placement();
    }

    /// Its own size, and nothing seen through it.
    fn reset(&mut self) {
        self.zoom = 1.0;
        self.opacity = 1.0;
        self.apply_placement();
    }

    pub fn adjust_opacity(&mut self, delta: f32) {
        self.opacity = (self.opacity + delta).clamp(MIN_OPACITY, MAX_OPACITY);
    }

    /// How much of it there is to be seen.
    pub fn opacity(&self) -> f32 {
        if self.click_through {
            self.opacity.min(GHOST_OPACITY)
        } else {
            self.opacity
        }
    }

    pub fn trigger_copy(&mut self) {
        self.copied_count += 1;
        if let (Some(cb), Some(frame)) = (&self.links.copy, &self.frame) {
            cb(frame.clone());
        }
    }

    pub fn trigger_close(&mut self) {
        self.closed = true;
        if let Some(cb) = &self.links.close {
            cb();
        }
    }
}

pub fn view(state: &PinState, cx: &mut Cx<PinState>) -> El {
    let dark = state.dark.unwrap_or_else(|| cx.system_dark());
    let p = theme::palette(dark);
    // On whole pixels of the screen, for each one of the image to be one of them.
    let scale = cx.env().scale;
    let on_pixels = |at: f32| (at * scale).round() / scale;
    let corner = state.corner_of(cx.window_size());
    let left = on_pixels(state.x.round() - corner.x);
    let top = on_pixels(state.y.round() - corner.y);
    let (width, height) = state.current_size();
    let image = (state.base_w * state.zoom, state.base_h * state.zoom);

    let root = el()
        .key("pin-root")
        .w_full()
        .h_full()
        .opacity(state.opacity())
        .cursor(if state.drag.is_some() {
            Cursor::Grabbing
        } else {
            Cursor::Grab
        })
        .on_hover_change(|s: &mut PinState, inside, tx| {
            tx.instant();
            s.hovered = inside;
        })
        .on_drag(|s: &mut PinState, d, tx| {
            tx.instant();
            match d.phase {
                Phase::Down => s.begin_drag(Pt::new(d.x, d.y), (d.w, d.h)),
                Phase::Move => s.move_drag(Pt::new(d.x, d.y)),
                Phase::Up => s.end_drag(d.cancelled()),
            }
        })
        .on_wheel(|s: &mut PinState, ev: WheelEvent, tx| {
            tx.instant();
            let up = notches(&ev);
            if ev.mods.alt {
                s.adjust_opacity(up * 0.08);
            } else {
                s.zoom_by(WHEEL_STEP.powf(up));
            }
            true
        })
        .on_double_press(|s: &mut PinState| {
            s.trigger_copy();
        })
        .on_secondary_press(|s: &mut PinState, _, tx| {
            tx.instant();
            s.trigger_close();
        });

    let mut card = el()
        .key("pin-card")
        .pin(Some(left), Some(top), None, None)
        .size(width, height)
        .center()
        .child(
            el().key("pin-image")
                .size(image.0, image.1)
                .pixels_fit(&state.pixels, SurfaceFit::Fit),
        );
    for shadow in theme::outline(1.0 / scale) {
        card = card.box_shadow(shadow);
    }
    if width > image.0 || height > image.1 {
        // More card than image.
        card = card.fill(p.surface);
    }

    if let Some(bar) = bar(state, &p) {
        card = card.child(bar);
    }
    root.child(card)
}

/// What the pin is like, and what can be done with it: as much of that as it has room for.
fn bar(state: &PinState, p: &Palette) -> Option<El> {
    /// How large it is with the text and the buttons, with the buttons alone and with those in two
    /// rows, in points.
    const WHOLE: (f32, f32) = (173.0, 22.0);
    const BUTTONS: (f32, f32) = (94.0, 22.0);
    const TWO_ROWS: (f32, f32) = (50.0, 44.0);
    const GAP: f32 = 6.0;
    let (width, height) = state.current_size();
    let opacity = state.opacity();
    let room = width + AROUND - GAP;
    let is_changed = (state.zoom - 1.0).abs() > 0.01 || opacity < 0.99;
    let says_how_it_is = room >= WHOLE.0 && (state.hovered || is_changed);
    if !state.hovered && !says_how_it_is {
        return None;
    }

    let button = |key: &'static str,
                  label: &'static str,
                  image: &'static Icon,
                  color: Color,
                  press: fn(&mut PinState)| {
        row()
            .key(key)
            .role("button")
            .label(label)
            .size(16.0, 16.0)
            .center()
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut PinState, tx: &mut Tx| {
                tx.instant();
                press(s);
            })
            .child(icon(image, 11.0).color(color))
    };
    let ghost = if state.click_through {
        p.stormlight
    } else {
        p.ink_muted
    };
    let turning = [
        button(
            "pin-rotate",
            "Rotate 90°",
            &theme::ICON_ROTATE,
            p.ink_muted,
            PinState::rotate_cw,
        ),
        button(
            "pin-ghost",
            "Click-through ghost mode",
            &theme::ICON_GHOST,
            ghost,
            |pin| pin.set_click_through(!pin.click_through),
        ),
    ];
    let leaving = [
        button(
            "pin-copy",
            "Copy",
            &theme::ICON_COPY,
            p.ink_muted,
            PinState::trigger_copy,
        ),
        button(
            "pin-close",
            "Close",
            &theme::ICON_CLOSE,
            p.ink_muted,
            PinState::trigger_close,
        ),
    ];

    let line = || row().gap(GAP).center_y();
    let is_in_a_row = room >= BUTTONS.0;
    let size = match (says_how_it_is, is_in_a_row) {
        (true, _) => WHOLE,
        (false, true) => BUTTONS,
        (false, false) => TWO_ROWS,
    };
    let mut content = if is_in_a_row { line() } else { col().gap(GAP) };
    if says_how_it_is {
        let percent = |part: f32| (part * 100.0).round() as u32;
        let how = format!("{}% · {}%", percent(state.zoom), percent(opacity));
        content = content.child(text(how).font(theme::MONO_READOUT).color(p.ink));
    }
    if !state.hovered {
        // Nobody could press them.
    } else if is_in_a_row {
        content = content.children(turning.into_iter().chain(leaving));
    } else {
        content = content
            .child(line().children(turning))
            .child(line().children(leaving));
    }
    // In the middle of one that is hardly any larger.
    let inset = |side: f32, own: f32| ((side - own) / 2.0).min(GAP);
    let bar = row()
        .key("pin-hud")
        .pin(
            Some(inset(width, size.0)),
            Some(inset(height, size.1)),
            None,
            None,
        )
        .h(size.1)
        .px(GAP)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .fill(p.surface)
        .border(1.0, p.border)
        .child(content);
    Some(bar)
}

pub fn on_key(state: &mut PinState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    // With the Super key they are for the desktop.
    if ev.mods.logo {
        return false;
    }
    let typed = match &ev.key {
        Key::Text(typed) if typed.is_ascii() => typed.chars().next(),
        // What a US keyboard has in the same place.
        Key::Text(_) => tx.physical_key().and_then(us_character),
        _ => None,
    };
    let (act, repeats): (fn(&mut PinState), bool) = match (&ev.key, typed) {
        (Key::Escape, _) => (PinState::trigger_close, false),
        (Key::Command('c'), _) => (PinState::trigger_copy, false),
        (Key::Command('t'), _) => (|pin| pin.set_click_through(!pin.click_through), false),
        (_, Some('r' | 'R')) => (PinState::rotate_cw, false),
        (_, Some('h' | 'H')) => (PinState::flip_h, false),
        (_, Some('v' | 'V')) => (PinState::flip_v, false),
        (_, Some('0')) => (PinState::reset, false),
        (_, Some('+' | '=')) => (|pin| pin.zoom_by(KEY_STEP), true),
        (_, Some('-')) => (|pin| pin.zoom_by(1.0 / KEY_STEP), true),
        _ => return false,
    };
    tx.instant();
    // One that is held would copy, or turn it, many times a second.
    if repeats || !tx.key_repeat() {
        act(state);
    }
    true
}
