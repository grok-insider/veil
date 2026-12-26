//! What is finished on the capture, with the pixels it will have in the file.
//!
//! The exporter draws it on a thread of its own, and only where the layers change something. What is
//! not in its last answer is drawn on top by the GPU, see `paint`: what is still being drawn or
//! moved, and for a moment what was just let go.

use std::collections::BTreeSet;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use rune::{El, Pixels, el};
use veil_core::geometry::{Pt, RectF};
use veil_core::{
    Annotation, CaptureFrame, Changing, CleanFrameStyle, Document, Finished, Layer, MultiLayout,
    PhysicalRect, RedactKind, Rgba8, SelectionPhase, SelectionSession,
};
use veil_export::{Renderer, frame_around, measure_text};

use super::Signal;
use super::paint::{Cover, Strokes, without};
use crate::picture::pixels_of;
use crate::theme;

/// The sides of the squares that the pieces of a picture are in, in pixels of the screen. With the
/// lines they have in common, nine of them go on a page of Rune's atlas.
const SIDE: u32 = 320;

/// How long to wait for what the GPU has no way to show, such as a blur. Most of the time it is
/// there by then, and nobody sees the box that is there instead.
const PATIENCE: Duration = Duration::from_millis(8);

/// What the screen shows of the finished layers.
#[derive(Default)]
pub(super) struct Preview {
    /// Made for the first thing there is to draw.
    studio: Option<Arc<Studio>>,
    /// What was asked for last.
    asked: Option<Asked>,
    /// How many times something was asked for.
    count: u64,
    /// The first answer that shows the picture the way it is turned now.
    since: u64,
    drawn: Option<Arc<Drawn>>,
    /// The layers that have been in an answer.
    seen: BTreeSet<u64>,
    /// The texts whose size was asked for and is not known yet.
    measured: Vec<Label>,
    /// The pasted pictures, to be moved without the exporter.
    images: Vec<(Arc<CaptureFrame>, Pixels)>,
    pub strokes: Strokes,
}

struct Asked {
    state: Finished,
    doc: Document,
    card: Option<Card>,
    shrink: u32,
}

/// Where the exporter works. Of what is wanted while it does, only the last counts.
#[derive(Default)]
struct Studio {
    desk: Mutex<Desk>,
    done: Condvar,
}

#[derive(Default)]
struct Desk {
    wish: Option<Wish>,
    busy: bool,
    /// Somebody waits for the answer, and need not be told.
    awaited: bool,
    /// The capture is over.
    closed: bool,
    drawn: Option<Arc<Drawn>>,
    sizes: Vec<(Label, (f32, f32))>,
    /// Between two times that something is wanted.
    renderer: Renderer,
}

struct Wish {
    number: u64,
    doc: Document,
    card: Option<Card>,
    /// How many pixels of the picture one of the screen stands for, across and down.
    shrink: u32,
    labels: Vec<Label>,
    tell: Option<Signal>,
}

/// An answer of the exporter.
struct Drawn {
    number: u64,
    shrink: u32,
    /// Where it shows the layers: outside of these nothing was drawn.
    regions: Vec<PhysicalRect>,
    /// The layers that it shows, or that are hidden.
    layers: Vec<u64>,
    lights: bool,
    pictures: Vec<Picture>,
    images: Vec<(Arc<CaptureFrame>, Pixels)>,
    card: Option<(Card, Vec<Strip>)>,
}

/// One of the pictures that the output is put together from, where the layers change it.
struct Picture {
    /// What it shows, in pixels of the capture.
    place: PhysicalRect,
    pieces: Vec<Piece>,
}

struct Piece {
    area: PhysicalRect,
    /// As it came from the exporter. The same memory is the same piece.
    frame: CaptureFrame,
    pixels: Pixels,
}

/// A text whose size is to be found out.
#[derive(Clone, Debug, PartialEq)]
struct Label {
    id: u64,
    text: String,
    /// In points of the tools.
    size: f32,
    mono: bool,
    /// The same for how wide its lines may get.
    wrap: Option<f32>,
    unit: f32,
}

