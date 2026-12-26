//! Moving a pin with the pointer.
//!
//! On Wayland a window is told where in it the pointer is, and not where on the screen. While a
//! button is held, some compositors count from where the window was when it was pressed and others
//! from where it is now, and nobody says when it has got there. A window that went along with the
//! pointer would chase itself.
//!
//! So where nobody else tells where the pointer is, the window does not go along. It is made as
//! large as the screen for as long as the pin is held, and the pin is drawn wherever it belongs in
//! it. Then there are only two corners the pointer can be counted from, far from each other, and
//! the right one is the one that leaves the pointer near where it was.

use super::PinCursor;
use veil_core::{Pt, RectF};

/// How far the pointer goes before the pin goes along: a click that shakes is still a click.
const SHAKES: f32 = 3.0;
/// The least there is between the corners of the small window and of the large one. The pointer
/// never goes half as far from one of its motions to the next.
const APART: f32 = 512.0;

/// A pin that is held.
#[derive(Clone, Debug)]
pub struct Drag {
    /// Where the pin was.
    from: Pt,
    /// Where on the pin it is held.
    hold: Pt,
    /// Where the pointer is on the screen of the pin, and where it was at the press.
    pointer: Pt,
    pressed_at: Pt,
    /// The corner of the window at the press, and those it has had or is about to have since.
    corners: Vec<Pt>,
    pub cursor: Option<PinCursor>,
    pub local: Pt,
    pub recovered: bool,
    is_moving: bool,
    has_room: bool,
}

impl Drag {
    /// Of a pin at `from`, pressed `at` that far into a window that has the first of `corners` and
    /// is about to have the others.
    pub fn begin(from: Pt, at: Pt, corners: Vec<Pt>) -> Self {
        let pointer = corners.first().map_or(at, |corner| plus(*corner, at));
        Self {
            from,
            hold: minus(pointer, from),
            pointer,
            pressed_at: pointer,
            corners,
            cursor: None,
            local: at,
            recovered: false,
            is_moving: false,
            has_room: false,
        }
    }

    /// Whether somebody tells where the pointer is, so that the window can go along with it.
    pub fn is_told(&self) -> bool {
        self.cursor.is_some()
    }

    pub fn from(&self) -> Pt {
        self.from
    }

    pub fn hold(&self) -> Pt {
        self.hold
    }

    pub fn pointer(&self) -> Pt {
        self.pointer
    }

    /// Whether its window is, or is about to be, as large as the screen.
    pub fn has_room(&self) -> bool {
        self.has_room
    }

    /// The window is about to have this `corner`, with room for the pin to go anywhere.
    pub fn give_room(&mut self, corner: Pt) {
        self.corners.push(corner);
        self.has_room = true;
    }

    /// The corner that the pointer is counted from.
    pub fn corner(&self) -> Pt {
        self.corners.first().copied().unwrap_or_default()
    }

    /// The pointer is `at` that far into the window.
    pub fn follow(&mut self, at: Pt) {
        let way = |corner: &Pt| plus(*corner, at).dist(self.pointer);
        let nearest = (0..self.corners.len())
            .min_by(|one, other| way(&self.corners[*one]).total_cmp(&way(&self.corners[*other])));
        // It never has one again that it had before.
        self.corners.drain(..nearest.unwrap_or(0));
        self.goes_to(plus(self.corner(), at));
    }

    pub fn goes_to(&mut self, pointer: Pt) {
        self.pointer = pointer;
        self.is_moving |= pointer.dist(self.pressed_at) > SHAKES;
    }

    /// Where the pin belongs, once the pointer has really gone somewhere.
    pub fn place(&self) -> Option<Pt> {
        self.is_moving.then(|| minus(self.pointer, self.hold))
    }

    /// The pin has become so many times as large. Where it belongs for the pointer to be on the
    /// same spot of it.
    pub fn grow(&mut self, times: (f32, f32)) -> Pt {
        self.hold = Pt::new(self.hold.x * times.0, self.hold.y * times.1);
        minus(self.pointer, self.hold)
    }
}

/// A window with room for a pin to go anywhere on a screen of that size, instead of the `small` one
/// that it has. `None` when nobody knows how large the screen is.
pub fn room(small: RectF, screen: (f32, f32)) -> Option<RectF> {
    if screen.0 == f32::MAX || screen.1 == f32::MAX {
        return None;
    }
    let is_near = small.x.hypot(small.y) < APART;
    let left = if is_near {
        small.x.min(0.0) - APART
    } else {
        0.0
    };
    let mut room = RectF::new(left, 0.0, screen.0.ceil() - left, screen.1.ceil());
    if is_of_size(room, (small.w, small.h)) {
        // How large it is tells which of the two is on the screen.
        room.w += 16.0;
    }
    Some(room)
}

/// Whether `window` is as large as `size`, but for what is lost by rounding.
pub fn is_of_size(window: RectF, size: (f32, f32)) -> bool {
    (window.w - size.0).abs() < 1.5 && (window.h - size.1).abs() < 1.5
}

fn plus(one: Pt, other: Pt) -> Pt {
    Pt::new(one.x + other.x, one.y + other.y)
}

fn minus(one: Pt, other: Pt) -> Pt {
    Pt::new(one.x - other.x, one.y - other.y)
}
