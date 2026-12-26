//! Adding, changing, ordering and removing layers.

use std::sync::Arc;

use super::history::{Change, Run};
use super::tools::{OPACITIES, within};
use super::{ANNOTATION_HIT_TOLERANCE, Editing, SelectionSession};
use crate::document::{Annotation, Layer, TextBg, Tool};
use crate::frame::CaptureFrame;
use crate::geometry::{Affine, Pt, RectF, Touch, annotation_bounds, text_margin, touch};

/// Layers are kept on a grid this fine, in pixels of the picture. On it there is no rounding when
/// they are moved and turned, so that whatever is undone is exactly as it was.
pub(super) fn on_grid(at: f32) -> f32 {
    (at * 256.0).round() / 256.0
}

pub(super) fn to_grid(ann: &mut Annotation) {
    let pt = |p: &mut Pt| *p = Pt::new(on_grid(p.x), on_grid(p.y));
    match ann {
        Annotation::Arrow { from, to, .. } => {
            pt(from);
            pt(to);
        }
        Annotation::Freehand { points, .. } | Annotation::Highlighter { points, .. } => {
            points.iter_mut().for_each(pt);
        }
        Annotation::Text { pos, .. } | Annotation::Step { pos, .. } => pt(pos),
        Annotation::Rect { rect, .. }
        | Annotation::Redact { rect, .. }
        | Annotation::Spotlight { rect, .. }
        | Annotation::SmartErase { rect }
        | Annotation::Image { rect, .. } => {
            *rect = RectF::new(
                on_grid(rect.x),
                on_grid(rect.y),
                on_grid(rect.w),
                on_grid(rect.h),
            );
        }
    }
}

/// How far of `(dx, dy)` an annotation can go on the picture: a part of it stays there to be seen.
fn way_on(canvas: RectF, ann: &Annotation, (dx, dy): (f32, f32), unit: f32) -> (f32, f32) {
    let bounds = annotation_bounds(ann, unit);
    let axis = |way: f32, at: f32, size: f32, room: f32| {
        let part = (8.0 * unit).min(size).min(room);
        on_grid(way.max(part - at - size).min(room - part - at))
    };
    (
        axis(dx, bounds.x, bounds.w, canvas.w),
        axis(dy, bounds.y, bounds.h, canvas.h),
    )
}

/// How wide the lines of a text at `pos` may get in `region`, where a point is `unit` long: up to
/// its edge, less what a pill needs there. When that is not much, the text goes to the left while it
/// grows. `None` when not even that would be more than a few letters: one below the other they could
/// be read no better than what goes over the edge.
fn room_for_text(region: RectF, pos: Pt, size: f32, unit: f32) -> Option<f32> {
    /// In sizes of the letters.
    const LEAST: f32 = 3.0;
    const ENOUGH: f32 = 10.0;
    let margin = text_margin(TextBg::DarkPill, unit).0;
    let whole = region.w - 2.0 * margin;
    let room = (region.right() - margin - pos.x).max(whole.min(size * ENOUGH));
    (room >= size * LEAST).then_some(room)
}

/// Keeps a text in the region it was in before it got larger: its lines get no wider than there is
/// room for, and then it is moved.
pub(super) fn stay_inside(region: RectF, ann: &mut Annotation, unit: f32) {
    let is_over = annotation_bounds(ann, unit).right() > region.right();
    if let Annotation::Text {
        pos,
        size,
        wrap,
        extent,
        ..
    } = ann
        && is_over
        && let Some(room) = room_for_text(region, *pos, *size, unit)
        && wrap.is_none_or(|wrap| wrap > room + unit * 0.5)
    {
        *wrap = Some(room);
        *extent = None;
    }
    let bounds = annotation_bounds(ann, unit);
    let to = bounds.moved_inside(region);
    ann.go(&Affine::moving(
        f64::from(to.x - bounds.x),
        f64::from(to.y - bounds.y),
    ));
}

