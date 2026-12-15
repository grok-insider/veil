//! Contextual toolbar drawers (Tool Options, Photo Transform & Resize, Clean Frame Presets),
//! floating Layers panel, Custom HSV + Hex Color Picker popover, and inline OCR drawer
//! for [`crate::overlay::OverlayState`].

use rune::{
    Cursor, El, Icon, Phase, ScrollSpec, SurfaceFit, Tx, auto_grow, col, el, icon, row,
    spacer, text, text_input,
};
use veil_core::document::{FillStyle, ImageResize, ShapeKind, TextBg, TransformOp};
use veil_core::{AspectPreset, FramePreset, RedactKind, RedactMode, Tool};

use crate::overlay::{OverlayState, floating_shadow};
use crate::theme::{self, Palette};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ToolbarDrawer {
    #[default]
    None,
    ToolOptions,
    Transform,
    CleanFrame,
}

fn mini_pill(
    key: impl Into<String>,
    label: impl Into<String>,
    tip: &'static str,
    active: bool,
    p: Palette,
    on_press: impl Fn(&mut OverlayState, &mut Tx) + 'static,
) -> El {
    let fg = if active { p.stormlight } else { p.ink };
    row()
        .key(key)
        .role("button")
        .help(tip)
        .h(22.0)
        .px(6.0)
        .center()
        .radius(theme::RADIUS_CONTROL)
        .fill(if active { p.active } else { p.well })
        .hover(p.raised)
        .border(1.0, if active { p.stormlight } else { p.border })
        .cursor(Cursor::Pointer)
        .on_press_tx(on_press)
        .child(text(label).font(theme::KEYCAP).color(fg))
}

fn mini_icon_pill(
    key: impl Into<String>,
    tip: &'static str,
    ic: &'static Icon,
    active: bool,
    p: Palette,
    on_press: impl Fn(&mut OverlayState, &mut Tx) + 'static,
) -> El {
    let fg = if active { p.stormlight } else { p.ink };
    row()
        .key(key)
        .role("button")
        .help(tip)
        .size(22.0, 22.0)
        .center()
        .radius(theme::RADIUS_CONTROL)
        .fill(if active { p.active } else { p.well })
        .hover(p.raised)
        .border(1.0, if active { p.stormlight } else { p.border })
        .cursor(Cursor::Pointer)
        .on_press_tx(on_press)
        .child(icon(ic, 12.0).color(fg))
}

fn sep(p: Palette) -> El {
    el().w(1.0).h(14.0).fill(p.separator)
}

pub fn effective_options_tool(session: &veil_core::SelectionSession) -> Option<Tool> {
    if session.active_tool == Tool::Select
        && let Some(idx) = session.selected_annotation
        && let Some(layer) = session.layers.get(idx)
    {
        return match layer.annotation {
            veil_core::Annotation::Arrow { .. } => Some(Tool::Arrow),
            veil_core::Annotation::Rect { .. } => Some(Tool::Rect),
            veil_core::Annotation::Freehand { .. } => Some(Tool::Freehand),
            veil_core::Annotation::Highlighter { .. } => Some(Tool::Highlighter),
            veil_core::Annotation::Redact { .. } => Some(Tool::Redact),
            veil_core::Annotation::Text { .. } => Some(Tool::Text),
            veil_core::Annotation::Step { .. } => Some(Tool::Step),
            veil_core::Annotation::Spotlight { .. } => Some(Tool::Spotlight),
            _ => None,
        };
    }
    match session.active_tool {
        Tool::Arrow
        | Tool::Rect
        | Tool::Freehand
        | Tool::Highlighter
        | Tool::Redact
        | Tool::Text
        | Tool::Step
        | Tool::Spotlight => Some(session.active_tool),
        _ => None,
    }
}

pub fn contextual_drawer_row(
    state: &OverlayState,
    session: &veil_core::SelectionSession,
    p: Palette,
) -> Option<El> {
    match state.active_drawer {
        ToolbarDrawer::None => None,
        ToolbarDrawer::ToolOptions => {
            let tool = effective_options_tool(session)?;
            Some(tool_options_row(tool, session, p))
        }
        ToolbarDrawer::Transform => Some(transform_drawer_row(state, session, p)),
        ToolbarDrawer::CleanFrame => Some(clean_frame_drawer_row(state, session, p)),
    }
}

