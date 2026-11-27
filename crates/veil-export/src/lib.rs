//! 1:1 CPU image pipeline: exact physical crop, destructive redaction
//! (pixelate/blur), vector annotation rasterization, and fast PNG/WebP/JPEG encoding.

use std::fs;
use std::io::Cursor;
use std::path::Path;

use image::codecs::jpeg::JpegEncoder;
use image::codecs::webp::WebPEncoder;
use image::ExtendedColorType;
use thiserror::Error;
use tiny_skia::{
    BlendMode, Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, PixmapMut, Stroke, Transform,
};
use veil_core::{
    Annotation, CaptureFrame, Document, ImageFormat, PhysicalRect, Pt, RedactKind, RectF, Rgba8,
};

#[derive(Debug, Error)]
pub enum ExportError {
    #[error("crop region is empty")]
    EmptyCrop,
    #[error("PNG encoding failed: {0}")]
    Png(#[from] png::EncodingError),
    #[error("image encoding failed: {0}")]
    Image(#[from] image::ImageError),
    #[error("I/O error writing {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
}

/// Crop `frame` to exact physical rectangle `crop`.
pub fn crop_frame(frame: &CaptureFrame, crop: PhysicalRect) -> Result<CaptureFrame, ExportError> {
    let crop = crop.clamped_to(frame.width, frame.height);
    if crop.is_empty() {
        return Err(ExportError::EmptyCrop);
    }
    let src_stride = (frame.width as usize) * 4;
    let dst_stride = (crop.width as usize) * 4;
    let mut rgba = vec![0u8; dst_stride * (crop.height as usize)];
    for row in 0..crop.height as usize {
        let src_start = (crop.y as usize + row) * src_stride + (crop.x as usize) * 4;
        let dst_start = row * dst_stride;
        rgba[dst_start..dst_start + dst_stride]
            .copy_from_slice(&frame.rgba[src_start..src_start + dst_stride]);
    }
    Ok(CaptureFrame {
        width: crop.width,
        height: crop.height,
        rgba,
    })
}

/// Render a `Document` into its final cropped RGBA8 image:
/// 1. Crop source pixels 1:1.
/// 2. Apply destructive `Redact` annotations strictly inside their rectangles.
/// 3. Rasterize vector annotations via `tiny-skia`.
pub fn render_document(doc: &Document) -> Result<CaptureFrame, ExportError> {
    let mut out = crop_frame(&doc.source, doc.crop)?;

    // Step 1: Destructive redactions (operates directly on cropped RGBA pixels).
    for ann in &doc.annotations {
        if let Annotation::Redact { rect, kind } = ann {
            let local = translate_rect(*rect, doc.crop);
            apply_redact(&mut out, local, *kind);
        }
    }

    // Step 2: Vector annotations via tiny-skia.
    let has_vectors = doc
        .annotations
        .iter()
        .any(|a| !matches!(a, Annotation::Redact { .. }));
    if has_vectors
        && let Some(mut pixmap) = PixmapMut::from_bytes(&mut out.rgba, out.width, out.height)
    {
        for ann in &doc.annotations {
            draw_vector(&mut pixmap, ann, doc.crop);
        }
    }

    Ok(out)
}

fn translate_pt(p: Pt, crop: PhysicalRect) -> Pt {
    Pt::new(p.x - crop.x as f32, p.y - crop.y as f32)
}

fn translate_rect(r: RectF, crop: PhysicalRect) -> RectF {
    RectF::new(r.x - crop.x as f32, r.y - crop.y as f32, r.w, r.h)
}

fn to_skia_color(c: Rgba8) -> Color {
    Color::from_rgba8(c.r, c.g, c.b, c.a)
}

/// Apply destructive pixelation or clamped separable blur strictly within `rect`.
/// Zero pixels outside `rect` are read or modified.
pub fn apply_redact(frame: &mut CaptureFrame, rect: RectF, kind: RedactKind) {
    let x0 = (rect.x.floor().max(0.0) as u32).min(frame.width);
    let y0 = (rect.y.floor().max(0.0) as u32).min(frame.height);
    let x1 = (rect.right().ceil().max(0.0) as u32).clamp(x0, frame.width);
    let y1 = (rect.bottom().ceil().max(0.0) as u32).clamp(y0, frame.height);
    if x1 <= x0 || y1 <= y0 {
        return;
    }

    match kind {
        RedactKind::Pixelate { block_px } => {
            let block = block_px.max(2);
            let fw = frame.width as usize;
            let mut by = y0;
            while by < y1 {
                let by_end = (by + block).min(y1);
                let mut bx = x0;
                while bx < x1 {
                    let bx_end = (bx + block).min(x1);
                    let mut sr = 0u64;
                    let mut sg = 0u64;
                    let mut sb = 0u64;
                    let mut count = 0u64;
                    for y in by..by_end {
                        for x in bx..bx_end {
                            let idx = (y as usize * fw + x as usize) * 4;
                            sr += u64::from(frame.rgba[idx]);
                            sg += u64::from(frame.rgba[idx + 1]);
                            sb += u64::from(frame.rgba[idx + 2]);
                            count += 1;
                        }
                    }
                    let avg = [
                        (sr / count) as u8,
                        (sg / count) as u8,
                        (sb / count) as u8,
                        255,
                    ];
                    for y in by..by_end {
                        for x in bx..bx_end {
                            let idx = (y as usize * fw + x as usize) * 4;
                            frame.rgba[idx..idx + 4].copy_from_slice(&avg);
                        }
                    }
                    bx = bx_end;
                }
                by = by_end;
            }
        }
        RedactKind::Blur { radius } => {
            let r = radius.clamp(1, 64) as usize;
            let rw = (x1 - x0) as usize;
            let rh = (y1 - y0) as usize;
            let fw = frame.width as usize;
            let mut buf = vec![0u8; rw * rh * 4];
            let mut tmp = vec![0u8; rw * rh * 4];
            // Extract region strictly from inside [x0..x1, y0..y1]
            for row in 0..rh {
                let src = ((y0 as usize + row) * fw + x0 as usize) * 4;
                let dst = row * rw * 4;
                buf[dst..dst + rw * 4].copy_from_slice(&frame.rgba[src..src + rw * 4]);
            }
            // 3-pass separable box blur approximates Gaussian cleanly without reading outside.
            for _ in 0..3 {
                // Horizontal
                for y in 0..rh {
                    for x in 0..rw {
                        let lo = x.saturating_sub(r);
                        let hi = (x + r).min(rw - 1);
                        let count = (hi - lo + 1) as u32;
                        let (mut sr, mut sg, mut sb) = (0u32, 0u32, 0u32);
                        for k in lo..=hi {
                            let idx = (y * rw + k) * 4;
                            sr += u32::from(buf[idx]);
                            sg += u32::from(buf[idx + 1]);
                            sb += u32::from(buf[idx + 2]);
                        }
                        let dst = (y * rw + x) * 4;
                        tmp[dst] = (sr / count) as u8;
                        tmp[dst + 1] = (sg / count) as u8;
                        tmp[dst + 2] = (sb / count) as u8;
                        tmp[dst + 3] = 255;
                    }
                }
                // Vertical
                for y in 0..rh {
                    let lo = y.saturating_sub(r);
                    let hi = (y + r).min(rh - 1);
                    let count = (hi - lo + 1) as u32;
                    for x in 0..rw {
                        let (mut sr, mut sg, mut sb) = (0u32, 0u32, 0u32);
                        for k in lo..=hi {
                            let idx = (k * rw + x) * 4;
                            sr += u32::from(tmp[idx]);
                            sg += u32::from(tmp[idx + 1]);
                            sb += u32::from(tmp[idx + 2]);
                        }
                        let dst = (y * rw + x) * 4;
                        buf[dst] = (sr / count) as u8;
                        buf[dst + 1] = (sg / count) as u8;
                        buf[dst + 2] = (sb / count) as u8;
                        buf[dst + 3] = 255;
                    }
                }
            }
            // Write back strictly inside [x0..x1, y0..y1]
            for row in 0..rh {
                let dst = ((y0 as usize + row) * fw + x0 as usize) * 4;
                let src = row * rw * 4;
                frame.rgba[dst..dst + rw * 4].copy_from_slice(&buf[src..src + rw * 4]);
            }
        }
    }
}

fn draw_vector(pixmap: &mut PixmapMut<'_>, ann: &Annotation, crop: PhysicalRect) {
    match ann {
        Annotation::Arrow {
            from,
            to,
            color,
            width,
        } => {
            let a = translate_pt(*from, crop);
            let b = translate_pt(*to, crop);
            let mut paint = Paint {
                anti_alias: true,
                ..Paint::default()
            };
            paint.set_color(to_skia_color(*color));

            let stroke = Stroke {
                width: *width,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Stroke::default()
            };
            let mut pb = PathBuilder::new();
            pb.move_to(a.x, a.y);
            pb.line_to(b.x, b.y);
            if let Some(path) = pb.finish() {
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }

            // Proportional arrowhead
            let dx = b.x - a.x;
            let dy = b.y - a.y;
            let len = (dx * dx + dy * dy).sqrt();
            if len > 1.0 {
                let ux = dx / len;
                let uy = dy / len;
                let head = (width * 4.0).clamp(10.0, 28.0);
                let wing = head * 0.55;
                let base_x = b.x - ux * head;
                let base_y = b.y - uy * head;
                let left = (base_x - uy * wing, base_y + ux * wing);
                let right = (base_x + uy * wing, base_y - ux * wing);
                let mut hb = PathBuilder::new();
                hb.move_to(b.x, b.y);
                hb.line_to(left.0, left.1);
                hb.line_to(right.0, right.1);
                hb.close();
                if let Some(path) = hb.finish() {
                    pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
                }
            }
        }
        Annotation::Rect {
            rect,
            color,
            width,
            filled,
        } => {
            let r = translate_rect(*rect, crop);
            let Some(sk_rect) = tiny_skia::Rect::from_xywh(r.x, r.y, r.w, r.h) else {
                return;
            };
            let path = PathBuilder::from_rect(sk_rect);
            let mut paint = Paint {
                anti_alias: true,
                ..Paint::default()
            };
            if *filled {
                paint.set_color(Color::from_rgba8(color.r, color.g, color.b, 48));
                pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
            }
            paint.set_color(to_skia_color(*color));
            let stroke = Stroke {
                width: *width,
                line_join: LineJoin::Miter,
                ..Stroke::default()
            };
            pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
        }
        Annotation::Freehand {
            points,
            color,
            width,
        } => {
            stroke_polyline(pixmap, points, crop, *color, *width, BlendMode::SourceOver);
        }
        Annotation::Highlighter {
            points,
            color,
            width,
        } => {
            let translucent = Rgba8::new(color.r, color.g, color.b, 96);
            stroke_polyline(pixmap, points, crop, translucent, *width, BlendMode::SourceOver);
        }
        Annotation::Step {
            pos,
            color,
            radius,
            ..
        } => {
            let p = translate_pt(*pos, crop);
            if let Some(path) = PathBuilder::from_circle(p.x, p.y, *radius) {
                let mut paint = Paint::default();
                paint.set_color(to_skia_color(*color));
                paint.anti_alias = true;
                pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
            }
        }
        Annotation::Redact { .. } | Annotation::Text { .. } => {}
    }
}

fn stroke_polyline(
    pixmap: &mut PixmapMut<'_>,
    points: &[Pt],
    crop: PhysicalRect,
    color: Rgba8,
    width: f32,
    blend_mode: BlendMode,
) {
    let Some((first, rest)) = points.split_first() else {
        return;
    };
    let mut pb = PathBuilder::new();
    let p0 = translate_pt(*first, crop);
    pb.move_to(p0.x, p0.y);
    if rest.is_empty() {
        pb.line_to(p0.x + 0.1, p0.y);
    } else {
        for pt in rest {
            let p = translate_pt(*pt, crop);
            pb.line_to(p.x, p.y);
        }
    }
    let Some(path) = pb.finish() else {
        return;
    };
    let mut paint = Paint {
        blend_mode,
        anti_alias: true,
        ..Paint::default()
    };
    paint.set_color(to_skia_color(color));
    let stroke = Stroke {
        width,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };
    pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
}

/// Encode an RGBA8 frame to PNG (fast compression), WebP (lossless), or JPEG.
pub fn encode_image(
    frame: &CaptureFrame,
    format: ImageFormat,
    jpeg_quality: u8,
) -> Result<Vec<u8>, ExportError> {
    if frame.width == 0 || frame.height == 0 {
        return Err(ExportError::EmptyCrop);
    }
    let mut out = Vec::new();
    match format {
        ImageFormat::Png => {
            let mut encoder = png::Encoder::new(&mut out, frame.width, frame.height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.set_compression(png::Compression::Fast);
            let mut writer = encoder.write_header()?;
            writer.write_image_data(&frame.rgba)?;
        }
        ImageFormat::Webp => {
            let encoder = WebPEncoder::new_lossless(Cursor::new(&mut out));
            encoder.encode(&frame.rgba, frame.width, frame.height, ExtendedColorType::Rgba8)?;
        }
        ImageFormat::Jpeg => {
            let mut rgb = Vec::with_capacity((frame.width as usize) * (frame.height as usize) * 3);
            for px in frame.rgba.as_chunks::<4>().0 {
                rgb.extend_from_slice(&px[0..3]);
            }
            let mut encoder = JpegEncoder::new_with_quality(&mut out, jpeg_quality.clamp(1, 100));
            encoder.encode(&rgb, frame.width, frame.height, ExtendedColorType::Rgb8)?;
        }
    }
    Ok(out)
}

/// Write encoded bytes atomically (temp sibling + rename), creating parent dirs.
pub fn save_atomic(path: &Path, bytes: &[u8]) -> Result<(), ExportError> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|source| ExportError::Io {
            path: parent.display().to_string(),
            source,
        })?;
    }
    let tmp = path.with_extension(format!(
        "{}.tmp-{}",
        path.extension().and_then(|s| s.to_str()).unwrap_or("img"),
        std::process::id()
    ));
    fs::write(&tmp, bytes).map_err(|source| ExportError::Io {
        path: tmp.display().to_string(),
        source,
    })?;
    fs::rename(&tmp, path).map_err(|source| ExportError::Io {
        path: path.display().to_string(),
        source,
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn pattern_frame(w: u32, h: u32) -> CaptureFrame {
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                // High-contrast checkerboard simulating sharp text glyphs
                let hi = ((x + y) % 2 == 0) as u8 * 255;
                rgba.extend_from_slice(&[hi, (x % 256) as u8, (y % 256) as u8, 255]);
            }
        }
        CaptureFrame::new(w, h, rgba).unwrap()
    }

