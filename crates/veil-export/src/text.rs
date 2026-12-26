//! Text, drawn by the engine that draws it on the screen, which needs neither a window nor a GPU.
//! The program's own fonts come first, and those of the system for whatever they lack.

use std::ops::Range;
use std::rc::Rc;

use rune_core::tok::{Family, TextStyle};
use rune_text::fonts::system_fonts::blobs;
use rune_text::{
    ATLAS_SIZE, BrokenParagraph, FontConfig, GlyphQuad, RichLayoutOptions, TextSystem,
};
use veil_core::Rgba8;

use crate::area::{Area, Canvas};
use crate::blend::over;

/// IBM Plex Sans SemiBold, which the interface uses as well.
pub const FONT_SEMIBOLD: &[u8] = include_bytes!("../../veil/assets/fonts/IBMPlexSans-SemiBold.ttf");
/// IBM Plex Mono Medium, which the interface uses as well.
pub const FONT_MONO_MEDIUM: &[u8] =
    include_bytes!("../../veil/assets/fonts/IBMPlexMono-Medium.ttf");

/// How some text is set: in points, with `unit` pixels to each.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Setting {
    pub size: f32,
    pub line: f32,
    pub mono: bool,
    /// How wide its lines may get.
    pub wrap: Option<f32>,
    pub unit: f32,
}

/// Draws text. The engine is made when the first text is met, and is gone with this: what it has
/// loaded can be tens of megabytes.
#[derive(Default)]
pub(crate) struct Writer(Option<TextSystem>);

impl Drop for Writer {
    fn drop(&mut self) {
        if self.0.take().is_some() {
            // The files of the system's fonts would stay in memory for the next text that needs
            // them. This lets go of all that nobody uses.
            blobs::rest();
        }
    }
}

/// Text ready to be put somewhere.
pub(crate) struct Written {
    /// The size of its box: the widest line by all the lines, in pixels.
    pub width: f32,
    pub height: f32,
    glyphs: Vec<Glyph>,
}

struct Glyph {
    /// Where it is, from the top left corner of the box.
    area: Area,
    ink: Ink,
}

enum Ink {
    /// How much of the text's colour each pixel takes.
    Shares(Vec<u8>),
    /// A picture with colours of its own, as an emoji is.
    Picture(Vec<[u8; 4]>),
}

impl Setting {
    /// For a text of `size` pixels whose lines go on below where they would be wider than `wrap`.
    pub fn text(size: f32, mono: bool, wrap: Option<f32>, unit: f32) -> Option<Self> {
        let size = points(size, unit)?;
        Some(Self {
            size,
            line: (size * 1.25).round(),
            mono,
            wrap: wrap.map(|wrap| rounded(wrap / unit).max(size)),
            unit,
        })
    }

    /// For the number in a badge of `radius` pixels.
    pub fn number(radius: f32, unit: f32) -> Option<Self> {
        let radius = points(radius, unit)?;
        Some(Self {
            size: radius * 1.05,
            line: radius * 2.0,
            mono: false,
            wrap: None,
            unit,
        })
    }
}

/// `size` pixels in points.
fn points(size: f32, unit: f32) -> Option<f32> {
    /// Far more than any letter on a picture needs, and few enough to draw.
    const LARGEST: f32 = 1000.0;
    let usable = size > 0.0 && unit > 0.0 && size.is_finite() && unit.is_finite();
    usable.then(|| rounded(size.min(LARGEST) / unit))
}

/// Without what is lost anyway on the way from points to pixels and back.
fn rounded(points: f32) -> f32 {
    (points * 64.0).round() / 64.0
}

/// The width and height of a text as it is drawn where a point is `px_per_pt` pixels, in points
/// like its `size` and `wrap`. They are what `Annotation::Text::extent` is for.
///
/// It may have to load a font, so it is nothing for the thread of a window.
pub fn measure_text(
    text: &str,
    size: f32,
    mono: bool,
    wrap: Option<f32>,
    px_per_pt: f32,
) -> (f32, f32) {
    let wrap = wrap.map(|wrap| wrap * px_per_pt);
    let Some(setting) = Setting::text(size * px_per_pt, mono, wrap, px_per_pt) else {
        return (0.0, 0.0);
    };
    let mut writer = Writer::default();
    // It uses the files of its fonts, so it goes before the writer.
    let layout = writer.set(text, setting).1;
    (layout.width / px_per_pt, layout.height / px_per_pt)
}

impl Writer {
    fn set(&mut self, text: &str, setting: Setting) -> (&mut TextSystem, Rc<BrokenParagraph>) {
        let system = self.0.get_or_insert_with(|| {
            let fonts = FontConfig::new()
                .fonts(&[FONT_SEMIBOLD, FONT_MONO_MEDIUM])
                .families("IBM Plex Sans", "IBM Plex Mono");
            TextSystem::with_config(fonts)
        });
        system.begin_frame();
        let family = if setting.mono {
            Family::Mono
        } else {
            Family::Sans
        };
        let style = TextStyle::new(setting.size, 600.0)
            .lh(setting.line)
            .family(family);
        let mut set = |room: Option<f32>| {
            let options = match room {
                // A word that is wider than all the room goes on below as well.
                Some(_) => RichLayoutOptions::new().wrap_anywhere(),
                // With that, Rune would leave out letters of a very long line.
                None => RichLayoutOptions::new(),
            };
            system.layout_rich_with(text, &[], style, setting.unit, room, options)
        };
        let mut layout = set(None);
        let room = setting.wrap.map(|wrap| wrap * setting.unit);
        if let Some(room) = room.filter(|room| layout.width > *room) {
            layout = set(Some(room));
            // Lines that are read from the right begin at the far end of the room, and the box
            // around them is as wide as the widest of them.
            layout = set(Some(layout.width.ceil().min(room)));
        }
        (system, layout)
    }

