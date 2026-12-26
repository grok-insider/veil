//! The strip along the bottom with the whole clip on it, where what is kept is chosen.

use rune::{Color, Cursor, Cx, El, Phase, SurfaceFit, el, row, text};
use veil_core::trim::{CutSpan, Handle, TrimSession};

use super::clip::Clip;
use super::{TRIM_SIZE, TrimState};
use crate::theme::{self, Palette};

const HEIGHT: f32 = 54.0;
/// What there is between it and the sides of the window.
pub const MARGIN: f32 = 14.0;
const HANDLE: f32 = 8.0;

const SHADE: Color = Color {
    r: 0.0,
    g: 0.0,
    b: 0.0,
    a: 0.65,
};
/// Seen on anything there may be in a clip.
const LIGHT: Color = Color {
    r: 0.98,
    g: 0.98,
    b: 0.99,
    a: 0.96,
};

pub fn timeline(clip: &Clip, cursor: Cursor, cx: &mut Cx<TrimState>, p: &Palette) -> El {
    let session = &clip.session;
    let width = cx
        .layout_size("trim-timeline")
        .map_or(TRIM_SIZE.0 - 2.0 * MARGIN, |[width, _]| width);
    let place = |ms| place(session, ms, width);
    let (start, end) = (place(session.in_ms), place(session.out_ms));

    let strip = clip.strip.iter().enumerate().map(|(n, picture)| {
        let slot = el().key(format!("thumb-{n}")).grow(1.0).min_w(0.0).h_full();
        match picture {
            Some(picture) => slot.pixels_fit(picture, SurfaceFit::Fill),
            None => slot,
        }
    });
    let shades = [
        ("trim-before", 0.0, start),
        ("trim-after", end, width - end),
    ];
    let shades = shades
        .into_iter()
        .map(|(key, left, width)| mark(key, left, width).fill(SHADE));
    let cuts = session.cuts.iter().map(|cut| {
        let left = place(cut.start_ms);
        let is_selected = session.selected_cut == Some(cut.id);
        band(cut, left, place(cut.end_ms) - left, is_selected, p)
    });
    let handle = |key, left: f32| {
        // They stay on it at both ends.
        let left = (left - HANDLE / 2.0).min(width - HANDLE).max(0.0);
        mark(key, left, HANDLE).radius(2.0).fill(p.stormlight)
    };
    let playhead = place(session.playhead_ms).min(width - 2.0).max(0.0);

    let timeline = el()
        .key("trim-timeline")
        .w_full()
        .h(HEIGHT)
        .radius(theme::RADIUS_CONTROL)
        .fill(p.well)
        .clip_rounded(theme::RADIUS_CONTROL)
        .cursor(match session.held() {
            Some(Handle::Cut { .. }) => Cursor::Grabbing,
            Some(handle) => cursor_over(handle),
            None => cursor,
        })
        .on_pointer_move_local(|s: &mut TrimState, ev, tx| {
            let over = s
                .clip
                .as_ref()
                .map(|clip| handle_at(&clip.session, ev.x, ev.w));
            let cursor = over.map_or(Cursor::Default, cursor_over);
            if cursor == s.cursor {
                tx.live_only();
            }
            s.cursor = cursor;
        })
        .on_drag(|s: &mut TrimState, drag, tx| {
            tx.instant();
            let (x, width) = (drag.x, drag.w);
            let to = move |session: &TrimSession| {
                TrimSession::px_to_ms(x, width, session.media.duration_ms)
            };
            match drag.phase {
                Phase::Down => s.go(|session| {
                    let handle = handle_at(session, x, width);
                    session.take_hold(handle);
                    if handle == Handle::Playhead {
                        session.drag_to(to(session));
                    }
                }),
                Phase::Move => s.go(|session| session.drag_to(to(session))),
                Phase::Up if drag.cancelled() => s.go(TrimSession::give_up),
                Phase::Up => s.go(TrimSession::let_go),
            }
        })
        .child(row().w_full().h_full().gap(1.0).children(strip))
        .children(shades)
        .children(cuts)
        .child(mark("trim-kept", start, end - start).border(2.0, p.stormlight))
        .child(handle("trim-handle-in", start))
        .child(handle("trim-handle-out", end))
        .child(mark("trim-playhead", playhead, 2.0).fill(LIGHT));
    row().w_full().px(MARGIN).py(8.0).child(timeline)
}