    #[test]
    fn crop_and_png_roundtrip_preserves_exact_pixels() {
        let frame = pattern_frame(64, 48);
        let cropped = crop_frame(&frame, PhysicalRect::new(10, 8, 20, 16)).unwrap();
        assert_eq!((cropped.width, cropped.height), (20, 16));
        assert_eq!(cropped.sample(0, 0), frame.sample(10, 8));
        assert_eq!(cropped.sample(19, 15), frame.sample(29, 23));

        let bytes = encode_image(&cropped, ImageFormat::Png, 92).unwrap();
        assert_eq!(&bytes[0..8], b"\x89PNG\r\n\x1a\n");

        let decoded = image::load_from_memory(&bytes).unwrap().to_rgba8();
        assert_eq!(decoded.dimensions(), (20, 16));
        assert_eq!(decoded.as_raw().as_slice(), cropped.rgba.as_slice());
    }

    #[test]
    fn redaction_destroys_pixels_inside_and_touches_nothing_outside() {
        let original = pattern_frame(64, 64);
        let redact_rect = RectF::new(16.0, 16.0, 24.0, 24.0);

        for kind in [
            RedactKind::Pixelate { block_px: 8 },
            RedactKind::Blur { radius: 6 },
        ] {
            let mut doc = Document::new(
                Arc::new(original.clone()),
                PhysicalRect::new(0, 0, 64, 64),
            );
            doc.push(Annotation::Redact {
                rect: redact_rect,
                kind,
            });
            let exported = render_document(&doc).unwrap();

            // Every pixel OUTSIDE [16..40, 16..40] must be byte-for-byte identical.
            let mut changed_inside = 0usize;
            for y in 0..64 {
                for x in 0..64 {
                    let orig = original.sample(x, y);
                    let now = exported.sample(x, y);
                    if (16..40).contains(&x) && (16..40).contains(&y) {
                        if orig != now {
                            changed_inside += 1;
                        }
                    } else {
                        assert_eq!(orig, now, "outside pixel ({x},{y}) was altered by {kind:?}");
                    }
                }
            }
            assert!(
                changed_inside > 400,
                "redaction {kind:?} did not destroy enough interior pixels ({changed_inside})"
            );
        }
    }
}
