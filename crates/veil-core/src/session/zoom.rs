//! An opened picture, looked at from nearer by.

use super::SelectionSession;
use super::view::{ViewState, on_whole_pixels};
use crate::geometry::{MonitorGeometry, Pt, RectF};

/// How far the edge of a picture that is larger than the screen can be pulled into it, in points: what
/// is at its edge can be seen beside the panels.
const EDGE: f64 = 100.0;
/// How many pixels of the monitor the side of a pixel of the picture can be.
const LARGEST_PIXEL: f64 = 32.0;

/// How many times as large as when it was opened, and moved by how many points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Zoom {
    by: f64,
    x: f64,
    y: f64,
}

impl Default for Zoom {
    fn default() -> Self {
        Self {
            by: 1.0,
            x: 0.0,
            y: 0.0,
        }
    }
}

impl Zoom {
    /// Where `rect` is once it is zoomed, on a monitor of this scale.
    pub(super) fn rect(&self, rect: RectF, scale: f64) -> RectF {
        if *self == Self::default() {
            return rect;
        }
        let at = |at: f32, by: f64| (f64::from(at) * self.by + by) as f32;
        let size = |size: f32| (f64::from(size) * self.by) as f32;
        on_whole_pixels(
            RectF::new(
                at(rect.x, self.x),
                at(rect.y, self.y),
                size(rect.w),
                size(rect.h),
            ),
            scale,
        )
    }

    pub(super) fn moved(self, dx: f32, dy: f32) -> Self {
        Self {
            x: self.x + f64::from(dx),
            y: self.y + f64::from(dy),
            ..self
        }
    }

    /// Where `rect` is when nothing is zoomed.
    pub(super) fn back(&self, rect: RectF) -> RectF {
        let at = |at: f32, by: f64| ((f64::from(at) - by) / self.by) as f32;
        let size = |size: f32| (f64::from(size) / self.by) as f32;
        RectF::new(
            at(rect.x, self.x),
            at(rect.y, self.y),
            size(rect.w),
            size(rect.h),
        )
    }
}

/// How many pixels a point of the tools is. On a frozen monitor that is its scale. An opened picture
/// gets lines as thick as if it filled the screen, but never finer than the screen's own pixels.
pub(super) fn pixels_per_tool_point(monitor: &MonitorGeometry) -> f32 {
    if monitor.picture.is_none() {
        let (sx, sy) = monitor.scale_xy();
        return (sx + sy) * 0.5;
    }
    let (vw, vh) = monitor.logical_size();
    let across = monitor.physical_width as f32 / vw.max(1.0);
    let down = monitor.physical_height as f32 / vh.max(1.0);
    across.min(down).max(monitor.scale as f32)
}

impl SelectionSession {
    /// How many points of the monitor a point of the tools is: with it a line of the width in the
    /// options is as thick on the screen as it will be in the file.
    pub fn tool_scale(&self) -> f32 {
        self.to_view.size(self.unit)
    }

    /// How many pixels of the picture a point of the tools is, whatever the zoom.
    pub fn unit(&self) -> f32 {
        self.unit
    }

    /// Whether there is an opened picture that can be looked at from nearer by.
    pub fn can_zoom(&self) -> bool {
        self.home.is_some()
    }

    /// Whether the picture is larger than the screen now.
    pub fn can_pan(&self) -> bool {
        let (vw, vh) = self.view_size();
        self.zoomed()
            .is_some_and(|rect| rect.w > vw + 0.5 || rect.h > vh + 0.5)
    }

    /// How large the picture is shown, in percent of its actual size.
    pub fn zoom_percent(&self) -> u32 {
        (f64::from(self.to_view.size(1.0)) * self.monitor.scale * 100.0).round() as u32
    }

    /// Makes the picture `factor` times as large and keeps what is under `at` there.
    pub fn zoom_by(&mut self, factor: f32, at: Pt) -> bool {
        let by = self.view.zoom.by * f64::from(factor);
        self.zoom_to(by, at)
    }

    /// Shows all of the picture, as when it was opened.
    pub fn zoom_to_fit(&mut self) -> bool {
        self.press.is_none() && self.set_zoom(Zoom::default())
    }

    /// Shows a pixel of the picture on every pixel of the monitor, and what is under `at` there.
    pub fn zoom_to_actual_size(&mut self, at: Pt) -> bool {
        self.zoom_to(self.actual_size(), at)
    }

    /// Moves the picture by points, as far as there is more of it to be seen.
    pub fn pan(&mut self, dx: f32, dy: f32) -> bool {
        self.press.is_none() && self.set_zoom(self.view.zoom.moved(dx, dy))
    }

    /// The zoom at which a pixel of the picture is one of the monitor.
    fn actual_size(&self) -> f64 {
        self.view.zoom.by / (f64::from(self.to_view.size(1.0)) * self.monitor.scale.max(0.1))
    }

    fn zoom_to(&mut self, by: f64, at: Pt) -> bool {
        if self.press.is_some() || !by.is_finite() {
            return false;
        }
        let by = by.clamp(1.0, (self.actual_size() * LARGEST_PIXEL).max(1.0));
        let zoom = self.view.zoom;
        let stay = |at: f32, from: f64| f64::from(at) - (f64::from(at) - from) * by / zoom.by;
        self.set_zoom(Zoom {
            by,
            x: stay(at.x, zoom.x),
            y: stay(at.y, zoom.y),
        })
    }

    /// What is zoomed, as it is when it is not: the picture, or the region of it that is turned.
    fn unzoomed(&self) -> Option<RectF> {
        let home = self.home?;
        Some(self.view.turned.map_or(home, |turned| turned.at))
    }

    fn zoomed(&self) -> Option<RectF> {
        self.unzoomed()
            .map(|rect| self.view.zoom.rect(rect, self.monitor.scale))
    }

    pub(super) fn set_zoom(&mut self, zoom: Zoom) -> bool {
        let Some(whole) = self.unzoomed() else {
            return false;
        };
        let (vw, vh) = self.view_size();
        let by = zoom.by;
        let axis = |moved: f64, from: f32, size: f32, room: f32| {
            let (from, size, room) = (f64::from(from), f64::from(size), f64::from(room));
            let start = if size * by <= room {
                // All of it can be seen, around the same middle.
                (from + size * (1.0 - by) * 0.5)
                    .min(room - size * by)
                    .max(0.0)
            } else {
                let edge = EDGE.min(room / 4.0);
                (from * by + moved).clamp(room - size * by - edge, edge)
            };
            start - from * by
        };
        let zoom = Zoom {
            by,
            x: axis(zoom.x, whole.x, whole.w, vw),
            y: axis(zoom.y, whole.y, whole.h, vh),
        };
        if zoom == self.view.zoom {
            return false;
        }
        self.show(ViewState {
            zoom,
            ..self.view.clone()
        });
        if self.cursor.is_some() {
            self.on_pointer_move(self.pointer);
        }
        true
    }
}
