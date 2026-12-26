//! The frame around the picture.

use rune::{Cursor, El, Side, Tx, el, icon, row};
use veil_core::{FramePreset, MultiLayout, Rgba8, SelectionSession};

use super::OverlayState;
use super::colors::Picked;
use super::controls::{caption, choice, drawer_row, line, mini_pill};
use super::preview::Preview;
use crate::theme::{self, Palette};

/// The frame as it will be in the file. As long as the exporter has not drawn it, or the region is
/// being dragged, a line is where it ends. Regions that are put next to each other have it around
/// all of them, which cannot be shown on the capture.
pub(super) fn clean_frame(
    session: &SelectionSession,
    preview: &Preview,
    veil: f32,
    p: Palette,
) -> Vec<El> {
    let apart = session.region_count() > 1 && session.multi_layout != MultiLayout::Spatial;
    let Some(shown) = session
        .union_crop()
        .filter(|_| session.clean_frame && !apart)
    else {
        return Vec::new();
    };
    preview.frame(session, veil).unwrap_or_else(|| {
        let style = session.clean_frame_style;
        let card = shown.grown(style.padding as f32 * session.tool_scale());
        vec![
            el().key("clean-frame-edge")
                .pin(Some(card.x), Some(card.y), None, None)
                .size(card.w, card.h)
                .border(1.0, p.stormlight)
                .border_dash(4.0, 4.0),
        ]
    })
}

fn swatch(preset: FramePreset, on: bool, p: Palette) -> El {
    let swatch = row()
        .key(format!("frame-preset-{}", preset.label()))
        .label(preset.label())
        .help(preset.label())
        .help_side(Side::Bottom)
        .size(18.0, 18.0)
        .center()
        .radius(theme::RADIUS_CONTROL)
        .border(
            if on { 2.0 } else { 1.0 },
            if on { p.stormlight } else { p.border },
        )
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut OverlayState, tx: &mut Tx| {
            tx.instant();
            s.style(|session| session.set_clean_frame_preset(preset));
        });
    if preset == FramePreset::None {
        let none = icon(&theme::ICON_NONE, 12.0).color(p.ink_muted);
        return swatch.fill(p.well).child(none);
    }
    let (from, to) = preset.swatch_rgb();
    let color = |[r, g, b]: [u8; 3]| theme::rgba8_to_color(Rgba8::rgb(r, g, b));
    swatch.linear_gradient(135_f32.to_radians(), [(0.0, color(from)), (1.0, color(to))])
}

/// The row of the toolbar with what the frame can look like.
pub(super) fn frame_row(session: &SelectionSession, p: Palette) -> El {
    let (framed, style) = (session.clean_frame, session.clean_frame_style);
    let custom = framed && style.preset == FramePreset::Custom;
    let mut strip = drawer_row("drawer-clean-frame")
        .child(choice(
            "frame-toggle-on",
            if framed { "Frame ON" } else { "Frame OFF" },
            "Put a frame around the picture or take it away",
            framed,
            p,
            SelectionSession::toggle_clean_frame,
        ))
        .child(line(p))
        .children(
            FramePreset::ALL_BUILTINS
                .map(|preset| swatch(preset, framed && style.preset == preset, p)),
        )
        .child(mini_pill(
            "frame-preset-custom",
            "Custom",
            "Choose any other color",
            custom,
            p,
            |s, _| s.open_color_picker(Picked::Frame),
        ))
        .child(line(p))
        .child(caption("Edge", p));
    for padding in [16, 32, 48] {
        strip = strip.child(choice(
            format!("frame-pad-{padding}"),
            padding.to_string(),
            "How wide the frame is",
            style.padding == padding,
            p,
            move |session| session.set_clean_frame_padding(padding),
        ));
    }
    strip = strip.child(caption("Corners", p));
    for radius in [0, 8, 16] {
        strip = strip.child(choice(
            format!("frame-rad-{radius}"),
            radius.to_string(),
            "How round the corners of the picture are",
            style.corner_radius == radius,
            p,
            move |session| session.set_clean_frame_radius(radius),
        ));
    }
    strip.child(line(p)).child(choice(
        "frame-shadow-toggle",
        "Shadow",
        "A shadow below the picture",
        style.shadow,
        p,
        SelectionSession::toggle_clean_frame_shadow,
    ))
}