fn tool_options_row(tool: Tool, session: &veil_core::SelectionSession, p: Palette) -> El {
    let mut strip = row()
        .key("drawer-tool-options")
        .w_full()
        .h(28.0)
        .px(6.0)
        .gap(4.0)
        .center_y()
        .child(text(tool.label()).font(theme::KEYCAP).color(p.ink_muted))
        .child(sep(p));

    match tool {
        Tool::Arrow => {
            let (dbl, dsh) = selected_arrow_opts(session);
            strip = strip
                .child(mini_pill(
                    "opt-arrow-single",
                    "1-Head",
                    "Single-headed arrow",
                    !dbl,
                    p,
                    |s, tx| {
                        tx.instant();
                        if let Some(sess) = &mut s.session {
                            sess.set_arrow_double(false);
                        }
                    },
                ))
                .child(mini_pill(
                    "opt-arrow-double",
                    "Both",
                    "Double-headed arrow",
                    dbl,
                    p,
                    |s, tx| {
                        tx.instant();
                        if let Some(sess) = &mut s.session {
                            sess.set_arrow_double(true);
                        }
                    },
                ))
                .child(sep(p))
                .child(mini_pill(
                    "opt-arrow-solid",
                    "Solid",
                    "Solid arrow shaft",
                    !dsh,
                    p,
                    |s, tx| {
                        tx.instant();
                        if let Some(sess) = &mut s.session {
                            sess.set_arrow_dashed(false);
                        }
                    },
                ))
                .child(mini_pill(
                    "opt-arrow-dash",
                    "Dashed",
                    "Dashed arrow shaft",
                    dsh,
                    p,
                    |s, tx| {
                        tx.instant();
                        if let Some(sess) = &mut s.session {
                            sess.set_arrow_dashed(true);
                        }
                    },
                ));
        }
        Tool::Rect => {
            let (kind, fill, rad, dashed) = selected_shape_opts(session);
            strip = strip
                .child(mini_icon_pill(
                    "opt-shape-rect",
                    "Rectangle shape",
                    &theme::ICON_RECT,
                    kind == ShapeKind::Rect,
                    p,
                    |s, tx| {
                        tx.instant();
                        if let Some(sess) = &mut s.session {
                            sess.set_shape_kind(ShapeKind::Rect);
                        }
                    },
                ))
                .child(mini_icon_pill(
                    "opt-shape-ellipse",
                    "Ellipse / circle shape",
                    &theme::ICON_ELLIPSE,
                    kind == ShapeKind::Ellipse,
                    p,
                    |s, tx| {
                        tx.instant();
                        if let Some(sess) = &mut s.session {
                            sess.set_shape_kind(ShapeKind::Ellipse);
                        }
                    },
                ))
                .child(sep(p));
            for (fk, lbl) in [
                (FillStyle::Outline, "Outline"),
                (FillStyle::Tinted, "Tint"),
                (FillStyle::Solid, "Solid"),
            ] {
                strip = strip.child(mini_pill(
                    format!("opt-fill-{lbl}"),
                    lbl,
                    "Shape fill style",
                    fill == fk,
                    p,
                    move |s, tx| {
                        tx.instant();
                        if let Some(sess) = &mut s.session {
                            sess.set_rect_fill(fk);
                        }
                    },
                ));
            }
            if kind == ShapeKind::Rect {
                strip = strip.child(sep(p));
                for (r_val, lbl) in [(0.0f32, "0px"), (6.0, "6px"), (12.0, "12px")] {
                    strip = strip.child(mini_pill(
                        format!("opt-rad-{lbl}"),
                        lbl,
                        "Corner radius",
                        (rad - r_val).abs() < 1.0,
                        p,
                        move |s, tx| {
                            tx.instant();
                            if let Some(sess) = &mut s.session {
                                sess.set_rect_corner_radius(r_val);
                            }
                        },
                    ));
                }
            }
            strip = strip.child(sep(p)).child(mini_pill(
                "opt-shape-dash",
                "Dashed",
                "Toggle dashed border",
                dashed,
                p,
                move |s, tx| {
                    tx.instant();
                    if let Some(sess) = &mut s.session {
                        sess.set_rect_dashed(!dashed);
                    }
                },
            ));
        }
        Tool::Freehand | Tool::Highlighter => {
            let cur_op = selected_stroke_opacity(session, tool);
            let presets: &[f32] = if tool == Tool::Freehand {
                &[1.0, 0.7, 0.4]
            } else {
                &[0.34, 0.6, 0.9]
            };
            strip = strip.child(text("Opacity").font(theme::KEYCAP).color(p.ink_muted));
            for &op in presets {
                let pct = (op * 100.0).round() as u32;
                strip = strip.child(mini_pill(
                    format!("opt-op-{pct}"),
                    format!("{pct}%"),
                    "Stroke opacity",
                    (cur_op - op).abs() < 0.08,
                    p,
                    move |s, tx| {
                        tx.instant();
                        if let Some(sess) = &mut s.session {
                            sess.set_stroke_opacity(op);
                        }
                    },
                ));
            }
        }
        Tool::Redact => {
            let (mode, strength) = selected_redact_opts(session);
            for (rm, lbl) in [
                (RedactMode::Pixelate, "Pix"),
                (RedactMode::Blur, "Blur"),
                (RedactMode::Solid, "Black"),
            ] {
                strip = strip.child(mini_pill(
                    format!("opt-redact-{lbl}"),
                    lbl,
                    "Redaction mode",
                    mode == rm,
                    p,
                    move |s, tx| {
                        tx.instant();
                        if let Some(sess) = &mut s.session {
                            sess.set_redact_mode(rm);
                        }
                        s.sync_redacts();
                    },
                ));
            }
            if mode != RedactMode::Solid {
                strip = strip
                    .child(sep(p))
                    .child(text("Strength").font(theme::KEYCAP).color(p.ink_muted))
                    .child(mini_icon_pill(
                        "opt-redact-dec",
                        "Decrease redaction intensity",
                        &theme::ICON_MINUS,
                        false,
                        p,
                        |s, tx| {
                            tx.instant();
                            if let Some(sess) = &mut s.session {
                                sess.adjust_redact_strength(-2);
                            }
                            s.sync_redacts();
                        },
                    ))
                    .child(
                        text(format!("{strength}px"))
                            .font(theme::MONO_READOUT)
                            .color(p.ink),
                    )
                    .child(mini_icon_pill(
                        "opt-redact-inc",
                        "Increase redaction intensity",
                        &theme::ICON_PLUS,
                        false,
                        p,
                        |s, tx| {
                            tx.instant();
                            if let Some(sess) = &mut s.session {
                                sess.adjust_redact_strength(2);
                            }
                            s.sync_redacts();
                        },
                    ));
            }
        }
        Tool::Text => {
            let (bg, mono, sz) = selected_text_opts(session);
            strip = strip
                .child(mini_pill(
                    "opt-text-sans",
                    "Sans",
                    "IBM Plex Sans font",
                    !mono,
                    p,
                    |s, tx| {
                        tx.instant();
                        if let Some(sess) = &mut s.session {
                            sess.set_text_mono(false);
                        }
                    },
                ))
                .child(mini_pill(
                    "opt-text-mono",
                    "Mono",
                    "IBM Plex Mono font",
                    mono,
                    p,
                    |s, tx| {
                        tx.instant();
                        if let Some(sess) = &mut s.session {
                            sess.set_text_mono(true);
                        }
                    },
                ))
                .child(sep(p));
            for (bg_mode, lbl) in [
                (TextBg::None, "Plain"),
                (TextBg::DarkPill, "Dark"),
                (TextBg::TintedPill, "Tint"),
            ] {
                strip = strip.child(mini_pill(
                    format!("opt-text-bg-{lbl}"),
                    lbl,
                    "Text background badge",
                    bg == bg_mode,
                    p,
                    move |s, tx| {
                        tx.instant();
                        if let Some(sess) = &mut s.session {
                            sess.set_text_bg(bg_mode);
                        }
                    },
                ));
            }
            strip = strip
                .child(sep(p))
                .child(mini_icon_pill(
                    "opt-text-smaller",
                    "Decrease text size",
                    &theme::ICON_MINUS,
                    false,
                    p,
                    move |s, tx| {
                        tx.instant();
                        if let Some(sess) = &mut s.session {
                            sess.set_text_size(sz - 2.0);
                        }
                    },
                ))
                .child(
                    text(format!("{}pt", sz.round() as u32))
                        .font(theme::MONO_READOUT)
                        .color(p.ink),
                )
                .child(mini_icon_pill(
                    "opt-text-larger",
                    "Increase text size",
                    &theme::ICON_PLUS,
                    false,
                    p,
                    move |s, tx| {
                        tx.instant();
                        if let Some(sess) = &mut s.session {
                            sess.set_text_size(sz + 2.0);
                        }
                    },
                ));
        }
        Tool::Step => {
            let rad = session.step_radius;
            strip = strip
                .child(text("Size").font(theme::KEYCAP).color(p.ink_muted))
                .child(mini_icon_pill(
                    "opt-step-dec",
                    "Smaller step badge",
                    &theme::ICON_MINUS,
                    false,
                    p,
                    move |s, tx| {
                        tx.instant();
                        if let Some(sess) = &mut s.session {
                            sess.set_step_radius(rad - 2.0);
                        }
                    },
                ))
                .child(
                    text(format!("{}px", rad.round() as u32))
                        .font(theme::MONO_READOUT)
                        .color(p.ink),
                )
                .child(mini_icon_pill(
                    "opt-step-inc",
                    "Larger step badge",
                    &theme::ICON_PLUS,
                    false,
                    p,
                    move |s, tx| {
                        tx.instant();
                        if let Some(sess) = &mut s.session {
                            sess.set_step_radius(rad + 2.0);
                        }
                    },
                ))
                .child(sep(p))
                .child(mini_pill(
                    "opt-step-reset",
                    format!("Next #{} · Reset #1", session.next_step_number()),
                    "Reset step counter to #1",
                    false,
                    p,
                    |s, tx| {
                        tx.instant();
                        if let Some(sess) = &mut s.session {
                            sess.reset_step_counter();
                        }
                    },
                ));
        }
        Tool::Spotlight => {
            let cur_dim = selected_spotlight_dim(session);
            strip = strip.child(text("Dim").font(theme::KEYCAP).color(p.ink_muted));
            for &d in &[0.40f32, 0.58, 0.78] {
                let pct = (d * 100.0).round() as u32;
                strip = strip.child(mini_pill(
                    format!("opt-spot-{pct}"),
                    format!("{pct}%"),
                    "Spotlight dim strength",
                    (cur_dim - d).abs() < 0.08,
                    p,
                    move |s, tx| {
                        tx.instant();
                        if let Some(sess) = &mut s.session {
                            sess.set_spotlight_dim(d);
                        }
                    },
                ));
            }
        }
        _ => {}
    }

    strip
}