/// Brings an annotation back if nothing of it is on the picture any more.
pub(super) fn bring_back(canvas: RectF, ann: &mut Annotation, unit: f32) {
    let (dx, dy) = way_on(canvas, ann, (0.0, 0.0), unit);
    if (dx, dy) != (0.0, 0.0) {
        ann.go(&Affine::moving(f64::from(dx), f64::from(dy)));
    }
}

impl SelectionSession {
    pub fn layer(&self, id: u64) -> Option<&Layer> {
        self.layers.iter().find(|layer| layer.id == id)
    }

    pub fn selected_layer(&self) -> Option<&Layer> {
        self.layer(self.selected?)
    }

    /// The box around all that a layer draws, in points of the monitor.
    pub fn layer_bounds(&self, id: u64) -> Option<RectF> {
        self.index_of(id).map(|index| self.bounds[index])
    }

    pub fn select_layer(&mut self, id: Option<u64>) {
        self.cancel_drag();
        self.history.end_run();
        self.shown.selected = id.filter(|id| self.layer(*id).is_some());
    }

    /// Selects the layer above the selected one or the one below it, and to begin with the one on
    /// top. `false` when there is none.
    pub fn select_next_layer(&mut self, above: bool) -> bool {
        let Some(top) = self.kept.len().checked_sub(1) else {
            return false;
        };
        let next = match self.selected.and_then(|id| self.index_of(id)) {
            None => top,
            Some(at) if above => (at + 1).min(top),
            Some(at) => at.saturating_sub(1),
        };
        let id = self.kept[next].id;
        self.select_tool(Tool::Select);
        self.select_layer(Some(id));
        true
    }

    pub(super) fn index_of(&self, id: u64) -> Option<usize> {
        self.kept.iter().position(|layer| layer.id == id)
    }

    /// Something about the layers changed.
    pub(super) fn touch_layers(&mut self) {
        self.shown.annotations_rev += 1;
    }

    /// Shows a layer as it is kept.
    pub(super) fn look_at(&mut self, index: usize) {
        let map = self.to_view;
        self.look_at_by(index, &map);
        let layer = &self.kept[index];
        let shown = &mut self.shown.layers[index];
        (shown.id, shown.visible, shown.locked, shown.opacity) =
            (layer.id, layer.visible, layer.locked, layer.opacity);
        self.shown.finished_rev += 1;
        self.touch_layers();
    }

    /// Shows a layer as if it was kept somewhere else.
    pub(super) fn look_at_by(&mut self, index: usize, map: &Affine) {
        let seen = &mut self.shown.layers[index].annotation;
        match (&self.kept[index].annotation, seen.points_mut()) {
            // A stroke can have thousands of points, and this happens for every move of the pointer:
            // they go where the old ones were.
            (kept, Some(points)) if kept.points().is_some() => {
                let mut points = std::mem::take(points);
                points.clear();
                points.extend(kept.points().into_iter().flatten().map(|p| map.point(*p)));
                *seen = kept.without_points();
                seen.go(map);
                if let Some(empty) = seen.points_mut() {
                    *empty = points;
                }
            }
            (kept, _) => {
                *seen = kept.clone();
                seen.go(map);
            }
        }
        self.bounds[index] = annotation_bounds(seen, self.to_view.size(self.unit));
    }

    pub(super) fn look_at_layers(&mut self) {
        for index in 0..self.kept.len() {
            self.look_at(index);
        }
        if let Some(editing) = self.editing {
            let at = editing
                .layer
                .and_then(|id| match &self.layer(id)?.annotation {
                    Annotation::Text { pos, .. } => Some(*pos),
                    _ => None,
                });
            let pos = at.unwrap_or_else(|| self.to_view.point(self.typing_at));
            let (dx, dy) = (pos.x - editing.pos.x, pos.y - editing.pos.y);
            self.shown.editing = Some(Editing {
                pos,
                seen_at: Pt::new(editing.seen_at.x + dx, editing.seen_at.y + dy),
                ..editing
            });
        }
    }

