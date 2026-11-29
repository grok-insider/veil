//! 1:1 CPU image pipeline: exact physical crop, destructive redaction
//! (pixelate/blur), shared-geometry vector + IBM Plex Sans glyph rasterization,
//! optional Clean Frame card wrapper, and fast PNG/WebP/JPEG encoding.

use std::fs;
use std::io::Cursor;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use ab_glyph::{Font, FontRef, PxScale, ScaleFont, point};
use image::codecs::jpeg::JpegEncoder;
use image::codecs::webp::WebPEncoder;
use image::ExtendedColorType;
use thiserror::Error;
use tiny_skia::{
    BlendMode, Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, PixmapMut, Stroke, Transform,
};
use veil_core::geometry::{arrow_geometry, simplify_and_smooth};
use veil_core::{
    Annotation, CaptureFrame, Document, ExportScale, ImageFormat, MultiLayout, PhysicalRect, Pt,
    RedactKind, RectF, Rgba8,
};

const FONT_SEMIBOLD: &[u8] = include_bytes!("../../veil/assets/fonts/IBMPlexSans-SemiBold.ttf");
static CACHED_FONT: OnceLock<Option<FontRef<'static>>> = OnceLock::new();
static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn embedded_font() -> Option<&'static FontRef<'static>> {
    CACHED_FONT
        .get_or_init(|| FontRef::try_from_slice(FONT_SEMIBOLD).ok())
        .as_ref()
}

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

/// Zero-copy fast path of [`render_document`]: when the crop covers the full
/// source frame and there are no extra regions, annotations, Clean Frame, or downscale,
/// returns `Arc::clone(&doc.source)` without copying the pixel buffer.
pub fn render_document_arc(doc: &Document) -> Result<Arc<CaptureFrame>, ExportError> {
    let crop = doc.crop.clamped_to(doc.source.width, doc.source.height);
    if crop.is_empty() && doc.extra_crops.is_empty() {
        return Err(ExportError::EmptyCrop);
    }
    let needs_scale = match doc.export_scale {
        ExportScale::Native => false,
        ExportScale::Logical1x => doc.source_scale > 1.05,
        ExportScale::Half => true,
    };
    if doc.extra_crops.is_empty()
        && doc.annotations.is_empty()
        && !doc.clean_frame
        && !needs_scale
        && crop.x == 0
        && crop.y == 0
        && crop.width == doc.source.width
        && crop.height == doc.source.height
    {
        return Ok(Arc::clone(&doc.source));
    }
    render_document(doc).map(Arc::new)
}

/// Render a `Document` (single or multi-region) into its final RGBA8 image:
/// 1. Crop source pixels 1:1 (or composite multiple regions via `StackHorizontal`/`StackVertical`/`Spatial`).
/// 2. Apply destructive `Redact`, `SmartErase`, and `Spotlight` annotations.
/// 3. Rasterize vector annotations via `tiny-skia` using shared `veil-core` geometry.
/// 4. Rasterize `Text` and `Step` labels with embedded IBM Plex Sans SemiBold.
/// 5. Optionally wrap with Clean Frame and apply `export_scale` downscaling.
pub fn render_document(doc: &Document) -> Result<CaptureFrame, ExportError> {
    let crops = doc.all_crops();
    if crops.is_empty() {
        return Err(ExportError::EmptyCrop);
    }

    let mut out = if crops.len() == 1 {
        render_single_crop(&doc.source, crops[0], &doc.annotations)?
    } else {
        render_multi_crop(&doc.source, &crops, doc.multi_layout, doc.multi_gap, &doc.annotations)?
    };

    // Optional Clean Frame presentation wrapper.
    if doc.clean_frame {
        out = apply_clean_frame(&out, doc.clean_frame_padding);
    }

    // Optional export downscaling (`@1x` on HiDPI or `50%`).
    let scale_div = match doc.export_scale {
        ExportScale::Native => 1.0f32,
        ExportScale::Logical1x => doc.source_scale.max(1.0),
        ExportScale::Half => 2.0,
    };
    if scale_div > 1.05 {
        let tw = ((out.width as f32) / scale_div).round().max(1.0) as u32;
        let th = ((out.height as f32) / scale_div).round().max(1.0) as u32;
        if tw < out.width || th < out.height {
            out = scale_frame_bilinear(&out, tw, th);
        }
    }

    Ok(out)
}

fn render_single_crop(
    source: &CaptureFrame,
    crop: PhysicalRect,
    annotations: &[Annotation],
) -> Result<CaptureFrame, ExportError> {
    let mut out = crop_frame(source, crop)?;
    apply_annotations_onto(&mut out, crop, annotations);
    Ok(out)
}