fn transform_drawer_row(
    state: &OverlayState,
    session: &veil_core::SelectionSession,
    p: Palette,
) -> El {
    let (out_w, out_h) = session.output_pixel_dims();
    let mut strip = row()
        .key("drawer-transform")
        .w_full()
        .h(28.0)
        .px(6.0)
        .gap(3.0)
        .center_y()
        .child(mini_icon_pill(
            "xform-ccw",
            "Rotate 90° CCW ([)",
            &theme::ICON_ROTATE_CCW,
            false,
            p,
            |s, tx| {
                tx.instant();
                if let Some(sess) = &mut s.session {
                    sess.apply_transform(TransformOp::RotateCcw);
                }
                s.sync_transform_preview();
                s.sync_redacts();
                s.sync_resize_edits();
            },
        ))
        .child(mini_icon_pill(
            "xform-cw",
            "Rotate 90° CW (])",
            &theme::ICON_ROTATE,
            false,
            p,
            |s, tx| {
                tx.instant();
                if let Some(sess) = &mut s.session {
                    sess.apply_transform(TransformOp::RotateCw);
                }
                s.sync_transform_preview();
                s.sync_redacts();
                s.sync_resize_edits();
            },
        ))
        .child(mini_icon_pill(
            "xform-fliph",
            "Flip horizontal (Shift+H)",
            &theme::ICON_FLIP_H,
            session.transform.flip_h,
            p,
            |s, tx| {
                tx.instant();
                if let Some(sess) = &mut s.session {
                    sess.apply_transform(TransformOp::FlipH);
                }
                s.sync_transform_preview();
                s.sync_redacts();
            },
        ))
        .child(mini_icon_pill(
            "xform-flipv",
            "Flip vertical (Shift+V)",
            &theme::ICON_FLIP_V,
            false,
            p,
            |s, tx| {
                tx.instant();
                if let Some(sess) = &mut s.session {
                    sess.apply_transform(TransformOp::FlipV);
                }
                s.sync_transform_preview();
                s.sync_redacts();
            },
        ));

    if !session.transform.is_identity() || session.resize != ImageResize::Original {
        strip = strip.child(mini_icon_pill(
            "xform-reset",
            "Reset rotation, flip, and resize (Alt+0)",
            &theme::ICON_RESET,
            false,
            p,
            |s, tx| {
                tx.instant();
                if let Some(sess) = &mut s.session {
                    sess.reset_transforms();
                    sess.set_resize_percent(100);
                }
                s.sync_transform_preview();
                s.sync_redacts();
                s.sync_resize_edits();
            },
        ));
    }

    strip = strip.child(sep(p));
    for aspect in AspectPreset::ALL {
        strip = strip.child(mini_pill(
            format!("xform-aspect-{}", aspect.label()),
            aspect.label(),
            "Lock crop aspect ratio",
            session.aspect_preset == aspect,
            p,
            move |s, tx| {
                tx.instant();
                if let Some(sess) = &mut s.session {
                    sess.set_aspect_preset(aspect);
                }
                s.sync_resize_edits();
            },
        ));
    }

    strip = strip.child(sep(p));
    for (pct, lbl) in [(50u16, "50%"), (100, "100%"), (150, "150%"), (200, "200%")] {
        let active = match session.resize {
            ImageResize::Original => pct == 100,
            ImageResize::ScalePercent(cur) => cur == pct,
            ImageResize::Custom { .. } => false,
        };
        strip = strip.child(mini_pill(
            format!("xform-scale-{pct}"),
            lbl,
            "Lanczos3 export resolution scale (shrink or enlarge)",
            active,
            p,
            move |s, tx| {
                tx.instant();
                if let Some(sess) = &mut s.session {
                    sess.set_resize_percent(pct);
                }
                s.sync_resize_edits();
            },
        ));
    }

    strip = strip
        .child(sep(p))
        .child(
            row()
                .key("xform-custom-w")
                .w(48.0)
                .h(22.0)
                .px(4.0)
                .center_y()
                .radius(theme::RADIUS_CONTROL)
                .fill(p.well)
                .border(1.0, p.border)
                .child(
                    text_input(&state.resize_w_edit, theme::MONO_READOUT)
                        .key("xform-w-input")
                        .label("Export width px")
                        .color(p.ink)
                        .on_edit(|s: &mut OverlayState| &mut s.resize_w_edit)
                        .on_submit(|s: &mut OverlayState, tx| {
                            tx.instant();
                            s.apply_custom_resize_edits();
                        }),
                ),
        )
        .child(text("×").font(theme::KEYCAP).color(p.ink_muted))
        .child(
            row()
                .key("xform-custom-h")
                .w(48.0)
                .h(22.0)
                .px(4.0)
                .center_y()
                .radius(theme::RADIUS_CONTROL)
                .fill(p.well)
                .border(1.0, p.border)
                .child(
                    text_input(&state.resize_h_edit, theme::MONO_READOUT)
                        .key("xform-h-input")
                        .label("Export height px")
                        .color(p.ink)
                        .on_edit(|s: &mut OverlayState| &mut s.resize_h_edit)
                        .on_submit(|s: &mut OverlayState, tx| {
                            tx.instant();
                            s.apply_custom_resize_edits();
                        }),
                ),
        )
        .child(mini_pill(
            "xform-apply-size",
            "Set",
            "Apply custom W×H pixels",
            matches!(session.resize, ImageResize::Custom { .. }),
            p,
            |s, tx| {
                tx.instant();
                s.apply_custom_resize_edits();
            },
        ))
        .child(
            text(format!("{out_w}×{out_h}"))
                .font(theme::MONO_READOUT)
                .color(p.ink_muted),
        );

    strip
}