    /// Puts a layer, in pixels of the picture, between the others.
    pub(super) fn put(&mut self, index: usize, layer: Layer) {
        let index = index.min(self.kept.len());
        self.shown.layers.insert(
            index,
            Layer {
                annotation: layer.annotation.without_points(),
                ..layer
            },
        );
        self.bounds.insert(index, RectF::default());
        self.kept.insert(index, layer);
        self.look_at(index);
    }

    /// Takes a layer away and returns it.
    pub(super) fn take(&mut self, index: usize) -> Layer {
        self.shown.layers.remove(index);
        self.bounds.remove(index);
        let layer = self.kept.remove(index);
        self.shown.finished_rev += 1;
        self.touch_layers();
        layer
    }

    pub(super) fn take_away(&mut self, index: usize) -> Change {
        Change::Presence {
            index,
            away: Some(Box::new(self.take(index))),
        }
    }

    pub(super) fn move_to(&mut self, from: usize, to: usize) {
        let layer = self.take(from);
        self.put(to, layer);
    }

    /// Puts an annotation on top of the others. It is in points of the monitor.
    fn add(&mut self, mut annotation: Annotation, opacity: f32) -> (u64, Change) {
        annotation.go(&self.to_view.back());
        self.add_kept(annotation, opacity)
    }

    fn add_kept(&mut self, mut annotation: Annotation, opacity: f32) -> (u64, Change) {
        to_grid(&mut annotation);
        let id = self.next_layer_id;
        self.next_layer_id += 1;
        let index = self.kept.len();
        self.put(
            index,
            Layer {
                opacity,
                ..Layer::new(id, annotation)
            },
        );
        self.shown.last_crop_from_snap = false;
        (id, Change::Presence { index, away: None })
    }

    /// Adds an annotation on top of the others, in points of the monitor.
    pub fn push_annotation(&mut self, annotation: Annotation) -> u64 {
        self.cancel_drag();
        let (id, change) = self.add(annotation, 1.0);
        self.record(vec![change], None);
        id
    }

    /// Changes a layer, which is in pixels of the picture.
    pub(super) fn change_layer(
        &mut self,
        id: u64,
        run: Option<Run>,
        change: impl FnOnce(&mut Layer),
    ) -> bool {
        let Some(index) = self.index_of(id) else {
            return false;
        };
        let mut layer = self.kept[index].clone();
        change(&mut layer);
        bring_back(self.canvas(), &mut layer.annotation, self.unit);
        to_grid(&mut layer.annotation);
        if layer == self.kept[index] {
            return false;
        }
        let other = std::mem::replace(&mut self.kept[index], layer);
        self.look_at(index);
        self.record(
            vec![Change::Look {
                other: Box::new(other),
            }],
            run,
        );
        true
    }

    /// How far of `way` a layer can go, in pixels.
    pub(super) fn way_to_go(&self, index: usize, way: (f32, f32)) -> (f32, f32) {
        way_on(self.canvas(), &self.kept[index].annotation, way, self.unit)
    }

    /// Moves a layer by pixels of the picture.
    pub(super) fn move_layer(&mut self, id: u64, way: (f32, f32), run: Option<Run>) -> bool {
        let Some(index) = self.index_of(id).filter(|index| !self.kept[*index].locked) else {
            return false;
        };
        let (dx, dy) = self.way_to_go(index, way);
        if (dx, dy) == (0.0, 0.0) {
            return false;
        }
        self.kept[index]
            .annotation
            .go(&Affine::moving(f64::from(dx), f64::from(dy)));
        self.look_at(index);
        self.record(vec![Change::Place { id, dx, dy }], run);
        true
    }