/// The frame around the picture, as far as it is on the screen.
#[derive(Clone, Debug, PartialEq)]
struct Card {
    /// What the picture is made of, in pixels from its corner.
    regions: Vec<PhysicalRect>,
    /// The size of the picture, in pixels.
    size: (u32, u32),
    style: CleanFrameStyle,
    unit: f32,
    /// The screen, in pixels from the corner of the picture.
    visible: RectF,
    /// How much darker the screen is outside of the picture.
    veil: f32,
}

/// A part of the frame, in pixels from the corner of the picture.
#[derive(Clone)]
struct Strip {
    place: RectF,
    pixels: Pixels,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Drop for Preview {
    fn drop(&mut self) {
        if let Some(studio) = &self.studio {
            let mut desk = lock(&studio.desk);
            desk.closed = true;
            desk.wish = None;
        }
    }
}

impl Preview {
    /// Sees to it that what is finished in `session` gets drawn, and takes what there is of it.
    /// Around the picture the screen is darker by `veil`. `tell` hears of whatever is ready later;
    /// without it everything is drawn right away.
    pub fn follow(&mut self, session: &SelectionSession, veil: f32, tell: Option<&Signal>) {
        let state = session.finished_state();
        let card = Card::of(session, veil);
        let shrink = shrink(session);
        let as_large = |asked: &Asked| asked.card == card && asked.shrink == shrink;
        let same = |asked: &Asked| asked.state == state && as_large(asked);
        if self.asked.as_ref().is_some_and(same) {
            self.take();
            return;
        }
        let doc = session.finished();
        let labels = match tell {
            Some(_) => self.unmeasured(session, &doc),
            None => Vec::new(),
        };
        let same = |asked: &Asked| asked.doc == doc && as_large(asked);
        if labels.is_empty() && self.asked.as_ref().is_some_and(same) {
            // Only what is changing is another one, or something that is not to be seen. It may also
            // have been turned and turned back since, and then the answer still holds.
            self.asked = Some(Asked {
                state,
                doc,
                card,
                shrink,
            });
            self.take();
            return;
        }
        let turned = |asked: &Asked| !asked.state.is_turned_like(&state);
        if self.asked.as_ref().is_some_and(turned) {
            self.forget();
        }
        let empty = doc.layers.is_empty() && card.is_none();
        if empty {
            self.forget();
        } else {
            self.count += 1;
            let wish = Wish {
                number: self.count,
                doc: doc.clone(),
                card: card.clone(),
                shrink,
                labels: labels.clone(),
                tell: tell.cloned(),
            };
            self.measured.extend(labels);
            let studio = self.studio.get_or_insert_default();
            studio.ask(wish);
            if tell.is_none() {
                studio.work();
            } else {
                let still = !matches!(
                    session.phase,
                    SelectionPhase::DraggingNew | SelectionPhase::Adjusting { .. }
                );
                let studio = Arc::clone(studio);
                self.take();
                if still && self.lacks_something(session) {
                    studio.wait_for(self.count);
                }
            }
        }
        self.asked = Some(Asked {
            state,
            doc,
            card,
            shrink,
        });
        self.take();
    }

    /// Nothing that was asked for until now is of any use.
    fn forget(&mut self) {
        self.since = self.count + 1;
        self.drawn = None;
    }

    /// Takes the last answer, if it is still good for anything.
    pub fn take(&mut self) {
        let Some(studio) = &self.studio else {
            return;
        };
        let drawn = lock(&studio.desk).drawn.clone();
        let Some(drawn) = drawn.filter(|drawn| drawn.number >= self.since) else {
            return;
        };
        for (frame, pixels) in &drawn.images {
            if self.image(frame).is_none() {
                self.images.push((Arc::clone(frame), pixels.clone()));
            }
        }
        self.seen.extend(&drawn.layers);
        self.drawn = Some(drawn);
    }

    /// The texts whose size nobody knows and nobody has asked for.
    fn unmeasured(&self, session: &SelectionSession, doc: &Document) -> Vec<Label> {
        let unknown =
            |layer: &&Layer| matches!(layer.annotation, Annotation::Text { extent: None, .. });
        let labels = session.layers.iter().filter(unknown).filter_map(|shown| {
            let layer = doc.layers.iter().find(|layer| layer.id == shown.id)?;
            Label::of(layer, doc.px_per_pt)
        });
        labels
            .filter(|label| !self.measured.contains(label))
            .collect()
    }

