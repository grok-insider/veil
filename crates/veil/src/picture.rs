//! Pictures from outside, and on their way to the screen.

use std::io::{BufRead, Cursor, Seek};
use std::sync::Arc;

use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageError, ImageReader};
use rune::Pixels;
use veil_core::CaptureFrame;

/// The longest side Rune draws. It leaves larger pictures out without a word.
const LONGEST_SIDE: u32 = 8192;

/// A picture takes four bytes for each, and drawing on it needs it more than once.
pub const MOST_PIXELS: u64 = 128_000_000;

/// The image in the bytes of a file. Not on the UI thread: a large one takes a while.
pub fn decode(bytes: &[u8]) -> Result<Arc<CaptureFrame>, String> {
    read(Cursor::new(bytes), MOST_PIXELS)
}

/// The image in a file, the way up it is meant to be seen: a photo says that apart from its pixels.
/// Of what is no image, or has more than `most` pixels, only the beginning is read. Not on the UI
/// thread.
pub fn read(file: impl BufRead + Seek, most: u64) -> Result<Arc<CaptureFrame>, String> {
    let unreadable = |err: ImageError| format!("this is not an image Veil can read: {err}");
    let mut decoder = ImageReader::new(file)
        .with_guessed_format()
        .map_err(|err| unreadable(err.into()))?
        .into_decoder()
        .map_err(unreadable)?;
    let (width, height) = decoder.dimensions();
    let pixels = u64::from(width) * u64::from(height);
    if pixels > MOST_PIXELS {
        return Err(format!(
            "it has {} megapixels, and Veil opens images of up to {}",
            pixels / 1_000_000,
            MOST_PIXELS / 1_000_000
        ));
    }
    if pixels > most {
        return Err(format!(
            "Veil opens no more than {} megapixels at once",
            MOST_PIXELS / 1_000_000
        ));
    }
    let way_up = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut image = DynamicImage::from_decoder(decoder).map_err(unreadable)?;
    image.apply_orientation(way_up);
    let image = image.into_rgba8();
    let (width, height) = image.dimensions();
    CaptureFrame::new(width, height, image.into_raw())
        .map(Arc::new)
        .map_err(|err| err.to_string())
}

/// `frame` ready to be drawn, sharing its pixels. A picture too long to be drawn as it is, such as
/// a scrolling capture, is shrunk, which copies it: that is not for the UI thread.
pub fn pixels_of(frame: &CaptureFrame) -> Pixels {
    pixels_within(frame, LONGEST_SIDE)
}

/// `frame` ready to be drawn, no longer than `longest` pixels on either side.
pub fn pixels_within(frame: &CaptureFrame, longest: u32) -> Pixels {
    let shrink = f64::from(longest) / f64::from(frame.width.max(frame.height));
    if shrink >= 1.0 {
        return Pixels::from_shared(frame.width, frame.height, frame.rgba.share());
    }
    let side = |pixels: u32| ((f64::from(pixels) * shrink).round() as u32).max(1);
    let small = frame.shrunk(side(frame.width), side(frame.height));
    Pixels::from_shared(small.width, small.height, small.rgba.share())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_from_outside_keeps_all_its_pixels() {
        let frame = CaptureFrame::blank(3840, 1700);
        let png = veil_export::encode_image(&frame, veil_core::ImageFormat::Png, 92).unwrap();
        let read = decode(&png).unwrap();
        assert_eq!((read.width, read.height), (3840, 1700));
        assert!(decode(b"").is_err());
        assert!(decode(b"\x89PNG\r\n\x1a\n and nothing else").is_err());
    }

    /// A JPEG 16 pixels wide and 8 high, dark in its left half, with a note of which way it is up.
    fn photo(orientation: u8) -> Vec<u8> {
        let mut rgba = Vec::new();
        for at in 0..16 * 8 {
            let light = if at % 16 < 8 { 0 } else { 255 };
            rgba.extend([light, light, light, 255]);
        }
        let frame = CaptureFrame::new(16, 8, rgba).unwrap();
        let jpeg = veil_export::encode_image(&frame, veil_core::ImageFormat::Jpeg, 95).unwrap();
        let mut note = b"Exif\0\0II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0".to_vec();
        note.extend([orientation, 0, 0, 0, 0, 0, 0, 0]);
        let len = u16::try_from(note.len() + 2).unwrap().to_be_bytes();
        let (start, rest) = jpeg.split_at(2);
        [start, &[0xff, 0xe1], &len, &note, rest].concat()
    }

    #[test]
    fn a_photo_is_seen_the_way_up_it_says() {
        let of = |orientation| {
            let seen = decode(&photo(orientation)).unwrap();
            let light = |x, y| seen.sample(x, y).r > 128;
            let (right, bottom) = (seen.width - 1, seen.height - 1);
            let corners = [
                light(0, 0),
                light(right, 0),
                light(0, bottom),
                light(right, bottom),
            ];
            ((seen.width, seen.height), corners)
        };
        assert_eq!(of(1), ((16, 8), [false, true, false, true]));
        assert_eq!(of(3), ((16, 8), [true, false, true, false]));
        assert_eq!(of(6), ((8, 16), [false, false, true, true]));
        assert_eq!(of(8), ((8, 16), [true, true, false, false]));
        // One that makes no sense says nothing.
        assert_eq!(of(77), of(1));
    }

    #[test]
    fn a_picture_that_would_take_all_memory_is_not_opened() {
        // The head of a PNG is enough to know how large it is.
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        png.extend(20_000_u32.to_be_bytes());
        png.extend(20_000_u32.to_be_bytes());
        png.extend([8, 6, 0, 0, 0]);
        png.extend(crc_of(&png[12..29]).to_be_bytes());
        png.extend(b"\0\0\0\0IDAT\x35\xaf\x06\x1e");
        let why = decode(&png).unwrap_err();
        assert!(why.contains("400 megapixels"), "{why}");
    }

    fn crc_of(bytes: &[u8]) -> u32 {
        !bytes.iter().fold(u32::MAX, |crc, byte| {
            (0..8).fold(crc ^ u32::from(*byte), |crc, _| {
                (crc >> 1) ^ (0xedb8_8320 * (crc & 1))
            })
        })
    }

    #[test]
    fn a_picture_is_shared_unless_it_is_too_long() {
        let frame = CaptureFrame::blank(40, 30);
        let pixels = pixels_of(&frame);
        assert_eq!(pixels.size(), (40, 30));
        let same =
            pixels.with_rgba(|_, _, bytes| std::ptr::eq(bytes.as_ptr(), frame.rgba.as_ptr()));
        assert_eq!(same, Some(true));

        assert_eq!(pixels_of(&CaptureFrame::blank(60, 8192)).size(), (60, 8192));
        assert_eq!(
            pixels_of(&CaptureFrame::blank(600, 16384)).size(),
            (300, 8192)
        );
        assert_eq!(pixels_of(&CaptureFrame::blank(20000, 1)).size(), (8192, 1));
        assert_eq!(
            pixels_within(&CaptureFrame::blank(2560, 1440), 128).size(),
            (128, 72)
        );
    }
}
