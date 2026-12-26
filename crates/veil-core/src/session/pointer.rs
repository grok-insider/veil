//! What the pointer does: hovering, pressing, dragging and letting go. Also the arrow keys, the
//! space bar and Escape.
//!
//! Nothing that a drag changes is kept before the button is let go. So whatever comes in the middle
//! of it can give it up, and everything is as it was before the press.

use super::history::{Change, Run};
use super::view::ViewState;
use super::zoom::Zoom;
use super::{
    ANNOTATION_HIT_TOLERANCE, HANDLE_HIT_RADIUS, MIN_CROP_PT, SelectionPhase, SelectionSession,
    SessionAction,
};
use crate::config::OnRelease;
use crate::document::{Annotation, Tool};
use crate::geometry::{
    Affine, AnnotationHandle, Handle, Pen, Pt, RectF, Touch, box_between,
    hit_test_annotation_handle, hit_test_crop, reduce_line, resize_annotation, snap_to_45,
};
use crate::pixel::Rgba8;

/// How far the line of a stroke can be, in points, from where it was drawn, once it is finished.
const LINE_ERROR: f32 = 0.15;
/// How many of its last places the eraser shows.
const TRAIL: usize = 28;

/// What a press takes hold of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Target {
    /// The colour of a pixel, for the eyedropper.
    Color,
    /// An opened picture that is larger than the screen, to look at another part of it.
    Picture,
    /// A place to draw, to type or to erase.
    Canvas,
    /// A handle of the selected layer.
    LayerHandle(u64, AnnotationHandle),
    /// A layer, to be moved or with the eraser to be erased.
    Layer(u64),
    /// An edge or a corner of the region, or all of it.
    Region(Handle),
    /// One of the other regions.
    OtherRegion(usize),
    /// The screen, for a new region.
    Screen,
    /// Nothing: the tools only work in a region.
    Nothing,
}

/// The button is down.
#[derive(Clone, Debug)]
pub(super) struct Press {
    target: Target,
    /// Where it began and where it is, or where the two ends of what is being made are.
    start: Pt,
    end: Pt,
    /// How far that end is ahead of the pointer. It is not under it any more after both were moved
    /// against the edge of the screen.
    ahead: (f32, f32),
    /// It went far enough to be a drag. Before that it can still be a click.
    moved: bool,
    before: ViewState,
    /// The way back to the picture as it was turned, once a new region is cut from it as it was taken.
    turned: Option<Change>,
    selected: Option<u64>,
    pen: Pen,
    /// A new region is one more, and does not replace the others.
    adds: bool,
    /// What a click takes instead of dragging out a region.
    click: Option<RectF>,
}

impl SelectionSession {
    /// What the pointer is over, or what it holds during a drag.
    pub fn hovered(&self) -> Option<Target> {
        match &self.press {
            Some(press) => Some(press.target),
            None => self.cursor.map(|_| self.target_at(self.pointer)),
        }
    }

    fn target_at(&self, pt: Pt) -> Target {
        if self.holding && self.can_pan() {
            return Target::Picture;
        }
        let tool = self.tools.active;
        if tool == Tool::Eyedropper {
            return Target::Color;
        }
        let Some(crop) = self.crop else {
            return Target::Screen;
        };
        match tool {
            Tool::Select => {}
            Tool::Eraser => {
                let layer = self.layer_at(pt, |_, how| how != Touch::Through);
                return layer.map_or(Target::Canvas, Target::Layer);
            }
            _ if self.in_a_region(pt) => return Target::Canvas,
            _ => return Target::Nothing,
        }
        if let Some(layer) = self
            .selected_layer()
            .filter(|layer| layer.visible && !layer.locked)
            && let Some(handle) = hit_test_annotation_handle(
                &layer.annotation,
                pt,
                HANDLE_HIT_RADIUS,
                self.tool_scale(),
            )
        {
            return Target::LayerHandle(layer.id, handle);
        }
        if self.can_resize_region()
            && let Some(handle) = hit_test_crop(crop, pt, HANDLE_HIT_RADIUS)
            && handle != Handle::Move
        {
            return Target::Region(handle);
        }
        if let Some(id) = self.layer_at(pt, |_, _| true) {
            return Target::Layer(id);
        }
        if crop.contains(pt) {
            // All of the picture has nowhere to go: a drag in it makes a smaller region.
            let is_all = self.can_resize_region() && self.physical_crop() == Some(self.whole());
            return if is_all {
                Target::Screen
            } else {
                Target::Region(Handle::Move)
            };
        }
        if let Some(index) = self
            .extra_crops
            .iter()
            .rposition(|region| region.contains(pt))
        {
            return Target::OtherRegion(index);
        }
        // Beside what is turned a new region is cut from the picture as it was taken. It cannot be a
        // second one, and a picture that is looked at from nearby would jump.
        let replaces = !self.adds_region() && self.view.zoom == Zoom::default();
        if self.can_resize_region() || replaces {
            Target::Screen
        } else {
            Target::Nothing
        }
    }