fn clean_frame_drawer_row(
    _state: &OverlayState,
    session: &veil_core::SelectionSession,
    p: Palette,
) -> El {
    let style = session.clean_frame_style;
    let mut strip = row()
        .key("drawer-clean-frame")
        .w_full()
        .h(28.0)
        .px(6.0)
        .gap(4.0)
        .center_y()
        .child(mini_pill(
            "frame-toggle-on",
            if session.clean_frame { "Frame ON" } else { "Frame OFF" },
            "Toggle Clean Frame backdrop card",
            session.clean_frame,
            p,
            |s, tx| {
                tx.instant();
                if let Some(sess) = &mut s.session {
                    sess.toggle_clean_frame();
                }
            },
        ))
        .child(sep(p));

    for preset in FramePreset::ALL_BUILTINS {
        let active = session.clean_frame && style.preset == preset;
        let (tl, br) = preset.swatch_rgb();
        let c0 = theme::rgba8_to_color(veil_core::Rgba8::rgb(tl[0], tl[1], tl[2]));
        let c1 = theme::rgba8_to_color(veil_core::Rgba8::rgb(br[0], br[1], br[2]));
        let mut sw = row()
            .key(format!("frame-preset-{}", preset.label()))
            .role("button")
            .help(format!("Frame backdrop: {}", preset.label()))
            .size(18.0, 18.0)
            .center()
            .radius(3.0)
            .border(
                if active { 2.0 } else { 1.0 },
                if active { p.stormlight } else { p.border },
            )
            .cursor(Cursor::Pointer)
            .on_press_tx(move |s: &mut OverlayState, tx| {
                tx.instant();
                if let Some(sess) = &mut s.session {
                    sess.set_clean_frame_preset(preset);
                }
            });
        if preset == FramePreset::None {
            sw = sw.fill(p.well).child(text("∅").font(theme::KEYCAP).color(p.ink_muted));
        } else {
            sw = sw.linear_gradient(135.0, [(0.0, c0), (1.0, c1)]);
        }
        strip = strip.child(sw);
    }

    strip = strip
        .child(mini_pill(
            "frame-preset-custom",
            "Custom",
            "Pick custom Clean Frame backdrop color",
            session.clean_frame && style.preset == FramePreset::Custom,
            p,
            |s, tx| {
                tx.instant();
                s.open_color_picker(true);
            },
        ))
        .child(sep(p));

    for pad in [16u32, 32, 48] {
        strip = strip.child(mini_pill(
            format!("frame-pad-{pad}"),
            format!("P{pad}"),
            "Frame outer padding",
            style.padding == pad,
            p,
            move |s, tx| {
                tx.instant();
                if let Some(sess) = &mut s.session {
                    sess.set_clean_frame_padding(pad);
                }
            },
        ));
    }
    strip = strip.child(sep(p));
    for rad in [0u32, 8, 16] {
        strip = strip.child(mini_pill(
            format!("frame-rad-{rad}"),
            format!("R{rad}"),
            "Inner corner radius",
            style.corner_radius == rad,
            p,
            move |s, tx| {
                tx.instant();
                if let Some(sess) = &mut s.session {
                    sess.set_clean_frame_radius(rad);
                }
            },
        ));
    }
    strip = strip.child(mini_pill(
        "frame-shadow-toggle",
        "Shadow",
        "Toggle drop shadow",
        style.shadow,
        p,
        |s, tx| {
            tx.instant();
            if let Some(sess) = &mut s.session {
                sess.toggle_clean_frame_shadow();
            }
        },
    ));

    strip
}