    /// Set `text`, and draw what of it is in `visible`, seen from the top left corner of its box.
    pub fn write(&mut self, text: &str, setting: Setting, color: Rgba8, visible: Area) -> Written {
        let (system, layout) = self.set(text, setting);
        // Light text would look thin on dark and dark text heavy on light without it.
        let fill = [color.r, color.g, color.b, 255].map(|channel| f32::from(channel) / 255.0);
        let gamma = system.coverage_exponent(fill);
        let shares: [u8; 256] =
            std::array::from_fn(|share| ((share as f32 / 255.0).powf(gamma) * 255.0).round() as u8);
        // Letters reach out of their line, though not by as much as another one.
        let line = setting.line * setting.unit;
        let columns = visible.x0 as f32 - line..visible.x1 as f32 + line;
        let row = |y: i32| (y as f32 / line).clamp(0.0, layout.len() as f32) as usize;
        let mut glyphs = Vec::new();
        for line in row(visible.y0).saturating_sub(1)..(row(visible.y1) + 2).min(layout.len()) {
            let quads = line_of(system, &layout, line, columns.clone());
            glyphs.extend(quads.iter().filter_map(|quad| glyph(system, quad, &shares)));
        }
        Written {
            width: layout.width,
            height: layout.height,
            glyphs,
        }
    }
}

fn line_of(
    system: &mut TextSystem,
    layout: &BrokenParagraph,
    line: usize,
    columns: Range<f32>,
) -> Vec<GlyphQuad> {
    let mut quads = Vec::new();
    let emit = |system: &mut TextSystem, quads: &mut Vec<GlyphQuad>| {
        let (lines, columns) = (line..line + 1, columns.clone());
        system.glyphs_in_lines_in_x(layout, lines, [0.0; 2], 1.0, false, columns, quads);
    };
    emit(system, &mut quads);
    if system.atlas.missed_this_frame() {
        // The glyphs of the lines before have left no room for all of these.
        system.release_masks();
        quads.clear();
        emit(system, &mut quads);
    }
    system.atlas.flush_all_fills_on_cpu();
    quads
}

fn glyph(system: &TextSystem, quad: &GlyphQuad, shares: &[u8; 256]) -> Option<Glyph> {
    let [x, y, width, height] = quad.rect.map(|side| side.round() as i32);
    let area = Area::new(x, y, x + width, y + height);
    let ink = if quad.color != 0 {
        let pixels = |_, _, rgba: &[u8]| rgba.as_chunks::<4>().0.to_vec();
        let picture = system.color_glyph(quad.color).with_rgba(pixels)?;
        if picture.len() != area.width() * area.height() {
            return None;
        }
        Ink::Picture(picture)
    } else {
        let page = system.atlas.page_data(quad.atlas_page())?;
        let [across, down] = quad.atlas_uv().map(|place| place as usize);
        let mut ink = Vec::with_capacity(area.width() * area.height());
        for row in down..down + area.height() {
            let row = page.get(row * ATLAS_SIZE as usize + across..)?;
            ink.extend(
                row.get(..area.width())?
                    .iter()
                    .map(|share| shares[usize::from(*share)]),
            );
        }
        Ink::Shares(ink)
    };
    Some(Glyph { area, ink })
}

impl Written {
    /// All the pixels it is in, from the top left corner of its box.
    pub fn area(&self) -> Area {
        let glyphs = self.glyphs.iter().map(|glyph| glyph.area);
        glyphs.fold(Area::default(), Area::joined)
    }

    /// Put it over `canvas` with the top left corner of its box at `x`, `y`.
    pub fn paint(&self, canvas: &mut Canvas<'_>, x: i32, y: i32, color: Rgba8) {
        let (ink, alpha) = ([color.r, color.g, color.b], u32::from(color.a));
        for glyph in &self.glyphs {
            let area = glyph.area.moved(x, y);
            let part = area.and(canvas.area);
            for y in part.y0..part.y1 {
                let start = (y - area.y0) as usize * area.width();
                let row =
                    start + (part.x0 - area.x0) as usize..start + (part.x1 - area.x0) as usize;
                let pixels = canvas.row_mut(y, part.x0, part.x1).iter_mut();
                match &glyph.ink {
                    Ink::Shares(shares) => {
                        for (pixel, share) in pixels.zip(&shares[row]) {
                            over(pixel, ink, alpha * u32::from(*share));
                        }
                    }
                    Ink::Picture(picture) => {
                        for (pixel, [r, g, b, a]) in pixels.zip(&picture[row]) {
                            over(pixel, [*r, *g, *b], alpha * u32::from(*a));
                        }
                    }
                }
            }
        }
    }
}