    /// Tells the session how large its texts are, as far as that was found out.
    pub fn measure(&mut self, session: &mut SelectionSession) {
        let Some(studio) = &self.studio else {
            return;
        };
        let sizes = std::mem::take(&mut lock(&studio.desk).sizes);
        let known = |label: &Label| sizes.iter().any(|(known, _)| known == label);
        self.measured.retain(|label| !known(label));
        let scale = session.tool_scale();
        for (label, (width, height)) in sizes {
            let shown = session
                .layer(label.id)
                .and_then(|layer| Label::of(layer, scale));
            // It may have been typed anew since.
            let near = |shown: f32, measured: f32| (shown - measured).abs() < measured * 1e-3;
            let same = shown.is_some_and(|shown| {
                (&shown.text, shown.mono) == (&label.text, label.mono)
                    && near(shown.size, label.size)
                    && match (shown.wrap, label.wrap) {
                        (Some(shown), Some(measured)) => near(shown, measured),
                        (shown, measured) => shown == measured,
                    }
            });
            if same {
                session.set_text_extent(label.id, width * scale, height * scale);
            }
        }
    }

    /// Whether the exporter has drawn the layer already, or has left it out because it is hidden.
    pub fn shows(&self, layer: &Layer) -> bool {
        self.drawn
            .as_ref()
            .is_some_and(|drawn| drawn.layers.contains(&layer.id))
    }

    /// Whether what a layer hides can be seen for now, although the exporter has not drawn it: the
    /// eraser has touched it, or it is a new one that takes something away, which is not worth a box
    /// for the moment until it is gone.
    pub fn leaves_open(&self, layer: &Layer, changing: &Changing) -> bool {
        let new = matches!(layer.annotation, Annotation::SmartErase { .. })
            && changing.held != Some(layer.id)
            && !self.seen.contains(&layer.id);
        new || changing.erased.contains(&layer.id)
    }

    /// Whether there are spotlights in what the exporter has drawn.
    pub fn shows_lights(&self) -> bool {
        self.drawn.as_ref().is_some_and(|drawn| drawn.lights)
    }

    /// Tells one answer from another.
    pub fn number(&self) -> u64 {
        self.drawn.as_ref().map_or(0, |drawn| drawn.number)
    }

    /// What `region` has gained since the exporter has drawn it: of what it shows, nothing is there.
    pub fn gained(&self, session: &SelectionSession, region: RectF) -> Vec<RectF> {
        let Some(drawn) = self.drawn.as_ref() else {
            return Vec::new();
        };
        let now = &session.view().regions;
        if now.iter().all(|region| drawn.regions.contains(region)) {
            return Vec::new();
        }
        let before = drawn.regions.iter();
        let before = before.map(|region| session.monitor.physical_to_logical(*region));
        without(region, &before.collect::<Vec<_>>())
    }

    /// A pasted picture ready to be drawn.
    pub fn image(&self, frame: &Arc<CaptureFrame>) -> Option<&Pixels> {
        let known = |(known, _): &&(Arc<CaptureFrame>, Pixels)| Arc::ptr_eq(known, frame);
        self.images.iter().find(known).map(|(_, pixels)| pixels)
    }

    /// Whether there is a finished layer that only the exporter can draw, and it has not yet.
    fn lacks_something(&self, session: &SelectionSession) -> bool {
        let changing = session.finished_state().changing;
        let regions = session.all_crops().into_iter();
        let gained: Vec<_> = regions
            .flat_map(|region| self.gained(session, region))
            .collect();
        let mut layers = session.layers.iter().filter(|layer| layer.visible);
        layers.any(|layer| {
            let only_there = match &layer.annotation {
                Annotation::Redact { kind, .. } => !matches!(kind, RedactKind::Solid { .. }),
                Annotation::SmartErase { .. } => true,
                Annotation::Image { frame, .. } => self.image(frame).is_none(),
                _ => false,
            };
            let is_there = |cover: Cover| !gained.iter().any(|part| cover.reaches(*part));
            let shows = self.shows(layer) && Cover::of(&layer.annotation).is_none_or(is_there);
            only_there && !changing.has(layer) && !shows
        })
    }