fn render_multi_crop(
    source: &CaptureFrame,
    crops: &[PhysicalRect],
    layout: MultiLayout,
    gap: u32,
    annotations: &[Annotation],
) -> Result<CaptureFrame, ExportError> {
    match layout {
        MultiLayout::Spatial => {
            let min_x = crops.iter().map(|r| r.x).min().unwrap_or(0);
            let min_y = crops.iter().map(|r| r.y).min().unwrap_or(0);
            let max_x = crops.iter().map(|r| r.x + r.width).max().unwrap_or(0);
            let max_y = crops.iter().map(|r| r.y + r.height).max().unwrap_or(0);
            let w = max_x.saturating_sub(min_x);
            let h = max_y.saturating_sub(min_y);
            if w == 0 || h == 0 {
                return Err(ExportError::EmptyCrop);
            }
            let union_crop = PhysicalRect::new(min_x, min_y, w, h);
            let mut canvas = CaptureFrame {
                width: w,
                height: h,
                rgba: vec![0u8; (w as usize) * (h as usize) * 4],
            };
            let src_stride = (source.width as usize) * 4;
            let dst_stride = (w as usize) * 4;
            for &r in crops {
                let row_bytes = (r.width as usize) * 4;
                let dx = (r.x - min_x) as usize;
                let dy = (r.y - min_y) as usize;
                for row in 0..r.height as usize {
                    let src_off = (r.y as usize + row) * src_stride + (r.x as usize) * 4;
                    let dst_off = (dy + row) * dst_stride + dx * 4;
                    canvas.rgba[dst_off..dst_off + row_bytes]
                        .copy_from_slice(&source.rgba[src_off..src_off + row_bytes]);
                }
            }
            apply_annotations_onto(&mut canvas, union_crop, annotations);
            Ok(canvas)
        }
        MultiLayout::StackHorizontal | MultiLayout::StackVertical => {
            let mut rendered = Vec::with_capacity(crops.len());
            for &r in crops {
                rendered.push(render_single_crop(source, r, annotations)?);
            }
            let g = gap.min(64);
            let (out_w, out_h) = match layout {
                MultiLayout::StackHorizontal => {
                    let w: u32 = rendered.iter().map(|f| f.width).sum::<u32>()
                        + g * (rendered.len().saturating_sub(1) as u32);
                    let h = rendered.iter().map(|f| f.height).max().unwrap_or(1);
                    (w, h)
                }
                MultiLayout::StackVertical => {
                    let w = rendered.iter().map(|f| f.width).max().unwrap_or(1);
                    let h: u32 = rendered.iter().map(|f| f.height).sum::<u32>()
                        + g * (rendered.len().saturating_sub(1) as u32);
                    (w, h)
                }
                MultiLayout::Spatial => unreachable!(),
            };
            let mut out = CaptureFrame {
                width: out_w,
                height: out_h,
                rgba: vec![0u8; (out_w as usize) * (out_h as usize) * 4],
            };
            let out_stride = (out_w as usize) * 4;
            let mut cursor = 0u32;
            for snippet in &rendered {
                let (ox, oy) = match layout {
                    MultiLayout::StackHorizontal => (cursor, (out_h - snippet.height) / 2),
                    MultiLayout::StackVertical => ((out_w - snippet.width) / 2, cursor),
                    MultiLayout::Spatial => unreachable!(),
                };
                let row_bytes = (snippet.width as usize) * 4;
                for row in 0..snippet.height as usize {
                    let dst = (oy as usize + row) * out_stride + (ox as usize) * 4;
                    let src = row * row_bytes;
                    out.rgba[dst..dst + row_bytes]
                        .copy_from_slice(&snippet.rgba[src..src + row_bytes]);
                }
                cursor += match layout {
                    MultiLayout::StackHorizontal => snippet.width + g,
                    MultiLayout::StackVertical => snippet.height + g,
                    MultiLayout::Spatial => 0,
                };
            }
            Ok(out)
        }
    }
}

