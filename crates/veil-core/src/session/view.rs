//! The regions, and the picture turned, mirrored and resized.

use std::sync::Arc;

use super::history::{Change, Run};
use super::layers::{bring_back, stay_inside, to_grid};
use super::zoom::Zoom;
use super::{MIN_CROP_PT, SelectionPhase, SelectionSession};
use crate::config::ExportScale;
use crate::document::{
    Annotation, AspectPreset, CleanFrameStyle, Document, ImageResize, ImageTransform, MultiLayout,
    TransformOp,
};
use crate::frame::apply_image_transform;
use crate::geometry::{
    Affine, Handle, PhysicalRect, Pt, RectF, annotation_bounds, box_between, drag_box,
};
use crate::pixel::Rgba8;

/// What is looked at, and how. The regions are in pixels of the picture, so none of it depends on
/// how near the picture is looked at.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ViewState {
    /// In the order they were chosen. The last one has the handles.
    pub regions: Vec<PhysicalRect>,
    pub turned: Option<Turned>,
    pub(super) size: Size,
    pub aspect: AspectPreset,
    /// The region as it was before the aspect preset.
    pub(super) drawn: Option<PhysicalRect>,
    /// How an opened picture is looked at.
    pub zoom: Zoom,
}

/// The size of the file as it was asked for. What it comes to depends on the picture, and is worked
/// out anew whenever that changes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Size {
    /// Whatever the settings make it.
    #[default]
    Usual,
    Percent(u16),
    /// This wide or this high. The other side follows from the shape of the picture.
    Width(u32),
    Height(u32),
    /// This wide and this high, whatever the shape of the picture is.
    Both(u32, u32),
}

impl Size {
    /// The same after a quarter of a turn.
    fn turned(self) -> Self {
        match self {
            Self::Width(side) => Self::Height(side),
            Self::Height(side) => Self::Width(side),
            Self::Both(width, height) => Self::Both(height, width),
            Self::Usual | Self::Percent(_) => self,
        }
    }

    /// What it comes to for a picture of that many pixels.
    fn of(self, (w, h): (u32, u32)) -> ImageResize {
        let in_shape =
            |side: u32, whole: u32| ImageResize::in_shape(w, h, f64::from(side) / f64::from(whole));
        let resize = match self {
            Self::Usual => ImageResize::Original,
            Self::Percent(percent) => ImageResize::ScalePercent(percent),
            Self::Width(side) => in_shape(side, w),
            Self::Height(side) => in_shape(side, h),
            Self::Both(width, height) => ImageResize::Custom { width, height },
        };
        resize.limited(w, h)
    }
}

/// A region that is turned or mirrored is not shown where it was, but on top of the picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Turned {
    pub by: ImageTransform,
    /// In points of the monitor, before the zoom.
    pub at: RectF,
}

impl ViewState {
    pub fn transform(&self) -> ImageTransform {
        self.turned
            .map_or(ImageTransform::IDENTITY, |turned| turned.by)
    }

    /// Gives the handles to another region.
    pub(super) fn activate(&mut self, index: usize) {
        let region = self.regions.remove(index);
        self.regions.push(region);
        self.drawn = None;
    }
}

impl SelectionSession {
    pub fn view_size(&self) -> (f32, f32) {
        self.monitor.logical_size()
    }

    pub fn view(&self) -> &ViewState {
        &self.view
    }

    /// All selected regions in order (`extra_crops` followed by active `crop`).
    pub fn all_crops(&self) -> Vec<RectF> {
        self.extra_crops.iter().copied().chain(self.crop).collect()
    }

    pub fn region_count(&self) -> usize {
        self.view.regions.len()
    }

    /// Whether a region is chosen. One that is still being dragged out is not.
    pub fn has_region(&self) -> bool {
        self.crop.is_some() && self.phase != SelectionPhase::DraggingNew
    }

