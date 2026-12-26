//! What is done to a picture for the layers on it, from the lowest up.

use std::sync::Arc;

use veil_core::{Annotation, CaptureFrame, Document, Layer, RectF, RedactKind};

use crate::area::{Area, Canvas};
use crate::heal::heal;
use crate::kept::{Capture, Found, Kept, Key, Look};
use crate::redact::Cover;
use crate::resize::resized_part;
use crate::shapes::{Shape, shapes};
use crate::sheet::Sheet;
use crate::text::Writer;
use crate::tiles::Tiles;
use crate::writing::Writing;

/// What is done for a layer, or for a few that go together.
pub(crate) struct Step<'a> {
    layers: Vec<&'a Layer>,
    /// The pixels it may change.
    changes: Vec<Area>,
    /// The pixels it has to look at before.
    pub reads: Vec<Area>,
    work: Work<'a>,
}

enum Work<'a> {
    /// Leave so many 255ths of the light.
    Dim(u32),
    Fill([u8; 4]),
    /// Hide what is there, with what can be seen around it.
    Hide(RedactKind, Vec<Area>),
    Heal,
    Draw(Vec<Shape>),
    /// Draw with a marker, which lets what is below it show.
    Mark(Shape),
    Write(Writing),
    Paste {
        frame: &'a Arc<CaptureFrame>,
        area: Area,
        alpha: u32,
    },
}

/// The steps for `sheet`, which is one of `sheets`, the pictures of `doc`.
pub(crate) fn steps<'a>(
    doc: &'a Document,
    sheets: &[Sheet],
    sheet: &Sheet,
    kept: &mut Kept,
) -> Vec<Step<'a>> {
    let layers = || doc.layers.iter().filter(|layer| layer.visible);
    let mut steps = Vec::from_iter(spotlights(layers(), sheets, sheet));
    // What the redactions that hide the rest leave open, all of them together.
    let open: Vec<_> = layers()
        .filter_map(|layer| match layer.annotation {
            Annotation::Redact {
                rect,
                inverse: true,
                ..
            } => Some(Area::within(rect)),
            _ => None,
        })
        .collect();
    let hidden = hidden(layers(), &open, sheet);
    let mut writer = Writer::default();
    for layer in layers() {
        let opacity = layer.opacity.clamp(0.0, 1.0);
        let step = |changes: Vec<Area>, work| Step {
            layers: vec![layer],
            changes,
            reads: Vec::new(),
            work,
        };
        match &layer.annotation {
            Annotation::Spotlight { .. } => {}
            // These two hide something, so they do all of it or are not there.
            Annotation::Redact {
                rect,
                kind,
                inverse,
            } => {
                let open = inverse.then_some(&open[..]);
                redact(layer, *rect, *kind, open, sheet, &hidden, &mut steps);
            }
            Annotation::SmartErase { rect } => erase(layer, *rect, sheet, &hidden, &mut steps),
            _ if opacity * 255.0 < 0.5 => {}
            Annotation::Text { .. } | Annotation::Step { .. } => {
                let unit = doc.px_per_pt;
                let writing = Writing::new(
                    &layer.annotation,
                    unit,
                    opacity,
                    sheet.area,
                    kept,
                    &mut writer,
                );
                if let Some(writing) = writing {
                    let area = writing.area().and(sheet.area);
                    steps.push(step(vec![area], Work::Write(writing)));
                }
            }
            Annotation::Image {
                rect,
                frame,
                opacity: own,
            } => {
                let Some(area) = pasted_at(*rect, frame) else {
                    continue;
                };
                let alpha = (own.clamp(0.0, 1.0) * opacity * 255.0).round() as u32;
                steps.push(step(
                    vec![area.and(sheet.area)],
                    Work::Paste { frame, area, alpha },
                ));
            }
            annotation => {
                let mut shapes = shapes(annotation, doc.px_per_pt, opacity);
                let area = |shapes: &[Shape]| {
                    let areas = shapes.iter().map(Shape::area);
                    vec![areas.fold(Area::default(), Area::joined).and(sheet.area)]
                };
                let changes = area(&shapes);
                if let Annotation::Highlighter { .. } = annotation {
                    steps.extend(shapes.pop().map(|shape| Step {
                        reads: changes.clone(),
                        ..step(changes, Work::Mark(shape))
                    }));
                } else {
                    steps.push(step(changes, Work::Draw(shapes)));
                }
            }
        }
    }
    steps.retain(|step| step.changes.iter().any(|area| !area.is_empty()));
    steps
}

