//! What the settings are made of: check boxes, choices, things to type in and buttons. What
//! pressing one does is up to whoever uses it.

use rune::{Color, Cursor, El, TextEdit, col, el, icon, row, text, text_input};
use veil_core::CleanFrameStyle;

use super::SettingsState;
use super::fields::Field;
use crate::theme::{self, Palette};

/// How high a field, a choice and a button are.
pub const HEIGHT: f32 = 32.0;
const LABEL_WIDTH: f32 = 116.0;

/// What a setting is called, and beside it what it is changed with, or under it where there is no
/// room.
pub fn line(p: Palette, is_narrow: bool, label: &str, control: El) -> El {
    let has_label = !label.is_empty();
    let label = text(label).font(theme::BODY).color(p.ink).wrap();
    if is_narrow {
        return col()
            .w_full()
            .gap(4.0)
            .children(has_label.then_some(label))
            .child(control);
    }
    // The words are on the line of those in the control.
    let above = (HEIGHT - 20.0) / 2.0;
    row()
        .w_full()
        .gap(16.0)
        .items_start()
        .child(el().w(LABEL_WIDTH).pt(above).child(label))
        .child(col().grow(1.0).shrink().min_w(0.0).child(control))
}

/// What a setting does.
pub fn note(p: Palette, words: impl Into<String>) -> El {
    text(words.into())
        .font(theme::NOTE)
        .color(p.ink_muted)
        .wrap_anywhere()
}

/// What is wrong with it.
pub fn problem(p: Palette, reason: &str) -> El {
    text(sentence(reason))
        .font(theme::NOTE)
        .color(p.danger)
        .wrap_anywhere()
}

/// `reason` the way it is written when it stands by itself.
pub fn sentence(reason: &str) -> String {
    let mut chars = reason.chars();
    let first = chars.next().into_iter().flat_map(char::to_uppercase);
    first.chain(chars).collect()
}

/// Yes or no.
pub fn check(p: Palette, key: impl Into<String>, label: &str, note: &str, is_on: bool) -> El {
    row()
        .key(key.into())
        .role("checkbox")
        .label(label)
        .checked(is_on)
        .focusable(true)
        .self_start()
        .min_h(HEIGHT)
        .py(6.0)
        .gap(10.0)
        .items_start()
        .cursor(Cursor::Pointer)
        .child(el().pt(2.0).child(tick(p, is_on)))
        .child(
            col()
                .shrink()
                .min_w(0.0)
                .gap(2.0)
                .child(text(label).font(theme::BODY).color(p.ink).wrap())
                .children((!note.is_empty()).then(|| self::note(p, note))),
        )
}

/// The box of a [`check`], which is where one sees that the keyboard is at it.
pub fn tick(p: Palette, is_on: bool) -> El {
    let square = row()
        .size(16.0, 16.0)
        .center()
        .radius(theme::RADIUS_KEYCAP)
        .focus_ring(2.0, 2.0, p.stormlight);
    if is_on {
        square
            .fill(p.stormlight)
            .child(icon(&theme::ICON_CHECK, 12.0).color(p.on_stormlight))
    } else {
        square.fill(p.well).border(1.0, p.edge)
    }
}

/// The ground on which a few [`segment`]s lie side by side, one of them chosen.
pub fn choice(p: Palette, key: &'static str, label: &str) -> El {
    row()
        .key(key)
        .role("radiogroup")
        .label(label)
        .focus_group()
        .self_start()
        .flex_wrap()
        .padding(2.0)
        .gap(2.0)
        .radius(theme::RADIUS_CONTROL)
        .fill(p.well)
        .border(1.0, p.border)
}

pub fn segment(p: Palette, key: String, label: &str, is_on: bool) -> El {
    let ink = if is_on { p.ink } else { p.ink_muted };
    let segment = one_of(key, label, is_on)
        .h(HEIGHT - 6.0)
        .px(12.0)
        .center()
        .child(text(label).font(theme::CONTROL).color(ink));
    if is_on {
        segment.fill(p.plate()).box_shadow(p.floating()[0])
    } else {
        segment.hover(p.hover)
    }
}

