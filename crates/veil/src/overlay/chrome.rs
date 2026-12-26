//! What surrounds the selection: the veil, the outlines and handles, the rulers and the pointer.

use rune::{Color, Cursor, El, el, row, text};
use veil_core::document::ImageResize;
use veil_core::geometry::{
    AnnotationHandle, Handle, RectF, annotation_handles, compute_veil_quads,
};
use veil_core::{
    Annotation, ExportScale, MonitorGeometry, MultiLayout, PALETTE_6, PhysicalRect, PixelRuler,
    SelectionPhase, SelectionSession, Target, Tool,
};

use super::{OverlayState, lifted};
use crate::theme::{self, Palette};

const BADGE_H: f32 = 24.0;

const HANDLE_SIZE: f32 = 7.0;

pub(super) fn cursor_for(state: &OverlayState) -> Cursor {
    let Some(session) = &state.session else {
        return Cursor::Crosshair;
    };
    if session.editing.is_some() {
        return Cursor::Text;
    }
    let held = matches!(
        session.phase,
        SelectionPhase::MovingAnnotation { .. }
            | SelectionPhase::ResizingAnnotation { .. }
            | SelectionPhase::Panning
    );
    match session.hovered() {
        Some(Target::Canvas) if session.tools.active == Tool::Text => Cursor::Text,
        Some(Target::Layer(_)) if session.tools.active == Tool::Eraser => Cursor::Pointer,
        Some(Target::LayerHandle(_, handle)) => annotation_handle_cursor(handle, held),
        Some(Target::Layer(_) | Target::Picture) if held => Cursor::Grabbing,
        Some(Target::Layer(_) | Target::Picture) => Cursor::Grab,
        Some(Target::Region(handle)) => handle_cursor(handle),
        Some(Target::OtherRegion(_)) => Cursor::Move,
        Some(Target::Nothing) => Cursor::Default,
        Some(Target::Color | Target::Canvas | Target::Screen) | None => Cursor::Crosshair,
    }
}

fn annotation_handle_cursor(handle: AnnotationHandle, active: bool) -> Cursor {
    match handle {
        AnnotationHandle::ArrowStart | AnnotationHandle::ArrowEnd => {
            if active {
                Cursor::Grabbing
            } else {
                Cursor::Grab
            }
        }
        AnnotationHandle::Box(h) => handle_cursor(h),
    }
}

fn handle_cursor(handle: Handle) -> Cursor {
    match handle {
        Handle::Move => Cursor::Move,
        Handle::East | Handle::West => Cursor::ResizeColumn,
        Handle::North | Handle::South => Cursor::ResizeRow,
        Handle::NorthWest | Handle::NorthEast | Handle::SouthEast | Handle::SouthWest => {
            Cursor::Crosshair
        }
    }
}

/// What a layer is and what the pointer does with it, to be said beside it.
pub(super) struct Tag {
    pub key: &'static str,
    said: String,
    /// The box around the layer.
    pub of: RectF,
    color: Color,
}

impl Tag {
    pub(super) fn draw(self, p: Palette) -> El {
        lifted(
            row()
                .key(self.key)
                .h(18.0)
                .px(6.0)
                .center()
                .radius(theme::RADIUS_KEYCAP)
                .fill(p.surface)
                .border(1.0, self.color)
                .child(text(self.said).font(theme::KEYCAP).color(self.color)),
            p,
        )
    }
}