pub fn layers_panel(
    state: &OverlayState,
    session: &veil_core::SelectionSession,
    vw: f32,
    vh: f32,
    p: Palette,
) -> El {
    let panel_w = 296.0f32.min((vw - 24.0).max(220.0));
    let px = (vw - panel_w - 12.0).max(12.0);
    let py = 16.0f32.min((vh - 200.0).max(8.0));

    let header = row()
        .w_full()
        .h(28.0)
        .px(10.0)
        .gap(6.0)
        .center_y()
        .child(icon(&theme::ICON_LAYERS, 13.0).color(p.stormlight))
        .child(
            text(format!("Layers ({})", session.layers.len()))
                .font(theme::LABEL)
                .color(p.ink),
        )
        .child(spacer())
        .child(mini_icon_pill(
            "layers-paste-top",
            "Paste clipboard image layer (Ctrl+V)",
            &theme::ICON_IMAGE,
            false,
            p,
            |s, tx| {
                tx.instant();
                let _ = s.paste_from_clipboard();
            },
        ))
        .child(mini_icon_pill(
            "layers-close",
            "Close Layers panel (Alt+L)",
            &theme::ICON_CLOSE,
            false,
            p,
            |s, tx| {
                tx.instant();
                s.layers_panel_open = false;
            },
        ));

    let mut list = col().w_full().gap(2.0).px(6.0).py(4.0);
    if session.layers.is_empty() {
        list = list.child(
            row()
                .w_full()
                .h(48.0)
                .center()
                .child(text("No layers yet · Ctrl+V image").font(theme::KEYCAP).color(p.ink_muted)),
        );
    } else {
        for (idx, layer) in session.layers.iter().enumerate().rev() {
            let selected = session.selected_annotation == Some(idx);
            let op_pct = (layer.opacity * 100.0).round() as u32;
            let op_next = if op_pct >= 95 {
                0.75
            } else if op_pct >= 70 {
                0.5
            } else if op_pct >= 45 {
                0.25
            } else {
                1.0
            };
            let summary = layer.annotation.display_summary();
            let row_item = row()
                .key(format!("layer-row-{idx}"))
                .w_full()
                .h(26.0)
                .px(5.0)
                .gap(3.0)
                .center_y()
                .radius(theme::RADIUS_CONTROL)
                .fill(if selected { p.active } else { p.well })
                .border(1.0, if selected { p.stormlight } else { p.border })
                .cursor(Cursor::Pointer)
                .on_press_tx(move |s: &mut OverlayState, tx| {
                    tx.instant();
                    if let Some(sess) = &mut s.session {
                        sess.select_tool(Tool::Select);
                        sess.selected_annotation = Some(idx);
                    }
                })
                .child(
                    row()
                        .grow(1.0)
                        .min_w(0.0)
                        .clip_rounded(0.0)
                        .child(
                            text(summary)
                                .font(theme::KEYCAP)
                                .color(if !layer.visible {
                                    p.ink_muted
                                } else if selected {
                                    p.stormlight
                                } else {
                                    p.ink
                                }),
                        ),
                )
                .child(mini_pill(
                    format!("layer-op-{idx}"),
                    format!("{op_pct}%"),
                    "Cycle layer opacity",
                    op_pct < 100,
                    p,
                    move |s, tx| {
                        tx.instant();
                        if let Some(sess) = &mut s.session {
                            sess.set_layer_opacity(idx, op_next);
                        }
                        s.sync_redacts();
                    },
                ))
                .child(mini_icon_pill(
                    format!("layer-up-{idx}"),
                    "Bring forward",
                    &theme::ICON_UP,
                    false,
                    p,
                    move |s, tx| {
                        tx.instant();
                        if let Some(sess) = &mut s.session
                            && idx + 1 < sess.layers.len()
                        {
                            sess.reorder_layer(idx, idx + 1);
                            sess.selected_annotation = Some(idx + 1);
                        }
                        s.sync_redacts();
                    },
                ))
                .child(mini_icon_pill(
                    format!("layer-dn-{idx}"),
                    "Send backward",
                    &theme::ICON_DOWN,
                    false,
                    p,
                    move |s, tx| {
                        tx.instant();
                        if let Some(sess) = &mut s.session
                            && idx > 0
                        {
                            sess.reorder_layer(idx, idx - 1);
                            sess.selected_annotation = Some(idx - 1);
                        }
                        s.sync_redacts();
                    },
                ))
                .child(mini_icon_pill(
                    format!("layer-vis-{idx}"),
                    "Toggle visibility",
                    if layer.visible {
                        &theme::ICON_EYE
                    } else {
                        &theme::ICON_EYE_OFF
                    },
                    !layer.visible,
                    p,
                    move |s, tx| {
                        tx.instant();
                        if let Some(sess) = &mut s.session {
                            sess.toggle_layer_visible(idx);
                        }
                        s.sync_redacts();
                    },
                ))
                .child(mini_icon_pill(
                    format!("layer-lock-{idx}"),
                    "Lock/unlock layer",
                    if layer.locked {
                        &theme::ICON_LOCK
                    } else {
                        &theme::ICON_UNLOCK
                    },
                    layer.locked,
                    p,
                    move |s, tx| {
                        tx.instant();
                        if let Some(sess) = &mut s.session {
                            sess.toggle_layer_locked(idx);
                        }
                    },
                ))
                .child(mini_icon_pill(
                    format!("layer-del-{idx}"),
                    "Delete layer",
                    &theme::ICON_CLOSE,
                    false,
                    p,
                    move |s, tx| {
                        tx.instant();
                        if let Some(sess) = &mut s.session {
                            sess.selected_annotation = Some(idx);
                            sess.delete_selected_annotation();
                        }
                        s.sync_redacts();
                    },
                ));
            list = list.child(row_item);
        }
    }

    let scroll_list = list
        .max_h((vh - 140.0).clamp(120.0, 260.0))
        .scroll(ScrollSpec::default());

    let footer = row()
        .w_full()
        .h(30.0)
        .px(8.0)
        .gap(5.0)
        .center_y()
        .child(mini_pill(
            "layers-paste-img",
            "Paste ^V",
            "Paste current clipboard image as layer",
            false,
            p,
            |s, tx| {
                tx.instant();
                s.paste_from_clipboard();
            },
        ))
        .child(mini_pill(
            "layers-ditox-btn",
            if state.ditox_installed {
                "Ditox Alt+D"
            } else {
                "Get Ditox"
            },
            if state.ditox_installed {
                "Pick an image from Ditox clipboard history as a layer (Alt+D / Ctrl+Shift+V)"
            } else {
                "Install Ditox clipboard history to pick past screenshots as layers (opens GitHub)"
            },
            state.ditox_picker_open,
            p,
            |s, tx| {
                tx.instant();
                if s.ditox_installed {
                    if s.ditox_picker_open {
                        s.ditox_picker_open = false;
                    } else {
                        s.open_ditox_picker();
                    }
                } else {
                    s.open_external_url(veil_platform::ditox_bridge::DITOX_GITHUB_URL);
                }
            },
        ))
        .child(spacer())
        .child(mini_pill(
            "layers-clear-all",
            "Clear",
            "Remove all unlocked layers",
            false,
            p,
            |s, tx| {
                tx.instant();
                if let Some(sess) = &mut s.session {
                    sess.layers.retain(|l| l.locked);
                    sess.selected_annotation = None;
                    sess.annotations_rev += 1;
                    sess.redact_revision += 1;
                }
                s.sync_redacts();
            },
        ));

    floating_shadow(
        col()
            .key("layers-panel")
            .pin(Some(px), Some(py), None, None)
            .w(panel_w)
            .radius(theme::RADIUS_BAR)
            .fill(p.surface)
            .border(1.0, p.border)
            .child(header)
            .child(el().w_full().h(1.0).fill(p.separator))
            .child(scroll_list)
            .child(el().w_full().h(1.0).fill(p.separator))
            .child(footer),
        p,
    )
}

