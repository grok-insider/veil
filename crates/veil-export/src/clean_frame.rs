//! The card a picture can be presented on.

use veil_core::{CaptureFrame, CleanFrameStyle, PhysicalRect, Pt, RectF};

use crate::area::{Area, Canvas};
use crate::blend::{WHOLE, over};

/// `picture` with a margin, round corners and a shadow, as `style` says. A point of the style is
/// `unit` pixels, so with half of it the same frame goes around a picture of half the size.
pub fn clean_frame(picture: &CaptureFrame, style: &CleanFrameStyle, unit: f32) -> CaptureFrame {
    let card = Card::new((picture.width, picture.height), style, unit);
    let margin = card.margin as usize;
    let (across, down) = (picture.width as usize, picture.height as usize);
    let width = across + margin * 2;
    let mut out = CaptureFrame::blank(width as u32, (down + margin * 2) as u32);
    if across == 0 || down == 0 {
        return out;
    }
    let pixels = picture.rgba.as_chunks::<4>().0;
    let opaque = pixels.iter().all(|pixel| pixel[3] == 255);
    let place = |at: usize| at as f32 + 0.5 - card.margin;
    // What is not next to a corner or to the edge is only copied.
    let edge = (card.edge() as usize).min(across);
    let rows = out.rgba.as_chunks_mut::<4>().0.chunks_exact_mut(width);
    for (row, out) in rows.enumerate() {
        let y = place(row);
        let picture = row
            .checked_sub(margin)
            .and_then(|row| pixels.chunks_exact(across).nth(row));
        let mut draw = |columns: std::ops::Range<usize>| {
            for (at, out) in columns.clone().zip(&mut out[columns]) {
                let x = place(at);
                *out = card.behind(x, y);
                let shown = picture.and_then(|row| row.get(at.checked_sub(margin)?));
                if let Some(&[r, g, b, a]) = shown {
                    let (share, rim) = card.shares(x, y);
                    over(out, [r, g, b], share * u32::from(a));
                    over(out, card.line, rim);
                }
            }
        };
        match picture {
            Some(picture) if opaque && card.is_straight(y) && edge * 2 < across => {
                draw(0..margin + edge);
                draw(margin + across - edge..width);
                out[margin + edge..margin + across - edge]
                    .copy_from_slice(&picture[edge..across - edge]);
            }
            _ => draw(0..width),
        }
    }
    out
}

/// What [`clean_frame`] puts around a picture, over its corners and in its gaps, for a screen that
/// shows the picture already: a few parts with their places. The picture is made of `regions`, which
/// keep their places. The parts leave it out, and what is not in `visible`, which like the places is
/// in pixels from the corner of the picture.
///
/// Where nothing is behind the card, `veil` is how much darker, up to 1, the screen is there.
pub fn frame_around(
    regions: &[PhysicalRect],
    style: &CleanFrameStyle,
    unit: f32,
    visible: RectF,
    veil: f32,
) -> Vec<(Pt, CaptureFrame)> {
    let regions = regions.iter().map(|region| Area::from(*region));
    let around = regions.clone().fold(Area::default(), Area::joined);
    if around.is_empty() {
        return Vec::new();
    }
    let regions: Vec<_> = regions
        .map(|region| region.moved(-around.x0, -around.y0))
        .collect();
    let picture = around.moved(-around.x0, -around.y0);
    let gaps = picture.without_all(&regions);
    let size = (picture.width() as u32, picture.height() as u32);
    let card = Card::new(size, style, unit);
    let framed = picture.grown(card.margin as i32);
    let middle = picture.grown(-card.edge());
    let visible = Area::around(visible);
    let open = gaps.iter().map(|gap| gap.and(middle).and(visible));
    let parts = framed
        .and(visible)
        .without(middle)
        .chain(open.filter(|part| !part.is_empty()));
    let drawn = parts.map(|part| {
        let gaps: Vec<_> = gaps.iter().filter(|gap| gap.touches(part)).collect();
        let mut frame = CaptureFrame::blank(part.width() as u32, part.height() as u32);
        let mut canvas = Canvas::new(part, frame.rgba.as_chunks_mut().0);
        for y in part.y0..part.y1 {
            let row = canvas.row_mut(y, part.x0, part.x1);
            for (at, pixel) in (part.x0..).zip(row) {
                let here = Area::new(at, y, at + 1, y + 1);
                let (x, y) = (at as f32 + 0.5, y as f32 + 0.5);
                *pixel = if !picture.holds(here) {
                    card.behind(x, y)
                } else if gaps.iter().any(|gap| gap.holds(here)) {
                    card.without_a_picture(x, y)
                } else {
                    card.over_a_picture(x, y, veil)
                };
            }
        }
        (Pt::new(part.x0 as f32, part.y0 as f32), frame)
    });
    drawn.collect()
}

