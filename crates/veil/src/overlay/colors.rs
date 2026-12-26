//! The colour picker.

use rune::{Cursor, Drag, El, Phase, SurfaceFit, TextEdit, Tx, col, el, row, text, text_input};
use veil_core::pixel::{build_hue_bar_rgba, build_sv_square_rgba, hsv_to_rgba8, rgba8_to_hsv};
use veil_core::{CleanFrameStyle, FramePreset, Rgba8, SelectionSession};

use super::OverlayState;
use super::cards::{Card, card, close_button, header};
use super::controls::{choice, mini_pill, rule};
use crate::theme::{self, Palette};

/// What is given the colour that is picked.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Picked {
    /// The selected layer, or else what is drawn next.
    #[default]
    Layer,
    /// The ground of the frame where it begins, in the top left corner.
    Frame,
    /// The same where it ends.
    FrameEnd,
}

impl OverlayState {
    pub fn open_color_picker(&mut self, picked: Picked) {
        self.picked = picked;
        self.show_color(self.color_in_use());
        let hue_rgba = build_hue_bar_rgba(18, 128);
        self.picker_hue_pixels.set(18, 128, hue_rgba);
        self.color_picker_open = true;
    }

    /// The colour that what the picker is for has now.
    fn color_in_use(&self) -> Rgba8 {
        match (&self.session, self.picked) {
            (Some(session), Picked::Layer) => session.options().1.color,
            (Some(session), Picked::Frame) => session.clean_frame_style.custom_color,
            (Some(session), Picked::FrameEnd) => session.clean_frame_style.custom_end(),
            (None, _) => self.custom_color,
        }
    }

    fn show_color(&mut self, color: Rgba8) {
        self.move_picker_to(color);
        self.picker_hex_edit = TextEdit::new(color.to_hex());
        self.picker_hex_wrong = false;
        self.picker_seen = color;
    }

    fn move_picker_to(&mut self, color: Rgba8) {
        let (h, s, v) = rgba8_to_hsv(color);
        self.picker_hue = h;
        self.picker_sat = s;
        self.picker_val = v;
        self.picker_sv_pixels
            .set(128, 128, build_sv_square_rgba(h, 128));
    }

    /// Shows the colour of another layer that is selected now, or another one that this has. What
    /// is chosen in the picker for a layer that is locked stays in it.
    pub(super) fn follow_color(&mut self) {
        let color = self.color_in_use();
        if self.color_picker_open && color != self.picker_seen {
            self.show_color(color);
        }
    }

    /// A drag in the picker is one step to undo, and nothing when it is given up.
    fn picker_drag(&mut self, drag: Drag, set: impl FnOnce(&mut Self)) {
        if drag.phase == Phase::Down {
            self.custom_before = self.custom_color;
            if let Some(session) = &mut self.session {
                session.begin_options_edit();
            }
        }
        if !drag.cancelled() {
            set(self);
        }
        if drag.phase == Phase::Up
            && let Some(session) = &mut self.session
        {
            session.end_options_edit(drag.cancelled());
        }
        if drag.cancelled() {
            self.custom_color = self.custom_before;
            self.show_color(self.color_in_use());
        }
    }

    pub fn set_picker_sv(&mut self, sat: f32, val: f32) {
        self.picker_sat = sat.clamp(0.0, 1.0);
        self.picker_val = val.clamp(0.0, 1.0);
        self.apply_picker_hsv();
    }

    pub fn set_picker_hue(&mut self, hue_deg: f32) {
        self.picker_hue = hue_deg.clamp(0.0, 359.9);
        let sv_rgba = build_sv_square_rgba(self.picker_hue, 128);
        self.picker_sv_pixels.set(128, 128, sv_rgba);
        self.apply_picker_hsv();
    }

    fn apply_picker_hsv(&mut self) {
        self.take_picked(hsv_to_rgba8(
            self.picker_hue,
            self.picker_sat,
            self.picker_val,
        ));
    }

    fn take_picked(&mut self, c: Rgba8) {
        self.picker_hex_edit = TextEdit::new(c.to_hex());
        self.picker_hex_wrong = false;
        if self.picked == Picked::Layer {
            self.custom_color = c;
        }
        if let Some(session) = &mut self.session {
            match self.picked {
                Picked::Layer => session.set_color(c),
                Picked::Frame => {
                    color_frame(session, |style| style.custom_color = c);
                }
                Picked::FrameEnd => {
                    color_frame(session, |style| style.custom_color_to = Some(c));
                }
            }
        }
        self.picker_seen = self.color_in_use();
    }

    /// Take what was typed. `false` when that is no colour.
    pub fn apply_picker_hex(&mut self) -> bool {
        let typed = Rgba8::from_hex(self.picker_hex_edit.text.trim());
        self.picker_hex_wrong = typed.is_none();
        // How much of it can be seen is chosen for each tool.
        let Some(color) = typed.map(|color| Rgba8 { a: 255, ..color }) else {
            return false;
        };
        self.move_picker_to(color);
        self.take_picked(color);
        true
    }
}

/// Change the custom ground of the frame, which is what the frame has then.
fn color_frame(session: &mut SelectionSession, change: impl FnOnce(&mut CleanFrameStyle)) {
    change(&mut session.clean_frame_style);
    session.set_clean_frame_preset(FramePreset::Custom);
}

