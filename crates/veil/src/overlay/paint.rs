//! What is still changing on the capture, or was finished a moment ago. The GPU draws it until the
//! exporter has, see `preview`.

use rune::tok::{Family, TextStyle};
use rune::{
    Area, BlendMode, Color, Cursor, El, FillRule, Path, Shape, Tx, canvas, col, el, row, text,
    text_input,
};
use veil_core::document::TextBg;
use veil_core::geometry::{Pt, RectF, compute_veil_quads, stroke_outlines};
use veil_core::{
    Annotation, FillStyle, Layer, RedactKind, Rgba8, SelectionPhase, SelectionSession,
};
use veil_export::outlines;

use super::OverlayState;
use super::preview::Preview;
use crate::theme::{self, Palette};

/// Over what a redaction hides, until its own pixels are there.
const COVER: Rgba8 = Rgba8::rgb(20, 20, 26);
/// Under light letters.
const PILL: Rgba8 = Rgba8::new(14, 14, 16, 210);
/// Where the eraser has been.
const TRAIL: Rgba8 = Rgba8::new(230, 87, 92, 122);
/// How much is left to see of what goes when the eraser is let go.
const ERASED: f32 = 0.3;

/// Strokes cut into triangles, which is most of the work of drawing them. They are kept in parts, so
/// that a line that grows has only its end cut anew, and one that is moved nothing.
#[derive(Default)]
pub(super) struct Strokes(Vec<Stroke>);

#[derive(Clone, Copy, Debug, PartialEq)]
enum StrokeOf {
    Layer(u64),
    Draft,
    Eraser,
}

struct Stroke {
    of: StrokeOf,
    width: f32,
    parts: Vec<Part>,
}

struct Part {
    /// Seen from the first point of the stroke.
    points: Vec<Pt>,
    area: Area,
}

impl Strokes {
    /// The parts of a stroke, seen from its first point. Filled one after the other they lie on top
    /// of each other where one ends and the next begins.
    fn parts(&mut self, of: StrokeOf, points: &[Pt], width: f32) -> impl Iterator<Item = &Area> {
        /// How many pieces of the line are in a part.
        const LENGTH: usize = 48;
        /// What moving a stroke may do to the distances in it, in points of the monitor.
        const OFF: f32 = 0.01;
        let known = self.0.iter().position(|stroke| stroke.of == of);
        let known = known.unwrap_or_else(|| {
            self.0.push(Stroke {
                of,
                width,
                parts: Vec::new(),
            });
            self.0.len() - 1
        });
        let stroke = &mut self.0[known];
        if stroke.width != width {
            stroke.width = width;
            stroke.parts.clear();
        }
        let first = points.first().copied().unwrap_or_default();
        let ends = points.len().min(1).max(points.len().saturating_sub(1));
        let mut count = 0;
        for from in (0..ends).step_by(LENGTH) {
            let points = &points[from..(from + LENGTH + 1).min(points.len())];
            let near = |known: &Pt, point: &Pt| {
                (point.x - first.x - known.x).abs() < OFF
                    && (point.y - first.y - known.y).abs() < OFF
            };
            let same = stroke.parts.get(count).is_some_and(|part| {
                part.points.len() == points.len()
                    && part
                        .points
                        .iter()
                        .zip(points)
                        .all(|(known, point)| near(known, point))
            });
            if !same {
                let points = points.iter().map(|p| Pt::new(p.x - first.x, p.y - first.y));
                let part = Part::new(points.collect(), width);
                stroke.parts.truncate(count);
                stroke.parts.push(part);
            }
            count += 1;
        }
        stroke.parts.truncate(count);
        stroke.parts.iter().map(|part| &part.area)
    }

    /// Lets go of all but the strokes of these layers and what is being drawn.
    fn keep(&mut self, layers: &[Layer]) {
        self.0.retain(|stroke| match stroke.of {
            StrokeOf::Layer(id) => layers.iter().any(|layer| layer.id == id),
            StrokeOf::Draft | StrokeOf::Eraser => true,
        });
    }
}

impl Part {
    fn new(points: Vec<Pt>, width: f32) -> Self {
        let path = path(&stroke_outlines(&points, width), Pt::default());
        Self {
            points,
            area: Area::new(&path, FillRule::NonZero),
        }
    }
}

