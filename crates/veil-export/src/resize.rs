//! Making pictures larger and smaller, as sharp as can be: with Lanczos' filter of three lobes.

use std::f64::consts::PI;
use std::ops::Range;

use veil_core::CaptureFrame;

use crate::area::{Area, Stamp};
use crate::redact::straight;

/// `frame` with `width` by `height` pixels.
pub fn resize_frame_high_quality(frame: &CaptureFrame, width: u32, height: u32) -> CaptureFrame {
    let (width, height) = (width.max(1), height.max(1));
    if (frame.width, frame.height) == (width, height) {
        return frame.clone();
    }
    let mut out = CaptureFrame::blank(width, height);
    if !frame.rgba.is_empty() {
        let whole = Area::sized(width, height);
        resize(frame, width, height, whole, out.rgba.as_chunks_mut().0);
    }
    out
}

/// The pixels in `part` of `frame` made `width` by `height`, which has to have some.
pub(crate) fn resized_part(frame: &CaptureFrame, width: u32, height: u32, part: Area) -> Stamp {
    let mut pixels = vec![[0; 4]; part.width() * part.height()];
    if !frame.rgba.is_empty() && !pixels.is_empty() {
        resize(frame, width, height, part, &mut pixels);
    }
    Stamp { area: part, pixels }
}

/// How the pixels along a side of the result are made of those along a side of the source.
struct Side {
    /// For each of them, where the pixels start that it is made of.
    first: Vec<usize>,
    /// How many these are.
    count: usize,
    /// How much each of them counts, for one pixel of the result after the other.
    shares: Vec<f32>,
}

impl Side {
    /// For the pixels in `part` of a side that goes from `from` to `to` pixels.
    fn new(from: u32, to: u32, part: Range<i32>) -> Self {
        let ratio = f64::from(from) / f64::from(to);
        // Of a larger picture every pixel is to count somewhere.
        let scale = ratio.max(1.0);
        let reach = 3.0 * scale;
        let count = ((reach * 2.0).ceil() as usize + 1).min(from as usize);
        let mut side = Self {
            first: Vec::with_capacity(part.len()),
            count,
            shares: Vec::with_capacity(part.len() * count),
        };
        for place in part {
            let middle = (f64::from(place) + 0.5) * ratio;
            let first = ((middle - reach).max(0.0) as usize).min(from as usize - count);
            let share = |at: usize| lanczos(((first + at) as f64 + 0.5 - middle) / scale);
            let all: f64 = (0..count).map(share).sum();
            side.first.push(first);
            side.shares
                .extend((0..count).map(|at| (share(at) / all) as f32));
        }
        side
    }

    fn shares(&self, at: usize) -> &[f32] {
        &self.shares[at * self.count..][..self.count]
    }
}

fn lanczos(x: f64) -> f64 {
    let wave = |x: f64| {
        if x == 0.0 {
            1.0
        } else {
            (PI * x).sin() / (PI * x)
        }
    };
    if x.abs() < 3.0 {
        wave(x) * wave(x / 3.0)
    } else {
        0.0
    }
}

fn resize(frame: &CaptureFrame, width: u32, height: u32, part: Area, out: &mut [[u8; 4]]) {
    let columns = Side::new(frame.width, width, part.x0..part.x1);
    let rows = Side::new(frame.height, height, part.y0..part.y1);
    let source = frame.rgba.as_chunks::<4>().0;
    let across = part.width();
    // The columns of the source that the result is made of.
    let from = columns.first[0];
    let wide = columns.first[across - 1] + columns.count - from;
    // The last rows of the source, as wide as the result, each in the place that its number has
    // when it is counted around.
    let mut kept = vec![[0.0; 4]; across * rows.count];
    let mut next = 0;
    let mut row = vec![[0.0; 4]; wide];
    let mut sums = vec![[0.0; 4]; across];
    for (y, out) in out.chunks_exact_mut(across).enumerate() {
        let first = rows.first[y];
        for line in next.max(first)..first + rows.count {
            let pixels = &source[line * frame.width as usize + from..];
            for (pixel, from) in row.iter_mut().zip(pixels) {
                *pixel = weighted(*from);
            }
            let kept = &mut kept[line % rows.count * across..][..across];
            for (x, pixel) in kept.iter_mut().enumerate() {
                let pixels = &row[columns.first[x] - from..][..columns.count];
                *pixel = [0.0; 4];
                for (from, share) in pixels.iter().zip(columns.shares(x)) {
                    add(pixel, from, *share);
                }
            }
        }
        next = first + rows.count;
        sums.fill([0.0; 4]);
        for (line, share) in (first..).zip(rows.shares(y)) {
            let kept = &kept[line % rows.count * across..][..across];
            for (sum, pixel) in sums.iter_mut().zip(kept) {
                add(sum, pixel, *share);
            }
        }
        for (pixel, sum) in out.iter_mut().zip(&sums) {
            *pixel = straight(*sum);
        }
    }
}

