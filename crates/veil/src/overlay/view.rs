//! Everything on the screen, put together.

use std::sync::PoisonError;

use rune::{
    Cx, El, HelpLook, Mods, Phase, Pixels, Side, SurfaceFit, TextEdit, Tx, WheelEvent, el, row,
    text,
};
use veil_core::geometry::{Pt, RectF, around, beside, place_toolbar};
use veil_core::{SelectionPhase, SelectionSession, SessionAction, Target, Tool};

use super::cards::{Card, Places, pinned};
use super::chrome::{
    add_component_outlines, add_crop_chrome, add_pixel_ruler, add_veil_cutout_multi, badge,
    cursor_for, measures,
};
use super::clean_frame::clean_frame;
use super::colors::color_picker;
use super::commands::ZOOM_STEP;
use super::controls::keycap;
use super::ditox::ditox_picker;
use super::help::keys_card;
use super::images::note;
use super::keys::{before_a_field, on_key_up};
use super::layers::layers_panel;
use super::magnifier::{LOUPE_H, LOUPE_W, loupe_card};
use super::paint::{drawing, text_field};
use super::reading::text_card;
use super::toolbar::toolbar;
use super::{OverlayState, PasteFrom};
use crate::theme::{self, Palette};
use crate::wheel::notches;

pub fn view(state: &OverlayState, cx: &mut Cx<OverlayState>) -> El {
    let dark = state.dark.unwrap_or_else(|| cx.system_dark());
    let p = theme::palette(dark);
    cx.help_look(
        HelpLook::system(dark)
            .fill(p.surface)
            .ink(p.ink)
            .ring(1.0, p.border)
            .radius(theme::RADIUS_CONTROL)
            .padding(8.0, 5.0)
            .font(theme::LABEL)
            .keycaps(p.well, p.ink_muted, theme::KEYCAP, false)
            .side(Side::Top)
            .gap(6.0)
            .delay(0.22)
            .skip_delay(0.35)
            .shadows(p.close_by()),
    );

    let Some(session) = &state.session else {
        return el().key("veil-empty").w_full().h_full();
    };

    let root = el()
        .key("veil-root")
        .w_full()
        .h_full()
        .on_window_focus(|s: &mut OverlayState, focused, tx| {
            if s.take_keys(focused) {
                tx.instant();
            } else {
                tx.live_only();
            }
        })
        .on_drop_files(|s: &mut OverlayState, paths, tx| {
            tx.instant();
            let at = tx.drop_point();
            let at = at.map(|at| Pt::new(at.window_x, at.window_y));
            s.paste(PasteFrom::Files(paths.to_vec()), at);
        })
        .on_key_preview(before_a_field)
        .on_key_up(|s: &mut OverlayState, ev, tx| {
            tx.instant();
            on_key_up(s, ev)
        })
        .child(canvas(state));
    let root = frozen(root, state, session);
    let mut places = Places::new(cx, state, session.view_size());
    let root = match session.crop.filter(|crop| !crop.is_empty()) {
        Some(crop) => with_region(root, crop, state, session, &mut places, p),
        None => without_region(root, state, session, &mut places, p),
    };
    root.children(note(state, p))
}

/// What is pressed, dragged or turned over the capture. It is behind everything else: what happens
/// on a card is none of its business.
fn canvas(state: &OverlayState) -> El {
    el().key("veil-canvas")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .cursor(cursor_for(state))
        .on_pointer_move_local(|s: &mut OverlayState, ev, tx| {
            s.notify_focus();
            // A drag tells by itself where the pointer is.
            if ev.pressing {
                return;
            }
            let ruler = s.follow_modifiers(tx);
            if s.point_at(Pt::new(ev.x, ev.y)) || ruler {
                tx.instant();
            } else {
                tx.live_only();
            }
        })
        .on_hover_change(|s: &mut OverlayState, inside, tx| {
            let session = s.session.as_mut().filter(|_| !inside);
            if session.and_then(|session| session.cursor.take()).is_some() {
                tx.instant();
            } else {
                tx.live_only();
            }
        })
        .on_drag(|s: &mut OverlayState, drag, tx| {
            tx.instant();
            s.follow_modifiers(tx);
            let at = Pt::new(drag.x, drag.y);
            let mut action = None;
            match drag.phase {
                Phase::Down => {
                    s.notify_focus();
                    s.press(at);
                }
                Phase::Move => s.drag_to(at),
                Phase::Up => action = s.release(at, drag.cancelled()),
            }
            s.refresh_loupe();
            if let Some(action) = action {
                s.emit(action);
            }
        })
        .on_wheel(|s: &mut OverlayState, ev: WheelEvent, tx| {
            s.notify_focus();
            if s.turn_wheel(&ev) {
                tx.instant();
            } else {
                tx.live_only();
            }
            true
        })
        .on_double_press(|s: &mut OverlayState, tx: &mut Tx| {
            tx.instant();
            s.notify_focus();
            s.press_twice();
        })
        .on_secondary_press(|s: &mut OverlayState, _, tx| {
            tx.instant();
            s.notify_focus();
            s.step_back(true);
        })
}