    /// Where something has to be hidden that the exporter has not hidden yet, in points of the
    /// monitor, and the colour that is there until then.
    fn covers(&self, session: &SelectionSession) -> Vec<(RectF, Rgba8)> {
        let changing = session.finished_state().changing;
        let mut covers = Vec::new();
        for region in session.all_crops() {
            let gained = self.gained(session, region);
            for layer in session.layers.iter().filter(|layer| layer.visible) {
                let Some(cover) = Cover::of(&layer.annotation) else {
                    continue;
                };
                let parts = match self.shows(layer) {
                    true => gained.clone(),
                    false if self.leaves_open(layer, &changing) => continue,
                    false => vec![region],
                };
                let parts = parts.into_iter().flat_map(|part| cover.parts(part));
                covers.extend(parts.map(|part| (part, cover.color)));
            }
        }
        covers
    }

    /// Puts what is seen of the layers into `pixels`, a square with sides of `across` that belongs
    /// to a larger picture: to the capture, or to the region when it is turned. There its first
    /// pixel is at `corner`.
    pub fn draw_on(
        &self,
        session: &SelectionSession,
        corner: (i32, i32),
        across: i32,
        pixels: &mut [u8],
    ) {
        if session.layers.is_empty() {
            return;
        }
        let turned = session.crop.filter(|_| !session.transform.is_identity());
        let (width, height) = session.picture_dims();
        let regions = match turned {
            Some(_) => vec![PhysicalRect::new(0, 0, width, height)],
            None => session.view().regions.clone(),
        };
        let shown = |x: i32, y: i32| {
            let along = |at: i32, from: u32, length: u32| {
                at >= from as i32 && at < from.saturating_add(length) as i32
            };
            let mut regions = regions.iter();
            regions
                .any(|region| along(x, region.x, region.width) && along(y, region.y, region.height))
        };
        let pixels = pixels.as_chunks_mut::<4>().0;
        let mut put = |area: PhysicalRect, from: (u32, u32), color: &dyn Fn(u32, u32) -> Rgba8| {
            let (left, top) = (area.x as i32 - from.0 as i32, area.y as i32 - from.1 as i32);
            let span = |at: i32, length: u32, corner: i32| {
                at.max(corner)..(at + length as i32).min(corner + across)
            };
            for y in span(top, area.height, corner.1) {
                for x in span(left, area.width, corner.0).filter(|x| shown(*x, y)) {
                    let at = (y - corner.1) * across + x - corner.0;
                    let Rgba8 { r, g, b, a } = color((x - left) as u32, (y - top) as u32);
                    pixels[at as usize] = [r, g, b, a];
                }
            }
        };
        for picture in self.drawn.iter().flat_map(|drawn| &drawn.pictures) {
            let from = turned.map_or((0, 0), |_| (picture.place.x, picture.place.y));
            for Piece { area, frame, .. } in &picture.pieces {
                put(*area, from, &|x, y| frame.sample(x, y));
            }
        }
        for (rect, color) in self.covers(session) {
            let area = turned.map_or_else(
                || session.monitor.logical_to_physical(rect),
                |shown| {
                    let along = |at: f32, from: f32, length: f32, pixels: u32| {
                        ((at - from) / length.max(1.0) * pixels as f32).round() as u32
                    };
                    let (x, y) = (
                        along(rect.x, shown.x, shown.w, width),
                        along(rect.y, shown.y, shown.h, height),
                    );
                    let (right, bottom) = (
                        along(rect.right(), shown.x, shown.w, width),
                        along(rect.bottom(), shown.y, shown.h, height),
                    );
                    PhysicalRect::new(x, y, right - x, bottom - y)
                },
            );
            put(area, (0, 0), &|_, _| color);
        }
    }

    /// The colour of a place on the monitor, with what the exporter has drawn there.
    pub fn color_at(&self, session: &SelectionSession, at: Pt) -> Rgba8 {
        let Rgba8 { r, g, b, a } = session.color_at(at);
        let mut pixel = [r, g, b, a];
        self.draw_on(session, pixel_at(session, at), 1, &mut pixel);
        let [r, g, b, a] = pixel;
        Rgba8 { r, g, b, a }
    }

