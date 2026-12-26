//! Writing pictures as PNG, WebP and JPEG.

use std::io::Write;

use image::codecs::jpeg::JpegEncoder;
use image::codecs::webp::WebPEncoder;
use image::{ExtendedColorType, GenericImageView, Rgb};
use veil_core::{CaptureFrame, ImageFormat};

use crate::ExportError;

/// The format to write a picture of that size in: the one that is `wanted`, or PNG when it is too
/// large for that one.
pub fn format_that_fits(wanted: ImageFormat, width: u32, height: u32) -> ImageFormat {
    if width.max(height) <= longest_side(wanted) {
        wanted
    } else {
        ImageFormat::Png
    }
}

/// How many pixels a side may have for every program to read it.
const fn longest_side(format: ImageFormat) -> u32 {
    match format {
        ImageFormat::Png => i32::MAX as u32,
        ImageFormat::Webp => 16_383,
        ImageFormat::Jpeg => 65_500,
    }
}

/// Write a picture as PNG, as WebP without any loss, or as JPEG.
pub fn encode_image(
    frame: &CaptureFrame,
    format: ImageFormat,
    jpeg_quality: u8,
) -> Result<Vec<u8>, ExportError> {
    let (width, height) = (frame.width, frame.height);
    if width == 0 || height == 0 {
        return Err(ExportError::EmptyCrop);
    }
    if format_that_fits(format, width, height) != format {
        return Err(ExportError::TooLong {
            format: format.label(),
            longest: longest_side(format),
            width,
            height,
        });
    }
    let mut out = Vec::new();
    match format {
        ImageFormat::Png => write_png(frame, &mut out)?,
        ImageFormat::Webp => WebPEncoder::new_lossless(&mut out).encode(
            &frame.rgba,
            width,
            height,
            ExtendedColorType::Rgba8,
        )?,
        ImageFormat::Jpeg => JpegEncoder::new_with_quality(&mut out, jpeg_quality.clamp(1, 100))
            .encode_image(&OnWhite(frame))?,
    }
    Ok(out)
}

/// Fast rather than small: it is what every copy waits for.
fn write_png(frame: &CaptureFrame, out: &mut Vec<u8>) -> Result<(), png::EncodingError> {
    /// How many bytes go into one piece of the file.
    const PIECE: usize = 1 << 16;
    let opaque = frame
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .all(|pixel| pixel[3] == 255);
    let mut encoder = png::Encoder::new(out, frame.width, frame.height);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_color(if opaque {
        png::ColorType::Rgb
    } else {
        png::ColorType::Rgba
    });
    encoder.set_compression(png::Compression::Fast);
    encoder.set_filter(png::Filter::Up);
    let mut file = encoder.write_header()?;
    let mut rows = file.stream_writer_with_size(PIECE)?;
    let mut packed = vec![0; frame.width as usize * 3];
    for row in frame.rgba.chunks_exact(frame.width as usize * 4) {
        if !opaque {
            rows.write_all(row)?;
            continue;
        }
        let pixels = row.as_chunks::<4>().0.iter();
        for (to, [red, green, blue, _]) in packed.as_chunks_mut::<3>().0.iter_mut().zip(pixels) {
            *to = [*red, *green, *blue];
        }
        rows.write_all(&packed)?;
    }
    rows.finish()?;
    file.finish()
}

/// A picture with white below what can be seen through, for a format that knows no transparency.
struct OnWhite<'a>(&'a CaptureFrame);