/// The outlines of the layer that is selected, pointed at or changed, and of those that the eraser
/// has touched, whatever kind they are. The tag has to go where nothing else is.
pub(super) fn add_component_outlines(
    mut root: El,
    session: &SelectionSession,
    p: Palette,
) -> (El, Option<Tag>) {
    let mut tag = None;
    let hovered = session
        .hovered()
        .filter(|_| session.phase == SelectionPhase::Selected);
    let (hover, hover_handle) = match hovered {
        Some(Target::Layer(id)) => (Some(id), None),
        Some(Target::LayerHandle(id, handle)) => (Some(id), Some(handle)),
        _ => (None, None),
    };
    let hover = hover.filter(|_| session.tools.active == Tool::Select);

    // 1. Selected / actively moving / resizing component: solid Stormlight frame + interactive handles.
    if let Some(id) = session.selected
        && session.editing.and_then(|editing| editing.layer) != Some(id)
        && let (Some(layer), Some(bounds)) = (session.layer(id), session.layer_bounds(id))
    {
        let ann = &layer.annotation;
        let is_arrow = matches!(ann, Annotation::Arrow { .. });
        let b = bounds.grown(if is_arrow { 4.0 } else { 0.0 });
        let is_moving = matches!(session.phase, SelectionPhase::MovingAnnotation { .. });
        let resizing = match session.phase {
            SelectionPhase::ResizingAnnotation { handle, .. } => Some(handle),
            _ => None,
        };
        let mut frame = el()
            .key("ann-selected-outline")
            .pin(Some(b.x), Some(b.y), None, None)
            .size(b.w.max(1.0), b.h.max(1.0))
            .radius(2.0);
        if is_arrow {
            frame = frame
                .border(1.0, p.stormlight.alpha(0.55))
                .border_dash(4.0, 3.0);
        } else {
            frame = frame.border(1.5, p.stormlight);
        }
        if is_moving {
            frame = frame.fill(Color {
                r: p.stormlight.r,
                g: p.stormlight.g,
                b: p.stormlight.b,
                a: 0.08,
            });
        }
        root = root.child(frame);

        let handles = annotation_handles(ann, session.tool_scale());
        let active_h = resizing.or(hover_handle);
        for (hi, (h, pos)) in handles.into_iter().filter(|_| !layer.locked).enumerate() {
            let is_endpoint =
                matches!(h, AnnotationHandle::ArrowStart | AnnotationHandle::ArrowEnd);
            let sz = if is_endpoint { 8.0 } else { 6.5 };
            let half = sz * 0.5;
            let lit = active_h == Some(h);
            root = root.child(
                el().key(format!("ann-sel-corner-{hi}"))
                    .pin(Some(pos.x - half), Some(pos.y - half), None, None)
                    .size(sz, sz)
                    .radius(if is_endpoint { sz * 0.5 } else { 1.5 })
                    .fill(if lit { p.stormlight } else { p.surface })
                    .border(1.2, p.stormlight),
            );
        }

        if is_moving || resizing.is_some() || layer.locked || hover == Some(id) {
            let said = if layer.locked {
                format!("{} · Locked", ann.kind_label())
            } else if is_moving {
                format!("Moving {}", ann.kind_label())
            } else if resizing.is_some() {
                if is_arrow {
                    "Aiming Arrow".to_string()
                } else {
                    format!("Resizing {}", ann.kind_label())
                }
            } else if matches!(ann, Annotation::Text { .. }) {
                "Text · Drag / Dbl-click".to_string()
            } else {
                format!("{} · Move / Resize", ann.kind_label())
            };
            tag = Some(Tag {
                key: "ann-selected-tag",
                said,
                of: b,
                color: p.stormlight,
            });
        }
    }

    // 2. Hovered (unselected) component in Select mode: dashed Stormlight preview + kind pill.
    if let Some(id) = hover
        && session.selected != Some(id)
        && let (Some(layer), Some(bounds)) = (session.layer(id), session.layer_bounds(id))
    {
        let ann = &layer.annotation;
        let b = bounds.grown(4.0);
        root = root.child(
            el().key("ann-hover-outline")
                .pin(Some(b.x), Some(b.y), None, None)
                .size(b.w.max(1.0), b.h.max(1.0))
                .radius(2.0)
                .fill(Color {
                    r: p.stormlight.r,
                    g: p.stormlight.g,
                    b: p.stormlight.b,
                    a: 0.08,
                })
                .border(1.5, p.stormlight)
                .border_dash(5.0, 3.0),
        );
        tag = Some(Tag {
            key: "ann-hover-tag",
            said: format!("{} · Move", ann.kind_label()),
            of: b,
            color: p.stormlight,
        });
    }

    // 3. Canvas Eraser mode: Garnet red hover / swipe-to-erase live previews.
    let garnet = theme::rgba8_to_color(PALETTE_6[0]);
    if let SelectionPhase::Erasing { pending, .. } = &session.phase {
        for (pos, &id) in pending.iter().enumerate() {
            let (Some(layer), Some(bounds)) = (session.layer(id), session.layer_bounds(id)) else {
                continue;
            };
            let ann = &layer.annotation;
            let b = bounds.grown(4.0);
            root = root.child(
                el().key(format!("ann-erase-pending-{id}"))
                    .pin(Some(b.x), Some(b.y), None, None)
                    .size(b.w.max(1.0), b.h.max(1.0))
                    .radius(2.0)
                    .fill(Color {
                        r: garnet.r,
                        g: garnet.g,
                        b: garnet.b,
                        a: 0.16,
                    })
                    .border(1.5, garnet),
            );
            if pos + 1 == pending.len() {
                let said = if pending.len() > 1 {
                    format!("Erase {} items", pending.len())
                } else {
                    format!("Erase {}", ann.kind_label())
                };
                tag = Some(Tag {
                    key: "ann-erase-tag",
                    said,
                    of: b,
                    color: garnet,
                });
            }
        }
    } else if session.tools.active == Tool::Eraser
        && let Some(Target::Layer(id)) = hovered
        && let (Some(layer), Some(bounds)) = (session.layer(id), session.layer_bounds(id))
    {
        let ann = &layer.annotation;
        let b = bounds.grown(4.0);
        root = root.child(
            el().key("ann-erase-hover")
                .pin(Some(b.x), Some(b.y), None, None)
                .size(b.w.max(1.0), b.h.max(1.0))
                .radius(2.0)
                .fill(Color {
                    r: garnet.r,
                    g: garnet.g,
                    b: garnet.b,
                    a: 0.10,
                })
                .border(1.5, garnet)
                .border_dash(5.0, 3.0),
        );
        tag = Some(Tag {
            key: "ann-erase-tag",
            said: format!("{} · Erase", ann.kind_label()),
            of: b,
            color: garnet,
        });
    }

    (root, tag)
}