/// Everything in pixels, from the top left corner of the picture.
struct Card {
    width: f32,
    height: f32,
    margin: f32,
    radius: f32,
    /// How far the shadow reaches, and how much lower than the card it is.
    shadow: Option<(f32, f32)>,
    /// The colours in the top left and in the bottom right corner.
    ground: Option<[[f32; 3]; 2]>,
    /// The thin line along the edge, which tells the card from a ground of the same colour.
    line: [u8; 3],
    rim: f32,
}

impl Card {
    fn new(size: (u32, u32), style: &CleanFrameStyle, unit: f32) -> Self {
        let (width, height) = (size.0 as f32, size.1 as f32);
        let margin = style.padding.clamp(8, 128) as f32;
        let ground = style
            .ground()
            .map(|ends| ends.map(|color| [color.r, color.g, color.b].map(f32::from)));
        let light = ground.is_some_and(|[from, to]| {
            let luma = |[r, g, b]: [f32; 3]| 0.299 * r + 0.587 * g + 0.114 * b;
            luma(from) + luma(to) > 320.0
        });
        Self {
            width,
            height,
            margin: style.margin(unit),
            radius: (style.corner_radius as f32 * unit).min(width.min(height) * 0.25),
            shadow: style.shadow.then(|| {
                let (reach, lower) = (margin * 0.55, margin * 0.18);
                (reach.clamp(6.0, 24.0) * unit, lower.clamp(2.0, 8.0) * unit)
            }),
            ground,
            line: if light { [0; 3] } else { [255; 3] },
            rim: unit.max(1.0),
        }
    }

    /// How far into the picture its corners and the line along its edge are.
    fn edge(&self) -> i32 {
        self.radius.max(self.rim).ceil() as i32 + 1
    }

    /// Whether there is no corner at this height.
    fn is_straight(&self, y: f32) -> bool {
        let end = self.radius.max(self.rim) + 1.0;
        y > end && y < self.height - end
    }

    /// How far a place is outside of the card, or, less than 0, inside.
    fn away(&self, x: f32, y: f32) -> f32 {
        let across = (x - self.width * 0.5).abs() - self.width * 0.5 + self.radius;
        let down = (y - self.height * 0.5).abs() - self.height * 0.5 + self.radius;
        // Only next to a corner there is a root to take, which costs more than all the rest.
        let outside = if across > 0.0 && down > 0.0 {
            across.hypot(down)
        } else {
            across.max(down).max(0.0)
        };
        outside + across.max(down).min(0.0) - self.radius
    }

    /// How much of a pixel the card takes, in 255ths, and how strong the line along its edge is.
    fn shares(&self, x: f32, y: f32) -> (u32, u32) {
        let away = self.away(x, y);
        let share = (0.5 - away).clamp(0.0, 1.0);
        let rim = (away + self.rim + 0.5).clamp(0.0, 1.0) * share;
        (
            (share * 255.0).round() as u32,
            (rim * 0.12 * WHOLE as f32) as u32,
        )
    }

