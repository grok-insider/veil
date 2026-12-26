//! The screen shows parts of what goes into the file, so a part has to be the same as in the
//! whole, whatever is on it and whatever was drawn before.

use std::sync::Arc;

use veil_core::{
    Annotation, CaptureFrame, Document, FillStyle, ImageTransform, MultiLayout, PALETTE_6,
    PhysicalRect, Pt, RectF, RedactKind, Rgba8, ShapeKind, TextBg,
};
use veil_export::{Renderer, render_document};

/// Numbers without a pattern, the same ones every time.
struct Dice(u64);

impl Dice {
    fn below(&mut self, most: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % most
    }

    fn one_in(&mut self, count: u64) -> bool {
        self.below(count) == 0
    }

    fn between(&mut self, from: f32, to: f32) -> f32 {
        from + (to - from) * self.below(10_000) as f32 / 10_000.0
    }

    fn of<T: Copy>(&mut self, all: &[T]) -> T {
        all[self.below(all.len() as u64) as usize]
    }

    fn picture(&mut self) -> Arc<CaptureFrame> {
        let (width, height) = (1 + self.below(150) as u32, 1 + self.below(110) as u32);
        let (kind, seed) = (self.below(4), self.below(1 << 20) as u32);
        let pixel = |at: u32| {
            let (x, y) = (at % width, at / width);
            let rough = (at ^ seed).wrapping_mul(0x9e37_79b1) >> 8;
            match kind {
                0 => [240, 242, 245, 255],
                1 => [(x * 2 + seed) as u8, (y * 3) as u8, (x + y) as u8, 255],
                2 => [rough as u8, (rough >> 8) as u8, (rough >> 16) as u8, 255],
                _ => [200, (x * 5) as u8, 40, ((x / 9 + y / 7) % 3 * 127) as u8],
            }
        };
        let rgba: Vec<_> = (0..width * height).flat_map(pixel).collect();
        Arc::new(CaptureFrame::new(width, height, rgba).unwrap())
    }

    fn part(&mut self, of: PhysicalRect) -> PhysicalRect {
        let (x, y) = (
            self.below(of.width.into()) as u32,
            self.below(of.height.into()) as u32,
        );
        let width = 1 + self.below(u64::from(of.width - x)) as u32;
        let height = 1 + self.below(u64::from(of.height - y)) as u32;
        PhysicalRect::new(of.x + x, of.y + y, width, height)
    }