    /// Everything that the exporter has drawn, with a name and where it is on the monitor.
    fn placed(&self, session: &SelectionSession) -> Vec<(String, RectF, &Piece)> {
        let turned = session.crop.filter(|_| !session.transform.is_identity());
        let place = |picture: &Picture, area: PhysicalRect| match turned {
            Some(shown) => picture.on(shown, area),
            None => session.monitor.physical_to_logical(area),
        };
        let mut placed = Vec::new();
        let Some(drawn) = &self.drawn else {
            return placed;
        };
        for (number, picture) in drawn.pictures.iter().enumerate() {
            for (at, piece) in picture.pieces.iter().enumerate() {
                let key = format!("piece-{number}-{at}");
                placed.push((key, place(picture, piece.area), piece));
            }
        }
        placed
    }

    /// The finished layers in `region`, for an element that is as large and cuts off the rest.
    pub fn pieces(&self, session: &SelectionSession, region: RectF) -> Vec<El> {
        // A picture that is zoomed has no pixels in common with the screen, and most of it may be
        // outside.
        let on_pixels = session.monitor.picture.is_none();
        let (width, height) = session.view_size();
        let seen = region.intersection(RectF::new(0.0, 0.0, width, height));
        let placed = self.placed(session).into_iter();
        let pieces = placed.filter(|(_, at, _)| at.meets(seen));
        let pieces = pieces.map(|(key, at, piece)| {
            el().key(key)
                .pin(Some(at.x - region.x), Some(at.y - region.y), None, None)
                .size(at.w, at.h)
                .pixel_snap(on_pixels)
                .pixels(&piece.pixels)
        });
        pieces.collect()
    }

    /// The frame around the picture, which is shown in `shown`. `None` while there is none.
    pub fn frame(&self, session: &SelectionSession, veil: f32) -> Option<Vec<El>> {
        let wanted = Card::of(session, veil)?;
        let shown = session.union_crop()?;
        let (card, strips) = self.drawn.as_ref()?.card.as_ref()?;
        if card.regions != wanted.regions {
            return None;
        }
        let (sx, sy) = (shown.w / card.size.0 as f32, shown.h / card.size.1 as f32);
        let strips = strips.iter().enumerate().map(|(at, strip)| {
            let place = strip.place;
            el().key(format!("clean-frame-{at}"))
                .pin(
                    Some(shown.x + place.x * sx),
                    Some(shown.y + place.y * sy),
                    None,
                    None,
                )
                .size(place.w * sx, place.h * sy)
                .pixels(&strip.pixels)
        });
        Some(strips.collect())
    }
}

impl Studio {
    /// Has something drawn, on a thread of its own unless it has to be right away.
    fn ask(self: &Arc<Self>, wish: Wish) {
        let later = wish.tell.is_some();
        {
            let mut desk = lock(&self.desk);
            desk.wish = Some(wish);
            if !later || std::mem::replace(&mut desk.busy, true) {
                return;
            }
        }
        let studio = Arc::clone(self);
        let work = move || {
            studio.work();
            let closed = lock(&studio.desk).closed;
            drop(studio);
            if closed {
                crate::startup::trim_heap();
            }
        };
        let thread = std::thread::Builder::new().name("veil-preview".into());
        if thread.spawn(work).is_err() {
            self.work();
        }
    }

    /// Draws until nothing more is wanted.
    fn work(&self) {
        let mut renderer = std::mem::take(&mut lock(&self.desk).renderer);
        loop {
            let (wish, before) = {
                let mut desk = lock(&self.desk);
                let Some(wish) = desk.wish.take() else {
                    desk.busy = false;
                    desk.renderer = renderer;
                    return;
                };
                (wish, desk.drawn.clone())
            };
            let drawn = Arc::new(Drawn::new(&mut renderer, &wish, before.as_deref()));
            let awaited = {
                let mut desk = lock(&self.desk);
                desk.drawn = Some(drawn);
                self.done.notify_all();
                std::mem::take(&mut desk.awaited) || desk.closed
            };
            if let Some(tell) = wish.tell.as_ref().filter(|_| !awaited) {
                tell();
            }
            if !wish.labels.is_empty() {
                let sizes = wish.labels.into_iter().map(|label| {
                    let Label {
                        text,
                        size,
                        mono,
                        wrap,
                        unit,
                        ..
                    } = &label;
                    let size = measure_text(text, *size, *mono, *wrap, *unit);
                    (label, size)
                });
                let sizes: Vec<_> = sizes.collect();
                lock(&self.desk).sizes.extend(sizes);
                if let Some(tell) = wish.tell {
                    tell();
                }
            }
        }
    }