/// The picture that was taken, or the part of it that is turned.
fn frozen(mut root: El, state: &OverlayState, session: &SelectionSession) -> El {
    let turned = !session.transform.is_identity();
    if turned || session.monitor.picture.is_some() {
        let ground = theme::rgba8_to_color(theme::GROUND);
        root = root.child(el().key("frozen-obsidian").w_full().h_full().fill(ground));
    }
    let picture = |key: &'static str, place: RectF, pixels: &Pixels| {
        let picture = el()
            .key(key)
            .size(place.w.max(1.0), place.h.max(1.0))
            .pixels_fit(pixels, SurfaceFit::Fill);
        pinned(picture, place)
    };
    if !turned {
        let place = session.monitor.picture_rect();
        root.child(picture("frozen-screen", place, &state.screen_pixels))
    } else if let Some(crop) = session.crop.filter(|crop| !crop.is_empty()) {
        root.child(picture(
            "transformed-screen",
            crop,
            &state.transformed_pixels,
        ))
    } else {
        root
    }
}

fn with_region(
    mut root: El,
    crop: RectF,
    state: &OverlayState,
    session: &SelectionSession,
    places: &mut Places,
    p: Palette,
) -> El {
    let (width, height) = session.view_size();
    let regions = session.all_crops();
    let union = session.union_crop().unwrap_or(crop);
    let veil = theme::veil_color(state.veil_opacity);
    root = add_veil_cutout_multi(root, &regions, width, height, veil);
    let mut preview = state.preview.lock().unwrap_or_else(PoisonError::into_inner);
    preview.follow(session, state.veil_opacity, state.on_drawn.as_ref());
    for (at, region) in regions.iter().enumerate().filter(|(_, r)| !r.is_empty()) {
        root = root.children(drawing(at, *region, session, &mut preview, p));
    }
    root = root.children(clean_frame(session, &preview, state.veil_opacity, p));
    drop(preview);
    let (outlined, tag) = add_component_outlines(root, session, p);
    root = outlined;
    root = add_crop_chrome(root, crop, union, &regions, session, p);
    root = root.children(text_field(state, session, p));

    for region in regions {
        places.avoid(region);
    }
    // While the region is changed all of the screen is free for it.
    if matches!(
        session.phase,
        SelectionPhase::Selected
            | SelectionPhase::Drawing
            | SelectionPhase::MovingAnnotation { .. }
            | SelectionPhase::ResizingAnnotation { .. }
            | SelectionPhase::Erasing { .. }
    ) {
        root = root.children(cards([crop, union], state, session, places, p));
    }
    let loupe = loupe(state, session, places, p);
    let measures = text(measures(session))
        .font(theme::MONO_READOUT)
        .color(p.ink);
    let place = places.put("dim-badge", (120.0, 24.0), |size| beside(crop, size));
    let tag = tag.map(|tag| {
        let place = places.put_with(tag.key, (150.0, 18.0), |size| beside(tag.of, size));
        pinned(tag.draw(p), place)
    });
    root.child(pinned(
        badge("dim-badge", p.border, p).child(measures),
        place,
    ))
    .children(loupe)
    .children(tag)
}