/// Outlines seen from `corner`, to be filled together.
fn path(outlines: &[Vec<Pt>], corner: Pt) -> Path {
    outlines.iter().fold(Path::new(), |path, outline| {
        let outline = outline.iter().map(|p| [p.x - corner.x, p.y - corner.y]);
        path.polygon(outline.collect::<Vec<_>>())
    })
}

/// What a layer hides, and the colour that is there until the exporter has drawn it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Cover {
    rect: RectF,
    /// It hides everything but the rectangle.
    inverse: bool,
    pub color: Rgba8,
}

impl Cover {
    pub fn of(annotation: &Annotation) -> Option<Self> {
        match *annotation {
            Annotation::Redact {
                rect,
                kind,
                inverse,
            } => Some(Self {
                rect,
                inverse,
                color: match kind {
                    RedactKind::Solid { color } => Rgba8::rgb(color.r, color.g, color.b),
                    _ => COVER,
                },
            }),
            Annotation::SmartErase { rect } => Some(Self {
                rect,
                inverse: false,
                color: COVER,
            }),
            _ => None,
        }
    }

    /// Whether it hides any of what is in `rect`.
    pub fn reaches(self, rect: RectF) -> bool {
        if self.inverse {
            !self.rect.contains_rect(rect)
        } else {
            self.rect.meets(rect)
        }
    }

    /// What it hides of `rect`.
    pub fn parts(self, rect: RectF) -> Vec<RectF> {
        if self.inverse {
            return without(rect, &[self.rect]);
        }
        let hidden = self.rect.intersection(rect);
        Vec::from_iter((!hidden.is_empty()).then_some(hidden))
    }
}

/// `rect` without `holes`, as rectangles that have nothing in common.
pub(super) fn without(rect: RectF, holes: &[RectF]) -> Vec<RectF> {
    let moved = |it: RectF, by: f32| RectF {
        x: it.x + rect.x * by,
        y: it.y + rect.y * by,
        ..it
    };
    let holes: Vec<_> = holes.iter().map(|hole| moved(*hole, -1.0)).collect();
    let parts = compute_veil_quads(&holes, rect.w, rect.h).into_iter();
    parts.map(|part| moved(part, 1.0)).collect()
}

/// All that is drawn in one of the regions, whose number is `at`.
pub(super) fn drawing(
    at: usize,
    region: RectF,
    session: &SelectionSession,
    preview: &mut Preview,
    p: Palette,
) -> Option<El> {
    let mut brush = Brush {
        region,
        session,
        drawn: preview.pieces(session, region),
        p,
    };
    let dark = brush.lights(preview);
    brush.brighten(&dark, preview);
    brush.layers(preview);
    brush.unfinished(preview);
    let drawn = brush.drawn;
    (!drawn.is_empty()).then(|| clipped(format!("drawing-{at}"), region).children(drawn))
}

/// As large as `place`, where it cuts off what is in it.
fn clipped(key: String, place: RectF) -> El {
    el().key(key)
        .pin(Some(place.x), Some(place.y), None, None)
        .size(place.w.max(1.0), place.h.max(1.0))
        .clip_rounded(0.0)
        .instant_changes()
}

/// Draws in a region or a part of one, whose corner its places are seen from.
struct Brush<'a> {
    region: RectF,
    session: &'a SelectionSession,
    drawn: Vec<El>,
    p: Palette,
}