impl GenericImageView for OnWhite<'_> {
    type Pixel = Rgb<u8>;

    fn dimensions(&self) -> (u32, u32) {
        (self.0.width, self.0.height)
    }

    fn get_pixel(&self, x: u32, y: u32) -> Rgb<u8> {
        let at = y as usize * self.0.width as usize + x as usize;
        let [red, green, blue, alpha] = self.0.rgba.as_chunks::<4>().0[at];
        let color = [red, green, blue];
        if alpha == 255 {
            return Rgb(color);
        }
        let alpha = u32::from(alpha);
        Rgb(color.map(|channel| {
            let sum = u32::from(channel) * alpha + 255 * (255 - alpha);
            ((sum + 127) / 255) as u8
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decoded(bytes: &[u8]) -> image::RgbaImage {
        image::load_from_memory(bytes).unwrap().to_rgba8()
    }

    /// Something with letters, a slope and noise, see-through in a corner when it is not `opaque`.
    fn picture(width: u32, height: u32, opaque: bool) -> CaptureFrame {
        let pixels = (0..height).flat_map(|y| {
            (0..width).flat_map(move |x| {
                let noise = (x * 7919 + y * 104_729) % 13;
                let ink = (x / 3 + y / 5) % 4 == 0;
                let alpha = if opaque || x + y > 9 { 255 } else { x * 20 };
                let color = if ink { 30 } else { 200 + noise };
                [color, (x + y) % 256, color / 2, alpha].map(|channel| channel as u8)
            })
        });
        CaptureFrame::new(width, height, pixels.collect::<Vec<_>>()).unwrap()
    }

    #[test]
    fn png_and_webp_keep_every_pixel() {
        for (width, height) in [(1, 1), (1, 90), (90, 1), (333, 77)] {
            for opaque in [true, false] {
                let frame = picture(width, height, opaque);
                for format in [ImageFormat::Png, ImageFormat::Webp] {
                    let file = encode_image(&frame, format, 90).unwrap();
                    let read = decoded(&file);
                    assert_eq!(read.dimensions(), (width, height));
                    assert_eq!(read.as_raw()[..], frame.rgba[..], "{format:?} {width}");
                }
            }
        }
    }

    #[test]
    fn jpeg_puts_transparency_on_white() {
        let mut frame = CaptureFrame::blank(48, 16);
        for (at, pixel) in frame.rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            *pixel = match at % 48 / 16 {
                0 => [0, 0, 0, 0],
                1 => [0, 0, 0, 128],
                _ => [40, 90, 200, 255],
            };
        }
        let read = decoded(&encode_image(&frame, ImageFormat::Jpeg, 95).unwrap());
        let near = |x: u32, color: [u8; 3]| {
            let pixel = read.get_pixel(x, 8).0;
            let off = pixel.iter().zip(color).map(|(is, due)| is.abs_diff(due));
            assert!(off.max() < Some(6), "{pixel:?} at {x}");
        };
        near(8, [255; 3]);
        near(24, [127; 3]);
        near(40, [40, 90, 200]);
    }

    #[test]
    fn a_picture_too_long_for_a_format_is_said_to_be_so() {
        let frame = CaptureFrame::blank(16_384, 1);
        let fits = |format| format_that_fits(format, frame.width, frame.height);
        assert_eq!(fits(ImageFormat::Webp), ImageFormat::Png);
        assert_eq!(fits(ImageFormat::Jpeg), ImageFormat::Jpeg);
        assert_eq!(
            format_that_fits(ImageFormat::Webp, 9, 16_383),
            ImageFormat::Webp
        );
        assert_eq!(
            encode_image(&frame, ImageFormat::Webp, 90)
                .unwrap_err()
                .to_string(),
            "a WebP picture can have at most 16383 pixels on a side, and this one is 16384 × 1"
        );
        for format in [ImageFormat::Png, ImageFormat::Jpeg] {
            let file = encode_image(&frame, format, 90).unwrap();
            assert_eq!(decoded(&file).dimensions(), (16_384, 1));
        }
    }

    #[test]
    fn nothing_is_not_a_picture() {
        for (width, height) in [(0, 0), (0, 5), (5, 0)] {
            let frame = CaptureFrame::blank(width, height);
            for format in [ImageFormat::Png, ImageFormat::Webp, ImageFormat::Jpeg] {
                let result = encode_image(&frame, format, 90);
                assert!(matches!(result, Err(ExportError::EmptyCrop)));
            }
        }
    }
}