    /// Bounding box enclosing all selected regions (used for Spatial multi-region export & live annotations).
    pub fn union_crop(&self) -> Option<RectF> {
        self.all_crops().into_iter().reduce(|a, b| {
            let far = Pt::new(a.right().max(b.right()), a.bottom().max(b.bottom()));
            RectF::from_points(Pt::new(a.x.min(b.x), a.y.min(b.y)), far)
        })
    }

    /// The active region in pixels of the picture.
    pub fn physical_crop(&self) -> Option<PhysicalRect> {
        self.view.regions.last().copied()
    }

    /// All of the picture, in its pixels.
    pub(super) fn whole(&self) -> PhysicalRect {
        PhysicalRect::new(
            0,
            0,
            self.monitor.physical_width,
            self.monitor.physical_height,
        )
    }

    /// All of the picture as it is turned.
    pub(super) fn canvas(&self) -> RectF {
        self.turning().rect(self.whole().into())
    }

    /// What is exported: the region, or all of it when there is none.
    pub(super) fn exported(&self) -> PhysicalRect {
        self.physical_crop().unwrap_or_else(|| self.whole())
    }

    /// The size of the file, without a frame around the picture.
    pub fn output_pixel_dims(&self) -> (u32, u32) {
        let (w, h) = self.picture_dims();
        self.resize
            .resolve_dimensions(w, h, self.export_scale, self.monitor.source_scale())
    }

    /// The size of the file, with the frame around the picture when it has one.
    pub fn file_dims(&self) -> (u32, u32) {
        let (width, height) = self.output_pixel_dims();
        if !self.clean_frame {
            return (width, height);
        }
        let unit = CleanFrameStyle::unit(self.unit, self.picture_dims(), (width, height));
        let margin = self.clean_frame_style.margin(unit) as u32;
        (width + margin * 2, height + margin * 2)
    }

    /// Whether the picture has the shape that was chosen for it. One that was taken whole, such as a
    /// window, keeps its own.
    pub fn has_its_aspect(&self) -> bool {
        // Both sides are whole pixels.
        const ROUNDED: f32 = 2.0;
        let (width, height) = self.view.regions.last().map_or((0, 0), |region| {
            let transform = self.view.transform();
            transform.transformed_dims(region.width, region.height)
        });
        self.aspect_preset
            .ratio()
            .is_some_and(|ratio| (width as f32 - height as f32 * ratio).abs() <= ROUNDED)
    }

    /// The size of the picture before it is resized: of the region as it is turned, or of all the
    /// regions put together.
    pub fn picture_dims(&self) -> (u32, u32) {
        let (w, h) = if self.view.regions.is_empty() {
            let whole = self.whole();
            (whole.width, whole.height)
        } else {
            let gap = Document::usual_gap(self.unit);
            self.multi_layout.size_of(&self.view.regions, gap)
        };
        self.view.transform().transformed_dims(w, h)
    }

    pub fn cycle_multi_layout(&mut self) {
        self.set_multi_layout(self.multi_layout.next());
    }

    pub(super) fn set_multi_layout(&mut self, layout: MultiLayout) {
        self.shown.multi_layout = layout;
        self.shown.resize = self.view.size.of(self.picture_dims());
    }

    /// The pixel under the pointer and its colour, also on a picture that is turned.
    pub fn cursor_pixel(&self) -> Option<(u32, u32, Rgba8)> {
        let at = match self.cursor? {
            at if self.view.turned.is_some() => at,
            // Not where a region would begin: on the last pixel that is the edge of the picture.
            _ => self.pointer,
        };
        let (x, y) = self.pixel_at(at);
        Some((x, y, self.frame.sample(x, y)))
    }

    /// The colour that the capture has at a place on the monitor, without what is drawn on it.
    pub fn color_at(&self, at: Pt) -> Rgba8 {
        let (x, y) = self.pixel_at(at);
        self.frame.sample(x, y)
    }

