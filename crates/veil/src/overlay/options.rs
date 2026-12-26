//! What there is to choose for the tool in hand, or for the layer that is selected.

use rune::El;
use veil_core::document::{FillStyle, ShapeKind, TextBg};
use veil_core::{RedactMode, SelectionSession, Tool, ToolChoices};

use super::controls::{caption, choice, drawer_row, line, mini_icon_pill, mini_pill, stepper};
use crate::theme::{self, Palette};

const fn has_options(tool: Tool) -> bool {
    !matches!(
        tool,
        Tool::Select | Tool::SmartErase | Tool::Eyedropper | Tool::Eraser
    )
}

pub(super) fn tool_options(session: &SelectionSession, p: Palette) -> Option<El> {
    let (tool, now) = session.options();
    if !has_options(tool) {
        return None;
    }
    let strip = drawer_row("drawer-tool-options")
        .child(caption(tool.label(), p))
        .child(line(p));
    Some(match tool {
        Tool::Arrow => arrow(strip, now, p),
        Tool::Rect => shape(strip, now, p),
        Tool::Freehand => opacity(strip, now.stroke_opacity, [1.0, 0.7, 0.4], p),
        Tool::Highlighter => opacity(strip, now.highlighter_opacity, [0.34, 0.6, 0.9], p),
        Tool::Redact => redaction(strip, now, p),
        Tool::Text => letters(strip, now, p),
        Tool::Step => steps(strip, now, session.next_step_number(), p),
        _ => dimmed(strip, now, p),
    })
}

fn arrow(strip: El, now: ToolChoices, p: Palette) -> El {
    let (double, dashed) = (now.arrow_double, now.arrow_dashed);
    strip
        .child(choice(
            "opt-arrow-single",
            "1-Head",
            "A head at the end",
            !double,
            p,
            |session| session.set_arrow_double(false),
        ))
        .child(choice(
            "opt-arrow-double",
            "Both",
            "A head at both ends",
            double,
            p,
            |session| session.set_arrow_double(true),
        ))
        .child(line(p))
        .child(choice(
            "opt-arrow-solid",
            "Solid",
            "Solid line",
            !dashed,
            p,
            |session| session.set_arrow_dashed(false),
        ))
        .child(choice(
            "opt-arrow-dash",
            "Dashed",
            "Dashed line",
            dashed,
            p,
            |session| session.set_arrow_dashed(true),
        ))
}

fn shape(mut strip: El, now: ToolChoices, p: Palette) -> El {
    for (key, name, icon, kind) in [
        (
            "opt-shape-rect",
            "Rectangle",
            &theme::ICON_RECT,
            ShapeKind::Rect,
        ),
        (
            "opt-shape-ellipse",
            "Ellipse",
            &theme::ICON_ELLIPSE,
            ShapeKind::Ellipse,
        ),
    ] {
        let on = now.shape_kind == kind;
        strip = strip.child(mini_icon_pill(key, name, name, icon, on, p, move |s, _| {
            s.style(|session| session.set_shape_kind(kind));
        }));
    }
    strip = strip.child(line(p));
    for (fill, name, tip) in [
        (FillStyle::Outline, "Outline", "Only the outline"),
        (FillStyle::Tinted, "Tint", "Lightly filled"),
        (FillStyle::Solid, "Solid", "Filled"),
    ] {
        strip = strip.child(choice(
            format!("opt-fill-{name}"),
            name,
            tip,
            now.rect_fill == fill,
            p,
            move |session| session.set_rect_fill(fill),
        ));
    }
    if now.shape_kind == ShapeKind::Rect {
        strip = strip.child(line(p));
        for (radius, name) in [(0.0, "0px"), (6.0, "6px"), (12.0, "12px")] {
            strip = strip.child(choice(
                format!("opt-rad-{name}"),
                name,
                "How round the corners are",
                (now.rect_corner_radius - radius).abs() < 1.0,
                p,
                move |session| session.set_rect_corner_radius(radius),
            ));
        }
    }
    let dashed = now.rect_dashed;
    strip.child(line(p)).child(choice(
        "opt-shape-dash",
        "Dashed",
        "Dashed outline",
        dashed,
        p,
        move |session| session.set_rect_dashed(!dashed),
    ))
}