    /// Whether a new region is one more, and does not replace the others.
    fn adds_region(&self) -> bool {
        self.crop.is_some() && (self.shift_held || self.multi_region_mode)
    }

    /// Whether Shift and Alt are held. With Shift what is being drawn is straight or as wide as it
    /// is high, right away and not only when the pointer moves on. Returns whether that changes
    /// anything there is to see.
    pub fn hold_modifiers(&mut self, shift: bool, alt: bool) -> bool {
        let had_ruler = self.active_pixel_ruler().is_some();
        let other = std::mem::replace(&mut self.shift_held, shift) != shift;
        self.alt_held = alt;
        let redraws = other
            && matches!(
                self.phase,
                SelectionPhase::Drawing | SelectionPhase::ResizingAnnotation { .. }
            );
        if redraws {
            self.on_drag_move(self.pointer);
        }
        redraws || self.active_pixel_ruler().is_some() != had_ruler
    }

    /// The pointer is at `pt`. It never leaves the picture: outside of it, it is at the edge.
    pub fn on_pointer_move(&mut self, pt: Pt) {
        let at = match self.view.turned.and(self.crop) {
            // What is turned is not where the picture is, but on top of it.
            Some(turned) => {
                let (vw, vh) = self.view_size();
                turned
                    .intersection(RectF::new(0.0, 0.0, vw, vh))
                    .nearest(pt)
            }
            None => self.monitor.pointed_at(pt),
        };
        self.pointer = pt;
        let from = self.cursor.replace(at);
        self.snap_to(from, at);
    }

    pub fn on_drag_down(&mut self, pt: Pt) {
        // If the button is still down, its release went to somebody else.
        self.finish_drag();
        self.on_pointer_move(pt);
        self.history.end_run();
        self.picked_color_feedback = None;
        let target = self.target_at(pt);
        if target == Target::Color {
            if let Some((_, _, color)) = self.cursor_pixel() {
                self.pick_color(color);
            }
            return;
        }
        let at = self.place_for(target);
        self.press = Some(Press {
            target,
            start: at,
            end: at,
            ahead: (0.0, 0.0),
            moved: false,
            before: self.view.clone(),
            turned: None,
            selected: self.selected,
            pen: Pen::new(at),
            adds: self.adds_region(),
            click: (target == Target::Screen)
                .then(|| self.click_takes(at))
                .flatten(),
        });
        match target {
            Target::Canvas | Target::Layer(_) if self.tools.active == Tool::Eraser => {
                self.shown.phase = SelectionPhase::Erasing {
                    trail: vec![at],
                    pending: Vec::new(),
                };
                self.erase(at, at);
            }
            Target::Canvas => {
                // What is chosen from now on is for the new one.
                self.shown.selected = None;
                if self.tools.active == Tool::Text {
                    self.type_at(at);
                } else {
                    self.shown.draft = self.new_annotation(self.tools.active, at);
                    self.shown.phase = SelectionPhase::Drawing;
                }
            }
            Target::Layer(id) => self.shown.selected = Some(id),
            Target::Region(_) | Target::OtherRegion(_) | Target::Screen | Target::Nothing => {
                self.shown.selected = None;
            }
            Target::LayerHandle(..) | Target::Picture | Target::Color => {}
        }
    }

    pub fn on_drag_move(&mut self, pt: Pt) {
        let from = self.cursor;
        self.on_pointer_move(pt);
        let Some(mut press) = self.press.take() else {
            return;
        };
        let to = self.place_for(press.target);
        self.follow(&mut press, from.unwrap_or(to), to);
        self.press = Some(press);
    }