    /// Paste or drop an image onto the canvas as a movable, resizable layer.
    pub fn paste_image_layer(&mut self, frame: Arc<CaptureFrame>, at: Option<Pt>) -> bool {
        if frame.width == 0 || frame.height == 0 {
            return false;
        }
        // Reading it can take a while. What was begun in the meantime is kept: a drag as far as it
        // is, and a text goes on being typed.
        self.finish_drag();
        let mut changes = Vec::new();
        if self.crop.is_none() {
            let whole = self.view_of(self.whole());
            changes.push(self.go_to(whole, Vec::new()));
        }
        let Some(crop) = self.crop else {
            return false;
        };
        let region = self.to_view.back().rect(crop);
        let (w, h) = (frame.width as f32, frame.height as f32);
        // A pixel for a pixel, unless that covers most of the region.
        let fit = (region.w * 0.65 / w).min(region.h * 0.65 / h).min(1.0);
        let (w, h) = (w * fit, h * fit);
        let middle = at.map_or(region.center(), |at| self.to_view.back().point(at));
        let rect = RectF::new(middle.x - w * 0.5, middle.y - h * 0.5, w, h).moved_inside(region);
        let (id, change) = self.add_kept(
            Annotation::Image {
                rect,
                frame,
                opacity: 1.0,
            },
            1.0,
        );
        changes.push(change);
        self.record(changes, None);
        if self.editing.is_none() {
            self.select_tool(Tool::Select);
            self.shown.selected = Some(id);
        }
        self.settle();
        true
    }

    /// Puts a copy of the selected layer beside it and selects it. A copy of a step is the next step.
    pub fn duplicate_selected_annotation(&mut self) -> bool {
        let selected = self.selected;
        self.cancel_drag();
        let Some(index) = selected.and_then(|id| self.index_of(id)) else {
            return false;
        };
        let mut copy = self.kept[index].annotation.clone();
        if let Annotation::Step { number, .. } = &mut copy {
            *number = self.next_step_number();
        }
        let beside = 16.0 * self.tool_scale();
        // To the side where there is room.
        let (bounds, crop) = (self.bounds[index], self.crop.unwrap_or_default());
        let way = |low: f32, high: f32, end: f32| {
            if high + beside > end && low - beside >= 0.0 {
                -16.0
            } else {
                16.0
            }
        };
        let dx = way(bounds.x - crop.x, bounds.right(), crop.right());
        let dy = way(bounds.y - crop.y, bounds.bottom(), crop.bottom());
        let (dx, dy) = self.way_to_go(index, (dx * self.unit, dy * self.unit));
        copy.go(&Affine::moving(f64::from(dx), f64::from(dy)));
        let (id, change) = self.add_kept(copy, self.kept[index].opacity);
        self.record(vec![change], None);
        self.shown.selected = Some(id);
        true
    }

    /// Moves a layer to another place between the others, 0 being the bottom.
    pub fn reorder_layer(&mut self, id: u64, to: usize) -> bool {
        self.cancel_drag();
        let Some(from) = self.index_of(id) else {
            return false;
        };
        let to = to.min(self.kept.len() - 1);
        if from == to || self.kept[from].locked {
            return false;
        }
        self.move_to(from, to);
        self.record(vec![Change::Order { from, to }], None);
        true
    }

    fn reorder_selected(&mut self, to: impl FnOnce(usize) -> usize) -> bool {
        let Some((id, index)) = self.selected.and_then(|id| Some((id, self.index_of(id)?))) else {
            return false;
        };
        self.reorder_layer(id, to(index))
    }

    pub fn bring_selected_forward(&mut self) -> bool {
        self.reorder_selected(|index| index + 1)
    }

    pub fn send_selected_backward(&mut self) -> bool {
        self.reorder_selected(|index| index.saturating_sub(1))
    }

    pub fn toggle_layer_visible(&mut self, id: u64) -> bool {
        self.cancel_drag();
        let changed = self.change_layer(id, None, |layer| layer.visible = !layer.visible);
        if self.selected_layer().is_some_and(|layer| !layer.visible) {
            self.shown.selected = None;
        }
        changed
    }

    pub fn toggle_layer_locked(&mut self, id: u64) -> bool {
        self.cancel_drag();
        self.change_layer(id, None, |layer| layer.locked = !layer.locked)
    }

    pub fn set_layer_opacity(&mut self, id: u64, opacity: f32) -> bool {
        self.cancel_drag();
        self.layer(id)
            .is_some_and(|layer| layer.annotation.can_fade() && !layer.locked)
            && self.change_layer(id, self.options_run(), |layer| {
                layer.opacity = within(opacity, OPACITIES)
            })
    }