fn apply_annotations_onto(out: &mut CaptureFrame, crop: PhysicalRect, annotations: &[Annotation]) {
    // Step 1: Destructive pixel annotations (Redact & SmartErase).
    let mut spotlights: Vec<RectF> = Vec::new();
    for ann in annotations {
        match ann {
            Annotation::Redact { rect, kind } => {
                apply_redact(out, translate_rect(*rect, crop), *kind);
            }
            Annotation::SmartErase { rect } => {
                apply_smart_erase(out, translate_rect(*rect, crop));
            }
            Annotation::Spotlight { rect } => {
                spotlights.push(translate_rect(*rect, crop));
            }
            _ => {}
        }
    }
    if !spotlights.is_empty() {
        apply_spotlights(out, &spotlights);
    }

    // Step 2: Vector annotations via tiny-skia.
    let has_vectors = annotations.iter().any(|a| !a.affects_pixels());
    if has_vectors
        && let Some(mut pixmap) = PixmapMut::from_bytes(&mut out.rgba, out.width, out.height)
    {
        for ann in annotations {
            draw_vector(&mut pixmap, ann, crop);
        }
    }

    // Step 3: Text and Step numbers with embedded IBM Plex Sans SemiBold.
    if let Some(font) = embedded_font() {
        for ann in annotations {
            match ann {
                Annotation::Text {
                    pos,
                    text,
                    color,
                    size,
                    bg,
                } => {
                    let p = translate_pt(*pos, crop);
                    draw_text_annotation(out, font, p, text, *color, *size, *bg);
                }
                Annotation::Step {
                    pos,
                    number,
                    color,
                    radius,
                } => {
                    let p = translate_pt(*pos, crop);
                    let fg = contrasting_ink(*color);
                    let label = number.to_string();
                    draw_centered_text(out, font, p, &label, fg, *radius * 1.15);
                }
                _ => {}
            }
        }
    }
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

fn contrasting_ink(bg: Rgba8) -> Rgba8 {
    let luma = 0.299 * f32::from(bg.r) + 0.587 * f32::from(bg.g) + 0.114 * f32::from(bg.b);
    if luma > 160.0 {
        Rgba8::rgb(14, 14, 16)
    } else {
        Rgba8::rgb(245, 245, 247)
    }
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
            for row in 0..rh {
                let src = ((y0 as usize + row) * fw + x0 as usize) * 4;
                let dst = row * rw * 4;
                buf[dst..dst + rw * 4].copy_from_slice(&frame.rgba[src..src + rw * 4]);
            }
            // 3-pass separable box blur with true O(1) sliding-window accumulators.
            let mut col_r = vec![0u32; rw];
            let mut col_g = vec![0u32; rw];
            let mut col_b = vec![0u32; rw];
            for _ in 0..3 {
                // Horizontal pass: sliding window over [lo..=hi] per row.
                for y in 0..rh {
                    let row_off = y * rw;
                    let init_hi = r.min(rw - 1);
                    let (mut sr, mut sg, mut sb) = (0u32, 0u32, 0u32);
                    for k in 0..=init_hi {
                        let idx = (row_off + k) * 4;
                        sr += u32::from(buf[idx]);
                        sg += u32::from(buf[idx + 1]);
                        sb += u32::from(buf[idx + 2]);
                    }
                    for x in 0..rw {
                        let lo = x.saturating_sub(r);
                        let hi = (x + r).min(rw - 1);
                        let count = (hi - lo + 1) as u32;
                        let dst = (row_off + x) * 4;
                        tmp[dst] = (sr / count) as u8;
                        tmp[dst + 1] = (sg / count) as u8;
                        tmp[dst + 2] = (sb / count) as u8;
                        tmp[dst + 3] = 255;

                        // Advance sliding window from x to x + 1.
                        if x >= r {
                            let rem = (row_off + (x - r)) * 4;
                            sr -= u32::from(buf[rem]);
                            sg -= u32::from(buf[rem + 1]);
                            sb -= u32::from(buf[rem + 2]);
                        }
                        if x + r + 1 < rw {
                            let add = (row_off + (x + r + 1)) * 4;
                            sr += u32::from(buf[add]);
                            sg += u32::from(buf[add + 1]);
                            sb += u32::from(buf[add + 2]);
                        }
                    }
                }
                // Vertical pass: cache-friendly row-major sliding window with column sums.
                col_r.fill(0);
                col_g.fill(0);
                col_b.fill(0);
                let init_hi = r.min(rh - 1);
                for k in 0..=init_hi {
                    let row_slice = &tmp[k * rw * 4..(k + 1) * rw * 4];
                    for (x, px) in row_slice.as_chunks::<4>().0.iter().enumerate() {
                        col_r[x] += u32::from(px[0]);
                        col_g[x] += u32::from(px[1]);
                        col_b[x] += u32::from(px[2]);
                    }
                }
                for y in 0..rh {
                    let lo = y.saturating_sub(r);
                    let hi = (y + r).min(rh - 1);
                    let count = (hi - lo + 1) as u32;
                    let dst_row = &mut buf[y * rw * 4..(y + 1) * rw * 4];
                    for (x, dst_px) in dst_row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                        *dst_px = [
                            (col_r[x] / count) as u8,
                            (col_g[x] / count) as u8,
                            (col_b[x] / count) as u8,
                            255,
                        ];
                    }
                    if y >= r {
                        let rem_y = y - r;
                        let rem_row = &tmp[rem_y * rw * 4..(rem_y + 1) * rw * 4];
                        for (x, px) in rem_row.as_chunks::<4>().0.iter().enumerate() {
                            col_r[x] -= u32::from(px[0]);
                            col_g[x] -= u32::from(px[1]);
                            col_b[x] -= u32::from(px[2]);
                        }
                    }
                    if y + r + 1 < rh {
                        let add_y = y + r + 1;
                        let add_row = &tmp[add_y * rw * 4..(add_y + 1) * rw * 4];
                        for (x, px) in add_row.as_chunks::<4>().0.iter().enumerate() {
                            col_r[x] += u32::from(px[0]);
                            col_g[x] += u32::from(px[1]);
                            col_b[x] += u32::from(px[2]);
                        }
                    }
                }
            }
            for row in 0..rh {
                let dst = ((y0 as usize + row) * fw + x0 as usize) * 4;
                let src = row * rw * 4;
                frame.rgba[dst..dst + rw * 4].copy_from_slice(&buf[src..src + rw * 4]);
            }
        }
    }
}

/// Seamless border-diffusion fill (`SmartErase`, Shottr-style): interpolates the
/// 1 px outer perimeter into `rect` via inverse-distance bilinear blending so
/// flat/gradient UI backgrounds heal cleanly without touching exterior pixels.
pub fn apply_smart_erase(frame: &mut CaptureFrame, rect: RectF) {
    let x0 = (rect.x.floor().max(0.0) as u32).min(frame.width);
    let y0 = (rect.y.floor().max(0.0) as u32).min(frame.height);
    let x1 = (rect.right().ceil().max(0.0) as u32).clamp(x0, frame.width);
    let y1 = (rect.bottom().ceil().max(0.0) as u32).clamp(y0, frame.height);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let rw = (x1 - x0) as usize;
    let rh = (y1 - y0) as usize;
    let top_y = y0.saturating_sub(1);
    let bot_y = y1.min(frame.height.saturating_sub(1));
    let left_x = x0.saturating_sub(1);
    let right_x = x1.min(frame.width.saturating_sub(1));

    let top: Vec<Rgba8> = (x0..x1).map(|x| frame.sample(x, top_y)).collect();
    let bot: Vec<Rgba8> = (x0..x1).map(|x| frame.sample(x, bot_y)).collect();
    let left: Vec<Rgba8> = (y0..y1).map(|y| frame.sample(left_x, y)).collect();
    let right: Vec<Rgba8> = (y0..y1).map(|y| frame.sample(right_x, y)).collect();

    let mut buf = vec![0u8; rw * rh * 4];
    for ly in 0..rh {
        let dy_t = (ly + 1) as f32;
        let dy_b = (rh - ly) as f32;
        let wt = 1.0 / (dy_t * dy_t);
        let wb = 1.0 / (dy_b * dy_b);
        let cl = left[ly];
        let cr = right[ly];
        for lx in 0..rw {
            let dx_l = (lx + 1) as f32;
            let dx_r = (rw - lx) as f32;
            let wl = 1.0 / (dx_l * dx_l);
            let wr = 1.0 / (dx_r * dx_r);
            let ct = top[lx];
            let cb = bot[lx];
            let sum_w = wt + wb + wl + wr;
            let r = (f32::from(ct.r) * wt
                + f32::from(cb.r) * wb
                + f32::from(cl.r) * wl
                + f32::from(cr.r) * wr)
                / sum_w;
            let g = (f32::from(ct.g) * wt
                + f32::from(cb.g) * wb
                + f32::from(cl.g) * wl
                + f32::from(cr.g) * wr)
                / sum_w;
            let b = (f32::from(ct.b) * wt
                + f32::from(cb.b) * wb
                + f32::from(cl.b) * wl
                + f32::from(cr.b) * wr)
                / sum_w;
            let idx = (ly * rw + lx) * 4;
            buf[idx] = r.round().clamp(0.0, 255.0) as u8;
            buf[idx + 1] = g.round().clamp(0.0, 255.0) as u8;
            buf[idx + 2] = b.round().clamp(0.0, 255.0) as u8;
            buf[idx + 3] = 255;
        }
    }

    let fw = frame.width as usize;
    for row in 0..rh {
        let dst = ((y0 as usize + row) * fw + x0 as usize) * 4;
        let src = row * rw * 4;
        frame.rgba[dst..dst + rw * 4].copy_from_slice(&buf[src..src + rw * 4]);
    }
}

