//! Attacks on exported pictures, by somebody who has the file and wants to know what was hidden.

use std::collections::HashSet;
use std::sync::Arc;

use veil_core::{
    Annotation, CaptureFrame, Document, MultiLayout, PhysicalRect, Pt, RectF, RedactKind, Rgba8,
    TextBg,
};
use veil_export::render_document;

/// Numbers without a pattern, the same ones every time.
struct Dice(u64);

impl Dice {
    fn below(&mut self, most: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % most
    }

    fn digits(&mut self, count: usize) -> String {
        (0..count)
            .map(|_| char::from(b'0' + self.below(10) as u8))
            .collect()
    }

    fn picture(&mut self, width: u32, height: u32) -> Arc<CaptureFrame> {
        let pixel = |_| {
            let bytes = self.below(1 << 24).to_le_bytes();
            [bytes[0], bytes[1], bytes[2], 255]
        };
        let rgba: Vec<_> = (0..width * height).flat_map(pixel).collect();
        Arc::new(CaptureFrame::new(width, height, rgba).unwrap())
    }
}

fn flat(width: u32, height: u32, pixel: [u8; 4]) -> Arc<CaptureFrame> {
    let rgba = pixel.repeat((width * height) as usize);
    Arc::new(CaptureFrame::new(width, height, rgba).unwrap())
}

/// Something in the way of a wallpaper, that whoever attacks knows to the pixel.
fn wallpaper(width: u32, height: u32) -> Arc<CaptureFrame> {
    let pixel = |at: u32| {
        let (x, y) = (at % width, at / width);
        [
            (90 + x / 3 + (x * y) % 13) as u8,
            (60 + y + (x ^ y) % 9) as u8,
            (200 - (x / 6).min(150) + (x * 7 + y * 3) % 17) as u8,
            255,
        ]
    };
    let rgba: Vec<_> = (0..width * height).flat_map(pixel).collect();
    Arc::new(CaptureFrame::new(width, height, rgba).unwrap())
}

fn whole(frame: &Arc<CaptureFrame>) -> Document {
    Document::new(
        Arc::clone(frame),
        PhysicalRect::new(0, 0, frame.width, frame.height),
    )
}

fn redact(rect: RectF, kind: RedactKind) -> Annotation {
    Annotation::Redact {
        rect,
        kind,
        inverse: false,
    }
}

/// The weakest of their kind, and stronger ones.
const KINDS: [RedactKind; 4] = [
    RedactKind::Pixelate { block_px: 2 },
    RedactKind::Pixelate { block_px: 12 },
    RedactKind::Blur { radius: 1 },
    RedactKind::Blur { radius: 10 },
];

/// How much there is around a secret on each side.
const MARGIN: u32 = 3;

/// Whoever knows how a secret was drawn can draw all that it could be, redact them the same way
/// and compare. That finds nothing when they all end up as the same picture. `secret` draws one
/// with a margin.
fn assert_all_look_the_same(what: &str, mut secret: impl FnMut() -> CaptureFrame) {
    let secrets: Vec<_> = (0..30).map(|_| Arc::new(secret())).collect();
    let (width, height) = (secrets[0].width, secrets[0].height);
    let hidden = PhysicalRect::new(MARGIN, MARGIN, width - 2 * MARGIN, height - 2 * MARGIN);
    for kind in KINDS {
        // Without the margin there is nothing but the secret itself to take a colour from.
        for crop in [PhysicalRect::new(0, 0, width, height), hidden] {
            let hide = |secret: &Arc<CaptureFrame>| {
                let mut doc = Document::new(Arc::clone(secret), crop);
                doc.push(redact(hidden.into(), kind));
                let (x, y) = (hidden.x - crop.x, hidden.y - crop.y);
                let part = PhysicalRect::new(x, y, hidden.width, hidden.height);
                let out = render_document(&doc).unwrap().crop(part);
                out.unwrap().rgba.to_vec()
            };
            let pictures: HashSet<_> = secrets.iter().map(hide).collect();
            assert!(
                pictures.len() == 1,
                "{what} under {kind:?} in {crop:?}: {} pictures for {} secrets",
                pictures.len(),
                secrets.len()
            );
        }
    }
}

#[test]
fn a_hidden_number_could_be_any_other() {
    let mut dice = Dice(0x9e37_79b9_7f4a_7c15);
    for size in [9.0f32, 12.0, 30.0, 130.0] {
        for count in [4, 12] {
            // As high as the digits, so that nothing around them evens them out.
            let width = (size * 0.62 * count as f32) as u32 + 4 + 2 * MARGIN;
            let height = (size * 0.75) as u32 + 2 * MARGIN;
            let (dark, light) = (Rgba8::rgb(31, 35, 40), Rgba8::rgb(236, 239, 244));
            for (what, ground, color) in [
                ("dark", flat(width, height, [246, 248, 250, 255]), dark),
                ("light", flat(width, height, [20, 24, 32, 255]), light),
                ("wallpaper", wallpaper(width, height), dark),
            ] {
                assert_all_look_the_same(&format!("{count} digits of {size} px, {what}"), || {
                    let mut doc = whole(&ground);
                    doc.push(Annotation::Text {
                        pos: Pt::new(MARGIN as f32 + 2.0, MARGIN as f32 - size * 0.25),
                        text: dice.digits(count),
                        color,
                        size,
                        bg: TextBg::None,
                        mono: false,
                        wrap: None,
                        extent: None,
                    });
                    render_document(&doc).unwrap()
                });
            }
        }
    }
}