impl Brush<'_> {
    fn local(&self, rect: RectF) -> RectF {
        RectF::new(
            rect.x - self.region.x,
            rect.y - self.region.y,
            rect.w,
            rect.h,
        )
    }

    fn pinned(&self, element: El, rect: RectF) -> El {
        let rect = self.local(rect);
        element
            .pin(Some(rect.x), Some(rect.y), None, None)
            .size(rect.w, rect.h)
    }

    /// Draws in a part of the region, and nowhere else.
    fn inside(&mut self, key: String, part: RectF, draw: impl FnOnce(&mut Brush<'_>)) {
        let mut brush = Brush {
            region: part,
            session: self.session,
            drawn: Vec::new(),
            p: self.p,
        };
        draw(&mut brush);
        if !brush.drawn.is_empty() {
            let place = self.local(part);
            self.drawn.push(clipped(key, place).children(brush.drawn));
        }
    }

    fn fill(&mut self, key: &str, parts: &[RectF], color: Color) {
        let parts = parts.iter().enumerate();
        let parts = parts.map(|(at, part)| {
            let part = self.pinned(el().key(format!("{key}-{at}")), *part);
            part.fill(color)
        });
        let parts: Vec<_> = parts.collect();
        self.drawn.extend(parts);
    }

    /// The spotlights, unless the exporter has drawn them. They dim everything outside of all of
    /// them. Returns where that is.
    fn lights(&mut self, preview: &Preview) -> Vec<RectF> {
        if preview.shows_lights() {
            return Vec::new();
        }
        let session = self.session;
        let erased = session.finished_state().changing.erased;
        let layers = session.layers.iter();
        let layers = layers.filter(|layer| layer.visible && !erased.contains(&layer.id));
        let layers = layers.map(|layer| (&layer.annotation, layer.opacity));
        let draft = session.draft.iter().map(|draft| (draft, 1.0));
        let regions = session.all_crops();
        let (mut open, mut strongest) = (Vec::new(), 0.0f32);
        for (annotation, opacity) in layers.chain(draft) {
            let Annotation::Spotlight { rect, dim_opacity } = annotation else {
                continue;
            };
            let strength = dim_opacity * opacity;
            let seen = !rect.is_empty() && regions.iter().any(|region| region.meets(*rect));
            if strength > 0.0 && seen {
                open.push(*rect);
                strongest = strongest.max(strength);
            }
        }
        if open.is_empty() {
            return Vec::new();
        }
        let dark = without(self.region, &open);
        self.fill("light", &dark, theme::veil_color(strongest));
        dark
    }

    /// In the file spotlights dim nothing but the capture. These are on top of what the exporter has
    /// drawn, so where it is `dark` the other layers are drawn once more. What hides something is
    /// not, and neither is anything below it: that must not be seen again.
    fn brighten(&mut self, dark: &[RectF], preview: &mut Preview) {
        if dark.is_empty() {
            return;
        }
        let session = self.session;
        let bounds = |layer: &Layer| session.layer_bounds(layer.id).unwrap_or_default();
        let (mut again, mut stay): (Vec<&Layer>, Vec<&Layer>) = (Vec::new(), Vec::new());
        let from_the_top = session.layers.iter().rev();
        for layer in from_the_top.filter(|layer| layer.visible && preview.shows(layer)) {
            let below = |above: &&Layer| match Cover::of(&above.annotation) {
                Some(cover) => cover.reaches(bounds(layer)),
                None => bounds(above).meets(bounds(layer)),
            };
            match &layer.annotation {
                Annotation::Spotlight { .. } => {}
                Annotation::Redact { .. }
                | Annotation::SmartErase { .. }
                | Annotation::Highlighter { .. } => stay.push(layer),
                _ if stay.iter().any(below) => stay.push(layer),
                _ => again.push(layer),
            }
        }
        for (at, part) in dark.iter().enumerate() {
            self.inside(format!("bright-{at}"), *part, |brush| {
                let layers = again.iter().rev();
                for layer in layers.filter(|layer| bounds(layer).meets(*part)) {
                    brush.live(layer, false, false, preview);
                }
            });
        }
    }

    /// The layers that the exporter has not drawn, and all that is above them.
    fn layers(&mut self, preview: &mut Preview) {
        let session = self.session;
        let changing = session.finished_state().changing;
        // Where something is on top of what the exporter has drawn, or where it has drawn nothing
        // yet. `filled` is where nothing of its drawing can be seen any more.
        let gained = preview.gained(session, self.region);
        let (mut raised, mut filled) = (gained.clone(), gained);
        for layer in session.layers.iter().filter(|layer| layer.visible) {
            if changing.typed == Some(layer.id) {
                continue;
            }
            let cover = Cover::of(&layer.annotation);
            if preview.shows(layer) {
                let twice = cover.is_some() || is_solid(layer);
                self.again(layer, if twice { &raised } else { &filled }, preview);
                continue;
            }
            if cover.is_some() && preview.leaves_open(layer, &changing) {
                continue;
            }
            let held = changing.held == Some(layer.id);
            let erased = changing.erased.contains(&layer.id);
            self.live(layer, held, erased, preview);
            if let Some(cover) = cover {
                let parts = cover.parts(self.region);
                raised.extend(&parts);
                filled.extend(parts);
            } else if let Some(bounds) = session.layer_bounds(layer.id) {
                raised.push(bounds);
                if matches!(layer.annotation, Annotation::Image { .. }) {
                    filled.push(bounds);
                }
            }
        }
        preview.strokes.keep(&session.layers);
    }

    /// Draws a layer that the exporter has drawn already once more, in these `parts` only: there
    /// something is on top of it that belongs below.
    fn again(&mut self, layer: &Layer, parts: &[RectF], preview: &mut Preview) {
        let Some(bounds) = self.session.layer_bounds(layer.id) else {
            return;
        };
        let cover = Cover::of(&layer.annotation);
        let reached = |part: &RectF| match cover {
            Some(cover) => cover.reaches(*part),
            None => bounds.meets(*part),
        };
        let parts = parts.iter().map(|part| part.grown(1.0)).filter(reached);
        let parts: Vec<_> = parts.collect();
        if parts.is_empty() {
            return;
        }
        // The same places, but none of them twice.
        let parts = without(self.region, &without(self.region, &parts));
        for (at, part) in parts.into_iter().enumerate() {
            self.inside(format!("again-{}-{at}", layer.id), part, |brush| {
                brush.live(layer, false, false, preview);
            });
        }
    }

    /// Draws a layer as well as it can be done without the exporter. `held` is one that is being
    /// moved, and `erased` one that goes when the eraser is let go.
    fn live(&mut self, layer: &Layer, held: bool, erased: bool, preview: &mut Preview) {
        let key = format!("live-{}", layer.id);
        let opacity = layer.opacity * if erased { ERASED } else { 1.0 };
        match &layer.annotation {
            Annotation::Spotlight { .. } => {}
            Annotation::Redact { rect, .. } | Annotation::SmartErase { rect } => {
                if let Some(cover) = Cover::of(&layer.annotation) {
                    self.cover(&key, cover);
                }
                if held {
                    self.outline(&key, *rect);
                }
            }
            Annotation::Image {
                rect,
                frame,
                opacity: own,
            } => {
                if let Some(pixels) = preview.image(frame) {
                    let image = self.pinned(el().key(key), *rect).pixels(pixels);
                    self.drawn.push(image.layer_opacity(own * opacity));
                }
            }
            annotation => {
                let of = StrokeOf::Layer(layer.id);
                let drawn = self.draw(annotation, opacity, of, preview);
                self.drawn.extend(drawn.map(|drawn| drawn.key(key)));
            }
        }
    }

    fn cover(&mut self, key: &str, cover: Cover) {
        let color = theme::rgba8_to_color(cover.color);
        self.fill(key, &cover.parts(self.region), color);
    }

    fn outline(&mut self, key: &str, rect: RectF) {
        let outline = self
            .pinned(el().key(format!("{key}-outline")), rect)
            .border(1.5, self.p.stormlight)
            .border_dash(4.0, 3.0);
        self.drawn.push(outline);
    }

    /// What is being drawn, and the trail of the eraser.
    fn unfinished(&mut self, preview: &mut Preview) {
        let session = self.session;
        match &session.draft {
            Some(
                Annotation::Redact { rect, .. }
                | Annotation::SmartErase { rect }
                | Annotation::Spotlight { rect, .. },
            ) if rect.is_empty() => {}
            Some(Annotation::Spotlight { rect, .. }) => self.outline("draft", *rect),
            Some(
                annotation @ (Annotation::Redact { rect, .. } | Annotation::SmartErase { rect }),
            ) => {
                if let Some(mut cover) = Cover::of(annotation) {
                    if !matches!(
                        annotation,
                        Annotation::Redact {
                            kind: RedactKind::Solid { .. },
                            ..
                        }
                    ) {
                        // What will be hidden can be seen until the button is let go.
                        cover.color.a = 107;
                    }
                    self.cover("draft", cover);
                }
                self.outline("draft", *rect);
            }
            Some(annotation) => {
                let drawn = self.draw(annotation, 1.0, StrokeOf::Draft, preview);
                self.drawn.extend(drawn.map(|drawn| drawn.key("draft")));
            }
            None => {}
        }
        if let SelectionPhase::Erasing { trail, .. } = &session.phase
            && trail.len() >= 2
        {
            let (parts, bounds) = (
                preview.strokes.parts(StrokeOf::Eraser, trail, 5.0),
                bounds(trail, 5.0),
            );
            let trail = self.stroke(parts, trail[0], bounds, TRAIL, 1.0);
            self.drawn.push(trail.key("eraser-trail"));
        }
    }

    fn draw(
        &self,
        annotation: &Annotation,
        opacity: f32,
        of: StrokeOf,
        preview: &mut Preview,
    ) -> Option<El> {
        let unit = self.session.tool_scale();
        match annotation {
            Annotation::Freehand {
                points,
                color,
                width,
                opacity: own,
            }
            | Annotation::Highlighter {
                points,
                color,
                width,
                opacity: own,
            } => {
                let first = *points.first()?;
                let bounds = bounds(points, *width);
                let marks = matches!(annotation, Annotation::Highlighter { .. });
                let marker = marks.then(|| self.marker(points, preview));
                let parts = preview.strokes.parts(of, points, *width);
                let stroke = self.stroke(parts, first, bounds, *color, own * opacity);
                Some(match marker {
                    Some(marker) => stroke.blend_mode(marker),
                    None => stroke,
                })
            }
            Annotation::Step {
                pos,
                number,
                color,
                radius,
            } => {
                let size = *radius * 2.0;
                let style = TextStyle::new(*radius * 1.05, 600.0).lh(size);
                let ink = theme::contrasting_ink(*color);
                let place = RectF::new(pos.x - radius, pos.y - radius, size, size);
                let badge = self
                    .pinned(row(), place)
                    .center()
                    .radius(*radius)
                    .fill(theme::rgba8_to_color(*color))
                    .child(text(number.to_string()).font(style).color(ink));
                Some(badge.layer_opacity(opacity))
            }
            Annotation::Text {
                pos,
                text: content,
                color,
                size,
                bg,
                mono,
                wrap,
                ..
            } => {
                let (across, down) = match bg {
                    TextBg::None => (0.0, 0.0),
                    TextBg::DarkPill | TextBg::TintedPill => (8.0 * unit, 5.0 * unit),
                };
                let ink = match bg {
                    TextBg::None | TextBg::DarkPill => theme::rgba8_to_color(*color),
                    TextBg::TintedPill => theme::contrasting_ink(*color),
                };
                let words = text(content).font(letters(*size, *mono)).color(ink);
                let place = row().items_start().pin(
                    Some(pos.x - self.region.x - across),
                    Some(pos.y - self.region.y - down),
                    None,
                    None,
                );
                let (words, place) = match *wrap {
                    // It has its room wherever the region ends.
                    Some(wrap) => (
                        words.wrap_anywhere().max_w(wrap),
                        place.w(wrap + across * 2.0),
                    ),
                    None => (words, place),
                };
                let label = el()
                    .px(across)
                    .py(down)
                    .radius(theme::RADIUS_CONTROL * unit)
                    .child(words);
                let label = match bg {
                    TextBg::None => label,
                    TextBg::DarkPill => label.fill(theme::rgba8_to_color(PILL)),
                    TextBg::TintedPill => label.fill(theme::rgba8_to_color(*color)),
                };
                Some(place.child(label).layer_opacity(opacity))
            }
            annotation => {
                let corner = Pt::new(self.region.x, self.region.y);
                let shapes = outlines(annotation, unit).into_iter();
                let shape = shapes.fold(Shape::new(), |shape, (outlines, color)| {
                    let mut color = theme::rgba8_to_color(color);
                    color.a *= opacity;
                    shape.fill_path_with(&path(&outlines, corner), FillRule::NonZero, color)
                });
                (!shape.is_empty()).then(|| self.pinned(canvas(shape), self.region))
            }
        }
    }

    /// A stroke as one thing: where its parts lie on top of each other it is no darker.
    fn stroke<'a>(
        &self,
        parts: impl Iterator<Item = &'a Area>,
        first: Pt,
        bounds: RectF,
        color: Rgba8,
        opacity: f32,
    ) -> El {
        let opacity = f32::from(color.a) / 255.0 * opacity;
        let color = theme::rgba8_to_color(Rgba8::rgb(color.r, color.g, color.b));
        let there = [1.0, 0.0, 0.0, 1.0, first.x - bounds.x, first.y - bounds.y];
        let shape = parts.fold(Shape::new(), |shape, part| {
            shape.fill_area(&part.transformed(there), color)
        });
        let line = canvas(shape)
            .pin(Some(0.0), Some(0.0), None, None)
            .size(bounds.w, bounds.h);
        self.pinned(el(), bounds).layer_opacity(opacity).child(line)
    }

    /// How a marker goes with what is under it, so that this can still be read.
    fn marker(&self, points: &[Pt], preview: &Preview) -> BlendMode {
        /// So many places tell enough about what is under a stroke.
        const LOOKS: usize = 64;
        let looks = points.iter().step_by(points.len() / LOOKS + 1);
        let light = looks.map(|point| {
            let Rgba8 { r, g, b, .. } = preview.color_at(self.session, *point);
            299 * u32::from(r) + 587 * u32::from(g) + 114 * u32::from(b) > 127_500
        });
        let (light, dark): (Vec<bool>, Vec<bool>) = light.partition(|light| *light);
        if light.len() < dark.len() {
            BlendMode::Screen
        } else {
            BlendMode::Multiply
        }
    }
}