/// Dim every pixel outside the union of `rects` inside `frame` (Spotlight annotation).
pub fn apply_spotlights(frame: &mut CaptureFrame, rects: &[RectF]) {
    if rects.is_empty() {
        return;
    }
    let bounds: Vec<(u32, u32, u32, u32)> = rects
        .iter()
        .filter_map(|r| {
            let x0 = (r.x.floor().max(0.0) as u32).min(frame.width);
            let y0 = (r.y.floor().max(0.0) as u32).min(frame.height);
            let x1 = (r.right().ceil().max(0.0) as u32).clamp(x0, frame.width);
            let y1 = (r.bottom().ceil().max(0.0) as u32).clamp(y0, frame.height);
            (x1 > x0 && y1 > y0).then_some((x0, y0, x1, y1))
        })
        .collect();
    if bounds.is_empty() {
        return;
    }
    let w = frame.width as usize;
    let mut spans: Vec<(usize, usize)> = Vec::with_capacity(bounds.len());
    for y in 0..frame.height {
        spans.clear();
        for &(x0, y0, x1, y1) in &bounds {
            if y >= y0 && y < y1 {
                spans.push((x0 as usize, x1 as usize));
            }
        }
        let row = &mut frame.rgba[(y as usize) * w * 4..(y as usize + 1) * w * 4];
        let row_px = row.as_chunks_mut::<4>().0;
        if spans.is_empty() {
            for px in row_px {
                if px[3] > 0 {
                    px[0] = ((u16::from(px[0]) * 108) / 255) as u8;
                    px[1] = ((u16::from(px[1]) * 108) / 255) as u8;
                    px[2] = ((u16::from(px[2]) * 108) / 255) as u8;
                }
            }
            continue;
        }
        spans.sort_unstable_by_key(|s| s.0);
        let mut cursor = 0usize;
        for &(sx0, sx1) in &spans {
            if sx0 > cursor {
                for px in &mut row_px[cursor..sx0.min(w)] {
                    if px[3] > 0 {
                        px[0] = ((u16::from(px[0]) * 108) / 255) as u8;
                        px[1] = ((u16::from(px[1]) * 108) / 255) as u8;
                        px[2] = ((u16::from(px[2]) * 108) / 255) as u8;
                    }
                }
            }
            cursor = cursor.max(sx1);
        }
        if cursor < w {
            for px in &mut row_px[cursor..w] {
                if px[3] > 0 {
                    px[0] = ((u16::from(px[0]) * 108) / 255) as u8;
                    px[1] = ((u16::from(px[1]) * 108) / 255) as u8;
                    px[2] = ((u16::from(px[2]) * 108) / 255) as u8;
                }
            }
        }
    }
}