/// The background of `style` to choose, with what it looks like.
pub fn swatch(p: Palette, key: String, style: &CleanFrameStyle, is_on: bool) -> El {
    let look = row()
        .size(28.0, 18.0)
        .center()
        .radius(theme::RADIUS_KEYCAP)
        .border(1.0, p.border);
    let look = if let Some(ends) = style.ground() {
        let [from, to] = ends.map(theme::rgba8_to_color);
        look.linear_gradient(135_f32.to_radians(), [(0.0, from), (1.0, to)])
    } else {
        let none = icon(&theme::ICON_NONE, 12.0).color(p.ink_muted);
        look.fill(p.well).child(none)
    };
    let label = style.preset.label();
    let swatch = one_of(key, label, is_on)
        .h(HEIGHT)
        .pl(6.0)
        .pr(10.0)
        .gap(8.0)
        .center_y()
        .border(1.0, if is_on { p.stormlight } else { p.border })
        .child(look)
        .child(
            text(label)
                .font(theme::CONTROL)
                .color(if is_on { p.ink } else { p.ink_muted }),
        );
    if is_on {
        swatch.fill(p.plate())
    } else {
        swatch.hover(p.hover)
    }
}

fn one_of(key: String, label: &str, is_on: bool) -> El {
    row()
        .key(key)
        .role("radio")
        .label(label)
        .checked(is_on)
        .focusable(true)
        .focus_selected(is_on)
        .radius(theme::RADIUS_CONTROL)
        .cursor(Cursor::Pointer)
}

/// Something to type in, all of it.
pub fn text_box(p: Palette, edit: &TextEdit, field: Field, label: &str, is_wrong: bool) -> El {
    text_input(edit, theme::CODE)
        .key(field.key())
        .label(label)
        .invalid(is_wrong)
        .color(p.ink)
        .min_h(HEIGHT)
        .px(10.0)
        .py((HEIGHT - 18.0) / 2.0)
        .radius(theme::RADIUS_CONTROL)
        .fill(p.well)
        .border(1.0, if is_wrong { p.danger } else { p.edge })
        .focus_within_ring(2.0, 0.0, p.stormlight)
        .on_edit(move |state: &mut SettingsState| state.edit_mut(field))
        .on_input_change(move |state: &mut SettingsState, _| state.typed(field))
        .on_focus_change(move |state: &mut SettingsState, has_it, _| {
            if !has_it {
                state.leave(field);
            }
        })
}

/// `is_main` for the one that does what the window is for.
pub fn button(p: Palette, key: impl Into<String>, label: &str, is_main: bool, can: bool) -> El {
    let button = row()
        .key(key.into())
        .role("button")
        .label(label)
        .focusable(true)
        .disabled(!can)
        .opacity(if can { 1.0 } else { 0.5 })
        .h(HEIGHT)
        .px(14.0)
        .center()
        .radius(theme::RADIUS_CONTROL)
        .cursor(if can {
            Cursor::Pointer
        } else {
            Cursor::Default
        });
    let words = text(label).font(theme::CONTROL);
    if is_main {
        button.fill(p.ink).child(words.color(p.page))
    } else {
        button
            .fill(p.plate())
            .border(1.0, p.edge)
            .hover(p.hover)
            .child(words.color(p.ink))
    }
}

/// A line between two parts.
pub fn rule(p: Palette) -> El {
    el().w_full().h(1.0).fill(p.separator)
}

/// Where in the window one is.
pub fn tab(p: Palette, key: String, label: &str, picture: &'static rune::Icon, is_on: bool) -> El {
    let ink = if is_on { p.ink } else { p.ink_muted };
    let tab = row()
        .key(key)
        .role("tab")
        .label(label)
        .checked(is_on)
        .focusable(true)
        .focus_selected(is_on)
        .w_full()
        .h(HEIGHT)
        .px(10.0)
        .gap(10.0)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .cursor(Cursor::Pointer)
        .fill(if is_on { p.plate() } else { Color::TRANSPARENT })
        .child(icon(picture, 16.0).color(ink))
        .child(text(label).font(theme::CONTROL).color(ink));
    if is_on {
        tab.box_shadow(p.floating()[0])
    } else {
        tab.hover(p.hover)
    }
}