    /// The ground with the shadow of the card on it.
    fn behind(&self, x: f32, y: f32) -> [u8; 4] {
        let shadow = self.shadow.map_or(0.0, |(reach, lower)| {
            (1.0 - self.away(x, y - lower) / reach)
                .clamp(0.0, 1.0)
                .powi(2)
        });
        let Some([from, to]) = self.ground else {
            return [0, 0, 0, (shadow * 0.45 * 255.0).round() as u8];
        };
        let along = |at: f32, length: f32| (at + self.margin) / (length + self.margin * 2.0);
        let part = along(x, self.width) * 0.65 + along(y, self.height) * 0.35;
        let light = 1.0 - shadow * 0.52;
        let channel = |at: usize| ((from[at] + (to[at] - from[at]) * part) * light + 0.5) as u8;
        [channel(0), channel(1), channel(2), 255]
    }

    /// What there is of the card where it shows no picture.
    fn without_a_picture(&self, x: f32, y: f32) -> [u8; 4] {
        let mut pixel = self.behind(x, y);
        over(&mut pixel, self.line, self.shares(x, y).1);
        pixel
    }

    /// What has to be put on a picture to have the frame there.
    fn over_a_picture(&self, x: f32, y: f32, veil: f32) -> [u8; 4] {
        let [r, g, b, behind] = self.behind(x, y);
        let (share, rim) = self.shares(x, y);
        let (share, rim) = (share as f32 / 255.0, rim as f32 / WHOLE as f32);
        // The corner that is cut off is as dark as what is next to it.
        let behind = 1.0 - (1.0 - f32::from(behind) / 255.0) * (1.0 - veil);
        let ground = (1.0 - rim) * (1.0 - share) * behind;
        let alpha = ground + rim;
        if alpha <= 0.0 {
            return [0; 4];
        }
        let mixed = |ground_part: u8, line: u8| {
            let sum = f32::from(ground_part) * ground + f32::from(line) * rim;
            (sum / alpha).round() as u8
        };
        [
            mixed(r, self.line[0]),
            mixed(g, self.line[1]),
            mixed(b, self.line[2]),
            (alpha * 255.0).round() as u8,
        ]
    }
}

#[cfg(test)]
mod tests {
    use veil_core::{FramePreset, Rgba8};

    use super::*;

    fn picture(width: u32, height: u32) -> CaptureFrame {
        let pixel = |at: u32| [(at % width) as u8, (at / width) as u8, 200, 255];
        let rgba: Vec<_> = (0..width * height).flat_map(pixel).collect();
        CaptureFrame::new(width, height, rgba).unwrap()
    }

    fn custom(padding: u32) -> CleanFrameStyle {
        CleanFrameStyle {
            preset: FramePreset::Custom,
            custom_color: Rgba8::rgb(200, 40, 40),
            custom_color_to: Some(Rgba8::rgb(20, 40, 220)),
            padding,
            corner_radius: 8,
            shadow: true,
        }
    }

    #[test]
    fn the_picture_is_in_the_middle_and_as_it_was() {
        let picture = picture(120, 90);
        for (padding, unit, margin) in [(32, 1.0, 32), (48, 1.0, 48), (32, 1.5, 48), (32, 0.25, 8)]
        {
            let out = clean_frame(&picture, &custom(padding), unit);
            assert_eq!((out.width, out.height), (120 + margin * 2, 90 + margin * 2));
            for (x, y) in [(20, 20), (60, 3), (3, 45), (99, 70)] {
                assert_eq!(out.sample(margin + x, margin + y), picture.sample(x, y));
            }
        }
    }

    #[test]
    fn a_frame_of_half_the_size_looks_the_same() {
        let small = clean_frame(&picture(120, 90), &custom(32), 1.0);
        let large = clean_frame(&picture(240, 180), &custom(32), 2.0);
        let shrunk = large.shrunk(small.width, small.height);
        // The pictures themselves have other pixels.
        let margin = (0..small.height).flat_map(|y| (0..small.width).map(move |x| (x, y)));
        for (x, y) in margin.filter(|(x, y)| !((31..153).contains(x) && (31..123).contains(y))) {
            let (one, other) = (small.sample(x, y), shrunk.sample(x, y));
            let apart = one.r.abs_diff(other.r).max(one.b.abs_diff(other.b));
            assert!(apart <= 3, "{one:?} and {other:?} at {x},{y}");
        }
    }