/// Bilinear downscale of an RGBA8 frame (used for `@1x` HiDPI or `50%` export scale).
pub fn scale_frame_bilinear(frame: &CaptureFrame, target_w: u32, target_h: u32) -> CaptureFrame {
    let tw = target_w.max(1);
    let th = target_h.max(1);
    let mut out = vec![0u8; (tw as usize) * (th as usize) * 4];
    if frame.width == 0 || frame.height == 0 {
        return CaptureFrame {
            width: tw,
            height: th,
            rgba: out,
        };
    }
    let sx = frame.width as f32 / tw as f32;
    let sy = frame.height as f32 / th as f32;
    let max_x = frame.width.saturating_sub(1);
    let max_y = frame.height.saturating_sub(1);
    let src_stride = (frame.width as usize) * 4;

    // Precompute horizontal interpolation weights once (eliminates redundant per-row math & bounds checks).
    let x_table: Vec<(usize, usize, f32)> = (0..tw)
        .map(|tx| {
            let fx = ((tx as f32 + 0.5) * sx - 0.5).clamp(0.0, max_x as f32);
            let x0 = fx.floor() as u32;
            let x1 = (x0 + 1).min(max_x);
            (x0 as usize * 4, x1 as usize * 4, fx - x0 as f32)
        })
        .collect();

    for ty in 0..th {
        let fy = ((ty as f32 + 0.5) * sy - 0.5).clamp(0.0, max_y as f32);
        let y0 = fy.floor() as u32;
        let y1 = (y0 + 1).min(max_y);
        let wy = fy - y0 as f32;
        let inv_wy = 1.0 - wy;
        let row0 = &frame.rgba[y0 as usize * src_stride..(y0 as usize + 1) * src_stride];
        let row1 = &frame.rgba[y1 as usize * src_stride..(y1 as usize + 1) * src_stride];
        let dst_row = &mut out[(ty as usize * tw as usize) * 4..((ty as usize + 1) * tw as usize) * 4];

        for (dst_px, &(o0, o1, wx)) in dst_row.as_chunks_mut::<4>().0.iter_mut().zip(&x_table) {
            let inv_wx = 1.0 - wx;
            for c in 0..4 {
                let top = f32::from(row0[o0 + c]) * inv_wx + f32::from(row0[o1 + c]) * wx;
                let bot = f32::from(row1[o0 + c]) * inv_wx + f32::from(row1[o1 + c]) * wx;
                dst_px[c] = (top * inv_wy + bot * wy).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    CaptureFrame {
        width: tw,
        height: th,
        rgba: out,
    }
}

/// Detect and decode the first QR code found inside `frame` (or `crop` region),
/// downsampling oversized inputs automatically so detection stays `< 5 ms`.
pub fn detect_qr_in_crop(frame: &CaptureFrame, crop: PhysicalRect) -> Option<String> {
    let crop = crop.clamped_to(frame.width, frame.height);
    if crop.width < 21 || crop.height < 21 {
        return None;
    }
    let step = ((crop.width.max(crop.height)) / 900).max(1);
    let gw = (crop.width / step).max(1);
    let gh = (crop.height / step).max(1);
    let mut luma = Vec::with_capacity((gw as usize) * (gh as usize));
    for y in 0..gh {
        let sy = crop.y + y * step;
        for x in 0..gw {
            let sx = crop.x + x * step;
            let px = frame.sample(sx, sy);
            let gray = ((u32::from(px.r) * 77 + u32::from(px.g) * 150 + u32::from(px.b) * 29) >> 8)
                as u8;
            luma.push(gray);
        }
    }
    let mut prepared = rqrr::PreparedImage::prepare_from_greyscale(gw as usize, gh as usize, |x, y| {
        luma[y * (gw as usize) + x]
    });
    for grid in prepared.detect_grids() {
        if let Ok((_meta, content)) = grid.decode()
            && !content.is_empty()
        {
            return Some(content);
        }
    }
    None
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
            let Some((shaft_end, head)) = arrow_geometry(a, b, *width) else {
                return;
            };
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
            pb.line_to(shaft_end.x, shaft_end.y);
            if let Some(path) = pb.finish() {
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }

            let mut hb = PathBuilder::new();
            hb.move_to(head[0].x, head[0].y);
            hb.line_to(head[1].x, head[1].y);
            hb.line_to(head[2].x, head[2].y);
            hb.close();
            if let Some(path) = hb.finish() {
                pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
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
            let smooth = simplify_and_smooth(points, 1.5);
            stroke_polyline(pixmap, &smooth, crop, *color, *width, BlendMode::SourceOver);
        }
        Annotation::Highlighter {
            points,
            color,
            width,
        } => {
            let smooth = simplify_and_smooth(points, 2.0);
            let translucent = Rgba8::new(color.r, color.g, color.b, 92);
            stroke_polyline(pixmap, &smooth, crop, translucent, *width, BlendMode::SourceOver);
        }
        Annotation::Step {
            pos,
            color,
            radius,
            ..
        } => {
            let p = translate_pt(*pos, crop);
            if let Some(path) = PathBuilder::from_circle(p.x, p.y, *radius) {
                let mut paint = Paint {
                    anti_alias: true,
                    ..Paint::default()
                };
                paint.set_color(to_skia_color(*color));
                pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
            }
        }
        Annotation::Redact { .. }
        | Annotation::Text { .. }
        | Annotation::Spotlight { .. }
        | Annotation::SmartErase { .. } => {}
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

fn blend_pixel(frame: &mut CaptureFrame, x: i32, y: i32, color: Rgba8, alpha: f32) {
    if x < 0 || y < 0 || x >= frame.width as i32 || y >= frame.height as i32 {
        return;
    }
    let a = (alpha * (f32::from(color.a) / 255.0)).clamp(0.0, 1.0);
    if a <= 0.001 {
        return;
    }
    let idx = (y as usize * frame.width as usize + x as usize) * 4;
    let dst_a = f32::from(frame.rgba[idx + 3]) / 255.0;
    let inv = 1.0 - a;
    if dst_a >= 0.999 {
        frame.rgba[idx] = (f32::from(color.r) * a + f32::from(frame.rgba[idx]) * inv).round() as u8;
        frame.rgba[idx + 1] =
            (f32::from(color.g) * a + f32::from(frame.rgba[idx + 1]) * inv).round() as u8;
        frame.rgba[idx + 2] =
            (f32::from(color.b) * a + f32::from(frame.rgba[idx + 2]) * inv).round() as u8;
        frame.rgba[idx + 3] = 255;
    } else {
        let out_a = a + dst_a * inv;
        let dst_w = dst_a * inv;
        frame.rgba[idx] =
            ((f32::from(color.r) * a + f32::from(frame.rgba[idx]) * dst_w) / out_a).round() as u8;
        frame.rgba[idx + 1] =
            ((f32::from(color.g) * a + f32::from(frame.rgba[idx + 1]) * dst_w) / out_a).round()
                as u8;
        frame.rgba[idx + 2] =
            ((f32::from(color.b) * a + f32::from(frame.rgba[idx + 2]) * dst_w) / out_a).round()
                as u8;
        frame.rgba[idx + 3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
    }
}

fn measure_line_width(font: &FontRef<'_>, text: &str, scale: PxScale) -> f32 {
    let scaled = font.as_scaled(scale);
    let mut width = 0.0f32;
    let mut prev = None;
    for ch in text.chars() {
        let id = scaled.glyph_id(ch);
        if let Some(p) = prev {
            width += scaled.kern(p, id);
        }
        width += scaled.h_advance(id);
        prev = Some(id);
    }
    width
}

fn draw_text_line(
    frame: &mut CaptureFrame,
    font: &FontRef<'_>,
    start_x: f32,
    baseline_y: f32,
    text: &str,
    color: Rgba8,
    scale: PxScale,
) {
    let scaled = font.as_scaled(scale);
    let mut pen_x = start_x;
    let mut prev = None;
    for ch in text.chars() {
        let id = scaled.glyph_id(ch);
        if let Some(p) = prev {
            pen_x += scaled.kern(p, id);
        }
        let glyph = id.with_scale_and_position(scale, point(pen_x, baseline_y));
        if let Some(outlined) = font.outline_glyph(glyph) {
            let bounds = outlined.px_bounds();
            let ox = bounds.min.x.floor() as i32;
            let oy = bounds.min.y.floor() as i32;
            outlined.draw(|gx, gy, cov| {
                blend_pixel(frame, ox + gx as i32, oy + gy as i32, color, cov);
            });
        }
        pen_x += scaled.h_advance(id);
        prev = Some(id);
    }
}

fn draw_text_annotation(
    frame: &mut CaptureFrame,
    font: &FontRef<'_>,
    pos: Pt,
    text: &str,
    color: Rgba8,
    size: f32,
    bg: bool,
) {
    let scale = PxScale::from(size.max(10.0));
    let scaled = font.as_scaled(scale);
    let ascent = scaled.ascent();
    let line_h = (scaled.height() + scaled.line_gap()).max(size * 1.25);
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        return;
    }

    if bg {
        let max_w = lines
            .iter()
            .map(|l| measure_line_width(font, l, scale))
            .fold(0.0f32, f32::max);
        let pad_x = 8.0f32;
        let pad_y = 5.0f32;
        let box_x = (pos.x - pad_x).floor() as i32;
        let box_y = (pos.y - pad_y).floor() as i32;
        let box_w = (max_w + pad_x * 2.0).ceil() as i32;
        let box_h = (lines.len() as f32 * line_h + pad_y * 2.0).ceil() as i32;
        let pill = Rgba8::new(14, 14, 16, 210);
        for y in box_y..(box_y + box_h) {
            for x in box_x..(box_x + box_w) {
                blend_pixel(frame, x, y, pill, 1.0);
            }
        }
    }

    for (i, line) in lines.iter().enumerate() {
        let baseline = pos.y + ascent + i as f32 * line_h;
        draw_text_line(frame, font, pos.x, baseline, line, color, scale);
    }
}

fn draw_centered_text(
    frame: &mut CaptureFrame,
    font: &FontRef<'_>,
    center: Pt,
    text: &str,
    color: Rgba8,
    size: f32,
) {
    let scale = PxScale::from(size.max(10.0));
    let scaled = font.as_scaled(scale);
    let w = measure_line_width(font, text, scale);
    let start_x = center.x - w * 0.5;
    let baseline_y = center.y + (scaled.ascent() + scaled.descent()) * 0.5;
    draw_text_line(frame, font, start_x, baseline_y, text, color, scale);
}

/// Wrap `inner` in an architectural Clean Frame card (subtle neutral carbon
/// gradient backdrop, soft drop shadow, 8 px rounded corners, 1 px hairline).
pub fn apply_clean_frame(inner: &CaptureFrame, padding: u32) -> CaptureFrame {
    let pad = padding.clamp(8, 128);
    let out_w = inner.width + pad * 2;
    let out_h = inner.height + pad * 2;
    let mut out = CaptureFrame {
        width: out_w,
        height: out_h,
        rgba: vec![0u8; (out_w as usize) * (out_h as usize) * 4],
    };

    let radius = 8.0f32
        .min(inner.width as f32 * 0.25)
        .min(inner.height as f32 * 0.25);
    let r_px = radius.ceil() as u32;
    let shadow_r = (pad as f32 * 0.55).clamp(6.0, 24.0);
    let sh_y_off = (pad as f32 * 0.18).clamp(2.0, 8.0);
    let rx0 = pad as f32;
    let ry0 = pad as f32;
    let rx1 = (pad + inner.width) as f32;
    let ry1 = (pad + inner.height) as f32;
    let inv_w = 1.0 / out_w.max(1) as f32;
    let inv_h = 1.0 / out_h.max(1) as f32;

    // Interior rectangle strictly inside the rounded corners is overwritten 100% opaquely
    // when `inner` is fully opaque, so skip backdrop/shadow computation there.
    let inner_opaque = inner.rgba.as_chunks::<4>().0.iter().all(|px| px[3] == 255);
    let opaque_x0 = pad + r_px;
    let opaque_x1 = (pad + inner.width).saturating_sub(r_px);
    let opaque_y0 = pad + r_px;
    let opaque_y1 = (pad + inner.height).saturating_sub(r_px);

    let paint_backdrop_px = |rgba: &mut [u8], x: u32, y: u32| {
        let u = x as f32 * inv_w;
        let v = y as f32 * inv_h;
        let t = (u * 0.65 + v * 0.35).clamp(0.0, 1.0);
        let mut r = 24.0 - t * 10.0;
        let mut g = 27.0 - t * 11.0;
        let mut b = 34.0 - t * 13.0;
        let fx = x as f32;
        let fy = y as f32 - sh_y_off;
        let dx = (rx0 - fx).max(0.0).max(fx - rx1);
        let dy = (ry0 - fy).max(0.0).max(fy - ry1);
        let dist_sq = dx * dx + dy * dy;
        if dist_sq > 0.0 && dist_sq < shadow_r * shadow_r {
            let falloff = 1.0 - dist_sq.sqrt() / shadow_r;
            let inv = 1.0 - falloff * falloff * 0.52;
            r *= inv;
            g *= inv;
            b *= inv;
        }
        let idx = (y as usize * out_w as usize + x as usize) * 4;
        rgba[idx] = r.round() as u8;
        rgba[idx + 1] = g.round() as u8;
        rgba[idx + 2] = b.round() as u8;
        rgba[idx + 3] = 255;
    };

    for y in 0..out_h {
        let in_opaque_y = inner_opaque && y >= opaque_y0 && y < opaque_y1 && opaque_x0 < opaque_x1;
        if in_opaque_y {
            for x in 0..opaque_x0 {
                paint_backdrop_px(&mut out.rgba, x, y);
            }
            for x in opaque_x1..out_w {
                paint_backdrop_px(&mut out.rgba, x, y);
            }
        } else {
            for x in 0..out_w {
                paint_backdrop_px(&mut out.rgba, x, y);
            }
        }
    }

    // Fast path: blit the opaque middle rows of `inner` via memcpy when `inner` is opaque;
    // composite alpha cleanly when `inner` has transparent gaps (e.g. Spatial multi-region).
    let inner_stride = (inner.width as usize) * 4;
    let out_stride = (out_w as usize) * 4;
    for iy in 0..inner.height {
        let in_corner_band = iy < r_px || iy + r_px >= inner.height;
        if !in_corner_band && inner_opaque {
            let src_start = iy as usize * inner_stride;
            let dst_start = (pad + iy) as usize * out_stride + (pad as usize) * 4;
            out.rgba[dst_start..dst_start + inner_stride]
                .copy_from_slice(&inner.rgba[src_start..src_start + inner_stride]);
            // 1 px subtle architectural hairline on left & right edges.
            blend_pixel(&mut out, pad as i32, (pad + iy) as i32, Rgba8::rgb(255, 255, 255), 0.12);
            blend_pixel(
                &mut out,
                (pad + inner.width - 1) as i32,
                (pad + iy) as i32,
                Rgba8::rgb(255, 255, 255),
                0.12,
            );
            continue;
        }
        for ix in 0..inner.width {
            let fx = ix as f32 + 0.5;
            let fy = iy as f32 + 0.5;
            let cx = fx.clamp(radius, inner.width as f32 - radius);
            let cy = fy.clamp(radius, inner.height as f32 - radius);
            let corner_dist = ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt();
            let cov = (radius + 0.5 - corner_dist).clamp(0.0, 1.0);
            if cov <= 0.0 {
                continue;
            }
            let src = inner.sample(ix, iy);
            blend_pixel(&mut out, (pad + ix) as i32, (pad + iy) as i32, src, cov);
            if (corner_dist - (radius - 0.8)).abs() <= 0.75
                || ix == 0
                || iy == 0
                || ix + 1 == inner.width
                || iy + 1 == inner.height
            {
                blend_pixel(
                    &mut out,
                    (pad + ix) as i32,
                    (pad + iy) as i32,
                    Rgba8::rgb(255, 255, 255),
                    0.12 * cov,
                );
            }
        }
    }

    out
}

fn pack_rgba_to_rgb(rgba: &[u8]) -> Vec<u8> {
    let px_count = rgba.len() / 4;
    let mut rgb = vec![0u8; px_count * 3];
    for (src, dst) in rgba
        .as_chunks::<4>()
        .0
        .iter()
        .zip(rgb.as_chunks_mut::<3>().0)
    {
        *dst = [src[0], src[1], src[2]];
    }
    rgb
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
    let px_count = (frame.width as usize) * (frame.height as usize);
    let mut out = Vec::with_capacity(px_count.min(4 * 1024 * 1024));
    match format {
        ImageFormat::Png => {
            let opaque = frame.rgba.as_chunks::<4>().0.iter().all(|px| px[3] == 255);
            let mut encoder = png::Encoder::new(&mut out, frame.width, frame.height);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.set_compression(png::Compression::Fast);
            encoder.set_filter(png::Filter::Sub);
            if opaque {
                encoder.set_color(png::ColorType::Rgb);
                let rgb = pack_rgba_to_rgb(&frame.rgba);
                let mut writer = encoder.write_header()?;
                writer.write_image_data(&rgb)?;
            } else {
                encoder.set_color(png::ColorType::Rgba);
                let mut writer = encoder.write_header()?;
                writer.write_image_data(&frame.rgba)?;
            }
        }
        ImageFormat::Webp => {
            let encoder = WebPEncoder::new_lossless(Cursor::new(&mut out));
            encoder.encode(
                &frame.rgba,
                frame.width,
                frame.height,
                ExtendedColorType::Rgba8,
            )?;
        }
        ImageFormat::Jpeg => {
            let rgb = pack_rgba_to_rgb(&frame.rgba);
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
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!(
        "{}.tmp-{}-{seq}",
        path.extension().and_then(|s| s.to_str()).unwrap_or("img"),
        std::process::id()
    ));
    fs::write(&tmp, bytes).map_err(|source| ExportError::Io {
        path: tmp.display().to_string(),
        source,
    })?;
    if let Err(source) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(ExportError::Io {
            path: path.display().to_string(),
            source,
        });
    }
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

        // Full-frame document with no annotations or clean frame reuses source Arc zero-copy.
        let src = Arc::new(frame);
        let full_doc = Document::new(Arc::clone(&src), PhysicalRect::new(0, 0, 64, 48));
        let fast = render_document_arc(&full_doc).unwrap();
        assert!(Arc::ptr_eq(&src, &fast));

        // Translucent PNG preserves alpha channel intact.
        let mut semi_rgba = vec![100u8, 150, 200, 128];
        semi_rgba.extend_from_slice(&[10, 20, 30, 255]);
        let semi = CaptureFrame::new(2, 1, semi_rgba).unwrap();
        let semi_png = encode_image(&semi, ImageFormat::Png, 92).unwrap();
        let semi_dec = image::load_from_memory(&semi_png).unwrap().to_rgba8();
        assert_eq!(semi_dec.as_raw().as_slice(), semi.rgba.as_slice());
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

    #[test]
    fn all_seven_tools_and_clean_frame_render_cleanly() {
        let base = CaptureFrame::new(200, 160, vec![20u8; 200 * 160 * 4]).unwrap();
        let mut doc = Document::new(Arc::new(base.clone()), PhysicalRect::new(0, 0, 200, 160));
        doc.push(Annotation::Arrow {
            from: Pt::new(10.0, 20.0),
            to: Pt::new(90.0, 20.0),
            color: Rgba8::rgb(229, 72, 77),
            width: 4.0,
        });
        doc.push(Annotation::Rect {
            rect: RectF::new(10.0, 40.0, 60.0, 40.0),
            color: Rgba8::rgb(156, 196, 255),
            width: 3.0,
            filled: true,
        });
        doc.push(Annotation::Freehand {
            points: vec![Pt::new(10.0, 100.0), Pt::new(40.0, 120.0), Pt::new(80.0, 105.0)],
            color: Rgba8::rgb(61, 188, 128),
            width: 3.0,
        });
        doc.push(Annotation::Highlighter {
            points: vec![Pt::new(100.0, 110.0), Pt::new(180.0, 110.0)],
            color: Rgba8::rgb(247, 209, 84),
            width: 14.0,
        });
        doc.push(Annotation::Text {
            pos: Pt::new(100.0, 40.0),
            text: "Bug #1".into(),
            color: Rgba8::rgb(242, 242, 242),
            size: 16.0,
            bg: true,
        });
        doc.push(Annotation::Step {
            pos: Pt::new(160.0, 80.0),
            number: 1,
            color: Rgba8::rgb(229, 72, 77),
            radius: 14.0,
        });
        doc.clean_frame = true;
        doc.clean_frame_padding = 24;

        let out = render_document(&doc).unwrap();
        assert_eq!((out.width, out.height), (248, 208));
        // Arrow midpoint inside clean frame (pad=24 + x=50, y=20) should be Garnet red.
        let arrow_px = out.sample(24 + 50, 24 + 20);
        assert!(arrow_px.r > 200 && arrow_px.g < 100, "{arrow_px:?}");
    }

    #[test]
    fn multi_region_compositing_spotlight_smart_erase_and_scaling() {
        let base = CaptureFrame::new(200, 160, vec![80u8; 200 * 160 * 4]).unwrap();
        let mut mdoc = Document::new(Arc::new(base), PhysicalRect::new(10, 10, 50, 40));
        mdoc.extra_crops.push(PhysicalRect::new(80, 30, 60, 40));
        mdoc.multi_layout = MultiLayout::StackHorizontal;
        mdoc.multi_gap = 10;
        let stacked_h = render_document(&mdoc).unwrap();
        assert_eq!((stacked_h.width, stacked_h.height), (120, 40));

        mdoc.multi_layout = MultiLayout::StackVertical;
        let stacked_v = render_document(&mdoc).unwrap();
        assert_eq!((stacked_v.width, stacked_v.height), (60, 90));

        mdoc.multi_layout = MultiLayout::Spatial;
        mdoc.push(Annotation::Spotlight {
            rect: RectF::new(15.0, 15.0, 30.0, 20.0),
        });
        mdoc.push(Annotation::SmartErase {
            rect: RectF::new(90.0, 35.0, 20.0, 15.0),
        });
        mdoc.export_scale = ExportScale::Half;
        let spatial_half = render_document(&mdoc).unwrap();
        assert_eq!((spatial_half.width, spatial_half.height), (65, 30));
    }

    #[test]
    fn multi_region_default_spatial_preserves_bounding_box_and_transparent_gaps() {
        // Two equal-sized 100x100 rectangles:
        // Left at (20, 20), Right separated horizontally and offset halfway down at (180, 70).
        // Expected Spatial output: union bounding box [20..280, 20..170] = 260x150,
        // with exact source pixels inside both boxes and transparent [0,0,0,0] in gaps & empty corners.
        let mut rgba = vec![0u8; 320 * 220 * 4];
        for y in 0..220u32 {
            for x in 0..320u32 {
                let idx = ((y * 320 + x) * 4) as usize;
                rgba[idx..idx + 4].copy_from_slice(&[
                    (x % 255) as u8,
                    (y % 255) as u8,
                    180,
                    255,
                ]);
            }
        }
        let base = Arc::new(CaptureFrame::new(320, 220, rgba).unwrap());
        let mut doc = Document::new(base.clone(), PhysicalRect::new(180, 70, 100, 100));
        doc.extra_crops.push(PhysicalRect::new(20, 20, 100, 100));
        assert_eq!(doc.multi_layout, MultiLayout::Spatial);

        let out = render_document(&doc).unwrap();
        assert_eq!((out.width, out.height), (260, 150));

        // Inside left box (20,20) -> output (0,0) has opaque source pixel.
        assert_eq!(out.sample(10, 10), base.sample(30, 30));
        // Inside right box (180,70) -> output (160,50) has opaque source pixel.
        assert_eq!(out.sample(170, 60), base.sample(190, 80));
        // Center gap between them -> transparent [0, 0, 0, 0].
        assert_eq!(out.sample(130, 75), Rgba8::new(0, 0, 0, 0));
        // Empty bottom-left corner below left box -> transparent.
        assert_eq!(out.sample(10, 130), Rgba8::new(0, 0, 0, 0));
        // Empty top-right corner above right box -> transparent.
        assert_eq!(out.sample(200, 10), Rgba8::new(0, 0, 0, 0));

        // Encoded PNG preserves full RGBA alpha transparency in gaps.
        let png_bytes = encode_image(&out, ImageFormat::Png, 92).unwrap();
        let decoded = image::load_from_memory(&png_bytes).unwrap().to_rgba8();
        assert_eq!(decoded.get_pixel(130, 75).0, [0, 0, 0, 0]);
        assert_eq!(decoded.get_pixel(10, 10).0[3], 255);

        // Clean Frame over Spatial multi-region composites transparent gaps onto backdrop (opaque).
        doc.clean_frame = true;
        doc.clean_frame_padding = 16;
        let framed = render_document(&doc).unwrap();
        assert_eq!((framed.width, framed.height), (292, 182));
        let gap_px = framed.sample(16 + 130, 16 + 75);
        assert_eq!(gap_px.a, 255, "Clean Frame gap must show opaque backdrop, not hole");
        assert!(gap_px.b >= 15 && gap_px.b <= 40, "unexpected backdrop color {gap_px:?}");
    }
}