/// The spotlights dim everything outside of all of them, in every picture. They are below all
/// other layers, so they never dim one. One that is outside of the capture does nothing.
fn spotlights<'a>(
    layers: impl Iterator<Item = &'a Layer>,
    sheets: &[Sheet],
    sheet: &Sheet,
) -> Option<Step<'a>> {
    let (mut lit, mut open, mut strongest) = (Vec::new(), Vec::new(), 0.0f32);
    for layer in layers {
        let Annotation::Spotlight { rect, dim_opacity } = layer.annotation else {
            continue;
        };
        let (area, strength) = (Area::around(rect), dim_opacity * layer.opacity);
        let mut regions = sheets.iter().flat_map(|sheet| &sheet.regions);
        if strength > 0.0 && regions.any(|region| region.touches(area)) {
            lit.push(layer);
            open.push(area);
            strongest = strongest.max(strength);
        }
    }
    let dimmed = sheet.shown(sheet.area).into_iter();
    (!lit.is_empty()).then(|| Step {
        layers: lit,
        changes: dimmed.flat_map(|area| area.without_all(&open)).collect(),
        reads: Vec::new(),
        work: Work::Dim(((1.0 - strongest.min(0.95)) * 255.0).round() as u32),
    })
}

/// What can be seen right around `areas`, in the regions that they are in.
fn around(areas: &[Area], sheet: &Sheet, hidden: &[Area]) -> Vec<Area> {
    let next_to = |region: &Area| {
        let areas = areas.iter().map(|area| area.and(*region));
        let hull = areas.fold(Area::default(), Area::joined);
        if hull.is_empty() {
            Vec::new()
        } else {
            hull.grown(1).and(*region).without_all(hidden)
        }
    };
    sheet.regions.iter().flat_map(next_to).collect()
}

/// What the redactions hide, whichever of them are below or above other layers.
fn hidden<'a>(layers: impl Iterator<Item = &'a Layer>, open: &[Area], sheet: &Sheet) -> Vec<Area> {
    let boxes = layers.filter_map(|layer| match layer.annotation {
        Annotation::Redact {
            rect,
            inverse: false,
            ..
        } => Some(Area::around(rect)),
        _ => None,
    });
    let rest = if open.is_empty() {
        Vec::new()
    } else {
        sheet.area.without_all(open)
    };
    boxes.chain(rest).collect()
}

/// Hide `rect`, or everything but `open`. Where there is no capture there may still be something
/// drawn, which is hidden apart from the rest: the one must not run into the other.
fn redact<'a>(
    layer: &'a Layer,
    rect: RectF,
    kind: RedactKind,
    open: Option<&[Area]>,
    sheet: &Sheet,
    hidden: &[Area],
    steps: &mut Vec<Step<'a>>,
) {
    let area = if open.is_some() {
        sheet.area
    } else {
        Area::around(rect)
    };
    let to_hide = |areas: &[Area]| -> Vec<Area> {
        let areas = areas.iter().map(|part| part.and(area));
        areas
            .flat_map(|part| part.without_all(open.unwrap_or_default()))
            .collect()
    };
    let (shown, gaps) = (to_hide(&sheet.shown(area)), to_hide(&sheet.gaps));
    for (changes, in_gap) in [(shown, false), (gaps, true)] {
        let work = match kind {
            // The room between the regions does not turn into a part of the picture.
            _ if in_gap && (open.is_some() || !matches!(kind, RedactKind::Solid { .. })) => {
                Work::Fill([0; 4])
            }
            RedactKind::Solid { color } => Work::Fill([color.r, color.g, color.b, 255]),
            _ => Work::Hide(kind, around(&changes, sheet, hidden)),
        };
        let reads = match &work {
            Work::Hide(_, around) => changes.iter().chain(around).copied().collect(),
            _ => Vec::new(),
        };
        steps.push(Step {
            layers: vec![layer],
            changes,
            reads,
            work,
        });
    }
}