/// The toolbar near one of `regions`, and the cards that are open.
fn cards(
    regions: [RectF; 2],
    state: &OverlayState,
    session: &SelectionSession,
    places: &mut Places,
    p: Palette,
) -> Vec<El> {
    let view @ (width, height) = session.view_size();
    let room = width - 16.0;
    let bar = places.put_card(Card::Toolbar, (820.0, 74.0), |(w, h)| {
        regions.map(|region| {
            let at = place_toolbar(region, w, h, width, height);
            Pt::new(at.x, at.y)
        })
    });
    // It must not get narrower where it is nearer to the edge.
    let toolbar = row()
        .key("toolbar-room")
        .items_start()
        .w(room)
        .child(toolbar(state, session, room, p));
    let mut cards = vec![pinned(toolbar, bar)];
    let corners @ [top, bottom, top_left, bottom_left] = places.corners();
    let mut open = |card, corners: [Pt; 4], el| {
        let place = places.put_card(card, (300.0, 200.0), |_| corners);
        cards.push(pinned(el, place));
    };
    if state.layers_panel_open {
        let panel = layers_panel(state, session, height, p);
        open(Card::Layers, corners, panel);
    }
    if state.ditox_picker_open {
        open(Card::History, corners, ditox_picker(state, height, p));
    }
    if state.ocr_drawer_visible {
        let corners = [bottom, top, bottom_left, top_left];
        open(Card::ReadText, corners, text_card(state, width, p));
    }
    if state.color_picker_open {
        let size = (192.0, 220.0);
        let place = places.put_card(Card::Colors, size, |size| beside(bar, size));
        cards.push(pinned(color_picker(state, p), place));
    }
    if state.keys_open {
        cards.push(keys(state, places, view, p));
    }
    cards
}

fn keys(state: &OverlayState, places: &mut Places, view: (f32, f32), p: Palette) -> El {
    let middle = |(w, h): (f32, f32)| [Pt::new((view.0 - w) * 0.5, (view.1 - h) * 0.5)];
    let place = places.put_card(Card::Keys, (860.0, 420.0), middle);
    pinned(keys_card(state, view, p), place)
}

/// Before there is a region.
fn without_region(
    mut root: El,
    state: &OverlayState,
    session: &SelectionSession,
    places: &mut Places,
    p: Palette,
) -> El {
    root = root.child(
        el().key("veil-full")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .fill(theme::veil_color(state.veil_opacity)),
    );
    if state.keys_open {
        root = root.child(keys(state, places, session.view_size(), p));
    }
    let loupe = loupe(state, session, places, p);
    // The window under the pointer, or with the wheel what is in it or around it.
    if let Some((window, name)) = session.hovered_snap()
        && !window.is_empty()
    {
        let edge = el()
            .key("window-snap-box")
            .size(window.w, window.h)
            .border(1.5, p.stormlight)
            .border_dash(6.0, 4.0);
        let name = text(name)
            .font(theme::MONO_READOUT)
            .color(p.ink)
            .truncate()
            .shrink();
        let pill = badge("window-snap-pill", p.stormlight, p)
            .max_w(480.0)
            .child(name)
            .child(keycap("Click", p));
        let place = places.put("window-snap-pill", (240.0, 24.0), |size| {
            beside(window, size)
        });
        root = root.child(pinned(edge, window)).child(pinned(pill, place));
    }
    if let Some(ruler) = session.active_pixel_ruler()
        && let Some(pointer) = session.cursor
    {
        root = add_pixel_ruler(root, ruler, &session.monitor, p);
        let spans = format!("↔ {}px · ↕ {}px", ruler.span_x(), ruler.span_y());
        let spans = text(spans).font(theme::MONO_READOUT).color(p.stormlight);
        places.keep_clear(near(pointer));
        let place = places.put("ruler-badge", (150.0, 24.0), |size| {
            let [right, left, above_right, above_left] = around(pointer, size, 14.0);
            [above_right, above_left, right, left]
        });
        let badge = badge("ruler-badge", p.stormlight, p).child(spans);
        root = root.child(pinned(badge, place));
    }
    root.children(loupe)
}

/// What is right at the pointer.
fn near(pointer: Pt) -> RectF {
    RectF::new(pointer.x, pointer.y, 0.0, 0.0).grown(12.0)
}

fn loupe(
    state: &OverlayState,
    session: &SelectionSession,
    places: &mut Places,
    p: Palette,
) -> Option<El> {
    let pointer = session.cursor.filter(|_| state.magnifies())?;
    let ((x, y, _), color) = (session.cursor_pixel()?, state.color_under_pointer()?);
    places.keep_clear(near(pointer));
    let place = places.put("loupe", (LOUPE_W, LOUPE_H), |size| {
        around(pointer, size, 18.0)
    });
    Some(pinned(loupe_card(state, (x, y), color, p), place))
}