    fn annotation(&mut self, frame: &CaptureFrame, unit: f32) -> Annotation {
        let (wide, high) = (frame.width as f32, frame.height as f32);
        let point = |dice: &mut Self| {
            Pt::new(
                dice.between(-20.0, wide + 20.0),
                dice.between(-20.0, high + 20.0),
            )
        };
        let mut color = self.of(&PALETTE_6);
        if self.one_in(4) {
            color.a = 120;
        }
        let width = self.of(&[2.0, 3.5, 6.5, 14.0]) * unit;
        let (from, to) = (point(self), point(self));
        let mut rect = RectF::from_points(from, to);
        if self.one_in(2) {
            rect = RectF::new(
                rect.x.round(),
                rect.y.round(),
                rect.w.round(),
                rect.h.round(),
            );
        }
        match self.below(11) {
            0 => Annotation::Arrow {
                from,
                to,
                color,
                width,
                double_headed: self.one_in(2),
                dashed: self.one_in(2),
            },
            1 | 2 => Annotation::Rect {
                rect,
                color,
                width,
                fill: self.of(&[FillStyle::Outline, FillStyle::Tinted, FillStyle::Solid]),
                corner_radius: self.of(&[0.0, 6.0]) * unit,
                dashed: self.one_in(2),
                shape: self.of(&[ShapeKind::Rect, ShapeKind::Ellipse]),
            },
            3 => Annotation::Freehand {
                points: (0..3 + self.below(20)).map(|_| point(self)).collect(),
                color,
                width,
                opacity: 1.0,
            },
            4 => Annotation::Highlighter {
                points: vec![from, to],
                color,
                width: 14.0 * unit,
                opacity: 0.4,
            },
            5 | 6 => Annotation::Redact {
                rect,
                kind: match self.below(3) {
                    0 => RedactKind::Pixelate {
                        block_px: 2 + self.below(20) as u32,
                    },
                    1 => RedactKind::Blur {
                        radius: 1 + self.below(20) as u32,
                    },
                    _ => RedactKind::Solid { color },
                },
                inverse: self.one_in(4),
            },
            7 => Annotation::Text {
                pos: from,
                text: self
                    .of(&["Text", "two\nlines 42", "a\tb", "", "more words on a line"])
                    .into(),
                color,
                size: self.of(&[11.0, 16.0, 40.0]) * unit,
                bg: self.of(&[TextBg::None, TextBg::DarkPill, TextBg::TintedPill]),
                mono: self.one_in(3),
                wrap: self.of(&[None, Some(70.0 * unit)]),
                extent: None,
            },
            8 => match self.below(2) {
                0 => Annotation::Step {
                    pos: from,
                    number: self.below(120) as u32,
                    color,
                    radius: self.between(10.0, 40.0) * unit,
                },
                _ => Annotation::Spotlight {
                    rect,
                    dim_opacity: 0.58,
                },
            },
            9 => Annotation::SmartErase { rect },
            _ => {
                let frame = self.picture();
                if self.one_in(2) {
                    (rect.w, rect.h) = (frame.width as f32, frame.height as f32);
                }
                Annotation::Image {
                    rect,
                    frame,
                    opacity: self.of(&[1.0, 1.0, 0.5]),
                }
            }
        }
    }

    fn document(&mut self) -> Document {
        let frame = self.picture();
        let whole = PhysicalRect::new(0, 0, frame.width, frame.height);
        let unit = self.of(&[1.0, 1.25, 1.5, 2.0]);
        let crop = if self.one_in(3) {
            whole
        } else {
            self.part(whole)
        };
        let mut doc = Document::new(Arc::clone(&frame), crop);
        doc.px_per_pt = unit;
        if self.one_in(3) {
            doc.extra_crops = (0..1 + self.below(2)).map(|_| self.part(whole)).collect();
            doc.multi_layout = self.of(&[
                MultiLayout::Spatial,
                MultiLayout::Spatial,
                MultiLayout::StackHorizontal,
                MultiLayout::StackVertical,
            ]);
        } else if self.one_in(2) {
            doc.transform = ImageTransform {
                quarter_turns: self.below(4) as u8,
                flip_h: self.one_in(2),
            };
        }
        for _ in 0..self.below(9) {
            let annotation = self.annotation(&frame, unit);
            doc.push(annotation);
            let layer = doc.layers.last_mut().unwrap();
            layer.visible = !self.one_in(8);
            layer.opacity = self.of(&[1.0, 1.0, 0.6, 0.0]);
        }
        doc
    }

    /// Something that somebody does to a document.
    fn change(&mut self, doc: &mut Document) {
        let count = doc.layers.len() as u64;
        if count == 0 {
            return;
        }
        let at = self.below(count) as usize;
        match self.below(4) {
            0 => {
                doc.layers.remove(at);
            }
            1 => doc.layers.swap(at, (count - 1) as usize),
            2 => doc.layers[at].visible ^= true,
            _ => doc.layers[at].annotation = self.annotation(&doc.source.clone(), doc.px_per_pt),
        }
    }
}

fn pictures(renderer: &mut Renderer, doc: &Document) -> Vec<CaptureFrame> {
    let pictures = Renderer::pictures(doc).into_iter().enumerate();
    pictures
        .map(|(picture, area)| renderer.area(doc, picture, area).unwrap())
        .collect()
}