/// Whether nothing can be seen through what a layer draws, so that it looks no different twice.
fn is_solid(layer: &Layer) -> bool {
    let own = match &layer.annotation {
        Annotation::Arrow { .. } | Annotation::Step { .. } => 1.0,
        Annotation::Rect { fill, .. } if *fill == FillStyle::Tinted => 0.0,
        Annotation::Rect { .. } => 1.0,
        Annotation::Text { bg, .. } if *bg == TextBg::DarkPill => 0.0,
        Annotation::Text { .. } => 1.0,
        Annotation::Freehand { opacity, .. } | Annotation::Image { opacity, .. } => *opacity,
        _ => 0.0,
    };
    let color = layer.annotation.color();
    own * layer.opacity >= 1.0 && color.is_none_or(|color| color.a == 255)
}

/// The box around a stroke.
fn bounds(points: &[Pt], width: f32) -> RectF {
    let first = points.first().copied().unwrap_or_default();
    let (from, to) = points.iter().fold((first, first), |(from, to), point| {
        (
            Pt::new(from.x.min(point.x), from.y.min(point.y)),
            Pt::new(to.x.max(point.x), to.y.max(point.y)),
        )
    });
    RectF::from_points(from, to).grown(width * 0.5 + 1.0)
}

fn letters(size: f32, mono: bool) -> TextStyle {
    let style = TextStyle::new(size, 600.0).lh((size * 1.25).round());
    if mono {
        style.family(Family::Mono)
    } else {
        style
    }
}