impl OverlayState {
    /// The keyboard came or went. Returns whether that changes what is shown.
    fn take_keys(&mut self, came: bool) -> bool {
        self.has_keys = came;
        if let Some(tell) = &self.on_keys {
            tell(came);
        }
        // Nobody will tell that they are let go. A drag ends as it began.
        let dragging = self.session.as_ref().is_some_and(|session| {
            !matches!(
                session.phase,
                SelectionPhase::Idle | SelectionPhase::Selected
            )
        });
        !came && !dragging && self.hold_modifiers(Mods::NONE)
    }

    /// Only who has the keyboard knows which modifiers are held, also from before it came. Returns
    /// whether that shows the ruler or takes it away.
    fn follow_modifiers(&mut self, tx: &Tx) -> bool {
        if !self.has_keys {
            return false;
        }
        let held = tx.mods();
        if let Some(tell) = &self.on_modifiers {
            tell(held);
        }
        self.hold_modifiers(held)
    }

    /// The pointer is at `at`. Returns whether that changes what is shown.
    fn point_at(&mut self, at: Pt) -> bool {
        let Some(session) = &mut self.session else {
            return false;
        };
        let choosing = session.phase == SelectionPhase::Idle;
        if !choosing && session.phase != SelectionPhase::Selected {
            return false;
        }
        let under = |session: &SelectionSession| {
            let window = session.hovered_window().map(|window| window.rect);
            (session.hovered(), window)
        };
        let (pixel, before) = (self.magnified, under(session));
        session.on_pointer_move(at);
        let now = under(session);
        // The panels and the ruler are other ones at every pixel.
        let follows = choosing
            && (now.1.is_none()
                || session.snap_level > 0
                || session.ruler_active
                || session.alt_held);
        self.refresh_loupe();
        follows || now != before || self.magnified != pixel
    }

    fn press(&mut self, at: Pt) {
        if let Some(hold) = &self.on_hold {
            hold(true);
        }
        self.hush();
        self.take_typed();
        let picks = self.session.as_mut().is_some_and(|session| {
            session.on_pointer_move(at);
            session.hovered() == Some(Target::Color)
        });
        // The one that is seen there, also when something is drawn on the capture.
        let color = self.color_under_pointer().filter(|_| picks);
        let Some(session) = &mut self.session else {
            return;
        };
        if let Some(color) = color {
            session.pick_color(color);
            self.copy_this_color(color);
        } else {
            session.on_drag_down(at);
            if session.editing.is_some() {
                self.text_edit = TextEdit::new("");
                self.text_edit.focused = true;
            }
        }
        self.follow_session();
    }

    fn drag_to(&mut self, at: Pt) {
        if let Some(session) = &mut self.session {
            session.on_drag_move(at);
            // Where it was moved was the right place for the region there was.
            if session.phase == SelectionPhase::DraggingNew {
                self.cards.put_back(Card::Toolbar);
            }
        }
    }

    /// The button is let go. Returns what is to be done with a new region right away. That ends the
    /// capture, so there is nothing of it while something is drawn on another screen.
    fn release(&mut self, at: Pt, cancelled: bool) -> Option<SessionAction> {
        let drawn_elsewhere = self.on_hold.as_ref().is_some_and(|hold| hold(false));
        let action = self.session.as_mut()?.on_drag_up(at, cancelled);
        self.follow_session();
        action.filter(|_| !drawn_elsewhere)
    }

    /// Up is larger. Returns whether anything changed.
    fn turn_wheel(&mut self, ev: &WheelEvent) -> bool {
        let Some(session) = &mut self.session else {
            return false;
        };
        if ev.mods.ctrl && session.can_zoom() {
            let factor = ZOOM_STEP.powf(notches(ev));
            let at = Pt::new(ev.x, ev.y);
            return self.change(|session| session.zoom_by(factor, at));
        }
        let up = self.wheel.turned(ev);
        if up == 0 {
            return false;
        }
        if session.has_region() {
            session.adjust_stroke_width(0.5 * up as f32);
        } else {
            session.step_snap_level(-up);
        }
        true
    }

    fn press_twice(&mut self) {
        let Some(session) = &mut self.session else {
            return;
        };
        if let Some(at) = session.cursor
            && let Some(existing) = session.try_begin_edit_text_at(at)
        {
            self.text_edit = TextEdit::new(existing);
            self.text_edit.focused = true;
        } else if session.crop.is_none()
            || (session.last_crop_from_snap && session.tools.active == Tool::Select)
        {
            session.select_fullscreen();
        }
        self.follow_session();
    }
}