/// Take what is under `rect` out of the picture.
///
/// Two of these next to each other are done as one, or the first would be filled from what the
/// second is there to take out. So this one goes down to those before it, as long as nothing on
/// the way there has to do with it. Nor must it be filled from what is `hidden`, which may still be
/// there when this is done.
fn erase<'a>(
    layer: &'a Layer,
    rect: RectF,
    sheet: &Sheet,
    hidden: &[Area],
    steps: &mut Vec<Step<'a>>,
) {
    let mut layers = vec![layer];
    let mut holes = vec![Area::around(rect).and(sheet.area)];
    let mut place = steps.len();
    for at in (0..steps.len()).rev() {
        let near = holes.iter().any(|hole| steps[at].touches(hole.grown(2)));
        match steps[at].work {
            Work::Heal if near => {
                let below = steps.remove(at);
                layers.splice(0..0, below.layers);
                holes.splice(0..0, below.changes);
                place = at;
            }
            _ if near => break,
            _ => {}
        }
    }
    let mut reads = around(&holes, sheet, hidden);
    reads.extend(&holes);
    let step = Step {
        reads,
        layers,
        changes: holes,
        work: Work::Heal,
    };
    steps.insert(place, step);
}

/// Where a pasted picture goes. It keeps its size to the pixel wherever it is.
fn pasted_at(rect: RectF, frame: &CaptureFrame) -> Option<Area> {
    let side = |side: f32| side.round().clamp(1.0, 65_536.0) as i32;
    let usable = (rect.x + rect.y + rect.w + rect.h).is_finite();
    let corner = Area::around(RectF::new(rect.x.round(), rect.y.round(), 0.0, 0.0));
    (usable && !frame.rgba.is_empty()).then(|| {
        let (x, y) = (corner.x0, corner.y0);
        Area::new(x, y, x + side(rect.w), y + side(rect.h))
    })
}

impl Step<'_> {
    pub fn touches(&self, area: Area) -> bool {
        self.changes.iter().any(|part| part.touches(area))
    }

    /// Mark where it may change something.
    pub fn mark(&self, tiles: &mut Tiles) {
        match &self.work {
            Work::Draw(shapes) => shapes.iter().for_each(|shape| shape.mark(tiles)),
            Work::Mark(shape) => shape.mark(tiles),
            _ => self.changes.iter().for_each(|area| tiles.mark(*area)),
        }
    }

    /// Draw the part in `clip`. For a step that reads something, `found` is what it has found.
    pub fn paint(
        &self,
        canvas: &mut Canvas<'_>,
        clip: Area,
        found: Option<&Found>,
        kept: &mut Kept,
    ) {
        match (&self.work, found) {
            (Work::Dim(light), _) => {
                for area in &self.changes {
                    dim(canvas, area.and(clip), *light);
                }
            }
            (Work::Fill(pixel), _) => {
                for area in &self.changes {
                    canvas.fill(area.and(clip), *pixel);
                }
            }
            (Work::Hide(..), Some(Found::Cover(cover))) => {
                for area in &self.changes {
                    cover.paint(canvas, area.and(clip));
                }
            }
            (Work::Heal, Some(Found::Stamp(stamp))) => {
                for area in &self.changes {
                    stamp.replace(canvas, area.and(clip));
                }
            }
            (Work::Draw(shapes), _) => {
                for shape in shapes {
                    shape.paint(canvas, clip, None);
                }
            }
            (Work::Mark(shape), Some(Found::Marker(marker))) => {
                shape.paint(canvas, clip, Some(*marker));
            }
            (Work::Write(writing), _) => writing.paint(canvas, clip),
            (Work::Paste { frame, area, alpha }, _) => {
                paste(canvas, clip, frame, *area, self.changes[0], *alpha, kept);
            }
            // Not to know how to hide something is no reason to show it.
            _ => {
                for area in &self.changes {
                    canvas.fill(area.and(clip), [0, 0, 0, 255]);
                }
            }
        }
    }

    /// Find out what to do from what is on the canvas so far.
    pub fn look(&self, canvas: &mut Canvas<'_>, sheet: &Sheet) -> Option<Found> {
        let hull = |areas: &[Area]| areas.iter().copied().fold(Area::default(), Area::joined);
        match &self.work {
            Work::Hide(kind, around) => {
                let bounds = hull(&self.changes);
                Cover::new(canvas, bounds, around, *kind).map(Found::Cover)
            }
            Work::Heal => {
                for region in &sheet.regions {
                    heal(canvas, *region, &self.changes, &self.reads);
                }
                for gap in &sheet.gaps {
                    for hole in &self.changes {
                        canvas.fill(hole.and(*gap), [0; 4]);
                    }
                }
                Some(Found::Stamp(Arc::new(canvas.cut(hull(&self.changes)))))
            }
            Work::Mark(shape) => Some(Found::Marker(shape.surface(canvas))),
            _ => None,
        }
    }
}

