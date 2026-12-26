//! The panels that float over the capture: what they have in common, where they go, and moving them
//! out of the way.

use rune::{Cursor, Cx, Drag, El, Icon, Phase, Tx, col, icon, row, text};
use veil_core::geometry::{NEVER, Pt, RectF, Taken, on_screen, place_panel};

use super::controls::mini_icon_pill;
use super::{OverlayState, lifted};
use crate::theme::{self, Palette};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Card {
    Toolbar,
    Layers,
    History,
    ReadText,
    Colors,
    Keys,
}

impl Card {
    const COUNT: usize = 6;

    pub(super) const fn key(self) -> &'static str {
        match self {
            Self::Toolbar => "action-bar",
            Self::Layers => "layers-panel",
            Self::History => "ditox-picker",
            Self::ReadText => "ocr-drawer",
            Self::Colors => "color-picker-popover",
            Self::Keys => "keys-card",
        }
    }
}

/// Where the cards were put by hand.
#[derive(Default)]
pub(super) struct Cards {
    moved: [Option<Pt>; Card::COUNT],
    /// Where the card was that is being moved, and where it had been put before.
    held: Option<(Pt, Option<Pt>)>,
}

impl Cards {
    /// Let it go where it goes by itself.
    pub(super) fn put_back(&mut self, card: Card) {
        self.moved[card as usize] = None;
    }
}

/// How bad it is to cover a region.
const RATHER_NOT: f32 = 1.0;

/// Finds a place for one thing after the other, so that each keeps clear of those before it.
pub(super) struct Places<'a> {
    cx: &'a Cx<OverlayState>,
    cards: &'a Cards,
    view: (f32, f32),
    taken: Vec<Taken>,
}

impl<'a> Places<'a> {
    pub(super) fn new(cx: &'a Cx<OverlayState>, state: &'a OverlayState, view: (f32, f32)) -> Self {
        Self {
            cx,
            cards: &state.cards,
            view,
            taken: Vec::new(),
        }
    }

    /// What should rather be seen.
    pub(super) fn avoid(&mut self, rect: RectF) {
        self.take(rect, RATHER_NOT);
    }

    /// What must be seen.
    pub(super) fn keep_clear(&mut self, rect: RectF) {
        self.take(rect, NEVER);
    }

    fn take(&mut self, rect: RectF, weight: f32) {
        self.taken.push(Taken { rect, weight });
    }

    /// How large the element with this key is. `guess` is only for the first time it is there: the
    /// view is made again before anybody sees it.
    fn size_of(&self, key: &str, guess: (f32, f32)) -> (f32, f32) {
        self.cx.layout_size(key).map_or(guess, |[w, h]| (w, h))
    }

    /// Where the element with this key goes: to the first of the places at which it covers nothing.
    pub(super) fn put<const N: usize>(
        &mut self,
        key: &str,
        guess: (f32, f32),
        wishes: impl FnOnce((f32, f32)) -> [Pt; N],
    ) -> RectF {
        let size = self.size_of(key, guess);
        let at = place_panel(size, &wishes(size), &self.taken, self.view);
        self.found(at, size)
    }

    /// The same for something about a thing in a region, which stays with that when it moves: the
    /// region may be covered.
    pub(super) fn put_with<const N: usize>(
        &mut self,
        key: &str,
        guess: (f32, f32),
        wishes: impl FnOnce((f32, f32)) -> [Pt; N],
    ) -> RectF {
        let size = self.size_of(key, guess);
        let taken = self.taken.iter().filter(|taken| taken.weight >= NEVER);
        let taken: Vec<_> = taken.copied().collect();
        let at = place_panel(size, &wishes(size), &taken, self.view);
        self.found(at, size)
    }

    /// The same for a card, unless it was put somewhere by hand.
    pub(super) fn put_card<const N: usize>(
        &mut self,
        card: Card,
        guess: (f32, f32),
        wishes: impl FnOnce((f32, f32)) -> [Pt; N],
    ) -> RectF {
        let Some(moved) = self.cards.moved[card as usize] else {
            return self.put(card.key(), guess, wishes);
        };
        let size = self.size_of(card.key(), guess);
        self.found(on_screen(moved, size, self.view), size)
    }

    fn found(&mut self, at: Pt, size: (f32, f32)) -> RectF {
        let place = RectF::new(at.x, at.y, size.0, size.1);
        self.keep_clear(place);
        place
    }

    /// The corners of the screen, the right ones first.
    pub(super) fn corners(&self) -> [Pt; 4] {
        let (w, h) = self.view;
        [
            Pt::new(w, 0.0),
            Pt::new(w, h),
            Pt::new(0.0, 0.0),
            Pt::new(0.0, h),
        ]
    }
}

/// What all cards have in common. Whatever is pressed in one stays in it, and a text that is being
/// typed goes on.
pub(super) fn card(which: Card, p: Palette) -> El {
    let card = col()
        .key(which.key())
        .radius(theme::RADIUS_BAR)
        .fill(p.surface)
        .border(1.0, p.border)
        .cursor(Cursor::Default)
        .preserve_focus_on_press(true)
        .on_press(|_: &mut OverlayState, tx: &mut Tx| tx.live_only())
        .on_secondary_press(|_: &mut OverlayState, _, tx| tx.live_only())
        .role("group");
    lifted(card, p)
}

/// Puts it where it goes.
pub(super) fn pinned(el: El, place: RectF) -> El {
    el.pin(Some(place.x), Some(place.y), None, None)
}

/// The first row of a card. By its name the card is moved.
pub(super) fn header(which: Card, ic: &'static Icon, name: impl Into<String>, p: Palette) -> El {
    let name = row()
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .gap(6.0)
        .center_y()
        .child(icon(ic, 13.0).color(p.stormlight))
        .child(text(name.into()).font(theme::LABEL).color(p.ink));
    row()
        .w_full()
        .h(28.0)
        .pl(10.0)
        .pr(6.0)
        .gap(6.0)
        .center_y()
        .child(grip(which, name))
}

/// Lets a card be moved by `el`. With a double click it goes back to where it goes by itself.
pub(super) fn grip(which: Card, el: El) -> El {
    el.key(format!("{}-grip", which.key()))
        .cursor(Cursor::Grab)
        .on_drag(move |s: &mut OverlayState, drag, tx| {
            tx.instant();
            s.move_card(which, drag, tx);
        })
}

pub(super) fn close_button(
    key: &'static str,
    tip: &'static str,
    p: Palette,
    close: impl Fn(&mut OverlayState) + 'static,
) -> El {
    let ic = &theme::ICON_CLOSE;
    mini_icon_pill(key, "Close", tip, ic, false, p, move |s, _| close(s))
}

impl OverlayState {
    fn move_card(&mut self, card: Card, drag: &Drag, tx: &mut Tx) {
        let at = card as usize;
        match drag.phase {
            Phase::Down if drag.clicks == 2 => {
                self.cards.held = None;
                self.cards.put_back(card);
            }
            Phase::Down => {
                self.cards.held = None;
                tx.read_layout(card.key(), move |s: &mut OverlayState, rect, _| {
                    s.cards.held = rect.map(|[x, y, ..]| (Pt::new(x, y), s.cards.moved[at]));
                });
            }
            Phase::Move => {
                if let Some((from, _)) = self.cards.held {
                    self.cards.moved[at] = Some(Pt::new(from.x + drag.dx, from.y + drag.dy));
                }
            }
            Phase::Up => {
                if let Some((_, before)) = self.cards.held.take()
                    && drag.cancelled()
                {
                    self.cards.moved[at] = before;
                }
            }
        }
    }
}