pub fn color_picker_popover(state: &OverlayState, vw: f32, vh: f32, p: Palette) -> El {
    let pop_w = 212.0f32;
    let pop_h = 204.0f32;
    let px = ((vw - pop_w) * 0.5).max(12.0);
    let py = ((vh - pop_h) * 0.5).max(12.0);

    let title = if state.picker_target_clean_frame {
        "Frame Custom Color"
    } else {
        "Custom Ink Color"
    };

    let sv_box = el()
        .key("picker-sv-square")
        .size(128.0, 128.0)
        .radius(3.0)
        .border(1.0, p.border)
        .cursor(Cursor::Crosshair)
        .on_drag(|s: &mut OverlayState, d, tx| {
            tx.instant();
            if matches!(d.phase, Phase::Down | Phase::Move | Phase::Up) {
                let sat = (d.x / 128.0).clamp(0.0, 1.0);
                let val = 1.0 - (d.y / 128.0).clamp(0.0, 1.0);
                s.set_picker_sv(sat, val);
            }
        })
        .pixels_fit(&state.picker_sv_pixels, SurfaceFit::Fill);

    let hue_bar = el()
        .key("picker-hue-bar")
        .size(20.0, 128.0)
        .radius(3.0)
        .border(1.0, p.border)
        .cursor(Cursor::Crosshair)
        .on_drag(|s: &mut OverlayState, d, tx| {
            tx.instant();
            if matches!(d.phase, Phase::Down | Phase::Move | Phase::Up) {
                let hue = (d.y / 128.0).clamp(0.0, 1.0) * 359.9;
                s.set_picker_hue(hue);
            }
        })
        .pixels_fit(&state.picker_hue_pixels, SurfaceFit::Fill);

    let preview_rgba = veil_core::hsv_to_rgba8(state.picker_hue, state.picker_sat, state.picker_val);

    floating_shadow(
        col()
            .key("color-picker-popover")
            .pin(Some(px), Some(py), None, None)
            .w(pop_w)
            .padding(10.0)
            .gap(8.0)
            .radius(theme::RADIUS_BAR)
            .fill(p.surface)
            .border(1.0, p.border)
            .child(
                row()
                    .w_full()
                    .center_y()
                    .child(text(title).font(theme::LABEL).color(p.ink))
                    .child(spacer())
                    .child(mini_icon_pill(
                        "picker-close",
                        "Close color picker",
                        &theme::ICON_CLOSE,
                        false,
                        p,
                        |s, tx| {
                            tx.instant();
                            s.color_picker_open = false;
                        },
                    )),
            )
            .child(row().gap(10.0).child(sv_box).child(hue_bar))
            .child(
                row()
                    .w_full()
                    .gap(6.0)
                    .center_y()
                    .child(
                        el().size(22.0, 22.0)
                            .radius(3.0)
                            .fill(theme::rgba8_to_color(preview_rgba))
                            .border(1.0, p.border),
                    )
                    .child(
                        row()
                            .w(92.0)
                            .h(24.0)
                            .px(6.0)
                            .center_y()
                            .radius(theme::RADIUS_CONTROL)
                            .fill(p.well)
                            .border(1.0, p.border)
                            .child(
                                text_input(&state.picker_hex_edit, theme::MONO_READOUT)
                                    .key("picker-hex-input")
                                    .label("Hex color")
                                    .color(p.ink)
                                    .on_edit(|s: &mut OverlayState| &mut s.picker_hex_edit)
                                    .on_submit(|s: &mut OverlayState, tx| {
                                        tx.instant();
                                        s.apply_picker_hex();
                                    }),
                            ),
                    )
                    .child(mini_pill(
                        "picker-apply-hex",
                        "Apply",
                        "Apply hex color",
                        true,
                        p,
                        |s, tx| {
                            tx.instant();
                            s.apply_picker_hex();
                            s.color_picker_open = false;
                        },
                    )),
            ),
        p,
    )
}