    /// Gives the answer to what was asked for a moment to come.
    fn wait_for(&self, number: u64) {
        let mut desk = lock(&self.desk);
        desk.awaited = true;
        let missing = |desk: &mut Desk| {
            let drawn = desk.drawn.as_ref();
            drawn.is_none_or(|drawn| drawn.number < number)
        };
        let waited = self.done.wait_timeout_while(desk, PATIENCE, missing);
        waited.unwrap_or_else(PoisonError::into_inner).0.awaited = false;
    }
}

impl Drawn {
    fn new(renderer: &mut Renderer, wish: &Wish, before: Option<&Self>) -> Self {
        let (doc, shrink) = (&wish.doc, wish.shrink);
        // What was there before is on the screen's graphics card already.
        let known = |frame: &CaptureFrame| {
            let before = before.filter(|before| before.shrink == shrink);
            let pieces = before.into_iter().flat_map(|before| &before.pictures);
            pieces
                .flat_map(|picture| &picture.pieces)
                .find(|piece| piece.frame.rgba.as_ptr() == frame.rgba.as_ptr())
                .map(|piece| piece.pixels.clone())
        };
        let mut pictures = Vec::new();
        let pieces = renderer.pieces(doc, SIDE * shrink);
        for (place, pieces) in Renderer::pictures(doc).into_iter().zip(pieces) {
            let pieces = pieces.into_iter().map(|(area, frame)| {
                let pixels = known(&frame).unwrap_or_else(|| {
                    let side = |pixels: u32| pixels.div_ceil(shrink);
                    pixels_on_ground(&frame.shrunk(side(frame.width), side(frame.height)))
                });
                Piece {
                    area,
                    frame,
                    pixels,
                }
            });
            let pieces = pieces.collect();
            pictures.push(Picture { place, pieces });
        }
        let pasted = doc.layers.iter().filter_map(|layer| {
            let Annotation::Image { frame, .. } = &layer.annotation else {
                return None;
            };
            let mut images = before.into_iter().flat_map(|before| &before.images);
            let known = images.find(|(known, _)| Arc::ptr_eq(known, frame));
            let pixels = known.map_or_else(|| pixels_of(frame), |(_, pixels)| pixels.clone());
            Some((Arc::clone(frame), pixels))
        });
        let card = wish.card.clone().map(|card| {
            let same = |known: &&(Card, Vec<Strip>)| known.0 == card;
            let known = before.and_then(|before| before.card.as_ref()).filter(same);
            let strips = known.map_or_else(|| card.strips(), |(_, strips)| strips.clone());
            (card, strips)
        });
        let is_light = |layer: &Layer| {
            layer.visible && matches!(layer.annotation, Annotation::Spotlight { .. })
        };
        Self {
            number: wish.number,
            shrink,
            regions: doc.all_crops(),
            layers: doc.layers.iter().map(|layer| layer.id).collect(),
            lights: doc.layers.iter().any(is_light),
            images: pasted.collect(),
            pictures,
            card,
        }
    }
}

impl Picture {
    /// Where a part of it is when all of it is shown in `shown`.
    fn on(&self, shown: RectF, area: PhysicalRect) -> RectF {
        let sx = shown.w / self.place.width.max(1) as f32;
        let sy = shown.h / self.place.height.max(1) as f32;
        RectF::new(
            shown.x + (area.x as f32 - self.place.x as f32) * sx,
            shown.y + (area.y as f32 - self.place.y as f32) * sy,
            area.width as f32 * sx,
            area.height as f32 * sy,
        )
    }
}

impl Label {
    /// The text of a layer that has `unit` of whatever its size is in to a point of the tools.
    fn of(layer: &Layer, unit: f32) -> Option<Self> {
        let Annotation::Text {
            text,
            size,
            mono,
            wrap,
            ..
        } = &layer.annotation
        else {
            return None;
        };
        Some(Self {
            id: layer.id,
            text: text.clone(),
            size: size / unit,
            mono: *mono,
            wrap: wrap.map(|wrap| wrap / unit),
            unit,
        })
    }
}

impl Card {
    /// `None` when there is no frame, or no place for one: regions that are put next to each other
    /// have it around all of them, and a region that is still being dragged is another one at every
    /// move.
    fn of(session: &SelectionSession, veil: f32) -> Option<Self> {
        let moves = matches!(
            session.phase,
            SelectionPhase::DraggingNew | SelectionPhase::Adjusting { .. }
        );
        if !session.clean_frame || moves {
            return None;
        }
        let shown = session.union_crop()?;
        let size = session.picture_dims();
        let regions = match session.view().regions.as_slice() {
            [_] => vec![PhysicalRect::new(0, 0, size.0, size.1)],
            _ if session.multi_layout != MultiLayout::Spatial => return None,
            regions => {
                let first = |from: fn(&PhysicalRect) -> u32| regions.iter().map(from).min();
                let (x, y) = (first(|region| region.x)?, first(|region| region.y)?);
                let moved = regions.iter().map(|region| PhysicalRect {
                    x: region.x - x,
                    y: region.y - y,
                    ..*region
                });
                moved.collect()
            }
        };
        let (width, height) = session.view_size();
        let sx = size.0 as f32 / shown.w.max(1.0);
        let sy = size.1 as f32 / shown.h.max(1.0);
        Some(Self {
            regions,
            size,
            style: session.clean_frame_style,
            unit: session.unit(),
            visible: RectF::new(-shown.x * sx, -shown.y * sy, width * sx, height * sy),
            veil,
        })
    }