    /// Tells how large a text is when it is drawn, in points of the monitor. Whoever has the fonts
    /// says it after a text was typed or its letters changed; it is not something to undo.
    pub fn set_text_extent(&mut self, id: u64, width: f32, height: f32) {
        let size = 1.0 / self.to_view.size(1.0);
        let canvas = self.canvas();
        let Some(index) = self.index_of(id) else {
            return;
        };
        let region = self.region_around(index);
        let text = &mut self.kept[index].annotation;
        if let Annotation::Text { extent, .. } = text {
            *extent = Some((width * size, height * size));
            if let Some(region) = region {
                stay_inside(region, text, self.unit);
            }
            bring_back(canvas, text, self.unit);
            to_grid(text);
            self.look_at(index);
        }
    }

    /// The region that all of a text is in, in pixels of the picture.
    pub(super) fn region_around(&self, index: usize) -> Option<RectF> {
        let Annotation::Text { pos, .. } = self.layers[index].annotation else {
            return None;
        };
        let region = self.to_view.back().rect(self.region_of_text(pos)?);
        let bounds = annotation_bounds(&self.kept[index].annotation, self.unit);
        let edge = self.unit * 0.5;
        region.grown(edge).contains_rect(bounds).then_some(region)
    }

    pub fn delete_layer(&mut self, id: u64) -> bool {
        self.cancel_drag();
        self.delete_all(|layer| layer.id == id)
    }

    /// Removes every layer that is not locked.
    pub fn clear_layers(&mut self) -> bool {
        self.cancel_drag();
        self.delete_all(|_| true)
    }

    pub(super) fn delete_all(&mut self, which: impl Fn(&Layer) -> bool) -> bool {
        let gone: Vec<usize> = (0..self.kept.len())
            .rev()
            .filter(|&index| !self.kept[index].locked && which(&self.kept[index]))
            .collect();
        if gone.is_empty() {
            return false;
        }
        let changes = gone
            .into_iter()
            .map(|index| self.take_away(index))
            .collect();
        self.record(changes, None);
        if self.selected_layer().is_none() {
            self.shown.selected = None;
        }
        true
    }

    /// Removes the selected layer, or else the active region when there are others.
    pub fn delete_selected_annotation(&mut self) -> bool {
        let selected = self.selected;
        self.cancel_drag();
        match selected {
            Some(id) => self.delete_layer(id),
            None => self.drop_region(),
        }
    }

    /// The layer the pointer means at `pt`. Something with ink there goes before a spotlight or a
    /// tint around it, and those are taken by their middle when there is nothing else.
    pub(super) fn layer_at(&self, pt: Pt, takes: impl Fn(&Layer, Touch) -> bool) -> Option<u64> {
        if !self.in_a_region(pt) {
            return None;
        }
        let touched = (0..self.layers.len()).rev().filter_map(|index| {
            let how = self
                .touch(index, pt)
                .filter(|how| takes(&self.layers[index], *how))?;
            Some((self.layers[index].id, how))
        });
        // The first of the best is the one on top.
        touched.min_by_key(|(_, how)| *how as u8).map(|(id, _)| id)
    }

    /// How the pointer at `pt` meets a layer, unless that cannot be touched.
    pub(super) fn touch(&self, index: usize, pt: Pt) -> Option<Touch> {
        let layer = &self.layers[index];
        let near = || {
            self.bounds[index]
                .grown(ANNOTATION_HIT_TOLERANCE)
                .contains(pt)
        };
        if !layer.visible || layer.locked || !near() {
            return None;
        }
        touch(
            &layer.annotation,
            pt,
            ANNOTATION_HIT_TOLERANCE,
            self.tool_scale(),
        )
    }

    /// Begins to type a new text at `at`, in points of the monitor.
    pub(super) fn type_at(&mut self, at: Pt) {
        self.typing_at = self.to_view.back().point(at);
        self.shown.editing = Some(Editing {
            pos: at,
            seen_at: at,
            layer: None,
        });
    }