    /// Where the pointer is for what it holds. What moves under it can be pulled from outside the
    /// picture, and the rest happens on it.
    fn place_for(&self, target: Target) -> Pt {
        match target {
            Target::Picture | Target::Region(_) | Target::OtherRegion(_) => self.pointer,
            Target::Screen => self.monitor.pointed_at(self.pointer),
            _ => self.cursor.unwrap_or(self.pointer),
        }
    }

    /// The pointer went from one place to another with the button down.
    fn follow(&mut self, press: &mut Press, from: Pt, at: Pt) {
        let end = Pt::new(at.x + press.ahead.0, at.y + press.ahead.1);
        match self.made(press).filter(|_| self.holding) {
            Some(made) => self.carry(press, made, at, end),
            None => press.end = end,
        }
        let least = if press.target == Target::Screen {
            MIN_CROP_PT
        } else {
            1.0
        };
        press.moved |= press.start.dist(press.end) >= least;
        match press.target {
            Target::Canvas | Target::Layer(_) if self.tools.active == Tool::Eraser => {
                self.erase(from, at)
            }
            Target::Canvas => self.go_on_drawing(press),
            _ if !press.moved => {}
            Target::Screen => {
                let view = self.view_with_new(&press.before, press.start, press.end, press.adds);
                if self.view.turned.is_some() {
                    press.turned = Some(self.go_to(view, Vec::new()));
                } else {
                    self.show(view);
                }
                self.shown.phase = SelectionPhase::DraggingNew;
            }
            Target::Region(_) | Target::OtherRegion(_) => {
                let handle = if let Target::Region(handle) = press.target {
                    handle
                } else {
                    Handle::Move
                };
                let before = press.held_view();
                let (dx, dy) = self.pulled(press, &before, handle);
                self.show(self.view_with_dragged(&before, handle, dx, dy));
                self.shown.phase = SelectionPhase::Adjusting { handle };
            }
            Target::Layer(id) => {
                if let Some(index) = self.index_of(id) {
                    let (dx, dy) = self.way_to_go(index, self.in_pixels(press));
                    let moved = Affine::moving(f64::from(dx), f64::from(dy));
                    self.look_at_by(index, &moved.then(self.to_view));
                    self.touch_layers();
                    self.shown.phase = SelectionPhase::MovingAnnotation { id };
                }
            }
            Target::LayerHandle(id, handle) => {
                if let Some(index) = self.index_of(id) {
                    let mut resized = self.resized(press, &self.kept[index].annotation, handle);
                    resized.go(&self.to_view);
                    self.shown.layers[index].annotation = resized;
                    self.touch_layers();
                    self.shown.phase = SelectionPhase::ResizingAnnotation { id, handle };
                }
            }
            Target::Picture => {
                let (dx, dy) = (press.end.x - press.start.x, press.end.y - press.start.y);
                self.set_zoom(press.before.zoom.moved(dx, dy));
                self.shown.phase = SelectionPhase::Panning;
            }
            Target::Color | Target::Nothing => {}
        }
    }

    /// How far the region or an edge of it is pulled. An edge that was not pressed exactly where it
    /// is gets to the edge of the picture all the same, together with the pointer.
    fn pulled(&self, press: &Press, before: &ViewState, handle: Handle) -> (f32, f32) {
        let by = (press.end.x - press.start.x, press.end.y - press.start.y);
        let (Some(region), Some(at)) = (before.regions.last(), self.cursor) else {
            return by;
        };
        if handle == Handle::Move {
            return by;
        }
        let from = handle.center(self.monitor.physical_to_logical(*region));
        let picture = self.monitor.picture_rect();
        let axis = |by: f32, from: f32, at: f32, low: f32, high: f32| {
            if at <= low || at >= high {
                at - from
            } else {
                by
            }
        };
        (
            axis(by.0, from.x, at.x, picture.x, picture.right()),
            axis(by.1, from.y, at.y, picture.y, picture.bottom()),
        )
    }