    #[test]
    fn a_custom_ground_goes_from_one_colour_to_the_other() {
        let style = CleanFrameStyle {
            shadow: false,
            ..custom(32)
        };
        let out = clean_frame(&picture(100, 100), &style, 1.0);
        let (first, last) = (out.sample(0, 0), out.sample(163, 163));
        assert!(first.r >= 198 && first.b <= 42, "{first:?}");
        assert!(last.r <= 22 && last.b >= 218, "{last:?}");
        let plain = CleanFrameStyle {
            custom_color_to: None,
            ..style
        };
        let last = clean_frame(&picture(100, 100), &plain, 1.0).sample(163, 163);
        assert!((186..=188).contains(&last.r), "{last:?}");
    }

    #[test]
    fn a_clear_ground_has_only_the_shadow() {
        let style = CleanFrameStyle {
            preset: FramePreset::None,
            ..custom(32)
        };
        let out = clean_frame(&picture(100, 100), &style, 1.0);
        assert_eq!(out.sample(0, 0).a, 0);
        let below = out.sample(82, 135);
        assert!(below.a > 60 && below.a < 120 && below.r == 0, "{below:?}");
        // The corner that is cut off shows what is behind the card, not a hole in the shadow.
        let corner = out.sample(131, 131);
        assert!(corner.a > 60, "{corner:?}");
    }

    const EVERYTHING: RectF = RectF {
        x: -1000.0,
        y: -1000.0,
        w: 9000.0,
        h: 9000.0,
    };

    /// Puts what goes around a picture on a screen with the picture and nothing else. It is made of
    /// `regions`, and in between it is clear.
    fn on_screen(
        picture: &CaptureFrame,
        regions: &[PhysicalRect],
        style: &CleanFrameStyle,
        unit: f32,
    ) -> CaptureFrame {
        let margin = Card::new((picture.width, picture.height), style, unit).margin as u32;
        let (width, height) = (picture.width + margin * 2, picture.height + margin * 2);
        let mut screen = CaptureFrame::blank(width, height);
        let area = Area::sized(width, height);
        let mut canvas = Canvas::new(area, screen.rgba.as_chunks_mut().0);
        let at = Area::sized(picture.width, picture.height).moved(margin as i32, margin as i32);
        canvas.put(area, at, picture.rgba.as_chunks().0, 255);
        for (place, part) in frame_around(regions, style, unit, EVERYTHING, 0.0) {
            let (x, y) = (
                place.x as i32 + margin as i32,
                place.y as i32 + margin as i32,
            );
            let at = Area::sized(part.width, part.height).moved(x, y);
            assert!(area.holds(at));
            canvas.put(area, at, part.rgba.as_chunks().0, 255);
        }
        screen
    }

    #[test]
    fn the_frame_on_the_screen_is_the_one_in_the_file() {
        // One region, and two or three that leave a part of the picture clear.
        let whole = [PhysicalRect::new(0, 0, 120, 90)];
        let apart = [
            PhysicalRect::new(0, 0, 50, 90),
            PhysicalRect::new(90, 30, 30, 40),
        ];
        let corners = [
            PhysicalRect::new(0, 0, 40, 30),
            PhysicalRect::new(30, 20, 40, 40),
            PhysicalRect::new(80, 60, 40, 30),
        ];
        for (style, unit) in [(custom(32), 1.0), (custom(16), 1.5), (custom(48), 0.5)] {
            for regions in [&whole[..], &apart, &corners] {
                let mut picture = picture(120, 90);
                let gaps = Area::sized(120, 90);
                let regions_in_it: Vec<_> = regions.iter().map(|it| Area::from(*it)).collect();
                let mut canvas = Canvas::new(gaps, picture.rgba.as_chunks_mut().0);
                for gap in gaps.without_all(&regions_in_it) {
                    canvas.fill(gap, [0; 4]);
                }
                let (file, screen) = (
                    clean_frame(&picture, &style, unit),
                    on_screen(&picture, regions, &style, unit),
                );
                assert_eq!((screen.width, screen.height), (file.width, file.height));
                let pixels = file.rgba.iter().zip(screen.rgba.iter());
                let furthest = pixels.map(|(one, other)| one.abs_diff(*other)).max();
                assert!(furthest <= Some(1), "{furthest:?} at {unit}, {regions:?}");
            }
        }
    }