/// The field that a text is typed in, right where it will be: where it was begun, and as far to the
/// left and up as it has to be to stay in its region while it grows.
pub(super) fn text_field(
    state: &OverlayState,
    session: &SelectionSession,
    p: Palette,
) -> Option<El> {
    let editing = session.editing?;
    let unit = session.tool_scale();
    let edited = editing
        .layer
        .and_then(|id| match session.layer(id)?.annotation {
            Annotation::Text {
                size, color, mono, ..
            } => Some((size, color, mono)),
            _ => None,
        });
    let tools = &session.tools;
    let (size, color, mono) =
        edited.unwrap_or((tools.text_size * unit, tools.color, tools.text_mono));
    let (across, down) = (8.0 * unit, 5.0 * unit);
    let (width, height) = session.view_size();
    let region = session.typing_region()?;
    // Rune gives the keyboard to nothing that has no size, and it is empty at first.
    let least = (region.right() - across - editing.pos.x).clamp(size, 104.0_f32.max(size));
    let room = session.typing_room();
    let field = text_input(&state.text_edit, letters(size, mono));
    let field = match room {
        Some(room) => field.wrap_anywhere().min_w(least.min(room)).max_w(room),
        None => field.min_w(least),
    };
    let field = el()
        .key("inline-text-box")
        .px(across)
        .py(down)
        .radius(theme::RADIUS_CONTROL)
        .fill(theme::rgba8_to_color(Rgba8 { a: 224, ..PILL }))
        .border(1.5, p.stormlight)
        .cursor(Cursor::Text)
        .preserve_focus_on_press(true)
        .on_press(|_: &mut OverlayState, tx: &mut Tx| tx.live_only())
        .on_layout_tx(move |s: &mut OverlayState, [x, y, _, _], tx| {
            tx.live_only();
            if let Some(session) = &mut s.session {
                session.text_seen_at(Pt::new(x + across, y + down));
            }
        })
        .role("textbox")
        .child(
            field
                .key("inline-text-input")
                .label("Annotation text")
                .color(theme::rgba8_to_color(color))
                .on_edit(|s: &mut OverlayState| &mut s.text_edit)
                .on_submit(|s: &mut OverlayState, tx| {
                    tx.instant();
                    s.commit_inline_text();
                }),
        );
    // What is before it gives way.
    let left = el()
        .w((editing.pos.x - across - region.x).max(0.0))
        .min_w(0.0)
        .shrink();
    let above = el()
        .h((editing.pos.y - down - region.y).max(0.0))
        .min_h(0.0)
        .shrink();
    Some(
        col()
            .key("inline-text-place")
            .pin(
                Some(region.x),
                Some(region.y),
                Some(width - region.right()),
                Some(height - region.bottom()),
            )
            .child(above)
            .child(row().w_full().child(left).child(field)),
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use veil_core::{CaptureFrame, Config, LogicalRect, MonitorGeometry, MonitorTransform};

    use super::*;

    /// A picture that was put on the capture counts as well as the capture itself.
    #[test]
    fn a_marker_goes_with_what_is_seen_below_it() {
        let (width, height) = (400, 300);
        let monitor = MonitorGeometry {
            display_id: 1,
            name: "DP-1".into(),
            logical: LogicalRect {
                x: 0,
                y: 0,
                width,
                height,
            },
            physical_width: width,
            physical_height: height,
            scale: 1.0,
            transform: MonitorTransform::Normal,
            focused: true,
            picture: None,
        };
        let page = |width: u32, height: u32, light: u8| {
            let mut frame = CaptureFrame::blank(width, height);
            for pixel in frame.rgba.as_chunks_mut::<4>().0 {
                *pixel = [light, light, light, 255];
            }
            Arc::new(frame)
        };
        let white = page(width, height, 255);
        let mut session = SelectionSession::new(monitor, white, &Config::default());
        session.select_fullscreen();
        session.push_annotation(Annotation::Image {
            rect: RectF::new(100.0, 100.0, 200.0, 100.0),
            frame: page(200, 100, 0),
            opacity: 1.0,
        });
        let mut preview = Preview::default();
        preview.follow(&session, 0.48, None);
        let brush = Brush {
            region: session.crop.unwrap(),
            session: &session,
            drawn: Vec::new(),
            p: theme::palette(true),
        };
        let marker = |y: f32| {
            let points = (0..40).map(|at| Pt::new(110.0 + at as f32 * 4.0, y));
            brush.marker(&points.collect::<Vec<_>>(), &preview)
        };
        assert_eq!(marker(150.0), BlendMode::Screen);
        assert_eq!(marker(50.0), BlendMode::Multiply);
    }

    /// Cutting a line of a thousand points into triangles takes many times as long as there is
    /// between two frames.
    #[test]
    fn only_the_end_of_a_line_that_grows_is_cut_anew() {
        let line = |count: usize, dx: f32, dy: f32| -> Vec<Pt> {
            let at = |i: usize| Pt::new(dx + i as f32 * 1.5, dy + (i as f32 * 0.3).sin() * 20.0);
            (0..count).map(at).collect()
        };
        let mut strokes = Strokes::default();
        let mut parts = |points: &[Pt], width: f32| -> Vec<Area> {
            let parts = strokes.parts(StrokeOf::Draft, points, width);
            parts.cloned().collect()
        };
        let same = |one: &[Area], other: &[Area]| {
            let pairs = one.iter().zip(other);
            pairs.filter(|(one, other)| one.shares(other)).count()
        };
        let before = parts(&line(1000, 100.0, 100.0), 4.0);
        assert_eq!(before.len(), 21);
        let longer = parts(&line(1001, 100.0, 100.0), 4.0);
        assert_eq!((longer.len(), same(&before, &longer)), (21, 20));
        let moved = parts(&line(1001, 433.25, 41.5), 4.0);
        assert_eq!((moved.len(), same(&longer, &moved)), (21, 21));
        let shorter = parts(&line(300, 433.25, 41.5), 4.0);
        assert_eq!((shorter.len(), same(&moved, &shorter)), (7, 6));
        let thicker = parts(&line(300, 433.25, 41.5), 6.0);
        assert_eq!(same(&shorter, &thicker), 0);
        assert_eq!(parts(&line(1, 5.0, 5.0), 6.0).len(), 1);
        assert_eq!(parts(&[], 6.0).len(), 0);
    }
}