    fn pixel_at(&self, at: Pt) -> (u32, u32) {
        match self.turned_region(&self.view) {
            Some(region) if self.crop.is_some_and(|crop| crop.contains(at)) => {
                // The middle of the pixel, which is in the same one from whatever side it is seen.
                let at = self.to_view.back().point(at);
                let last = RectF::new(region.x, region.y, region.w - 1.0, region.h - 1.0);
                let at = last.nearest(Pt::new(at.x.floor(), at.y.floor()));
                let at = self.turning().back().point(Pt::new(at.x + 0.5, at.y + 0.5));
                (at.x as u32, at.y as u32)
            }
            _ => self.monitor.logical_point_to_physical(at),
        }
    }

    /// From the picture as it was taken to the picture as it is turned.
    pub(super) fn turning(&self) -> Affine {
        let whole = self.whole();
        Affine::turning(self.view.transform(), whole.width, whole.height)
    }

    /// The region in pixels of the turned picture, when it is turned.
    fn turned_region(&self, view: &ViewState) -> Option<RectF> {
        let (turned, region) = (view.turned?, *view.regions.last()?);
        let whole = self.whole();
        Some(Affine::turning(turned.by, whole.width, whole.height).rect(region.into()))
    }

    /// Shows another view. There is no other way to change it: the layers come along and stay on the
    /// pixels they were put on.
    pub(super) fn show(&mut self, view: ViewState) {
        let turned = |view: &ViewState| {
            view.turned
                .map(|turned| (turned.by, view.regions.last().copied()))
        };
        let turns = turned(&self.view) != turned(&view);
        self.view = view;

        let scale = self.monitor.scale;
        let resize = self.view.size.of(self.picture_dims());
        let shown = &mut self.shown;
        shown.monitor.picture = self.home.map(|home| self.view.zoom.rect(home, scale));
        shown.transform = self.view.transform();
        shown.resize = resize;
        shown.aspect_preset = self.view.aspect;
        let mut regions: Vec<RectF> = self
            .view
            .regions
            .iter()
            .map(|region| shown.monitor.physical_to_logical(*region))
            .collect();
        shown.crop = regions.pop();
        shown.extra_crops = regions;
        let mut to_view = shown.monitor.to_pixels().back();
        if let (Some(turned), Some(region)) = (self.view.turned, self.turned_region(&self.view)) {
            let at = self.view.zoom.rect(turned.at, scale);
            let (sx, sy) = (
                f64::from(at.w) / f64::from(region.w),
                f64::from(at.h) / f64::from(region.h),
            );
            let (x, y) = (
                f64::from(at.x) - f64::from(region.x) * sx,
                f64::from(at.y) - f64::from(region.y) * sy,
            );
            to_view = Affine::scaling(sx, sy, x, y);
            self.shown.crop = Some(at);
        }
        if turns {
            self.shown.transform_rev += 1;
        }
        if turns || self.to_view != to_view {
            self.to_view = to_view;
            self.look_at_layers();
        }
        self.settle();
    }

    /// Goes to another view, and returns the way back. When it is turned, `known` are the texts as
    /// they were when it was looked at last.
    pub(super) fn go_to(&mut self, mut view: ViewState, known: Vec<(u64, Annotation)>) -> Change {
        let other = self.view.clone();
        if other.regions.last() != view.regions.last() {
            self.detected_qr = None;
        }
        let mut upright = Vec::new();
        if other.transform() != view.transform() {
            upright = self.turn_layers(&view, known);
            // What was just turned is seen whole again.
            view.zoom = Zoom::default();
        }
        self.show(view);
        // What is turned was perhaps moved since, and looked at from nearby where it was then.
        self.set_zoom(self.view.zoom);
        Change::View { other, upright }
    }