    #[test]
    fn where_the_regions_are_makes_no_difference() {
        let (near, far) = (
            [
                PhysicalRect::new(0, 0, 50, 90),
                PhysicalRect::new(90, 30, 30, 40),
            ],
            [
                PhysicalRect::new(700, 400, 50, 90),
                PhysicalRect::new(790, 430, 30, 40),
            ],
        );
        let parts = |regions: &[PhysicalRect], style: &CleanFrameStyle| {
            frame_around(regions, style, 1.0, EVERYTHING, 0.48)
        };
        let (near_parts, far_parts) = (parts(&near, &custom(32)), parts(&far, &custom(32)));
        assert_eq!(near_parts.len(), far_parts.len());
        for ((at, one), (there, other)) in near_parts.iter().zip(&far_parts) {
            assert_eq!((at, &one.rgba[..]), (there, &other.rgba[..]));
        }

        // Without a ground there is only the shadow between them, on a screen that is dark there.
        let clear = CleanFrameStyle {
            preset: FramePreset::None,
            ..custom(32)
        };
        let middle = Pt::new(70.0, 50.0);
        let parts = parts(&far, &clear);
        let between = parts.iter().find_map(|(at, part)| {
            let (x, y) = (middle.x - at.x, middle.y - at.y);
            let inside = x >= 0.0 && y >= 0.0 && x < part.width as f32 && y < part.height as f32;
            inside.then(|| part.sample(x as u32, y as u32))
        });
        assert_eq!(between, Some(Rgba8::new(0, 0, 0, 115)));
    }

    #[test]
    fn only_what_is_visible_of_a_frame_is_drawn() {
        let style = custom(32);
        let regions = [PhysicalRect::new(0, 0, 400, 300)];
        let parts = |visible| frame_around(&regions, &style, 1.0, visible, 0.0);
        assert_eq!(parts(RectF::new(0.0, 0.0, 400.0, 300.0)).len(), 4);
        let area = |parts: Vec<(Pt, CaptureFrame)>| -> u32 {
            parts.iter().map(|(_, part)| part.width * part.height).sum()
        };
        // Without the picture, but with its corners and its edge.
        let all = area(parts(RectF::new(-500.0, -500.0, 5000.0, 5000.0)));
        assert_eq!(all, 464 * 364 - (400 - 18) * (300 - 18));
        assert_eq!(area(parts(RectF::new(100.0, -20.0, 50.0, 20.0))), 50 * 20);
        assert!(parts(RectF::new(100.0, 100.0, 50.0, 20.0)).is_empty());
        let corner = RectF::new(0.0, 0.0, 9.0, 9.0);
        assert!(frame_around(&[], &style, 1.0, corner, 0.0).is_empty());
    }

    #[test]
    fn corners_without_a_ground_are_as_dark_as_the_screen_next_to_them() {
        let style = CleanFrameStyle {
            preset: FramePreset::None,
            shadow: false,
            ..custom(32)
        };
        let regions = [PhysicalRect::new(0, 0, 100, 100)];
        let corner = RectF::new(0.0, 0.0, 9.0, 9.0);
        let parts = frame_around(&regions, &style, 1.0, corner, 0.48);
        let [(place, corner)] = &parts[..] else {
            panic!("{} parts", parts.len());
        };
        assert_eq!(*place, Pt::default());
        assert_eq!(corner.sample(0, 0), Rgba8::new(0, 0, 0, 122));
        assert_eq!(corner.sample(8, 8).a, 0);
    }

    #[test]
    fn what_can_be_seen_through_shows_the_ground() {
        let clear = CaptureFrame::blank(60, 60);
        let out = clean_frame(&clear, &custom(16), 1.0);
        assert!(
            out.rgba
                .as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| pixel[3] == 255)
        );
        assert!(out.sample(46, 46).b > 40);
        clean_frame(&CaptureFrame::blank(0, 0), &custom(16), 1.0);
        clean_frame(&CaptureFrame::blank(1, 1), &custom(16), 3.0);
    }
}