#[test]
fn a_part_has_the_pixels_of_the_whole() {
    const DOCUMENTS: usize = 150;
    let mut dice = Dice(0x2545_f491_4f6c_dd1d);
    let mut kept = Renderer::new();
    for number in 0..DOCUMENTS {
        let mut doc = dice.document();
        for _ in 0..3 {
            let whole = pictures(&mut Renderer::new(), &doc);
            if let [only] = &whole[..] {
                assert!(render_document(&doc).unwrap() == *only, "document {number}");
            }
            for (picture, place) in Renderer::pictures(&doc).into_iter().enumerate() {
                let whole = &whole[picture];
                assert_eq!((whole.width, whole.height), (place.width, place.height));
                for _ in 0..3 {
                    let area = dice.part(place);
                    let part = PhysicalRect::new(
                        area.x - place.x,
                        area.y - place.y,
                        area.width,
                        area.height,
                    );
                    let expected = whole.crop(part);
                    for (how, renderer) in [("kept", &mut kept), ("new", &mut Renderer::new())] {
                        assert!(
                            renderer.area(&doc, picture, area) == expected,
                            "document {number}, {how} renderer, {area:?} of {place:?}: {doc:#?}"
                        );
                    }
                }
            }
            assert!(
                pictures(&mut kept, &doc) == whole,
                "document {number}: {doc:#?}"
            );
            dice.change(&mut doc);
        }
    }
}

#[test]
fn nothing_changes_outside_of_the_changed_parts() {
    let mut dice = Dice(0x9e37_79b9_7f4a_7c15);
    let mut renderer = Renderer::new();
    for number in 0..150 {
        let doc = dice.document();
        let mut bare = doc.clone();
        bare.layers.clear();
        assert!(renderer.changed(&bare, 0).is_empty());
        let (drawn, before) = (
            pictures(&mut renderer, &doc),
            pictures(&mut renderer, &bare),
        );
        for (picture, place) in Renderer::pictures(&doc).into_iter().enumerate() {
            let changed = renderer.changed(&doc, picture);
            let inside = |rect: &PhysicalRect, x: u32, y: u32| {
                (rect.x..rect.x + rect.width).contains(&x)
                    && (rect.y..rect.y + rect.height).contains(&y)
            };
            for y in 0..place.height {
                for x in 0..place.width {
                    let (at_x, at_y) = (place.x + x, place.y + y);
                    let count = changed
                        .iter()
                        .filter(|rect| inside(rect, at_x, at_y))
                        .count();
                    let same = drawn[picture].sample(x, y) == before[picture].sample(x, y);
                    assert!(
                        count == 1 || (count == 0 && same),
                        "document {number}, pixel {x},{y} is in {count} parts"
                    );
                }
            }
        }
    }
}

/// The screen shows the capture with these pieces on it, each in its place.
#[test]
fn the_pieces_on_the_capture_make_the_whole() {
    let mut dice = Dice(0x51ed_270b_9f8e_7a2d);
    let mut renderer = Renderer::new();
    for number in 0..100 {
        let doc = dice.document();
        let mut bare = doc.clone();
        bare.layers.clear();
        let side = dice.of(&[16, 50, 64, 512]);
        let whole = pictures(&mut Renderer::new(), &doc);
        let mut shown = pictures(&mut renderer, &bare);
        let pieces = renderer.pieces(&doc, side);
        let places = Renderer::pictures(&doc);
        assert_eq!(pieces.len(), places.len());
        for (picture, (place, pieces)) in places.into_iter().zip(pieces).enumerate() {
            let shown = &mut shown[picture];
            let across = shown.width as usize;
            let squares = |from: u32, size: u32| (from + size).div_ceil(side) - from / side;
            let most = squares(place.x, place.width) * squares(place.y, place.height);
            assert!(pieces.len() <= most as usize);
            for (area, piece) in pieces {
                assert_eq!((piece.width, piece.height), (area.width, area.height));
                assert!(area.width <= side + 2 && area.height <= side + 2);
                let (x, y) = ((area.x - place.x) as usize, (area.y - place.y) as usize);
                let width = area.width as usize;
                let rows = shown.rgba.as_chunks_mut::<4>().0.chunks_exact_mut(across);
                let pixels = piece.rgba.as_chunks::<4>().0.chunks_exact(width);
                for (row, pixels) in rows.skip(y).zip(pixels) {
                    row[x..x + width].copy_from_slice(pixels);
                }
            }
            assert!(*shown == whole[picture], "document {number}: {doc:#?}");
        }
    }
}