    fn strips(&self) -> Vec<Strip> {
        let Self {
            regions,
            style,
            unit,
            visible,
            veil,
            ..
        } = self;
        let parts = frame_around(regions, style, *unit, *visible, *veil);
        let strips = parts.into_iter().map(|(Pt { x, y }, frame)| Strip {
            place: RectF::new(x, y, frame.width as f32, frame.height as f32),
            pixels: pixels_of(&frame),
        });
        strips.collect()
    }
}

/// How many pixels of the picture there are for each of the screen, across and down, as a power of
/// two. An opened picture can be far larger than the screen, and Rune would keep all of it on the
/// graphics card.
fn shrink(session: &SelectionSession) -> u32 {
    let points = session.tool_scale() / session.unit().max(0.001);
    let pixels = 1.0 / (points * session.monitor.scale.max(0.1) as f32).max(0.001);
    // Rounded a little up: twice as large may come out as a bit less.
    1 << (pixels * 1.001).log2().clamp(0.0, 8.0) as u32
}

/// The pixel of the capture, or of the region when that is turned, that a place on the monitor is on.
pub(super) fn pixel_at(session: &SelectionSession, at: Pt) -> (i32, i32) {
    let Some(shown) = session.crop.filter(|_| !session.transform.is_identity()) else {
        let (x, y) = session.monitor.logical_point_to_physical(at);
        return (x as i32, y as i32);
    };
    let along = |at: f32, from: f32, length: f32, pixels: u32| {
        let at = (at - from) / length.max(1.0) * pixels as f32;
        (at.floor() as i32).clamp(0, pixels.max(1) as i32 - 1)
    };
    let (width, height) = session.picture_dims();
    (
        along(at.x, shown.x, shown.w, width),
        along(at.y, shown.y, shown.h, height),
    )
}

/// A pixel as it looks on the ground, which it lets show where it is clear.
pub(super) fn on_ground([r, g, b, a]: [u8; 4]) -> [u8; 4] {
    let ground = theme::GROUND;
    let share = u32::from(a);
    let mixed = |channel: u8, ground: u8| {
        let mixed = u32::from(channel) * share + u32::from(ground) * (255 - share);
        ((mixed + 127) / 255) as u8
    };
    [
        mixed(r, ground.r),
        mixed(g, ground.g),
        mixed(b, ground.b),
        255,
    ]
}

/// A piece ready to be drawn. It is put over the picture itself, so where that lets the ground show
/// it has to be there already, or both would be seen on top of each other.
fn pixels_on_ground(frame: &CaptureFrame) -> Pixels {
    let clear = |pixel: &[u8; 4]| pixel[3] < 255;
    if !frame.rgba.as_chunks().0.iter().any(clear) {
        return pixels_of(frame);
    }
    let mut rgba = frame.rgba.to_vec();
    for pixel in rgba.as_chunks_mut().0 {
        *pixel = on_ground(*pixel);
    }
    Pixels::from_shared(frame.width, frame.height, rgba.into())
}

#[cfg(test)]
mod tests;