    /// The region or the box that is being dragged out. A line of the pen has no such thing.
    fn made(&self, press: &Press) -> Option<RectF> {
        match &self.draft {
            Some(Annotation::Arrow { from, to, .. }) => Some(RectF::from_points(*from, *to)),
            Some(
                Annotation::Rect { rect, .. }
                | Annotation::Redact { rect, .. }
                | Annotation::Spotlight { rect, .. }
                | Annotation::SmartErase { rect },
            ) => Some(*rect),
            None if press.target != Target::Screen => None,
            None if press.moved => self.crop,
            None => Some(RectF::from_points(press.start, press.end)),
            Some(_) => None,
        }
    }

    /// Moves both ends of what is being made with the pointer, as far as there is room.
    fn carry(&self, press: &mut Press, made: RectF, at: Pt, end: Pt) {
        let room = if self.draft.is_some() {
            self.room_to_draw()
        } else {
            self.monitor.picture_rect()
        };
        let (dx, dy) = (end.x - press.end.x, end.y - press.end.y);
        let to = RectF::new(made.x + dx, made.y + dy, made.w, made.h).moved_inside(room);
        let (dx, dy) = (to.x - made.x, to.y - made.y);
        press.start = Pt::new(press.start.x + dx, press.start.y + dy);
        press.end = Pt::new(press.end.x + dx, press.end.y + dy);
        press.ahead = (press.end.x - at.x, press.end.y - at.y);
    }

    /// Where something can be drawn: in the region, or anywhere when there are several, to connect
    /// them.
    fn room_to_draw(&self) -> RectF {
        let picture = self.monitor.picture_rect();
        self.crop
            .filter(|_| self.extra_crops.is_empty())
            .unwrap_or(picture)
    }

    /// How far a drag went, in pixels of the picture as it is turned.
    fn in_pixels(&self, press: &Press) -> (f32, f32) {
        let back = self.to_view.back();
        let (start, end) = (back.point(press.start), back.point(press.end));
        (end.x - start.x, end.y - start.y)
    }

    fn resized(&self, press: &Press, ann: &Annotation, handle: AnnotationHandle) -> Annotation {
        resize_annotation(
            ann,
            handle,
            self.in_pixels(press),
            self.shift_held,
            self.canvas(),
            self.unit,
        )
    }

    /// Goes on with what is being drawn.
    fn go_on_drawing(&mut self, press: &mut Press) {
        let room = self.room_to_draw();
        let straight = self.shift_held;
        let (start, end) = (press.start, room.nearest(press.end));
        match &mut self.shown.draft {
            Some(Annotation::Arrow { from, to, .. }) => {
                *from = start;
                *to = if straight {
                    snap_to_45(start, end, room)
                } else {
                    end
                };
            }
            Some(
                Annotation::Rect { rect, .. }
                | Annotation::Redact { rect, .. }
                | Annotation::Spotlight { rect, .. }
                | Annotation::SmartErase { rect },
            ) => *rect = box_between(start, end, straight.then_some(1.0), room, 0.0),
            Some(Annotation::Freehand { points, .. } | Annotation::Highlighter { points, .. }) => {
                if straight {
                    press
                        .pen
                        .draw_straight(points, end, |from| snap_to_45(from, end, room));
                } else {
                    press.pen.draw(points, end, 1.5);
                }
            }
            Some(Annotation::Step { pos, .. }) => *pos = end,
            Some(Annotation::Text { .. } | Annotation::Image { .. }) | None => {}
        }
    }

    /// The eraser went from one place to another: every layer with ink on the way goes when the
    /// button is let go.
    fn erase(&mut self, from: Pt, to: Pt) {
        let SelectionPhase::Erasing { pending, .. } = &self.phase else {
            return;
        };
        let steps = (from.dist(to) / 6.0).ceil().max(1.0);
        let on_the_way = (0..=steps as usize).map(|i| {
            let t = i as f32 / steps;
            Pt::new(from.x + (to.x - from.x) * t, from.y + (to.y - from.y) * t)
        });
        let on_the_way: Vec<Pt> = on_the_way.filter(|at| self.in_a_region(*at)).collect();
        let swept = RectF::from_points(from, to).grown(ANNOTATION_HIT_TOLERANCE);
        let found: Vec<u64> = (0..self.layers.len())
            .filter(|&index| {
                self.bounds[index].meets(swept) && !pending.contains(&self.layers[index].id)
            })
            .filter(|&index| {
                on_the_way.iter().any(|at| {
                    self.touch(index, *at)
                        .is_some_and(|how| how != Touch::Through)
                })
            })
            .map(|index| self.layers[index].id)
            .collect();
        if let SelectionPhase::Erasing { trail, pending } = &mut self.shown.phase {
            pending.extend(found);
            if trail.last().is_none_or(|last| last.dist(to) >= 1.5) {
                trail.push(to);
                if trail.len() > TRAIL {
                    trail.remove(0);
                }
            }
        }
    }