    /// Turns the layers together with the picture. A text stays upright, and one that was inside the
    /// region stays inside as long as it is the same region. So turning back does not always bring it
    /// back to where it was, and the texts are returned as they were.
    fn turn_layers(
        &mut self,
        to: &ViewState,
        mut known: Vec<(u64, Annotation)>,
    ) -> Vec<(u64, Annotation)> {
        let turn = self.view.transform().inverse().then(to.transform());
        let whole = self.canvas();
        let map = Affine::turning(turn, whole.w as u32, whole.h as u32);
        let region = |view: &ViewState| {
            let plain = || view.regions.last().map(|region| RectF::from(*region));
            self.turned_region(view).or_else(plain)
        };
        let same = self.view.regions.last() == to.regions.last();
        let (old, new) = (region(&self.view), region(to).filter(|_| same));
        let unit = self.unit;
        let mut upright = Vec::new();
        self.typing_at = map.point(self.typing_at);
        for layer in &mut self.kept {
            let ann = &mut layer.annotation;
            let turned = known
                .iter()
                .position(|(id, _)| *id == layer.id)
                .map(|i| known.swap_remove(i).1);
            let before = matches!(ann, Annotation::Text { .. }).then(|| ann.clone());
            match (turned, &mut *ann) {
                (Some(turned), ann) => *ann = turned,
                (None, Annotation::Text { .. }) => {
                    let inside = old.is_some_and(|old| {
                        old.grown(0.5).contains_rect(annotation_bounds(ann, unit))
                    });
                    ann.go(&map);
                    if let (true, Some(new)) = (inside, new) {
                        stay_inside(new, ann, unit);
                    }
                    bring_back(map.rect(whole), ann, unit);
                    to_grid(ann);
                }
                (None, ann) => {
                    ann.go(&map);
                    if let Annotation::Image { frame, .. } = ann {
                        *frame = Arc::new(apply_image_transform(frame, turn));
                    }
                }
            }
            upright.extend(before.map(|before| (layer.id, before)));
        }
        upright
    }

    /// The phase when nothing is going on.
    pub(super) fn settle(&mut self) {
        self.shown.phase = if self.crop.is_some() {
            SelectionPhase::Selected
        } else {
            SelectionPhase::Idle
        };
    }

    /// Goes to another view as something the person did.
    pub(super) fn change_view(&mut self, view: ViewState, run: Option<Run>) -> bool {
        if view == self.view {
            return false;
        }
        let back = self.go_to(view, Vec::new());
        self.shown.last_crop_from_snap = false;
        self.record(vec![back], run);
        true
    }

    /// The same view with nothing but `region` in it, as it was taken.
    pub(super) fn view_of(&self, region: PhysicalRect) -> ViewState {
        ViewState {
            regions: vec![region],
            turned: None,
            drawn: None,
            ..self.view.clone()
        }
    }

    /// The view without any region, as when the overlay was opened.
    pub(super) fn bare_view(&self) -> ViewState {
        ViewState {
            aspect: self.view.aspect,
            zoom: self.view.zoom,
            ..ViewState::default()
        }
    }

    pub fn toggle_multi_region(&mut self) {
        self.multi_region_mode = !self.multi_region_mode;
    }

    /// Starts with a region that is there from the beginning: there is nothing before it to undo.
    pub fn open_with(&mut self, region: PhysicalRect) {
        let region = region.clamped_to(self.monitor.physical_width, self.monitor.physical_height);
        if !region.is_empty() {
            self.show(self.view_of(region));
        }
    }

    /// Selects a rectangle of the picture, such as the region of the last capture (`L`).
    pub fn select_physical_region(&mut self, region: PhysicalRect) -> bool {
        self.cancel_drag();
        let region = region.clamped_to(self.monitor.physical_width, self.monitor.physical_height);
        !region.is_empty() && self.change_view(self.view_of(region), None)
    }

    /// Select the entire monitor (`F` or double click).
    pub fn select_fullscreen(&mut self) -> bool {
        self.select_physical_region(self.whole())
    }

    /// Takes the active region away when there are others.
    pub(super) fn drop_region(&mut self) -> bool {
        let mut view = self.view.clone();
        view.regions.pop();
        view.drawn = None;
        !view.regions.is_empty() && self.change_view(view, None)
    }