fn opacity(strip: El, now: f32, steps: [f32; 3], p: Palette) -> El {
    let steps = steps.map(|step| {
        let percent = (step * 100.0).round() as u32;
        choice(
            format!("opt-op-{percent}"),
            format!("{percent}%"),
            "How much of it can be seen",
            (now - step).abs() < 0.08,
            p,
            move |session| session.set_stroke_opacity(step),
        )
    });
    strip.child(caption("Opacity", p)).children(steps)
}

fn redaction(mut strip: El, now: ToolChoices, p: Palette) -> El {
    let mode = now.redact_mode;
    for (other, name, tip) in [
        (RedactMode::Pixelate, "Pix", "Large pixels"),
        (RedactMode::Blur, "Blur", "Blurred"),
        (
            RedactMode::Solid,
            "Black",
            "Black: nothing at all can be made out",
        ),
    ] {
        strip = strip.child(choice(
            format!("opt-redact-{name}"),
            name,
            tip,
            mode == other,
            p,
            move |session| session.set_redact_mode(other),
        ));
    }
    let strength = match mode {
        RedactMode::Pixelate => Some(now.pixelate_block_px),
        RedactMode::Blur => Some(now.blur_radius),
        RedactMode::Solid => None,
    };
    if let Some(strength) = strength {
        strip = strip
            .child(line(p))
            .child(caption("Strength", p))
            .children(stepper(
                "opt-redact",
                ["Weaker", "Stronger"],
                format!("{strength}px"),
                p,
                |session, way| session.adjust_redact_strength(way * 2),
            ));
    }
    let inverse = now.redact_inverse;
    strip.child(line(p)).child(choice(
        "opt-redact-inverse",
        "Around",
        "Hide everything around it instead",
        inverse,
        p,
        move |session| session.set_redact_inverse(!inverse),
    ))
}

fn letters(mut strip: El, now: ToolChoices, p: Palette) -> El {
    for (key, name, tip, mono) in [
        ("opt-text-sans", "Sans", "IBM Plex Sans", false),
        ("opt-text-mono", "Mono", "IBM Plex Mono", true),
    ] {
        strip = strip.child(choice(
            key,
            name,
            tip,
            now.text_mono == mono,
            p,
            move |session| session.set_text_mono(mono),
        ));
    }
    strip = strip.child(line(p));
    for (ground, name, tip) in [
        (TextBg::None, "Plain", "Nothing behind it"),
        (TextBg::DarkPill, "Dark", "On a dark ground"),
        (TextBg::TintedPill, "Tint", "On a ground of its color"),
    ] {
        strip = strip.child(choice(
            format!("opt-text-bg-{name}"),
            name,
            tip,
            now.text_bg == ground,
            p,
            move |session| session.set_text_bg(ground),
        ));
    }
    strip.child(line(p)).children(stepper(
        "opt-text",
        ["Smaller", "Larger"],
        format!("{}pt", now.text_size.round()),
        p,
        |session, way| {
            let size = session.options().1.text_size;
            session.set_text_size(size + 2.0 * way as f32);
        },
    ))
}

fn steps(strip: El, now: ToolChoices, next: u32, p: Palette) -> El {
    strip
        .child(caption("Size", p))
        .children(stepper(
            "opt-step",
            ["Smaller", "Larger"],
            format!("{}px", now.step_radius.round()),
            p,
            |session, way| {
                let radius = session.options().1.step_radius;
                session.set_step_radius(radius + 2.0 * way as f32);
            },
        ))
        .child(line(p))
        .child(caption("Next", p))
        .child(mini_pill(
            "opt-step-reset",
            format!("#{next}"),
            "Begin again with 1",
            false,
            p,
            |s, _| s.style(SelectionSession::reset_step_counter),
        ))
}

fn dimmed(strip: El, now: ToolChoices, p: Palette) -> El {
    let steps = [0.40, 0.58, 0.78].map(|dim: f32| {
        let percent = (dim * 100.0).round() as u32;
        choice(
            format!("opt-spot-{percent}"),
            format!("{percent}%"),
            "How dark it is around it",
            (now.spotlight_dim - dim).abs() < 0.08,
            p,
            move |session| session.set_spotlight_dim(dim),
        )
    });
    strip.child(caption("Dim", p)).children(steps)
}