    /// Opens the text at `pt` to be changed, and returns what it says.
    pub fn try_begin_edit_text_at(&mut self, pt: Pt) -> Option<String> {
        self.cancel_drag();
        if !matches!(self.tools.active, Tool::Select | Tool::Text) {
            return None;
        }
        let id = self.layer_at(pt, |layer, _| {
            matches!(layer.annotation, Annotation::Text { .. })
        })?;
        let Annotation::Text { pos, text, .. } = &self.layer(id)?.annotation else {
            return None;
        };
        let (pos, text) = (*pos, text.clone());
        self.typing_at = self.to_view.back().point(pos);
        self.shown.editing = Some(Editing {
            pos,
            seen_at: pos,
            layer: Some(id),
        });
        self.shown.selected = Some(id);
        Some(text)
    }

    /// Tells where the text that is being typed is seen, in points of the monitor.
    pub fn text_seen_at(&mut self, at: Pt) {
        if let Some(editing) = &mut self.shown.editing {
            editing.seen_at = at;
        }
    }

    /// The region that a text at `pos` stays in, in points of the monitor.
    fn region_of_text(&self, pos: Pt) -> Option<RectF> {
        let mut regions = self.crop.iter().chain(&self.extra_crops);
        let region = regions.find(|region| region.contains(pos));
        region.or(self.crop.as_ref()).copied()
    }

    /// The region that the text that is being typed stays in, in points of the monitor.
    pub fn typing_region(&self) -> Option<RectF> {
        self.region_of_text(self.editing?.pos)
    }

    /// How wide the lines of a text at `pos` may get, in points of the monitor.
    pub(super) fn room_for_text(&self, pos: Pt, size: f32) -> Option<f32> {
        room_for_text(self.region_of_text(pos)?, pos, size, self.tool_scale())
    }

    /// How wide the lines of the text that is being typed may get, in points of the monitor.
    pub fn typing_room(&self) -> Option<f32> {
        let editing = self.editing?;
        let edited = |id| match self.layer(id)?.annotation {
            Annotation::Text { size, .. } => Some(size),
            _ => None,
        };
        let new = || self.tools.text_size * self.tool_scale();
        let size = editing.layer.and_then(edited).unwrap_or_else(new);
        self.room_for_text(editing.pos, size)
    }

    /// Stops typing without changing anything.
    pub fn cancel_text(&mut self) -> bool {
        self.shown.editing.take().is_some()
    }

    /// Ends typing and keeps the text. Returns the layer it is in. An existing one that is left empty
    /// is removed, and if it went away in the meantime the text becomes a new layer.
    pub fn commit_text(&mut self, content: &str) -> Option<u64> {
        if self.editing.is_some() {
            self.cancel_drag();
        }
        let room = self.typing_room();
        let editing = self.shown.editing.take()?;
        let content = content.trim();
        if let Some(id) = editing.layer.filter(|id| self.layer(*id).is_some()) {
            if content.is_empty() {
                self.delete_layer(id);
                return None;
            }
            let back = self.to_view.back();
            let (room, at) = (
                room.map(|room| back.size(room)),
                back.point(editing.seen_at),
            );
            let unit = self.unit;
            self.change_layer(id, None, |layer| {
                let is_same = layer.annotation.breaks_alike(room, unit);
                if let Annotation::Text {
                    pos,
                    text,
                    wrap,
                    extent,
                    ..
                } = &mut layer.annotation
                    && (text != content || !is_same)
                {
                    *pos = at;
                    *text = content.into();
                    *wrap = room;
                    *extent = None;
                }
            });
            return Some(id);
        }
        if content.is_empty() {
            return None;
        }
        let mut new = self.new_annotation(Tool::Text, editing.pos)?;
        if let Annotation::Text { pos, text, .. } = &mut new {
            *pos = editing.seen_at;
            *text = content.into();
        }
        Some(self.push_annotation(new))
    }
}