    /// The eyedropper takes `color`, for the tools and for the selected layer. A press takes that of
    /// the capture. Who shows what is drawn on it as well can tell which one is really seen there.
    pub fn pick_color(&mut self, color: Rgba8) {
        // How much of it can be seen is chosen for each tool.
        let color = Rgba8 { a: 255, ..color };
        self.finish_drag();
        self.history.end_run();
        self.put_eyedropper_down();
        self.set_color(color);
        self.picked_color_feedback = Some((color.to_hex(), color));
    }

    /// The button is let go, or the drag is taken away from us. Returns what the settings want to be
    /// done with a new region right away.
    pub fn on_drag_up(&mut self, pt: Pt, cancelled: bool) -> Option<SessionAction> {
        if cancelled {
            self.on_pointer_move(pt);
            self.cancel_drag();
            return None;
        }
        self.on_drag_move(pt);
        self.finish_drag()
    }

    /// Gives up the drag. Returns whether anything of it was to be seen.
    pub fn cancel_drag(&mut self) -> bool {
        let Some(press) = self.press.take() else {
            return false;
        };
        let seen = !matches!(self.phase, SelectionPhase::Idle | SelectionPhase::Selected);
        self.holding &= self.can_pan();
        self.shown.draft = None;
        let selected = press.selected;
        if press.moved {
            self.go_back(press);
        }
        self.shown.selected = selected;
        self.settle();
        seen
    }

    /// Shows everything as it was before the press.
    fn go_back(&mut self, press: Press) {
        match (press.turned, press.target) {
            (Some(mut way_back), _) => self.toggle(&mut way_back),
            (_, Target::Layer(id) | Target::LayerHandle(id, _)) => self.look_again(id),
            _ => self.show(press.before),
        }
    }

    fn look_again(&mut self, id: u64) {
        if let Some(index) = self.index_of(id) {
            self.look_at(index);
        }
    }

    /// Ends the drag here and keeps what it did.
    pub(super) fn finish_drag(&mut self) -> Option<SessionAction> {
        let press = self.press.take()?;
        self.holding &= self.can_pan();
        let mut new_region = false;
        let phase = std::mem::replace(&mut self.shown.phase, SelectionPhase::Idle);
        self.settle();
        match press.target {
            _ if matches!(phase, SelectionPhase::Erasing { .. }) => {
                if let SelectionPhase::Erasing { pending, .. } = phase {
                    self.delete_all(|layer| pending.contains(&layer.id));
                }
            }
            Target::Canvas => self.keep_draft(),
            Target::Screen if press.moved => {
                new_region = self.crop.is_some_and(|crop| self.is_a_region(crop));
                if new_region {
                    self.keep_view(press)
                } else {
                    self.go_back(press)
                }
            }
            Target::Screen => new_region = self.clicked(&press),
            Target::Region(_) | Target::OtherRegion(_) if press.moved => self.keep_view(press),
            Target::OtherRegion(_) => {
                self.change_view(press.held_view(), None);
            }
            Target::Layer(id) if press.moved => {
                if !self.move_layer(id, self.in_pixels(&press), None) {
                    self.look_again(id);
                }
            }
            Target::LayerHandle(id, handle) if press.moved => {
                let resized = self
                    .index_of(id)
                    .map(|i| self.resized(&press, &self.kept[i].annotation, handle));
                if !resized
                    .is_some_and(|new| self.change_layer(id, None, |layer| layer.annotation = new))
                {
                    self.look_again(id);
                }
            }
            _ => {}
        }
        if new_region { self.released() } else { None }
    }

    /// Keeps the view that a drag has made.
    fn keep_view(&mut self, press: Press) {
        if press.before.regions.last() != self.view.regions.last() {
            self.detected_qr = None;
        }
        self.shown.last_crop_from_snap = false;
        let way_back = press.turned.unwrap_or(Change::View {
            other: press.before,
            upright: Vec::new(),
        });
        self.record(vec![way_back], None);
    }