pub fn ocr_drawer(state: &OverlayState, vw: f32, vh: f32, p: Palette) -> El {
    let w = 360.0f32.min(vw - 24.0);
    let bottom_right_clear = !state.layers_panel_open
        && state
            .session
            .as_ref()
            .and_then(|s| s.crop)
            .is_some_and(|c| c.bottom() <= vh - 196.0);
    let (px, py) = if bottom_right_clear {
        ((vw - w - 16.0).max(16.0), (vh - 184.0).max(16.0))
    } else {
        (16.0f32, 16.0f32)
    };

    let mut header = row()
        .w_full()
        .h(28.0)
        .px(10.0)
        .gap(6.0)
        .center_y()
        .child(icon(&theme::ICON_OCR, 13.0).color(p.stormlight))
        .child(text("OCR Text").font(theme::LABEL).color(p.ink));

    if state.ocr_copied_flash && !state.ocr_busy && state.ocr_error.is_none() {
        header = header.child(
            row()
                .h(16.0)
                .px(5.0)
                .center()
                .radius(theme::RADIUS_KEYCAP)
                .fill(p.active)
                .child(text("Copied").font(theme::KEYCAP).color(p.stormlight)),
        );
    }

    header = header
        .child(spacer())
        .child(mini_pill(
            "ocr-rerun",
            "Re-run",
            "Re-run OCR on current selection",
            false,
            p,
            |s, tx| {
                tx.instant();
                s.trigger_inline_ocr();
            },
        ))
        .child(mini_pill(
            "ocr-copy-btn",
            "Copy",
            "Copy recognized text to clipboard",
            true,
            p,
            |s, tx| {
                tx.instant();
                let txt = s.ocr_text_edit.text.clone();
                if !txt.is_empty() {
                    s.copy_text_keep_open(txt);
                }
            },
        ))
        .child(mini_icon_pill(
            "ocr-close-btn",
            "Close OCR drawer",
            &theme::ICON_CLOSE,
            false,
            p,
            |s, tx| {
                tx.instant();
                s.ocr_drawer_visible = false;
            },
        ));

    let body = if state.ocr_busy {
        row()
            .w_full()
            .h(72.0)
            .padding(12.0)
            .center()
            .child(
                text("Recognizing text offline…")
                    .font(theme::LABEL)
                    .color(p.ink_muted),
            )
    } else {
        let field = auto_grow(
            text_input(&state.ocr_text_edit, theme::MONO_READOUT)
                .key("ocr-text-input")
                .label("Extracted OCR text")
                .color(p.ink)
                .on_edit(|s: &mut OverlayState| &mut s.ocr_text_edit),
            4,
            8,
        );
        let mut content = col()
            .w_full()
            .padding(8.0)
            .radius(theme::RADIUS_CONTROL)
            .fill(p.well)
            .border(1.0, p.border);
        if let Some(err) = &state.ocr_error {
            content = content.child(text(err).font(theme::MONO_READOUT).color(p.danger).wrap());
        }
        content.child(field)
    };

    floating_shadow(
        col()
            .key("ocr-drawer")
            .pin(Some(px), Some(py), None, None)
            .w(w)
            .radius(theme::RADIUS_BAR)
            .fill(p.surface)
            .border(1.0, p.border)
            .child(header)
            .child(el().w_full().h(1.0).fill(p.separator))
            .child(col().w_full().padding(8.0).child(body)),
        p,
    )
}

fn selected_arrow_opts(session: &veil_core::SelectionSession) -> (bool, bool) {
    if let Some(idx) = session.selected_annotation
        && let Some(veil_core::Annotation::Arrow {
            double_headed,
            dashed,
            ..
        }) = session.layers.get(idx).map(|l| &l.annotation)
    {
        return (*double_headed, *dashed);
    }
    (session.arrow_double, session.arrow_dashed)
}

fn selected_shape_opts(session: &veil_core::SelectionSession) -> (ShapeKind, FillStyle, f32, bool) {
    if let Some(idx) = session.selected_annotation
        && let Some(veil_core::Annotation::Rect {
            shape,
            fill,
            corner_radius,
            dashed,
            ..
        }) = session.layers.get(idx).map(|l| &l.annotation)
    {
        return (*shape, *fill, *corner_radius, *dashed);
    }
    (
        session.shape_kind,
        session.rect_fill,
        session.rect_corner_radius,
        session.rect_dashed,
    )
}

fn selected_stroke_opacity(session: &veil_core::SelectionSession, tool: Tool) -> f32 {
    if let Some(idx) = session.selected_annotation {
        match session.layers.get(idx).map(|l| &l.annotation) {
            Some(veil_core::Annotation::Freehand { opacity, .. })
            | Some(veil_core::Annotation::Highlighter { opacity, .. }) => return *opacity,
            _ => {}
        }
    }
    if tool == Tool::Highlighter {
        session.highlighter_opacity
    } else {
        session.stroke_opacity
    }
}

fn selected_redact_opts(session: &veil_core::SelectionSession) -> (RedactMode, u32) {
    if let Some(idx) = session.selected_annotation
        && let Some(veil_core::Annotation::Redact { kind, .. }) =
            session.layers.get(idx).map(|l| &l.annotation)
    {
        return match *kind {
            RedactKind::Pixelate { block_px } => (RedactMode::Pixelate, block_px),
            RedactKind::Blur { radius } => (RedactMode::Blur, radius),
            RedactKind::Solid { .. } => (RedactMode::Solid, 0),
        };
    }
    let val = match session.redact_mode {
        RedactMode::Pixelate => session.pixelate_block_px,
        RedactMode::Blur => session.blur_radius,
        RedactMode::Solid => 0,
    };
    (session.redact_mode, val)
}

fn selected_text_opts(session: &veil_core::SelectionSession) -> (TextBg, bool, f32) {
    if let Some(idx) = session.selected_annotation
        && let Some(veil_core::Annotation::Text { bg, mono, size, .. }) =
            session.layers.get(idx).map(|l| &l.annotation)
    {
        return (*bg, *mono, *size);
    }
    (session.text_bg, session.text_mono, session.text_size)
}