pub(super) fn add_veil_cutout_multi(
    mut root: El,
    regions: &[RectF],
    vw: f32,
    vh: f32,
    veil: Color,
) -> El {
    let quads = compute_veil_quads(regions, vw, vh);
    for (i, q) in quads.into_iter().enumerate() {
        root = root.child(
            el().key(format!("veil-q-{i}"))
                .pin(Some(q.x), Some(q.y), None, None)
                .size(q.w, q.h)
                .fill(veil),
        );
    }
    root
}

pub(super) fn add_pixel_ruler(
    mut root: El,
    ruler: PixelRuler,
    monitor: &MonitorGeometry,
    p: Palette,
) -> El {
    let left = ruler.origin_x.saturating_sub(ruler.left);
    let top = ruler.origin_y.saturating_sub(ruler.up);
    let spans = monitor.physical_to_logical(PhysicalRect::new(
        left,
        top,
        ruler.origin_x + ruler.right - left,
        ruler.origin_y + ruler.down - top,
    ));
    let origin = PhysicalRect::new(ruler.origin_x, ruler.origin_y, 0, 0);
    let RectF { x: ox, y: oy, .. } = monitor.physical_to_logical(origin);
    let (x0, x1) = (spans.x, spans.right());
    let (y0, y1) = (spans.y, spans.bottom());

    if x1 > x0 {
        root = root.child(
            el().key("ruler-h")
                .pin(Some(x0), Some(oy), None, None)
                .size((x1 - x0).max(1.0), 1.5)
                .fill(p.stormlight),
        );
    }
    if y1 > y0 {
        root = root.child(
            el().key("ruler-v")
                .pin(Some(ox), Some(y0), None, None)
                .size(1.5, (y1 - y0).max(1.0))
                .fill(p.stormlight),
        );
    }
    root
}

/// Something short on a little plate of its own.
pub(super) fn badge(key: &'static str, edge: Color, p: Palette) -> El {
    let badge = row()
        .key(key)
        .h(BADGE_H)
        .px(8.0)
        .gap(6.0)
        .center()
        .radius(theme::RADIUS_CONTROL)
        .fill(p.surface)
        .border(1.0, edge);
    lifted(badge, p)
}