/// Square codes, bars as in shops, and letters as heavy as they get.
#[test]
fn a_hidden_code_could_be_any_other() {
    let mut dice = Dice(0x2545_f491_4f6c_dd1d);
    for (across, down, wide, high) in [
        (25, 25, 3, 3),
        (25, 25, 12, 12),
        (95, 1, 5, 60),
        (15, 5, 8, 8),
        (30, 5, 26, 26),
    ] {
        let what = format!("{across} by {down} cells of {wide} by {high} px");
        let (width, height) = (across * wide + 2 * MARGIN, down * high + 2 * MARGIN);
        assert_all_look_the_same(&what, || {
            let mut pixels = vec![[255; 4]; (width * height) as usize];
            for cell in (0..across * down).filter(|_| dice.below(2) == 0) {
                let (x, y) = (cell % across * wide, cell / across * high);
                for row in 0..high {
                    let at = ((MARGIN + y + row) * width + MARGIN + x) as usize;
                    pixels[at..at + wide as usize].fill([20, 20, 20, 255]);
                }
            }
            CaptureFrame::new(width, height, pixels.into_flattened()).unwrap()
        });
    }
}

#[test]
fn no_size_or_strength_leaves_a_pixel_as_it_was() {
    let mut dice = Dice(42);
    let source = dice.picture(100, 100);
    for width in 2..=100 {
        let height = 2 + dice.below(99) as u32;
        for kind in [4, 7, 12, 16, 48].map(|block_px| RedactKind::Pixelate { block_px }) {
            let mut doc = whole(&source);
            doc.push(redact(
                RectF::new(0.0, 0.0, width as f32, height as f32),
                kind,
            ));
            let out = render_document(&doc).unwrap();
            for (x, y) in (0..height).flat_map(|y| (0..width).map(move |x| (x, y))) {
                assert_ne!(
                    out.sample(x, y),
                    source.sample(x, y),
                    "{kind:?} on {width}x{height} at {x},{y}"
                );
            }
        }
    }
}

#[test]
fn smart_erase_over_everything_leaves_nothing() {
    let source = Dice(7).picture(100, 60);
    let regions = [
        PhysicalRect::new(5, 5, 40, 30),
        PhysicalRect::new(50, 20, 45, 35),
    ];
    for layout in [
        MultiLayout::Spatial,
        MultiLayout::StackHorizontal,
        MultiLayout::StackVertical,
    ] {
        for beyond in [0.0, 25.0] {
            let mut doc = Document::new(Arc::clone(&source), regions[0]);
            doc.extra_crops.push(regions[1]);
            doc.multi_layout = layout;
            for region in regions {
                doc.push(Annotation::SmartErase {
                    rect: RectF::new(
                        region.x as f32 - beyond,
                        region.y as f32 - beyond,
                        region.width as f32 + 2.0 * beyond,
                        region.height as f32 + 2.0 * beyond,
                    ),
                });
            }
            let out = render_document(&doc).unwrap();
            let left: HashSet<_> = source.rgba.as_chunks::<4>().0.iter().collect();
            let found = out
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|pixel| left.contains(pixel))
                .count();
            assert_eq!(found, 0, "{layout:?}, {beyond} px beyond the regions");
        }
    }
}

/// Fill a rectangle with other colours every time.
fn scribble(frame: &CaptureFrame, rect: PhysicalRect, dice: &mut Dice) -> Arc<CaptureFrame> {
    let mut frame = frame.clone();
    for y in rect.y..rect.y + rect.height {
        for x in rect.x..rect.x + rect.width {
            let at = (y * frame.width + x) as usize * 4;
            frame.rgba[at..at + 3].copy_from_slice(&dice.below(1 << 24).to_le_bytes()[..3]);
        }
    }
    Arc::new(frame)
}

/// The same surroundings give the same picture, whatever was there.
#[test]
fn smart_erase_does_not_look_at_what_it_takes_away() {
    let hole = PhysicalRect::new(30, 20, 40, 25);
    let mut dice = Dice(99);
    let ground = wallpaper(120, 80);
    let pictures: HashSet<_> = (0..8)
        .map(|_| {
            let mut doc = whole(&scribble(&ground, hole, &mut dice));
            doc.push(Annotation::SmartErase { rect: hole.into() });
            render_document(&doc).unwrap().rgba.to_vec()
        })
        .collect();
    assert_eq!(pictures.len(), 1);
}

/// What is hidden next to it does not run into the place that is filled.
#[test]
fn smart_erase_does_not_show_what_is_under_a_redaction() {
    let secret = PhysicalRect::new(30, 20, 40, 25);
    let black = RedactKind::Solid {
        color: Rgba8::rgb(0, 0, 0),
    };
    let ground = wallpaper(120, 80);
    let all_but = Annotation::Redact {
        rect: RectF::new(70.0, 0.0, 50.0, 80.0),
        kind: black,
        inverse: true,
    };
    for hidden in [redact(secret.into(), black), all_but] {
        for erase in [
            RectF::new(70.0, 20.0, 20.0, 25.0),
            RectF::new(70.0, 10.0, 30.0, 30.0),
        ] {
            let mut dice = Dice(99);
            let mut pictures = HashSet::new();
            for _ in 0..4 {
                let frame = scribble(&ground, secret, &mut dice);
                for hidden_first in [false, true] {
                    let mut doc = whole(&frame);
                    let mut layers = vec![Annotation::SmartErase { rect: erase }, hidden.clone()];
                    if hidden_first {
                        layers.reverse();
                    }
                    layers.into_iter().for_each(|layer| doc.push(layer));
                    pictures.insert(render_document(&doc).unwrap().rgba.to_vec());
                }
            }
            assert_eq!(pictures.len(), 1, "{erase:?} next to {hidden:?}");
        }
    }
}