    /// Puts everything away: the regions and what was drawn. Undo brings it all back.
    pub fn put_away(&mut self) -> bool {
        self.cancel_drag();
        self.shown.editing = None;
        self.shown.selected = None;
        self.snap_level = 0;
        self.picked_color_feedback = None;
        if self.view.regions.is_empty() && self.kept.is_empty() {
            return false;
        }
        let mut changes: Vec<Change> = (0..self.kept.len())
            .rev()
            .map(|index| self.take_away(index))
            .collect();
        changes.push(self.go_to(self.bare_view(), Vec::new()));
        self.shown.last_crop_from_snap = false;
        self.record(changes, None);
        true
    }

    /// Why the picture cannot be turned now, in words for the person.
    pub fn why_not_turn(&self) -> Option<&'static str> {
        (self.view.regions.len() > 1).then_some("Works with one region")
    }

    /// Turns or mirrors the region, or all of the picture when there is none.
    pub fn apply_transform(&mut self, op: TransformOp) -> bool {
        self.cancel_drag();
        if self.why_not_turn().is_some() {
            return false;
        }
        let region = self.exported();
        let by = self.view.transform().compose(op);
        let mut view = self.view_of(region);
        view.turned = (!by.is_identity()).then(|| Turned {
            by,
            at: self.room_for(region, by),
        });
        if op.transform().swaps_axes() {
            view.size = view.size.turned();
        }
        self.change_view(view, None)
    }

    /// Where a region is shown once it is turned: around the middle of where it was, smaller when
    /// there is no room for it and the toolbar.
    fn room_for(&self, region: PhysicalRect, by: ImageTransform) -> RectF {
        let (vw, vh) = self.view_size();
        let (w, h) = by.transformed_dims(region.width, region.height);
        let picture = self.home.unwrap_or_else(|| self.monitor.picture_rect());
        let per_pixel = picture.w / self.monitor.physical_width as f32;
        let (w, h) = (w as f32 * per_pixel, h as f32 * per_pixel);
        let room = |side: f32, chrome: f32| (side - chrome).max(64.0).min(side);
        let fit = (room(vw, 24.0) / w).min(room(vh, 124.0) / h).min(1.0);
        let middle = self
            .crop
            .unwrap_or_else(|| self.monitor.picture_rect())
            .center();
        let (w, h) = (w * fit, h * fit);
        let at = RectF::new(middle.x - w * 0.5, middle.y - h * 0.5, w, h)
            .moved_inside(RectF::new(0.0, 0.0, vw, vh));
        on_whole_pixels(at, self.monitor.scale)
    }

    /// Back to the picture as it was taken, in its own size.
    pub fn reset_transforms(&mut self) -> bool {
        self.cancel_drag();
        let view = ViewState {
            turned: None,
            size: Size::Usual,
            ..self.view.clone()
        };
        self.change_view(view, None)
    }

    pub fn set_resize_percent(&mut self, pct: u16) -> bool {
        if pct == 100 {
            // Of the picture, and not of what the settings make of it.
            self.export_scale = ExportScale::Native;
            return self.set_size(Size::Usual, None);
        }
        self.set_size(Size::Percent(pct), None)
    }

    /// Makes the file as large as was typed for one or both of its sides. A side that was not typed
    /// follows the other one, or stays when the shape is not kept.
    pub fn set_resize_custom(&mut self, width: Option<u32>, height: Option<u32>) -> bool {
        let typed = |side: Option<u32>| side.filter(|side| *side > 0);
        let now = self.output_pixel_dims();
        let size = match (typed(width), typed(height)) {
            (None, None) => return false,
            (Some(width), None) if self.resize_lock_aspect => Size::Width(width),
            (None, Some(height)) if self.resize_lock_aspect => Size::Height(height),
            (width, height) => Size::Both(width.unwrap_or(now.0), height.unwrap_or(now.1)),
        };
        self.set_size(size, Some(Run::OutputSize))
    }

    pub(super) fn set_size(&mut self, size: Size, run: Option<Run>) -> bool {
        self.cancel_drag();
        let view = ViewState {
            size,
            ..self.view.clone()
        };
        self.change_view(view, run)
    }

    /// Why the region cannot get another shape now, in words for the person.
    pub fn why_not_reshape(&self) -> Option<&'static str> {
        self.view.turned.map(|_| "Straighten the picture first")
    }

    /// Gives the region a fixed ratio of width to height, always starting from the region the person
    /// made, so that `Free` returns to that.
    pub fn set_aspect_preset(&mut self, aspect: AspectPreset) {
        self.cancel_drag();
        if self.why_not_reshape().is_some() {
            return;
        }
        let mut view = ViewState {
            aspect,
            ..self.view.clone()
        };
        if let Some(region) = view.regions.last_mut() {
            let drawn = view.drawn.unwrap_or(*region);
            *region = aspect.ratio().map_or(drawn, |ratio| {
                let whole = RectF::from(self.whole());
                let from = RectF::from(drawn);
                let w = from.w.min(whole.w).min(whole.h * ratio);
                let h = w / ratio;
                let middle = from.center();
                self.pixels(
                    RectF::new(middle.x - w * 0.5, middle.y - h * 0.5, w, h).moved_inside(whole),
                )
            });
            view.drawn = aspect.ratio().map(|_| drawn);
        }
        if view.regions == self.view.regions {
            // Only how the next region will be made: nothing to undo.
            self.show(view);
        } else {
            self.change_view(view, None);
        }
    }

    pub fn cycle_aspect_preset(&mut self) {
        self.set_aspect_preset(self.aspect_preset.next());
    }

    /// The view with a region from the corner `anchor` to the pointer, as the last or the only one.
    pub(super) fn view_with_new(
        &self,
        before: &ViewState,
        anchor: Pt,
        at: Pt,
        adds: bool,
    ) -> ViewState {
        let picture = self.monitor.picture_rect();
        let made = box_between(anchor, at, before.aspect.ratio(), picture, 0.0);
        self.view_with_rect(before, made, adds)
    }

    /// The view with `rect`, in points of the monitor, as the last region or as the only one.
    pub(super) fn view_with_rect(&self, before: &ViewState, rect: RectF, adds: bool) -> ViewState {
        let mut view = ViewState {
            turned: None,
            drawn: None,
            ..before.clone()
        };
        if !adds {
            view.regions.clear();
        }
        view.regions
            .push(self.pixels(self.monitor.to_pixels().rect(rect)));
        view
    }

    /// The view after the region was dragged by one of its handles. What is turned can only be
    /// moved, and not on the picture but on the screen.
    pub(super) fn view_with_dragged(
        &self,
        before: &ViewState,
        handle: Handle,
        dx: f32,
        dy: f32,
    ) -> ViewState {
        let mut view = ViewState {
            drawn: None,
            ..before.clone()
        };
        if let Some(turned) = &mut view.turned {
            let (vw, vh) = self.view_size();
            let screen = RectF::new(0.0, 0.0, vw, vh);
            let at = before.zoom.rect(turned.at, self.monitor.scale);
            // It stays on the screen, unless it is larger than that.
            let room = RectF::from_points(
                Pt::new(at.x.min(0.0), at.y.min(0.0)),
                Pt::new(
                    at.right().max(screen.right()),
                    at.bottom().max(screen.bottom()),
                ),
            );
            let moved = RectF::new(at.x + dx, at.y + dy, at.w, at.h).moved_inside(room);
            turned.at = before.zoom.back(on_whole_pixels(moved, self.monitor.scale));
        } else if let Some(region) = view.regions.last_mut() {
            let (sx, sy) = self.monitor.scale_xy();
            let least = (MIN_CROP_PT * sx.max(sy)).ceil();
            let whole = self.whole().into();
            let from = (*region).into();
            let ratio = if handle == Handle::Move {
                None
            } else {
                view.aspect.ratio()
            };
            let dragged = drag_box(from, handle, dx * sx, dy * sy, ratio, whole, least);
            *region = self.pixels(dragged);
        }
        view
    }

    /// Moves the region by pixels of the picture, or when it is turned, of the screen.
    pub(super) fn nudge_region(&mut self, dx: i32, dy: i32) -> bool {
        let scale = self.monitor.scale as f32;
        let (sx, sy) = if self.view.turned.is_some() {
            (scale, scale)
        } else {
            self.monitor.scale_xy()
        };
        let view = self.view_with_dragged(&self.view, Handle::Move, dx as f32 / sx, dy as f32 / sy);
        self.change_view(view, Some(Run::MoveRegion))
    }

    /// Moves the right and the bottom edge of the region by pixels of the picture.
    pub fn resize_region(&mut self, dw: i32, dh: i32) -> bool {
        if self.press.is_some() || !self.can_resize_region() {
            return false;
        }
        let mut view = ViewState {
            drawn: None,
            ..self.view.clone()
        };
        let whole = self.whole();
        if let Some(region) = view.regions.last_mut() {
            let (most_w, most_h) = (whole.width - region.x, whole.height - region.y);
            let side =
                |side: u32, by: i32, most: u32| side.saturating_add_signed(by).clamp(1, most);
            let (mut w, mut h) = (
                side(region.width, dw, most_w),
                side(region.height, dh, most_h),
            );
            if let Some(ratio) = view.aspect.ratio() {
                // The other side follows, as far as there is room for it.
                let wide = if dw != 0 { w as f32 } else { h as f32 * ratio };
                let wide = wide.min(most_w as f32).min(most_h as f32 * ratio);
                (w, h) = (
                    (wide.round() as u32).max(1),
                    ((wide / ratio).round() as u32).max(1),
                );
            }
            (region.width, region.height) = (w, h);
        }
        self.change_view(view, Some(Run::ResizeRegion))
    }

    /// Whether the region has handles. One that is turned is only shown, it cannot be cut anew.
    pub fn can_resize_region(&self) -> bool {
        self.crop.is_some() && self.view.turned.is_none()
    }

    /// Whether a region is large enough to have been meant.
    pub(super) fn is_a_region(&self, rect: RectF) -> bool {
        let picture = self.monitor.picture_rect();
        rect.w + 0.01 >= MIN_CROP_PT.min(picture.w) && rect.h + 0.01 >= MIN_CROP_PT.min(picture.h)
    }

    /// The whole pixels of a box in pixels of the picture, one at least.
    fn pixels(&self, rect: RectF) -> PhysicalRect {
        let axis = |from: f32, to: f32, most: u32| {
            let from = (from.round().max(0.0) as u32).min(most.saturating_sub(1));
            let to = (to.round().max(0.0) as u32).clamp(from + 1, most.max(from + 1));
            (from, to - from)
        };
        let whole = self.whole();
        let ((x, width), (y, height)) = (
            axis(rect.x, rect.right(), whole.width),
            axis(rect.y, rect.bottom(), whole.height),
        );
        PhysicalRect {
            x,
            y,
            width,
            height,
        }
    }

    /// Whether `pt` is in one of the regions.
    pub(super) fn in_a_region(&self, pt: Pt) -> bool {
        self.extra_crops
            .iter()
            .chain(&self.crop)
            .any(|region| region.contains(pt))
    }
}

/// Moved up and left by less than a pixel of the monitor, so that the pixels of the picture are not
/// smeared over two of them.
pub(super) fn on_whole_pixels(rect: RectF, scale: f64) -> RectF {
    // What is on one already, but for the rounding, stays there.
    let at = |at: f32| ((f64::from(at) * scale + 0.01).floor() / scale) as f32;
    RectF {
        x: at(rect.x),
        y: at(rect.y),
        ..rect
    }
}
