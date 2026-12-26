//! Draws documents: all of one for a file, or a part of it for the screen, with the same pixels.

use std::collections::BTreeMap;
use std::sync::Arc;

use veil_core::{CaptureFrame, CleanFrameStyle, Document, MultiLayout, PhysicalRect};

use crate::ExportError;
use crate::area::{Area, Canvas};
use crate::clean_frame::clean_frame;
use crate::kept::{Capture, Found, Kept, Key};
use crate::resize::resize_frame_high_quality;
use crate::sheet::Sheet;
use crate::steps::{Step, key, key_of, steps};
use crate::tiles::Tiles;

/// Draws documents, and keeps what takes long, such as a blur, for as long as nothing below it
/// changes. It also holds on to the captures of these documents, so it should go when they do.
///
/// The output is put together from one or more pictures, see [`Renderer::pictures`]. Places in
/// them are those of the layers: pixels of the capture.
#[derive(Default)]
pub struct Renderer {
    kept: Kept,
    /// The pieces that were asked for last.
    pieces: Vec<(Key, CaptureFrame)>,
}

impl Renderer {
    pub fn new() -> Self {
        Self::default()
    }

    /// The pictures the output is put together from, before it is resized and framed: one for each
    /// region, or a single one around all of them when they keep their places.
    pub fn pictures(doc: &Document) -> Vec<PhysicalRect> {
        let sheets = Sheet::all(doc);
        sheets.iter().map(|sheet| sheet.area.into()).collect()
    }

    /// The parts of a picture that the layers may have changed, no two of which overlap. All the
    /// rest looks like the capture.
    pub fn changed(&mut self, doc: &Document, picture: usize) -> Vec<PhysicalRect> {
        let sheets = Sheet::all(doc);
        let Some(sheet) = sheets.get(picture) else {
            return Vec::new();
        };
        let mut tiles = Tiles::new(sheet.area);
        self.kept.begin();
        for step in steps(doc, &sheets, sheet, &mut self.kept) {
            step.mark(&mut tiles);
        }
        self.kept.end(doc.source.rgba.len());
        let changed = tiles.rectangles().into_iter();
        changed.map(PhysicalRect::from).collect()
    }

    /// The pixels that the part of a picture in `area` has in the output. `None` when there is no
    /// such part.
    pub fn area(
        &mut self,
        doc: &Document,
        picture: usize,
        area: PhysicalRect,
    ) -> Option<CaptureFrame> {
        let sheets = Sheet::all(doc);
        let sheet = sheets.get(picture)?;
        let area = Area::from(area).and(sheet.area);
        self.kept.begin();
        let steps = steps(doc, &sheets, sheet, &mut self.kept);
        let frame = (!area.is_empty()).then(|| self.draw(doc, &steps, sheet, area));
        self.kept.end(doc.source.rgba.len());
        frame
    }

    /// For each picture, all the parts that the layers may have changed, with the pixels they have
    /// in the output.
    ///
    /// There is no more than one in each square of a grid, whose sides are `side` pixels. So they
    /// are never many, and most of them stay the same when a layer changes elsewhere: those that
    /// were there the last time come with the same memory again. And they go on for a pixel into
    /// the next one, because on a screen that enlarges or shrinks them lines would show between
    /// them otherwise.
    pub fn pieces(&mut self, doc: &Document, side: u32) -> Vec<Vec<(PhysicalRect, CaptureFrame)>> {
        let (sheets, capture) = (Sheet::all(doc), Capture::of(doc));
        let side = side.clamp(1, 1 << 16) as i32;
        let known = std::mem::take(&mut self.pieces);
        self.kept.begin();
        let mut pictures = Vec::new();
        for sheet in &sheets {
            let steps = steps(doc, &sheets, sheet, &mut self.kept);
            let mut tiles = Tiles::new(sheet.area);
            for step in &steps {
                step.mark(&mut tiles);
            }
            let mut squares: BTreeMap<(i32, i32), Area> = BTreeMap::new();
            for part in tiles
                .rectangles()
                .into_iter()
                .flat_map(|area| area.cut(side))
            {
                let square = (part.y0.div_euclid(side), part.x0.div_euclid(side));
                let area = squares.entry(square).or_default();
                *area = area.joined(part);
            }
            let mut pieces = Vec::new();
            for area in squares.into_values() {
                let area = area.grown(1).and(sheet.area);
                let key = key_of(&steps, area, &capture);
                let frame = match known.iter().find(|(known, _)| *known == key) {
                    Some((_, frame)) => frame.clone(),
                    None => self.draw(doc, &steps, sheet, area),
                };
                self.pieces.push((key, frame.clone()));
                pieces.push((area.into(), frame));
            }
            pictures.push(pieces);
        }
        self.kept.end(doc.source.rgba.len());
        pictures
    }

