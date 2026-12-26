//! Turning, flipping and resizing the picture.

use std::sync::Arc;

use rune::{El, Pixels, TextEdit, row, text, text_input};
use veil_core::document::{ImageResize, TransformOp};
use veil_core::{AspectPreset, PhysicalRect, SelectionSession};

use super::OverlayState;
use super::commands::{Command, keycaps};
use super::controls::{
    caption, drawer_row, idle_icon_pill, idle_pill, line, mini_icon_pill, mini_pill,
};
use crate::picture::pixels_of;
use crate::theme::{self, Palette};

impl OverlayState {
    /// Turns the picture itself, without the layers, when the session has it turned another way.
    pub fn sync_transform_preview(&mut self) {
        let Some(session) = &self.session else {
            return;
        };
        if session.transform.is_identity() {
            if self.transformed_crop_frame.is_some() {
                self.transformed_pixels = Pixels::new();
                self.transformed_crop_frame = None;
                self.rendered_transform_rev = session.transform_rev;
            }
            return;
        }
        if self.rendered_transform_rev == session.transform_rev
            && self.transformed_crop_frame.is_some()
        {
            return;
        }
        let whole = PhysicalRect::new(0, 0, session.frame.width, session.frame.height);
        let src_phys = session.physical_crop().unwrap_or(whole);
        let longest = whole.width.max(whole.height);
        let all = PhysicalRect::new(0, 0, longest, longest);
        let turned = session.frame.crop_turned(src_phys, session.transform, all);
        if let Some(turned) = turned {
            self.transformed_pixels = pixels_of(&turned);
            self.transformed_crop_frame = Some(Arc::new(turned));
        }
        self.rendered_transform_rev = session.transform_rev;
    }

    /// Show the size there is now, unless another one is just being typed.
    pub fn sync_resize_edits(&mut self) {
        let (w, h) = self.resize_shown;
        let is_typed = |edit: &TextEdit, shown: u32| edit.focused && edit.text != shown.to_string();
        if !is_typed(&self.resize_w_edit, w) && !is_typed(&self.resize_h_edit, h) {
            self.show_size();
        }
    }

    pub(super) fn show_size(&mut self) {
        if let Some(session) = &self.session {
            let (w, h) = session.output_pixel_dims();
            self.resize_w_edit = TextEdit::new(w.to_string());
            self.resize_h_edit = TextEdit::new(h.to_string());
            self.resize_shown = (w, h);
        }
    }

    /// Take the size that was typed, if there is one.
    pub fn apply_custom_resize_edits(&mut self) {
        let typed = |edit: &TextEdit, shown: u32| {
            let side = edit.text.trim().parse::<u32>().ok();
            side.filter(|side| *side != shown)
        };
        let w = typed(&self.resize_w_edit, self.resize_shown.0);
        let h = typed(&self.resize_h_edit, self.resize_shown.1);
        if let Some(session) = &mut self.session {
            session.set_resize_custom(w, h);
        }
        self.show_size();
    }

    /// Forget what is being typed for the size. `false` when nobody is at it.
    pub(super) fn leave_size(&mut self) -> bool {
        let is_there = self.resize_w_edit.focused || self.resize_h_edit.focused;
        if is_there {
            self.show_size();
        }
        is_there
    }
}

fn digits_only(edit: &mut TextEdit) {
    if !edit.text.bytes().all(|byte| byte.is_ascii_digit()) {
        let digits: String = edit.text.chars().filter(char::is_ascii_digit).collect();
        edit.amend_text(digits);
    }
}