    /// Keeps what was drawn, unless it is too small to have been meant.
    fn keep_draft(&mut self) {
        let Some(mut draft) = self.shown.draft.take() else {
            return;
        };
        let meant = match &mut draft {
            Annotation::Arrow { from, to, .. } => from.dist(*to) >= 4.0,
            Annotation::Rect { rect, .. }
            | Annotation::Redact { rect, .. }
            | Annotation::Spotlight { rect, .. }
            | Annotation::SmartErase { rect } => rect.w >= 4.0 && rect.h >= 4.0,
            Annotation::Freehand { points, .. } | Annotation::Highlighter { points, .. } => {
                *points = reduce_line(points, LINE_ERROR);
                true
            }
            _ => true,
        };
        if meant {
            self.push_annotation(draft);
        }
    }

    /// The button is down on the screen, beside the regions, and the pointer has not moved since.
    pub(super) fn may_be_a_click(&self) -> bool {
        let press = self.press.as_ref();
        press.is_some_and(|press| !press.moved && press.target == Target::Screen)
    }

    /// A click on the screen, beside the regions: takes the window there, or lets go of the region.
    /// Once something is drawn it takes nothing away, and only lets go of the selected layer.
    fn clicked(&mut self, press: &Press) -> bool {
        if !(press.adds || self.layers.is_empty()) || self.in_a_region(press.start) {
            return false;
        }
        if let Some(rect) = press.click {
            self.change_view(self.view_with_rect(&press.before, rect, press.adds), None);
            self.shown.last_crop_from_snap = true;
            return true;
        }
        if !press.adds {
            self.change_view(self.bare_view(), None);
        }
        false
    }

    /// What the settings want for a new region. Not when it is only the beginning of something: more
    /// regions, or something that was drawn or opened.
    fn released(&self) -> Option<SessionAction> {
        let more = self.shift_held || self.alt_held || self.multi_region_mode;
        if more || self.region_count() != 1 || !self.layers.is_empty() || self.can_zoom() {
            return None;
        }
        match self.on_release {
            OnRelease::Edit => None,
            OnRelease::Copy => Some(SessionAction::CopyPng(self.build_document())),
            OnRelease::Save => Some(SessionAction::SavePng(self.build_document())),
        }
    }

    /// The space bar went down or up. While something is dragged out it moves it, and with an opened
    /// picture that is larger than the screen a drag moves that. Returns whether it meant anything.
    pub fn hold(&mut self, held: bool) -> bool {
        let means = self.press.is_some() || self.can_pan();
        let was = std::mem::replace(&mut self.holding, held && means);
        means || was
    }

    /// Moves the selected layer, or the region when none is selected, by pixels of the picture.
    pub fn nudge(&mut self, dx: i32, dy: i32) -> bool {
        if self.press.is_some() {
            return false;
        }
        match self.selected {
            Some(id) => self.move_layer(id, (dx as f32, dy as f32), Some(Run::MoveLayer(id))),
            None => self.crop.is_some() && self.nudge_region(dx, dy),
        }
    }

    /// Escape gives up one thing after the other: a text, a drag, the selected layer, the tool, the
    /// regions with all that is in them. Returns `Cancel` when nothing is left and the overlay is to
    /// close.
    pub fn on_escape(&mut self) -> Option<SessionAction> {
        if self.cancel_text() || self.cancel_drag() {
            return None;
        }
        if self.escape_always_cancels {
            return Some(SessionAction::Cancel);
        }
        if self.shown.selected.take().is_some() {
            return None;
        }
        if self.tools.active == Tool::Eyedropper {
            self.put_eyedropper_down();
            return None;
        }
        if self.crop.is_none() {
            return Some(SessionAction::Cancel);
        }
        if self.tools.active != Tool::Select {
            self.select_tool(Tool::Select);
            return None;
        }
        if !self.drop_region() {
            self.put_away();
        }
        None
    }
}

impl Press {
    /// The view that is dragged: the one at the press, with the region that was pressed as the
    /// active one.
    fn held_view(&self) -> ViewState {
        let mut view = self.before.clone();
        if let Target::OtherRegion(index) = self.target {
            view.activate(index);
        }
        view
    }
}