    fn draw(
        &mut self,
        doc: &Document,
        steps: &[Step<'_>],
        sheet: &Sheet,
        area: Area,
    ) -> CaptureFrame {
        let capture = Capture::of(doc);
        // From the highest step down: what is needed of it is what those above it look at, and
        // the area itself.
        let mut needed = area;
        let mut plan = Vec::new();
        for (at, step) in steps.iter().enumerate().rev() {
            if !step.touches(needed) {
                continue;
            }
            let clip = needed;
            let known = if step.reads.is_empty() {
                None
            } else {
                let known = self.kept.get(&key(steps, at, &capture));
                if known.is_none() {
                    needed = step.reads.iter().copied().fold(needed, Area::joined);
                }
                known
            };
            plan.push((at, clip, known));
        }
        let mut frame = sheet.capture(&doc.source, needed);
        let mut canvas = Canvas::new(needed, frame.rgba.as_chunks_mut().0);
        for (at, clip, mut known) in plan.into_iter().rev() {
            let step = &steps[at];
            if known.is_none() && !step.reads.is_empty() {
                known = step.look(&mut canvas, sheet);
                if let Some(found) = &known {
                    self.kept.put(key(steps, at, &capture), Found::clone(found));
                }
            }
            step.paint(&mut canvas, clip, known.as_ref(), &mut self.kept);
        }
        if needed != area {
            let part = area.moved(-needed.x0, -needed.y0);
            frame = frame.crop(part.into()).unwrap_or(frame);
        }
        frame
    }

    /// All of `doc` as it goes into a file.
    pub fn render(&mut self, doc: &Document) -> Result<CaptureFrame, ExportError> {
        let sheets = Sheet::all(doc);
        let [first, ..] = &sheets[..] else {
            return Err(ExportError::EmptyCrop);
        };
        self.kept.begin();
        let mut out = if sheets.len() == 1 {
            self.whole(doc, &sheets, first)
        } else {
            self.stacked(doc, &sheets)
        };
        self.kept.end(doc.source.rgba.len());
        let (width, height) = doc.resize.resolve_dimensions(
            out.width,
            out.height,
            doc.export_scale,
            doc.source_scale,
        );
        let (own, size) = ((out.width, out.height), (width, height));
        if size != own {
            out = resize_frame_high_quality(&out, width, height);
        }
        if doc.clean_frame {
            let unit = CleanFrameStyle::unit(doc.px_per_pt, own, size);
            out = clean_frame(&out, &doc.clean_frame_style, unit);
        }
        Ok(out)
    }

    fn whole(&mut self, doc: &Document, sheets: &[Sheet], sheet: &Sheet) -> CaptureFrame {
        let steps = steps(doc, sheets, sheet, &mut self.kept);
        self.draw(doc, &steps, sheet, sheet.area)
    }

    /// The pictures in a row or a column, each in the middle of it.
    fn stacked(&mut self, doc: &Document, sheets: &[Sheet]) -> CaptureFrame {
        let across = doc.multi_layout == MultiLayout::StackHorizontal;
        let (width, height) = doc.multi_layout.size_of(&doc.all_crops(), doc.gap());
        let mut out = CaptureFrame::blank(width, height);
        let (gap, width, height) = (doc.gap() as i32, width as i32, height as i32);
        let whole = Area::new(0, 0, width, height);
        let mut canvas = Canvas::new(whole, out.rgba.as_chunks_mut().0);
        let mut place = 0;
        for sheet in sheets {
            let picture = self.whole(doc, sheets, sheet);
            let (w, h) = (picture.width as i32, picture.height as i32);
            let (x, y) = if across {
                (place, (height - h) / 2)
            } else {
                ((width - w) / 2, place)
            };
            let rows = picture.rgba.as_chunks::<4>().0.chunks(w as usize);
            for (y, row) in (y..).zip(rows) {
                canvas.row_mut(y, x, x + w).copy_from_slice(row);
            }
            place += gap + if across { w } else { h };
        }
        out
    }
}

/// All of `doc` as it goes into a file.
pub fn render_document(doc: &Document) -> Result<CaptureFrame, ExportError> {
    Renderer::new().render(doc)
}

/// Like [`render_document`], without a copy when the output is the capture as it is.
pub fn render_document_arc(doc: &Document) -> Result<Arc<CaptureFrame>, ExportError> {
    let whole = PhysicalRect::new(0, 0, doc.source.width, doc.source.height);
    let sides = (whole.width, whole.height);
    let untouched = doc.all_crops() == [whole]
        && doc.layers.is_empty()
        && doc.transform.is_identity()
        && !doc.clean_frame
        && doc.resize.resolve_dimensions(
            whole.width,
            whole.height,
            doc.export_scale,
            doc.source_scale,
        ) == sides;
    if untouched && !whole.is_empty() {
        return Ok(Arc::clone(&doc.source));
    }
    render_document(doc).map(Arc::new)
}

#[cfg(test)]
mod tests {
    use super::*;
    use veil_core::Annotation;

    #[test]
    fn pasted_pictures_that_do_not_fit_in_together_are_drawn_all_the_same() {
        let all = PhysicalRect::new(0, 0, 2400, 1600);
        let source = CaptureFrame::blank(all.width, all.height);
        let mut doc = Document::new(Arc::new(source), all);
        for shade in 1..=6 {
            let rgba: Vec<_> = (0..30 * 20 * 4).map(|at| (at / 4 * shade) as u8).collect();
            doc.push(Annotation::Image {
                rect: all.into(),
                frame: Arc::new(CaptureFrame::new(30, 20, rgba).unwrap()),
                opacity: 0.5,
            });
        }
        let mut renderer = Renderer::new();
        let sheets = Sheet::all(&doc);
        renderer.kept.begin();
        let whole = renderer.whole(&doc, &sheets, &sheets[0]);
        assert!(renderer.kept.has_room(0));
        for (area, piece) in renderer.pieces(&doc, 900).remove(0) {
            assert!(whole.crop(area) == Some(piece), "{area:?}");
        }
    }
}
