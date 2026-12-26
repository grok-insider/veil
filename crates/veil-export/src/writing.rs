//! Texts and numbered badges.

use std::sync::Arc;

use veil_core::{Annotation, Pt, RectF, Rgba8, TextBg};

use crate::area::{Area, Canvas, Stamp};
use crate::kept::{Found, Kept, Key};
use crate::shapes::{Shape, disc, plate};
use crate::text::{Setting, Writer};

/// A text or a badge, and where it goes.
pub(crate) struct Writing {
    stamp: Arc<Stamp>,
    x: i32,
    y: i32,
    alpha: u32,
}

impl Writing {
    /// `annotation` with `unit` pixels to a point. What of it is not in `visible` may be missing.
    pub fn new(
        annotation: &Annotation,
        unit: f32,
        opacity: f32,
        visible: Area,
        kept: &mut Kept,
        writer: &mut Writer,
    ) -> Option<Self> {
        let mut annotation = annotation.clone();
        // It is the same wherever it is, but for the part of a pixel that the middle of a badge is
        // away from the corner of one. A text always starts at a corner.
        let corner = match &mut annotation {
            Annotation::Text { pos, extent, .. } => {
                *extent = None;
                let corner = Pt::new((pos.x + 0.5).floor(), (pos.y + 0.5).floor());
                *pos = Pt::default();
                corner
            }
            Annotation::Step { pos, .. } => {
                let corner = Pt::new(pos.x.floor(), pos.y.floor());
                *pos = Pt::new(pos.x - corner.x, pos.y - corner.y);
                corner
            }
            _ => return None,
        };
        let corner = Area::around(RectF::from_points(corner, corner));
        let (x, y) = (corner.x0, corner.y0);
        let visible = visible.moved(-x, -y);
        let key = |part| Key::Writing {
            annotation: annotation.clone(),
            unit,
            part,
        };
        let known = [None, Some(visible)]
            .into_iter()
            .find_map(|part| kept.get(&key(part)));
        let stamp = match known {
            Some(Found::Stamp(stamp)) => stamp,
            _ => {
                let (stamp, whole) = draw(&annotation, unit, visible, writer)?;
                let stamp = Arc::new(stamp);
                let part = (!whole).then_some(visible);
                kept.put(key(part), Found::Stamp(Arc::clone(&stamp)));
                stamp
            }
        };
        let alpha = (opacity * 255.0).round() as u32;
        Some(Self { stamp, x, y, alpha })
    }

    pub fn area(&self) -> Area {
        self.stamp.area.moved(self.x, self.y)
    }

    pub fn paint(&self, canvas: &mut Canvas<'_>, clip: Area) {
        canvas.put(clip, self.area(), &self.stamp.pixels, self.alpha);
    }
}

/// Draw the part of a text or badge that is in `visible`, and tell whether that is all of it.
fn draw(
    annotation: &Annotation,
    unit: f32,
    visible: Area,
    writer: &mut Writer,
) -> Option<(Stamp, bool)> {
    match annotation {
        Annotation::Text {
            text,
            color,
            size,
            bg,
            mono,
            wrap,
            ..
        } => {
            let setting = Setting::text(*size, *mono, *wrap, unit)?;
            let (back, ink) = match bg {
                TextBg::None => (None, *color),
                TextBg::DarkPill => (Some(Rgba8::new(14, 14, 16, 210)), *color),
                TextBg::TintedPill => (Some(*color), contrasting(*color)),
            };
            let written = writer.write(text, setting, ink, visible);
            let (across, down) = ((8.0 * unit).round(), (5.0 * unit).round());
            let rect = RectF::new(
                -across,
                -down,
                written.width.ceil() + across * 2.0,
                written.height.ceil() + down * 2.0,
            );
            let back = back.map(|color| plate(rect, 4.0 * unit, color));
            // Letters reach out of their line, though not by as much as another one.
            let whole = visible.holds(Area::around(rect).grown((setting.line * unit) as i32));
            let area = back.as_ref().map_or(Area::default(), Shape::area);
            let stamp = Stamp::draw(area.joined(written.area()).and(visible), |canvas| {
                if let Some(back) = back {
                    back.paint(canvas, canvas.area, None);
                }
                written.paint(canvas, 0, 0, ink);
            });
            Some((stamp, whole))
        }
        Annotation::Step {
            pos,
            number,
            color,
            radius,
        } => {
            let setting = Setting::number(*radius, unit)?;
            let ink = contrasting(*color);
            let disc = disc(*pos, *radius, *color);
            let written = writer.write(&number.to_string(), setting, ink, disc.area());
            let x = (pos.x - written.width / 2.0).round() as i32;
            let y = (pos.y - written.height / 2.0).round() as i32;
            let stamp = Stamp::draw(disc.area(), |canvas| {
                disc.paint(canvas, canvas.area, None);
                written.paint(canvas, x, y, ink);
            });
            Some((stamp, true))
        }
        _ => None,
    }
}

/// Dark or light, whichever can be read on `color`.
fn contrasting(color: Rgba8) -> Rgba8 {
    let luma = 0.299 * f32::from(color.r) + 0.587 * f32::from(color.g) + 0.114 * f32::from(color.b);
    if luma > 160.0 {
        Rgba8::rgb(14, 14, 16)
    } else {
        Rgba8::rgb(245, 245, 247)
    }
}
