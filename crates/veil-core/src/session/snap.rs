//! What the pointer is over before there is a region: windows, panels and distances.

use super::{SelectionPhase, SelectionSession};
use crate::document::Tool;
use crate::geometry::{Pt, RectF, WindowCandidate};
use crate::pixel::{PixelRuler, detect_visual_boxes, measure_pixel_ruler};

/// The panels that were found in the picture around a pixel. To look for them takes a moment, and
/// they are the same a few pixels further, but not in another window.
#[derive(Clone, Debug)]
pub(super) struct Boxes {
    at: (u32, u32),
    window: Option<usize>,
    /// In pixels of the picture.
    found: Vec<RectF>,
}

impl SelectionSession {
    pub fn set_windows(&mut self, windows: Vec<WindowCandidate>) {
        self.windows = windows;
        self.boxes = None;
    }

    /// The window on top at `pt`.
    fn window_at(&self, pt: Pt) -> Option<usize> {
        self.windows
            .iter()
            .position(|window| window.rect.contains(pt))
    }

    /// A window on this monitor, as far as it can be seen.
    fn visible(&self, window: usize) -> Option<RectF> {
        let rect = self.windows[window]
            .rect
            .intersection(self.monitor.picture_rect());
        (!rect.is_empty()).then_some(rect)
    }

    fn find_boxes(&self, pt: Pt) -> Boxes {
        let at = self.monitor.logical_point_to_physical(pt);
        let window = self.window_at(pt);
        let within = window
            .and_then(|window| self.visible(window))
            .map(|rect| self.monitor.logical_to_physical(rect));
        Boxes {
            at,
            window,
            found: detect_visual_boxes(&self.frame, at.0, at.1, within),
        }
    }

    fn known_boxes(&self, pt: Pt) -> Option<&Boxes> {
        let (x, y) = self.monitor.logical_point_to_physical(pt);
        self.boxes.as_ref().filter(|boxes| {
            boxes.at.0.abs_diff(x) <= 6
                && boxes.at.1.abs_diff(y) <= 6
                && boxes.window == self.window_at(pt)
        })
    }

    /// What can be taken with a click at `pt`, and its name: the window, the panels in it from the
    /// smallest to the largest, and the whole screen.
    fn candidates(&self, pt: Pt, boxes: Option<&Boxes>) -> Vec<(RectF, String)> {
        let picture = self.monitor.picture_rect();
        let mut out: Vec<(RectF, String)> = Vec::new();
        if let Some(index) = self.window_at(pt)
            && let Some(rect) = self.visible(index)
        {
            let window = &self.windows[index];
            let title: String = window.title.chars().take(34).collect();
            let label = if title.is_empty() {
                window.class.clone()
            } else {
                format!("{} · {title}", window.class)
            };
            out.push((rect, label));
        }
        for found in boxes.map_or(&[][..], |boxes| &boxes.found) {
            let rect = self
                .monitor
                .physical_f32_to_logical(*found)
                .intersection(picture);
            let known = out.iter().any(|(r, _)| {
                (r.x - rect.x).abs() < 10.0
                    && (r.y - rect.y).abs() < 10.0
                    && (r.w - rect.w).abs() < 14.0
                    && (r.h - rect.h).abs() < 14.0
            });
            if !known && rect.w >= 40.0 && rect.h >= 24.0 {
                out.push((
                    rect,
                    format!(
                        "Panel {} × {}",
                        found.w.round() as u32,
                        found.h.round() as u32
                    ),
                ));
            }
        }
        if !out
            .iter()
            .any(|(r, _)| (r.w - picture.w).abs() < 8.0 && (r.h - picture.h).abs() < 8.0)
        {
            let whole = if self.can_zoom() {
                "Picture".into()
            } else {
                format!("Display {}", self.monitor.name)
            };
            out.push((picture, whole));
        }
        out
    }

    /// Whether a click takes what is under the pointer.
    fn snaps(&self) -> bool {
        self.window_snap_enabled
            && self.phase == SelectionPhase::Idle
            && self.tools.active != Tool::Eyedropper
    }

    /// Panels are only looked for where there is no window, or when the wheel asked for them.
    fn wants_boxes(&self, pt: Pt) -> bool {
        self.snap_level > 0 || self.window_at(pt).is_none()
    }

    /// What a click would take, and its name.
    pub fn hovered_snap(&self) -> Option<(RectF, String)> {
        let pt = self.cursor.filter(|_| self.snaps())?;
        let fresh;
        let boxes = match self.known_boxes(pt) {
            _ if !self.wants_boxes(pt) => None,
            None => {
                fresh = self.find_boxes(pt);
                Some(&fresh)
            }
            known => known,
        };
        let mut candidates = self.candidates(pt, boxes);
        let count = candidates.len();
        let level = self.snap_level.min(count - 1);
        let (rect, mut label) = candidates.swap_remove(level);
        if count > 1 {
            label.push_str(&format!(" · {}/{count}", level + 1));
        }
        Some((rect, label))
    }

    /// Goes from the window to the panels in it and to the whole screen, with the wheel.
    pub fn step_snap_level(&mut self, delta: i32) {
        let Some(pt) = self.cursor.filter(|_| self.snaps()) else {
            return;
        };
        self.look_for_boxes(pt);
        let count = self.candidates(pt, self.boxes.as_ref()).len();
        self.snap_level =
            (self.snap_level.min(count - 1) as i32 + delta).rem_euclid(count as i32) as usize;
    }

    fn look_for_boxes(&mut self, pt: Pt) {
        if self.known_boxes(pt).is_none() {
            self.boxes = Some(self.find_boxes(pt));
        }
    }

    /// The pointer went from one place to another.
    pub(super) fn snap_to(&mut self, from: Option<Pt>, to: Pt) {
        if !self.snaps() {
            return;
        }
        if self.snap_level > 0 && from.and_then(|from| self.window_at(from)) != self.window_at(to) {
            self.snap_level = 0;
        }
        if self.wants_boxes(to) {
            self.look_for_boxes(to);
        }
    }

    /// What a press at `pt` takes when it turns out to be a click. With a region there already it is
    /// only a window, and not one as large as the screen.
    pub(super) fn click_takes(&self, pt: Pt) -> Option<RectF> {
        if self.crop.is_none() {
            return self.hovered_snap().map(|(rect, _)| rect);
        }
        let picture = self.monitor.picture_rect();
        let window = self.window_at(pt).filter(|_| self.window_snap_enabled)?;
        self.visible(window)
            .filter(|rect| rect.w + 4.0 <= picture.w || rect.h + 4.0 <= picture.h)
    }

    /// Top-most window under the cursor when in `Idle` mode and `window_snap_enabled`.
    pub fn hovered_window(&self) -> Option<&WindowCandidate> {
        let pt = self.cursor.filter(|_| self.snaps())?;
        self.window_at(pt).map(|window| &self.windows[window])
    }

    pub fn toggle_window_snap(&mut self) {
        self.window_snap_enabled = !self.window_snap_enabled;
    }

    /// Active 4-way pixel ruler measurement under cursor when `ruler_active || alt_held` in `Idle`.
    pub fn active_pixel_ruler(&self) -> Option<PixelRuler> {
        if self.phase != SelectionPhase::Idle || !(self.ruler_active || self.alt_held) {
            return None;
        }
        let (px, py, _) = self.cursor_pixel()?;
        Some(measure_pixel_ruler(&self.frame, px, py, 18))
    }

    pub fn toggle_ruler(&mut self) {
        self.ruler_active = !self.ruler_active;
    }
}