pub(super) fn add_crop_chrome(
    mut root: El,
    crop: RectF,
    union: RectF,
    all_crops: &[RectF],
    session: &SelectionSession,
    p: Palette,
) -> El {
    // Secondary regions (multi-region mode) get subtle frames + numbered pills.
    let multi = all_crops.len() > 1;
    if multi && session.multi_layout == MultiLayout::Spatial {
        // Visualize the exact Spatial bounding box (from top-leftmost corner to bottom-rightmost
        // corner, showing the transparent empty gaps that will be preserved in the output PNG).
        root = root.child(
            el().key("multi-union-box")
                .pin(Some(union.x), Some(union.y), None, None)
                .size(union.w.max(1.0), union.h.max(1.0))
                .border(1.0, p.ink_muted)
                .border_dash(4.0, 5.0),
        );
    }
    for (idx, &r) in session.extra_crops.iter().enumerate() {
        if r.is_empty() {
            continue;
        }
        root = root.child(
            el().key(format!("extra-crop-{idx}"))
                .pin(Some(r.x), Some(r.y), None, None)
                .size(r.w.max(1.0), r.h.max(1.0))
                .border(1.0, p.stormlight)
                .border_dash(5.0, 3.0),
        );
        root = root.child(
            row()
                .key(format!("extra-badge-{idx}"))
                .pin(Some(r.x + 4.0), Some(r.y + 4.0), None, None)
                .size(18.0, 18.0)
                .center()
                .radius(theme::RADIUS_KEYCAP)
                .fill(p.surface)
                .border(1.0, p.stormlight)
                .child(
                    text(format!("{}", idx + 1))
                        .font(theme::KEYCAP)
                        .color(p.stormlight),
                ),
        );
    }

    // Determine whether Select mode is currently targeting the crop region (vs a component).
    let active_region_handle = match session.hovered() {
        Some(Target::Region(handle)) => Some(handle),
        _ => None,
    };

    // Crisp 1 px Stormlight selection frame on the active crop (1.5 px when targeting region).
    let crop_border_w = if active_region_handle.is_some() {
        1.5
    } else {
        1.0
    };
    root = root.child(
        el().key("crop-frame")
            .pin(Some(crop.x), Some(crop.y), None, None)
            .size(crop.w.max(1.0), crop.h.max(1.0))
            .border(crop_border_w, p.stormlight),
    );
    if multi {
        let active_num = session.extra_crops.len() + 1;
        root = root.child(
            row()
                .key("active-region-badge")
                .pin(Some(crop.x + 4.0), Some(crop.y + 4.0), None, None)
                .size(18.0, 18.0)
                .center()
                .radius(theme::RADIUS_KEYCAP)
                .fill(p.stormlight)
                .child(
                    text(format!("{active_num}"))
                        .font(theme::KEYCAP)
                        .color(p.on_stormlight),
                ),
        );
    }

    // 8 architectural handles when in Select mode.
    if session.tools.active == Tool::Select
        && session.can_resize_region()
        && matches!(
            session.phase,
            SelectionPhase::Selected | SelectionPhase::Adjusting { .. }
        )
    {
        let half = HANDLE_SIZE * 0.5;
        for (i, handle) in Handle::PERIMETER.iter().enumerate() {
            let c = handle.center(crop);
            let lit = active_region_handle == Some(*handle);
            root = root.child(
                el().key(format!("handle-{i}"))
                    .pin(Some(c.x - half), Some(c.y - half), None, None)
                    .size(HANDLE_SIZE, HANDLE_SIZE)
                    .radius(1.5)
                    .fill(if lit { p.stormlight } else { p.surface })
                    .border(1.0, p.stormlight),
            );
        }
    }

    root
}

/// How large the file will be, and what else there is to know about it.
pub(super) fn measures(session: &SelectionSession) -> String {
    let regions = session.region_count();
    let (width, height) = session.file_dims();
    let mut told = vec![format!("{width} × {height}")];
    if regions > 1 {
        told.push(format!(
            "{regions} regions ({})",
            session.multi_layout.label()
        ));
    }
    if session.has_its_aspect() {
        told.push(session.aspect_preset.label().into());
    }
    if session.resize != ImageResize::Original {
        told.push(session.resize.label());
    } else if session.export_scale != ExportScale::Native {
        told.push(session.export_scale.label().into());
    }
    if session.clean_frame {
        told.push("FRAME".into());
    }
    if let Some((hex, _)) = &session.picked_color_feedback {
        told.push(format!("Picked {hex}"));
    }
    match session.hovered() {
        Some(Target::Region(Handle::Move)) => told.push("Region".into()),
        Some(Target::Region(_)) => told.push("Resize".into()),
        _ => {}
    }
    told.join(" · ")
}