fn selected_spotlight_dim(session: &veil_core::SelectionSession) -> f32 {
    if let Some(idx) = session.selected_annotation
        && let Some(veil_core::Annotation::Spotlight { dim_opacity, .. }) =
            session.layers.get(idx).map(|l| &l.annotation)
    {
        return *dim_opacity;
    }
    session.spotlight_dim
}

pub fn ditox_picker_panel(state: &OverlayState, vw: f32, vh: f32, p: Palette) -> El {
    let panel_w = 320.0f32.min((vw - 24.0).max(240.0));
    let px = if state.layers_panel_open {
        let layers_w = 296.0f32.min((vw - 24.0).max(220.0));
        (vw - layers_w - 12.0 - panel_w - 10.0).max(16.0)
    } else {
        (vw - panel_w - 12.0).max(16.0)
    };
    let py = 16.0f32.min((vh - 200.0).max(8.0));

    let mut header = row()
        .w_full()
        .h(28.0)
        .px(10.0)
        .gap(6.0)
        .center_y()
        .child(icon(&theme::ICON_IMAGE, 13.0).color(p.stormlight))
        .child(
            text(format!("Ditox History ({})", state.ditox_items.len()))
                .font(theme::LABEL)
                .color(p.ink),
        )
        .child(spacer());

    if state.ditox_installed || state.ditox_available {
        header = header.child(mini_pill(
            "ditox-refresh",
            "Refresh",
            "Reload recent images from Ditox daemon",
            false,
            p,
            |s, tx| {
                tx.instant();
                s.open_ditox_picker();
            },
        ));
    }

    header = header.child(mini_icon_pill(
        "ditox-close",
        "Close Ditox picker (Esc)",
        &theme::ICON_CLOSE,
        false,
        p,
        |s, tx| {
            tx.instant();
            s.ditox_picker_open = false;
        },
    ));

    let body = if !state.ditox_installed && !state.ditox_available {
        col()
            .w_full()
            .padding(14.0)
            .gap(10.0)
            .child(
                text("Ditox is not installed")
                    .font(theme::LABEL)
                    .color(p.ink),
            )
            .child(
                text("Install Ditox clipboard history to pick past screenshots as layers.")
                    .font(theme::KEYCAP)
                    .color(p.ink_muted)
                    .wrap(),
            )
            .child(
                row().w_full().child(mini_pill(
                    "ditox-open-github",
                    "Open on GitHub",
                    "Open https://github.com/grok-insider/ditox in your browser",
                    true,
                    p,
                    |s, tx| {
                        tx.instant();
                        s.open_external_url(veil_platform::ditox_bridge::DITOX_GITHUB_URL);
                    },
                )),
            )
    } else if state.ditox_loading && state.ditox_items.is_empty() {
        row()
            .w_full()
            .h(96.0)
            .center()
            .child(
                text("Loading images from Ditox…")
                    .font(theme::LABEL)
                    .color(p.ink_muted),
            )
    } else if let Some(err) = &state.ditox_error {
        col()
            .w_full()
            .padding(12.0)
            .gap(4.0)
            .child(text(err).font(theme::MONO_READOUT).color(p.danger).wrap())
    } else if state.ditox_items.is_empty() {
        row()
            .w_full()
            .h(96.0)
            .center()
            .child(
                text("No images stored in Ditox history")
                    .font(theme::LABEL)
                    .color(p.ink_muted),
            )
    } else {
        let mut grid = col().w_full().gap(6.0).px(8.0).py(6.0);
        let card_w = ((panel_w - 22.0) * 0.5).floor();
        for pair in state.ditox_items.chunks(2) {
            let mut r = row().w_full().gap(6.0);
            for item in pair {
                let id = item.id;
                let dims = format!("{}×{}", item.width, item.height);
                let src = item.source_app.as_deref().unwrap_or("");
                let card = col()
                    .key(format!("ditox-item-{id}"))
                    .role("button")
                    .label(format!("Insert Ditox image {dims}"))
                    .help("Click to add image as movable layer")
                    .w(card_w)
                    .radius(theme::RADIUS_CONTROL)
                    .fill(p.well)
                    .hover(p.raised)
                    .border(1.0, p.border)
                    .clip_rounded(theme::RADIUS_CONTROL)
                    .cursor(Cursor::Pointer)
                    .on_press_tx(move |s: &mut OverlayState, tx| {
                        tx.instant();
                        s.pick_ditox_image(id);
                    })
                    .child(
                        el().w_full()
                            .h(72.0)
                            .fill(rune::Color {
                                r: 0.04,
                                g: 0.05,
                                b: 0.07,
                                a: 1.0,
                            })
                            .pixels_fit(&item.pixels, SurfaceFit::Fit),
                    )
                    .child(
                        row()
                            .w_full()
                            .h(20.0)
                            .px(6.0)
                            .gap(4.0)
                            .center_y()
                            .border_sides([1.0, 0.0, 0.0, 0.0], p.separator)
                            .child(
                                text(dims)
                                    .font(theme::MONO_READOUT)
                                    .color(p.ink),
                            )
                            .child(spacer())
                            .child(
                                text(src)
                                    .font(theme::KEYCAP)
                                    .color(p.ink_muted),
                            ),
                    );
                r = r.child(card);
            }
            grid = grid.child(r);
        }
        grid.max_h((vh - 200.0).clamp(160.0, 340.0))
            .scroll(ScrollSpec::default())
    };

    let footer = row()
        .w_full()
        .h(26.0)
        .px(10.0)
        .center_y()
        .child(
            text("Click image to add as layer · Ctrl+Shift+V")
                .font(theme::KEYCAP)
                .color(p.ink_muted),
        );

    floating_shadow(
        col()
            .key("ditox-picker")
            .pin(Some(px), Some(py), None, None)
            .w(panel_w)
            .radius(theme::RADIUS_BAR)
            .fill(p.surface)
            .border(1.0, p.border)
            .child(header)
            .child(el().w_full().h(1.0).fill(p.separator))
            .child(body)
            .child(el().w_full().h(1.0).fill(p.separator))
            .child(footer),
        p,
    )
}