/// So that nothing but what changed has to be brought to the screen anew.
#[test]
fn a_change_in_one_place_leaves_the_other_pieces_alone() {
    let frame = Arc::new(CaptureFrame::new(2000, 1200, vec![200; 2000 * 1200 * 4]).unwrap());
    let mut doc = Document::new(frame, PhysicalRect::new(0, 0, 2000, 1200));
    let boxed = |x: f32, y: f32| Annotation::Rect {
        rect: RectF::new(x, y, 300.0, 150.0),
        color: PALETTE_6[0],
        width: 3.0,
        fill: FillStyle::Outline,
        corner_radius: 0.0,
        dashed: false,
        shape: ShapeKind::Rect,
    };
    doc.push(boxed(1500.0, 900.0));
    doc.push(boxed(100.0, 100.0));
    let mut renderer = Renderer::new();
    let mut pieces = |doc: &Document| renderer.pieces(doc, 320).remove(0);
    let before = pieces(&doc);
    doc.layers[1].annotation = boxed(140.0, 120.0);
    let after = pieces(&doc);
    let same = |piece: &&(PhysicalRect, CaptureFrame)| {
        let memory = |piece: &(PhysicalRect, CaptureFrame)| piece.1.rgba.as_ptr();
        before.iter().any(|old| memory(old) == memory(piece))
    };
    let far = |piece: &&(PhysicalRect, CaptureFrame)| piece.0.x > 1000;
    let count = before.iter().filter(far).count();
    assert!(count >= 4, "{count}");
    assert_eq!(after.iter().filter(far).filter(same).count(), count);
    assert!(
        after
            .iter()
            .filter(|piece| !far(piece))
            .any(|piece| !same(&piece))
    );

    // The layers may change places and come back: what they look like together decides.
    doc.layers.swap(0, 1);
    let swapped = pieces(&doc);
    assert!(std::iter::zip(&after, &swapped).all(|(one, other)| one == other));
}

/// Going once around a colour that was never there: a change to a layer shows at once.
#[test]
fn what_is_kept_is_let_go_when_something_below_changes() {
    let frame =
        Arc::new(CaptureFrame::new(200, 120, [250, 250, 250, 255].repeat(200 * 120)).unwrap());
    let mut doc = Document::new(frame, PhysicalRect::new(0, 0, 200, 120));
    let filled = |color| Annotation::Rect {
        rect: RectF::new(20.0, 20.0, 160.0, 80.0),
        color,
        width: 2.0,
        fill: FillStyle::Solid,
        corner_radius: 0.0,
        dashed: false,
        shape: ShapeKind::Rect,
    };
    doc.push(filled(Rgba8::rgb(200, 0, 0)));
    doc.push(Annotation::Redact {
        rect: RectF::new(40.0, 40.0, 60.0, 40.0),
        kind: RedactKind::Pixelate { block_px: 10 },
        inverse: false,
    });
    doc.push(Annotation::SmartErase {
        rect: RectF::new(110.0, 40.0, 40.0, 40.0),
    });
    let mut renderer = Renderer::new();
    for color in [
        Rgba8::rgb(200, 0, 0),
        Rgba8::rgb(0, 0, 200),
        Rgba8::rgb(200, 0, 0),
    ] {
        doc.layers[0].annotation = filled(color);
        let out = renderer.render(&doc).unwrap();
        assert_eq!((out.sample(60, 60), out.sample(130, 60)), (color, color));
    }
}