fn add(sum: &mut [f32; 4], pixel: &[f32; 4], share: f32) {
    for (sum, channel) in sum.iter_mut().zip(pixel) {
        *sum += channel * share;
    }
}

/// A pixel with its colour as strong as it is opaque.
fn weighted([r, g, b, a]: [u8; 4]) -> [f32; 4] {
    let part = f32::from(a) / 255.0;
    [
        f32::from(r) * part,
        f32::from(g) * part,
        f32::from(b) * part,
        f32::from(a),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> CaptureFrame {
        let rgba: Vec<u8> = (0..width * height)
            .flat_map(|at| pixel(at % width, at / width))
            .collect();
        CaptureFrame::new(width, height, rgba).unwrap()
    }

    /// Smooth, with sharp letters of a kind on it.
    fn varied(x: u32, y: u32) -> [u8; 4] {
        if (x / 3 + y / 5).is_multiple_of(7) {
            [250, 240, 30, 255]
        } else {
            [(x * 3 % 200) as u8, (y * 2 % 220) as u8, (x + y) as u8, 255]
        }
    }

    #[test]
    fn the_result_is_that_of_the_known_filter() {
        use image::imageops::{FilterType, resize};
        let frame = picture(97, 61, varied);
        let source = image::RgbaImage::from_raw(97, 61, frame.rgba.to_vec()).unwrap();
        for (width, height) in [(48, 30), (194, 122), (33, 61), (97, 200), (1, 1), (300, 7)] {
            let found = resize_frame_high_quality(&frame, width, height);
            let known = resize(&source, width, height, FilterType::Lanczos3);
            let apart = |(one, other): (&u8, &u8)| u32::from(one.abs_diff(*other));
            let off: u32 = found.rgba.iter().zip(known.as_raw()).map(apart).sum();
            let most = found.rgba.iter().zip(known.as_raw()).map(apart).max();
            let mean = f64::from(off) / found.rgba.len() as f64;
            assert!(
                mean < 0.6 && most < Some(4),
                "{width}x{height}: {mean} {most:?}"
            );
        }
    }

    #[test]
    fn a_part_is_the_same_as_in_the_whole() {
        let frame = picture(70, 50, varied);
        for (width, height) in [(31, 22), (161, 99)] {
            let whole = resize_frame_high_quality(&frame, width, height);
            let part = Area::new(7, 9, 26, 21);
            let found = resized_part(&frame, width, height, part);
            let expected = whole.crop(part.into()).unwrap();
            assert_eq!(found.pixels.as_flattened(), &expected.rgba[..]);
        }
    }

    #[test]
    fn what_cannot_be_seen_does_not_colour_what_can() {
        // White to the left, and to the right nothing, stored as black.
        let frame = picture(40, 8, |x, _| if x < 20 { [255; 4] } else { [0; 4] });
        for (width, height) in [(17, 4), (90, 19)] {
            let resized = resize_frame_high_quality(&frame, width, height);
            for pixel in resized.rgba.as_chunks::<4>().0 {
                assert!(pixel[3] == 0 || pixel[..3] == [255; 3], "{pixel:?}");
            }
        }
    }
}