fn side_field(
    key: &'static str,
    name: &'static str,
    edit: &TextEdit,
    field: fn(&mut OverlayState) -> &mut TextEdit,
    p: Palette,
) -> El {
    let input = text_input(edit, theme::MONO_READOUT)
        .key(format!("{key}-input"))
        .label(name)
        .color(p.ink)
        .on_edit(field)
        .on_input_change(move |s: &mut OverlayState, _| digits_only(field(s)))
        .on_submit(|s: &mut OverlayState, tx| {
            tx.instant();
            s.apply_custom_resize_edits();
            s.leave_field(tx);
        })
        .on_focus_lost(|s: &mut OverlayState, tx| {
            tx.instant();
            s.apply_custom_resize_edits();
        });
    row()
        .key(key)
        .w(48.0)
        .h(22.0)
        .px(4.0)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .fill(p.well)
        .border(1.0, p.border)
        .role("textbox")
        .child(input)
}

/// The row of the toolbar for turning, flipping and resizing.
pub(super) fn transform_row(state: &OverlayState, session: &SelectionSession, p: Palette) -> El {
    let (width, height) = session.file_dims();
    let why_not = session.why_not_turn();
    let turns = [
        ("xform-ccw", TransformOp::RotateCcw, &theme::ICON_ROTATE_CCW),
        ("xform-cw", TransformOp::RotateCw, &theme::ICON_ROTATE),
        ("xform-fliph", TransformOp::FlipH, &theme::ICON_FLIP_H),
        ("xform-flipv", TransformOp::FlipV, &theme::ICON_FLIP_V),
    ];
    let mut strip = drawer_row("drawer-transform").children(turns.map(|(key, op, ic)| {
        let command = Command::Turn(op);
        let entry = command.entry();
        if let Some(why) = why_not {
            return idle_icon_pill(key, entry.name, why, ic, p);
        }
        let on = op == TransformOp::FlipH && session.transform.flip_h;
        let pill = mini_icon_pill(key, entry.name, entry.does, ic, on, p, move |s, _| {
            s.run(command);
        });
        pill.help_keys(keycaps(entry.keys[0]))
    }));
    if !session.transform.is_identity() || session.resize != ImageResize::Original {
        let entry = Command::Straighten.entry();
        let ic = &theme::ICON_RESET;
        let reset = mini_icon_pill(
            "xform-reset",
            entry.name,
            entry.does,
            ic,
            false,
            p,
            |s, _| {
                s.run(Command::Straighten);
            },
        );
        strip = strip.child(reset.help_keys(keycaps(entry.keys[0])));
    }

    strip = strip.child(line(p));
    let why_not = session.why_not_reshape();
    for aspect in AspectPreset::ALL {
        let key = format!("xform-aspect-{}", aspect.label());
        if let Some(why) = why_not {
            strip = strip.child(idle_pill(key, aspect.label(), why, p));
            continue;
        }
        strip = strip.child(mini_pill(
            key,
            aspect.label(),
            "Keep the region in this aspect ratio",
            session.aspect_preset == aspect,
            p,
            move |s, _| {
                s.change(|session| {
                    session.set_aspect_preset(aspect);
                    true
                });
            },
        ));
    }

    strip = strip.child(line(p));
    for percent in [50, 100, 150, 200] {
        strip = strip.child(mini_pill(
            format!("xform-scale-{percent}"),
            format!("{percent}%"),
            "Make the file larger or smaller",
            session.percent() == Some(percent),
            p,
            move |s, _| {
                s.change(|session| session.set_resize_percent(percent));
            },
        ));
    }

    let custom = matches!(session.resize, ImageResize::Custom { .. });
    strip
        .child(line(p))
        .child(side_field(
            "xform-w",
            "Width in pixels",
            &state.resize_w_edit,
            |s| &mut s.resize_w_edit,
            p,
        ))
        .child(caption("×", p))
        .child(side_field(
            "xform-h",
            "Height in pixels",
            &state.resize_h_edit,
            |s| &mut s.resize_h_edit,
            p,
        ))
        .child(mini_pill(
            "xform-apply-size",
            "Set",
            "Make the picture this large",
            custom,
            p,
            |s, tx| {
                s.apply_custom_resize_edits();
                s.leave_field(tx);
            },
        ))
        .child(
            text(format!("{width}×{height}"))
                .font(theme::MONO_READOUT)
                .color(p.ink_muted),
        )
}