/// What the result of looking depends on for step `at`.
pub(crate) fn key(steps: &[Step<'_>], at: usize, capture: &Capture) -> Key {
    let mut key = key_to(&steps[..at], &steps[at].reads, capture);
    if let Key::Below { steps: looks, .. } = &mut key {
        looks.push(steps[at].as_seen());
    }
    key
}

/// What the pixels in `area` depend on once all of `steps` are taken.
pub(crate) fn key_of(steps: &[Step<'_>], area: Area, capture: &Capture) -> Key {
    key_to(steps, &[area], capture)
}

/// The steps that change the pixels in `reads`, and those that change what these look at.
fn key_to(steps: &[Step<'_>], reads: &[Area], capture: &Capture) -> Key {
    let mut wanted = reads.to_vec();
    let mut looks = Vec::new();
    for step in steps.iter().rev() {
        if wanted.iter().any(|area| step.touches(*area)) {
            wanted.extend(&step.reads);
            looks.push(step.as_seen());
        }
    }
    Key::Below {
        capture: capture.clone(),
        reads: reads.to_vec(),
        steps: looks,
    }
}

impl Step<'_> {
    fn as_seen(&self) -> Look {
        let layers = self.layers.iter();
        Look {
            layers: layers
                .map(|layer| (layer.annotation.clone(), layer.opacity))
                .collect(),
            changes: self.changes.clone(),
            reads: self.reads.clone(),
        }
    }
}

fn dim(canvas: &mut Canvas<'_>, area: Area, light: u32) {
    let area = area.and(canvas.area);
    for y in area.y0..area.y1 {
        for [r, g, b, _] in canvas.row_mut(y, area.x0, area.x1) {
            for channel in [r, g, b] {
                *channel = ((u32::from(*channel) * light + 127) / 255) as u8;
            }
        }
    }
}

/// Put `frame` on the canvas, made as large as `at`. Only the part in `seen` is ever shown.
fn paste(
    canvas: &mut Canvas<'_>,
    clip: Area,
    frame: &Arc<CaptureFrame>,
    at: Area,
    seen: Area,
    alpha: u32,
    kept: &mut Kept,
) {
    let (width, height) = (at.width() as u32, at.height() as u32);
    if (frame.width, frame.height) == (width, height) {
        return canvas.put(clip, at, frame.rgba.as_chunks().0, alpha);
    }
    let resized = |part: Area| resized_part(frame, width, height, part.moved(-at.x0, -at.y0));
    let key = Key::Scaled {
        frame: Arc::clone(frame),
        width,
        height,
        part: seen.moved(-at.x0, -at.y0),
    };
    let stamp = match kept.get(&key) {
        Some(Found::Stamp(stamp)) => stamp,
        _ if kept.has_room(seen.width() * seen.height() * 4) => {
            let stamp = Arc::new(resized(seen));
            kept.put(key, Found::Stamp(Arc::clone(&stamp)));
            stamp
        }
        // A few as large as the screen are too many to keep, so it is only the part that is drawn.
        _ => {
            let part = seen.and(clip);
            return canvas.put(part, part, &resized(part).pixels, alpha);
        }
    };
    canvas.put(clip, seen, &stamp.pixels, alpha);
}
