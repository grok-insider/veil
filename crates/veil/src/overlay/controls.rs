//! The small parts that the toolbar and the panels are made of.

use rune::{Color, Cursor, El, Icon, Side, Tx, el, icon, row, text};
use veil_core::SelectionSession;

use super::OverlayState;
use crate::theme::{self, Palette};

pub(super) fn keycap(label: impl Into<String>, p: Palette) -> El {
    keycap_on(p.well, label, p.ink_muted).border(1.0, p.border)
}

/// One without an edge, for where another colour is behind it.
pub(super) fn keycap_on(fill: Color, label: impl Into<String>, ink: Color) -> El {
    row()
        .h(16.0)
        .px(4.0)
        .center()
        .radius(theme::RADIUS_KEYCAP)
        .fill(fill)
        .child(text(label.into()).font(theme::KEYCAP).color(ink))
}

/// A line between two groups of buttons.
pub(super) fn line(p: Palette) -> El {
    el().w(1.0).h(14.0).fill(p.separator)
}

/// A line between two rows.
pub(super) fn rule(p: Palette) -> El {
    el().w_full().h(1.0).fill(p.separator)
}

/// A row of the toolbar that opens below the others. It does not make the toolbar wider: what does
/// not fit goes on the next line.
pub(super) fn drawer_row(key: &'static str) -> El {
    row()
        .key(key)
        .w(0.0)
        .min_w_frac(1.0)
        .min_h(28.0)
        .px(6.0)
        .flex_wrap()
        .gaps(4.0, 4.0)
        .center_y()
}

/// The name of what the buttons after it are for.
pub(super) fn caption(name: &'static str, p: Palette) -> El {
    text(name).font(theme::KEYCAP).color(p.ink_muted)
}

pub(super) fn readout(value: String, p: Palette) -> El {
    text(value).font(theme::MONO_READOUT).color(p.ink)
}

fn face(key: impl Into<String>, tip: impl Into<String>, on: bool, p: Palette) -> El {
    row()
        .key(key.into())
        .role("button")
        .help(tip)
        .help_side(Side::Bottom)
        .h(22.0)
        .center()
        .radius(theme::RADIUS_CONTROL)
        .fill(if on { p.active } else { p.well })
        .border(1.0, if on { p.stormlight } else { p.border })
}

fn button(
    key: impl Into<String>,
    tip: impl Into<String>,
    on: bool,
    p: Palette,
    on_press: impl Fn(&mut OverlayState, &mut Tx) + 'static,
) -> El {
    face(key, tip, on, p)
        .hover(p.raised)
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut OverlayState, tx: &mut Tx| {
            tx.instant();
            on_press(s, tx);
        })
}

fn ink(on: bool, p: Palette) -> Color {
    if on { p.stormlight } else { p.ink }
}

pub(super) fn mini_pill(
    key: impl Into<String>,
    label: impl Into<String>,
    tip: impl Into<String>,
    on: bool,
    p: Palette,
    on_press: impl Fn(&mut OverlayState, &mut Tx) + 'static,
) -> El {
    let label = text(label.into()).font(theme::KEYCAP).color(ink(on, p));
    button(key, tip, on, p, on_press).px(6.0).child(label)
}

/// With a name for those who cannot see the icon.
pub(super) fn mini_icon_pill(
    key: impl Into<String>,
    name: &'static str,
    tip: impl Into<String>,
    ic: &'static Icon,
    on: bool,
    p: Palette,
    on_press: impl Fn(&mut OverlayState, &mut Tx) + 'static,
) -> El {
    button(key, tip, on, p, on_press)
        .label(name)
        .w(22.0)
        .child(icon(ic, 12.0).color(ink(on, p)))
}

/// A button that cannot do anything now, and why.
fn idle(key: impl Into<String>, why: &'static str, p: Palette) -> El {
    face(key, why, false, p)
        .disabled(true)
        .cursor(Cursor::Default)
}

pub(super) fn idle_pill(
    key: impl Into<String>,
    label: impl Into<String>,
    why: &'static str,
    p: Palette,
) -> El {
    let label = text(label.into()).font(theme::KEYCAP).color(p.off);
    idle(key, why, p).px(6.0).child(label)
}

pub(super) fn idle_icon_pill(
    key: impl Into<String>,
    name: &'static str,
    why: &'static str,
    ic: &'static Icon,
    p: Palette,
) -> El {
    let icon = icon(ic, 12.0).color(p.off);
    idle(key, why, p).label(name).w(22.0).child(icon)
}

/// Chooses something for what is drawn.
pub(super) fn choice(
    key: impl Into<String>,
    label: impl Into<String>,
    tip: &'static str,
    on: bool,
    p: Palette,
    choose: impl Fn(&mut SelectionSession) + 'static,
) -> El {
    mini_pill(key, label, tip, on, p, move |s, _| s.style(&choose))
}

/// A number with a button on each side to make it smaller or larger.
pub(super) fn stepper(
    key: &str,
    tips: [&'static str; 2],
    value: String,
    p: Palette,
    change: impl Fn(&mut SelectionSession, i32) + Clone + 'static,
) -> [El; 3] {
    let less = change.clone();
    [
        mini_icon_pill(
            format!("{key}-dec"),
            "Less",
            tips[0],
            &theme::ICON_MINUS,
            false,
            p,
            move |s, _| s.style(|session| less(session, -1)),
        ),
        readout(value, p),
        mini_icon_pill(
            format!("{key}-inc"),
            "More",
            tips[1],
            &theme::ICON_PLUS,
            false,
            p,
            move |s, _| s.style(|session| change(session, 1)),
        ),
    ]
}

impl OverlayState {
    /// Chooses something for what is drawn next or for the selected layer. A text that is being
    /// typed takes it as well, and goes on.
    pub(super) fn style(&mut self, choose: impl FnOnce(&mut SelectionSession)) {
        let Some(session) = &mut self.session else {
            return;
        };
        choose(session);
        self.follow_color();
        self.go_on_typing();
    }

    /// Gives the keyboard back to the text that is being typed on the capture. `false` when there
    /// is none.
    pub(super) fn go_on_typing(&mut self) -> bool {
        let typing = self.is_editing();
        if typing {
            self.text_edit.focused = true;
        }
        typing
    }

    /// What was typed in the field of a card is taken: the keys are for the capture again.
    pub(super) fn leave_field(&mut self, tx: &mut Tx) {
        if !self.go_on_typing() {
            tx.blur();
        }
    }
}