fn place(session: &TrimSession, ms: u64, width: f32) -> f32 {
    TrimSession::ms_to_frac(ms, session.media.duration_ms) * width
}

/// Something on the timeline, from its top to its bottom.
fn mark(key: impl Into<String>, left: f32, width: f32) -> El {
    el().key(key.into())
        .pin(Some(left), Some(0.0), None, Some(0.0))
        .w(width.max(0.0))
}

/// What is cut out from the middle.
fn band(cut: &CutSpan, left: f32, width: f32, is_selected: bool, p: &Palette) -> El {
    /// The least there is room for how long it is in.
    const ROOM: f32 = 42.0;
    let (strength, line) = if is_selected {
        (0.48, 1.5)
    } else {
        (0.36, 1.0)
    };
    let end = |left, right| {
        el().pin(left, Some(0.0), right, Some(0.0))
            .w(4.0)
            .fill(p.danger)
    };
    let band = mark(format!("trim-cut-{}", cut.id), left, width.max(4.0))
        .fill(p.danger.alpha(strength))
        .border(line, p.danger)
        .child(end(Some(0.0), None))
        .child(end(None, Some(0.0)));
    if width < ROOM {
        return band;
    }
    let length = format!("-{:.1}s", cut.duration_ms() as f64 / 1000.0);
    let length = text(length).font(theme::KEYCAP).color(LIGHT);
    band.child(row().w_full().h_full().center().child(length))
}

/// What is taken hold of `x` from the left of a timeline this wide. Where there is nothing, that is
/// the playhead, which comes to the pointer.
pub fn handle_at(session: &TrimSession, x: f32, width: f32) -> Handle {
    /// How far from an end of what is kept it still counts.
    const REACH: f32 = 10.0;
    /// The same for a cut, whose middle is there to move all of it.
    const OUTSIDE: f32 = 6.0;
    let off = |ms| (x - place(session, ms, width)).abs();
    let (to_in, to_out) = (off(session.in_ms), off(session.out_ms));
    if to_in.min(to_out) <= REACH {
        // Even when they are at the same place, both can be dragged away from the other.
        let is_in = to_in < to_out || to_in == to_out && x < place(session, session.in_ms, width);
        return if is_in { Handle::In } else { Handle::Out };
    }
    let cut = session.cuts.iter().find_map(|cut| {
        let (start, end) = (
            place(session, cut.start_ms, width),
            place(session, cut.end_ms, width),
        );
        let inside = ((end - start) * 0.28).clamp(2.5, 7.0);
        if !(start - OUTSIDE..=end + OUTSIDE).contains(&x) {
            return None;
        }
        let (is_start, is_end) = (x <= start + inside, x >= end - inside);
        let is_nearer_start = x - start <= end - x;
        Some(if is_start && (!is_end || is_nearer_start) {
            Handle::CutStart(cut.id)
        } else if is_end {
            Handle::CutEnd(cut.id)
        } else {
            let at = TrimSession::px_to_ms(x, width, session.media.duration_ms);
            Handle::Cut {
                id: cut.id,
                held_at: at.saturating_sub(cut.start_ms),
            }
        })
    });
    cut.unwrap_or(Handle::Playhead)
}

fn cursor_over(handle: Handle) -> Cursor {
    match handle {
        Handle::Cut { .. } => Cursor::Grab,
        Handle::Playhead => Cursor::Pointer,
        _ => Cursor::ResizeColumn,
    }
}