/// The two colours of the custom ground, and which of them is picked now.
fn ends(style: &CleanFrameStyle, picked: Picked, p: Palette) -> El {
    let end = |key: &'static str, name: &'static str, tip: &'static str, color, which| {
        let open = move |s: &mut OverlayState, _: &mut Tx| s.open_color_picker(which);
        mini_pill(key, name, tip, picked == which, p, open)
            .gap(5.0)
            .child(
                el().size(10.0, 10.0)
                    .radius(2.0)
                    .fill(theme::rgba8_to_color(color))
                    .border(1.0, p.border),
            )
    };
    let (from, to) = (style.custom_color, style.custom_end());
    row()
        .key("picker-ends")
        .w_full()
        .gap(6.0)
        .center_y()
        .child(end(
            "picker-from",
            "From",
            "The color in the top left corner",
            from,
            Picked::Frame,
        ))
        .child(end(
            "picker-to",
            "To",
            "The color in the bottom right corner",
            to,
            Picked::FrameEnd,
        ))
        .child(choice(
            "picker-to-auto",
            "Auto",
            "Let the second color be a little darker than the first",
            style.custom_color_to.is_none(),
            p,
            |session| color_frame(session, |style| style.custom_color_to = None),
        ))
}

pub(super) fn color_picker(state: &OverlayState, p: Palette) -> El {
    let session = state.session.as_ref();
    let frame = session.filter(|_| state.picked != Picked::Layer);
    let name = if frame.is_some() {
        "Frame color"
    } else {
        "Color"
    };
    let ends = frame.map(|session| ends(&session.clean_frame_style, state.picked, p));
    let shade = el()
        .key("picker-sv-square")
        .size(128.0, 128.0)
        .radius(theme::RADIUS_CONTROL)
        .border(1.0, p.border)
        .cursor(Cursor::Crosshair)
        .on_drag(|s: &mut OverlayState, d, tx| {
            tx.instant();
            let (x, y) = (d.x / 128.0, d.y / 128.0);
            s.picker_drag(*d, |s| s.set_picker_sv(x, 1.0 - y));
        })
        .pixels_fit(&state.picker_sv_pixels, SurfaceFit::Fill);
    let hue = el()
        .key("picker-hue-bar")
        .size(20.0, 128.0)
        .radius(theme::RADIUS_CONTROL)
        .border(1.0, p.border)
        .cursor(Cursor::Crosshair)
        .on_drag(|s: &mut OverlayState, d, tx| {
            tx.instant();
            let y = d.y / 128.0;
            s.picker_drag(*d, |s| s.set_picker_hue(y * 359.9));
        })
        .pixels_fit(&state.picker_hue_pixels, SurfaceFit::Fill);
    let color = hsv_to_rgba8(state.picker_hue, state.picker_sat, state.picker_val);
    let hex = text_input(&state.picker_hex_edit, theme::MONO_READOUT)
        .key("picker-hex-input")
        .label("Hex color")
        .color(p.ink)
        .invalid(state.picker_hex_wrong)
        .on_edit(|s: &mut OverlayState| &mut s.picker_hex_edit)
        .on_input_change(|s: &mut OverlayState, _| s.picker_hex_wrong = false)
        .on_submit(|s: &mut OverlayState, tx| {
            tx.instant();
            if s.apply_picker_hex() {
                s.leave_field(tx);
            }
        });
    let wrong = state.picker_hex_wrong.then(|| {
        text("Write it like #8A63FF or #83F")
            .font(theme::KEYCAP)
            .color(p.danger)
    });

    card(Card::Colors, p)
        .w(192.0)
        .child(
            header(Card::Colors, &theme::ICON_EYEDROPPER, name, p).child(close_button(
                "picker-close",
                "Close (Esc)",
                p,
                |s| s.color_picker_open = false,
            )),
        )
        .child(rule(p))
        .child(
            col()
                .w_full()
                .padding(12.0)
                .gap(8.0)
                .children(ends)
                .child(row().w_full().justify_between().child(shade).child(hue))
                .child(
                    row()
                        .w_full()
                        .gap(6.0)
                        .center_y()
                        .child(
                            el().size(22.0, 22.0)
                                .radius(theme::RADIUS_CONTROL)
                                .fill(theme::rgba8_to_color(color))
                                .border(1.0, p.border),
                        )
                        .child(
                            row()
                                .key("picker-hex")
                                .grow(1.0)
                                .min_w(0.0)
                                .h(24.0)
                                .px(6.0)
                                .center_y()
                                .radius(theme::RADIUS_CONTROL)
                                .fill(p.well)
                                .border(
                                    1.0,
                                    if state.picker_hex_wrong {
                                        p.danger
                                    } else {
                                        p.border
                                    },
                                )
                                .role("textbox")
                                .child(hex),
                        )
                        .child(mini_pill(
                            "picker-apply-hex",
                            "Apply",
                            "Take this color",
                            true,
                            p,
                            |s, tx| {
                                if s.apply_picker_hex() {
                                    s.color_picker_open = false;
                                    s.leave_field(tx);
                                }
                            },
                        )),
                )
                .children(wrong),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_no_colour_is_told_and_changes_nothing() {
        let mut state = OverlayState::default();
        state.open_color_picker(Picked::Layer);
        let before = state.custom_color;
        state.picker_hex_edit = TextEdit::new("#12");
        assert!(!state.apply_picker_hex());
        assert!(state.picker_hex_wrong && state.custom_color == before);
        assert_eq!(state.picker_hex_edit.text, "#12");

        state.picker_hex_edit = TextEdit::new(" 0af ");
        assert!(state.apply_picker_hex());
        assert!(!state.picker_hex_wrong);
        assert_eq!(state.custom_color, Rgba8::rgb(0, 170, 255));
    }
}
