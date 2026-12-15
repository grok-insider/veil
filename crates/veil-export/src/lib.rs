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
use image::imageops::{FilterType, resize as imageops_resize};
use image::{ExtendedColorType, RgbaImage};
use thiserror::Error;
use tiny_skia::{
    BlendMode, Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, PixmapMut, Stroke, Transform,
};
use veil_core::geometry::{
    arrow_geometry, dash_polyline, double_arrow_geometry, ellipse_polygon, freehand_outline,
    highlighter_outline, rounded_rect_polygon,
};
use veil_core::{
    Annotation, CaptureFrame, CleanFrameStyle, Document, FillStyle, FramePreset, ImageFormat,
    ImageResize, ImageTransform, Layer, MultiLayout, PhysicalRect, Pt, RedactKind, RectF, Rgba8,
    ShapeKind, TextBg, apply_image_transform,
};

/// Embedded IBM Plex Sans SemiBold shared with `veil::theme` so the 198 KB font is linked once.
pub const FONT_SEMIBOLD: &[u8] = include_bytes!("../../veil/assets/fonts/IBMPlexSans-SemiBold.ttf");
/// Embedded IBM Plex Mono Medium shared with `veil::theme`.
pub const FONT_MONO_MEDIUM: &[u8] =
    include_bytes!("../../veil/assets/fonts/IBMPlexMono-Medium.ttf");
static CACHED_FONT: OnceLock<Option<FontRef<'static>>> = OnceLock::new();
static CACHED_MONO_FONT: OnceLock<Option<FontRef<'static>>> = OnceLock::new();
static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn embedded_font() -> Option<&'static FontRef<'static>> {
    CACHED_FONT
        .get_or_init(|| FontRef::try_from_slice(FONT_SEMIBOLD).ok())
        .as_ref()
}

fn embedded_mono_font() -> Option<&'static FontRef<'static>> {
    CACHED_MONO_FONT
        .get_or_init(|| FontRef::try_from_slice(FONT_MONO_MEDIUM).ok())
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
/// source frame and there are no extra regions, layers, transforms, resize, or Clean Frame,
/// returns `Arc::clone(&doc.source)` without copying the pixel buffer.
pub fn render_document_arc(doc: &Document) -> Result<Arc<CaptureFrame>, ExportError> {
    let crop = doc.crop.clamped_to(doc.source.width, doc.source.height);
    if crop.is_empty() && doc.extra_crops.is_empty() {
        return Err(ExportError::EmptyCrop);
    }
    let (tw, th) = doc.resize.resolve_dimensions(
        crop.width,
        crop.height,
        doc.export_scale,
        doc.source_scale,
    );
    let needs_scale = tw != crop.width || th != crop.height;
    if doc.extra_crops.is_empty()
        && doc.layers.is_empty()
        && doc.transform.is_identity()
        && doc.resize == ImageResize::Original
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

/// Render a `Document` (single or multi-region) into its final RGBA8 image in exact layer Z-order.
pub fn render_document(doc: &Document) -> Result<CaptureFrame, ExportError> {
    let crops = doc.all_crops();
    if crops.is_empty() {
        return Err(ExportError::EmptyCrop);
    }

    let mut out = if crops.len() == 1 {
        render_single_crop(&doc.source, crops[0], doc.transform, &doc.layers)?
    } else {
        render_multi_crop(&doc.source, &crops, doc.multi_layout, doc.multi_gap, &doc.layers)?
    };

    let (tw, th) = doc.resize.resolve_dimensions(
        out.width,
        out.height,
        doc.export_scale,
        doc.source_scale,
    );
    if tw != out.width || th != out.height {
        out = resize_frame_high_quality(&out, tw, th);
    }

    if doc.clean_frame {
        out = apply_clean_frame_style(&out, &doc.effective_clean_frame_style());
    }

    Ok(out)
}

fn render_single_crop(
    source: &CaptureFrame,
    crop: PhysicalRect,
    transform: ImageTransform,
    layers: &[Layer],
) -> Result<CaptureFrame, ExportError> {
    let mut out = crop_frame(source, crop)?;
    if !transform.is_identity() {
        out = apply_image_transform(&out, transform);
    }
    apply_layers_onto(&mut out, crop, layers);
    Ok(out)
}

fn render_multi_crop(
    source: &CaptureFrame,
    crops: &[PhysicalRect],
    layout: MultiLayout,
    gap: u32,
    layers: &[Layer],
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
            apply_layers_onto(&mut canvas, union_crop, layers);
            Ok(canvas)
        }
        MultiLayout::StackHorizontal | MultiLayout::StackVertical => {
            let mut rendered = Vec::with_capacity(crops.len());
            for &r in crops {
                rendered.push(render_single_crop(source, r, ImageTransform::IDENTITY, layers)?);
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

fn scale_alpha(color: Rgba8, opacity: f32) -> Rgba8 {
    let a = (f32::from(color.a) * opacity.clamp(0.0, 1.0))
        .round()
        .clamp(0.0, 255.0) as u8;
    Rgba8::new(color.r, color.g, color.b, a)
}

fn fill_solid_rect(frame: &mut CaptureFrame, rect: RectF, color: Rgba8) {
    let x0 = (rect.x.floor().max(0.0) as u32).min(frame.width);
    let y0 = (rect.y.floor().max(0.0) as u32).min(frame.height);
    let x1 = (rect.right().ceil().max(0.0) as u32).clamp(x0, frame.width);
    let y1 = (rect.bottom().ceil().max(0.0) as u32).clamp(y0, frame.height);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    // Solid redaction replaces every channel, even for translucent source colors.
    let fw = frame.width as usize;
    let px = [color.r, color.g, color.b, 255];
    for y in y0..y1 {
        for x in x0..x1 {
            let idx = (y as usize * fw + x as usize) * 4;
            frame.rgba[idx..idx + 4].copy_from_slice(&px);
        }
    }
}

fn composite_image_layer(
    out: &mut CaptureFrame,
    rect: RectF,
    pasted: &CaptureFrame,
    opacity: f32,
) {
    let alpha = opacity.clamp(0.0, 1.0);
    if alpha <= 0.001 || pasted.width == 0 || pasted.height == 0 {
        return;
    }
    let tw = rect.w.round().clamp(1.0, 8192.0) as u32;
    let th = rect.h.round().clamp(1.0, 8192.0) as u32;
    let scaled_owned;
    let src_ref = if pasted.width == tw && pasted.height == th {
        pasted
    } else {
        scaled_owned = resize_frame_high_quality(pasted, tw, th);
        &scaled_owned
    };
    let dx0 = rect.x.round() as i32;
    let dy0 = rect.y.round() as i32;
    let out_w = out.width as i32;
    let out_h = out.height as i32;
    for iy in 0..src_ref.height as i32 {
        let oy = dy0 + iy;
        if oy < 0 || oy >= out_h {
            continue;
        }
        for ix in 0..src_ref.width as i32 {
            let ox = dx0 + ix;
            if ox < 0 || ox >= out_w {
                continue;
            }
            let px = src_ref.sample(ix as u32, iy as u32);
            if px.a == 0 {
                continue;
            }
            if px.a == 255 && alpha >= 0.999 {
                let idx = (oy as usize * out.width as usize + ox as usize) * 4;
                out.rgba[idx..idx + 4].copy_from_slice(&[px.r, px.g, px.b, 255]);
            } else {
                blend_pixel(out, ox, oy, px, alpha);
            }
        }
    }
}

fn apply_layers_onto(out: &mut CaptureFrame, crop: PhysicalRect, layers: &[Layer]) {
    let spotlight_rects: Vec<RectF> = layers
        .iter()
        .filter(|l| l.visible && l.opacity > 0.001)
        .filter_map(|l| match &l.annotation {
            Annotation::Spotlight { rect, .. } => Some(translate_rect(*rect, crop)),
            _ => None,
        })
        .collect();
    let spotlight_dim = layers
        .iter()
        .filter(|l| l.visible && l.opacity > 0.001)
        .filter_map(|l| match &l.annotation {
            Annotation::Spotlight { dim_opacity, .. } => Some(*dim_opacity * l.opacity),
            _ => None,
        })
        .fold(0.0f32, f32::max);

    let mut spotlights_applied = false;
    let mut pending_erases: Vec<RectF> = Vec::new();
    let flush_erases = |frame: &mut CaptureFrame, pending: &mut Vec<RectF>| {
        if !pending.is_empty() {
            flush_smart_erase_components(frame, pending);
            pending.clear();
        }
    };

    for layer in layers {
        if !layer.visible || layer.opacity <= 0.001 {
            continue;
        }
        let op = layer.opacity.clamp(0.0, 1.0);
        match &layer.annotation {
            Annotation::SmartErase { rect } => {
                pending_erases.push(translate_rect(*rect, crop));
            }
            Annotation::Spotlight { .. } => {
                flush_erases(out, &mut pending_erases);
                if !spotlights_applied && !spotlight_rects.is_empty() {
                    apply_spotlights_with_opacity(out, &spotlight_rects, spotlight_dim);
                    spotlights_applied = true;
                }
            }
            Annotation::Redact { rect, kind } => {
                flush_erases(out, &mut pending_erases);
                apply_redact(out, translate_rect(*rect, crop), *kind);
            }
            Annotation::Image {
                rect,
                frame,
                opacity,
            } => {
                flush_erases(out, &mut pending_erases);
                composite_image_layer(out, translate_rect(*rect, crop), frame, *opacity * op);
            }
            Annotation::Text {
                pos,
                text,
                color,
                size,
                bg,
                mono,
            } => {
                flush_erases(out, &mut pending_erases);
                let font = if *mono {
                    embedded_mono_font().or_else(embedded_font)
                } else {
                    embedded_font()
                };
                if let Some(font) = font {
                    let p = translate_pt(*pos, crop);
                    draw_text_annotation(out, font, p, text, *color, *size, *bg, op);
                }
            }
            ann @ (Annotation::Arrow { .. }
            | Annotation::Rect { .. }
            | Annotation::Freehand { .. }
            | Annotation::Highlighter { .. }
            | Annotation::Step { .. }) => {
                flush_erases(out, &mut pending_erases);
                if let Some(mut pixmap) = PixmapMut::from_bytes(&mut out.rgba, out.width, out.height) {
                    draw_vector(&mut pixmap, ann, crop, op);
                }
                if let Annotation::Step {
                    pos,
                    number,
                    color,
                    radius,
                } = ann
                    && let Some(font) = embedded_font()
                {
                    let p = translate_pt(*pos, crop);
                    let fg = scale_alpha(contrasting_ink(*color), op);
                    let label = number.to_string();
                    draw_centered_text(out, font, p, &label, fg, *radius * 1.15);
                }
            }
        }
    }
    flush_erases(out, &mut pending_erases);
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
        RedactKind::Solid { color } => {
            fill_solid_rect(frame, rect, color);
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

/// Apply pixel-modifying annotations (`Redact` and `SmartErase`) onto `frame` in exact z-order,
/// translating each annotation by `(-offset_x, -offset_y)`.
///
/// Consecutive `SmartErase` operations (ignoring non-pixel vector annotations in between) are
/// grouped into connected components and solved over their unified mask so overlapping or repeated
/// erasures never sample stale/original pixels or leave seams. Shared 1:1 between live GPU preview
/// patches and final CPU export.
pub fn apply_pixel_annotations(
    frame: &mut CaptureFrame,
    annotations: &[Annotation],
    offset_x: f32,
    offset_y: f32,
) {
    let mut pending_erases: Vec<RectF> = Vec::new();
    for ann in annotations {
        match ann {
            Annotation::SmartErase { rect } => {
                pending_erases.push(RectF::new(
                    rect.x - offset_x,
                    rect.y - offset_y,
                    rect.w,
                    rect.h,
                ));
            }
            Annotation::Redact { rect, kind } => {
                if !pending_erases.is_empty() {
                    flush_smart_erase_components(frame, &pending_erases);
                    pending_erases.clear();
                }
                let local = RectF::new(rect.x - offset_x, rect.y - offset_y, rect.w, rect.h);
                apply_redact(frame, local, *kind);
            }
            _ => {}
        }
    }
    if !pending_erases.is_empty() {
        flush_smart_erase_components(frame, &pending_erases);
    }
}

fn rects_touch_within(a: RectF, b: RectF, margin: f32) -> bool {
    a.x - margin <= b.right()
        && a.right() + margin >= b.x
        && a.y - margin <= b.bottom()
        && a.bottom() + margin >= b.y
}

fn flush_smart_erase_components(frame: &mut CaptureFrame, rects: &[RectF]) {
    let n = rects.len();
    if n == 0 {
        return;
    }
    if n == 1 {
        apply_smart_erase_union(frame, rects);
        return;
    }
    let mut visited = vec![false; n];
    let mut queue = Vec::with_capacity(n);
    let mut comp = Vec::with_capacity(n);
    for i in 0..n {
        if visited[i] {
            continue;
        }
        visited[i] = true;
        queue.clear();
        comp.clear();
        queue.push(i);
        while let Some(cur) = queue.pop() {
            comp.push(rects[cur]);
            for j in 0..n {
                if !visited[j] && rects_touch_within(rects[cur], rects[j], 2.0) {
                    visited[j] = true;
                    queue.push(j);
                }
            }
        }
        apply_smart_erase_union(frame, &comp);
    }
}

/// Seamless content-aware background heal (`SmartErase`) for a single rectangle.
/// Delegates to [`apply_smart_erase_union`] with outlier-filtered boundary + pyramidal harmonic fill.
pub fn apply_smart_erase(frame: &mut CaptureFrame, rect: RectF) {
    apply_smart_erase_union(frame, &[rect]);
}

/// Multi-scale harmonic (Laplace) border-diffusion heal over the union of one or more
/// `SmartErase` rectangles:
/// 1. Builds a unified binary mask `M = ⋃ rects` so overlapping/re-erased areas share one clean
///    exterior contour with zero internal seams or ghost pixels.
/// 2. Median-filters the 1 px exterior boundary shell (rejecting stray 1–3 px text/line strokes
///    grazing an edge so they never smear inward).
/// 3. Solves `∇²u = 0` coarse-to-fine via pyramidal initialization + SOR Gauss-Seidel relaxation,
///    writing strictly inside `M` without touching any exterior pixel.
pub fn apply_smart_erase_union(frame: &mut CaptureFrame, rects: &[RectF]) {
    if rects.is_empty() || frame.width == 0 || frame.height == 0 {
        return;
    }
    let fw = frame.width;
    let fh = frame.height;
    let mut clamped: Vec<(u32, u32, u32, u32)> = Vec::with_capacity(rects.len());
    let mut ux0 = fw;
    let mut uy0 = fh;
    let mut ux1 = 0u32;
    let mut uy1 = 0u32;
    for r in rects {
        let x0 = (r.x.floor().max(0.0) as u32).min(fw);
        let y0 = (r.y.floor().max(0.0) as u32).min(fh);
        let x1 = (r.right().ceil().max(0.0) as u32).clamp(x0, fw);
        let y1 = (r.bottom().ceil().max(0.0) as u32).clamp(y0, fh);
        if x1 > x0 && y1 > y0 {
            ux0 = ux0.min(x0);
            uy0 = uy0.min(y0);
            ux1 = ux1.max(x1);
            uy1 = uy1.max(y1);
            clamped.push((x0, y0, x1, y1));
        }
    }
    if clamped.is_empty() || ux1 <= ux0 || uy1 <= uy0 {
        return;
    }

    // 3 px exterior margin so the boundary median filter can sample clean exterior neighbors.
    const MARGIN: u32 = 3;
    let px0 = ux0.saturating_sub(MARGIN);
    let py0 = uy0.saturating_sub(MARGIN);
    let px1 = (ux1 + MARGIN).min(fw);
    let py1 = (uy1 + MARGIN).min(fh);
    let sw = (px1 - px0) as usize;
    let sh = (py1 - py0) as usize;
    let len = sw * sh;

    let mut mask = vec![false; len];
    for &(rx0, ry0, rx1, ry1) in &clamped {
        let lx0 = (rx0 - px0) as usize;
        let ly0 = (ry0 - py0) as usize;
        let lx1 = (rx1 - px0) as usize;
        let ly1 = (ry1 - py0) as usize;
        for y in ly0..ly1 {
            let row = y * sw;
            mask[row + lx0..row + lx1].fill(true);
        }
    }

    let mut raw_r = vec![0.0f32; len];
    let mut raw_g = vec![0.0f32; len];
    let mut raw_b = vec![0.0f32; len];
    let fwu = fw as usize;
    for y in 0..sh {
        let src_row = (py0 as usize + y) * fwu + px0 as usize;
        let dst_row = y * sw;
        for x in 0..sw {
            let off = (src_row + x) * 4;
            raw_r[dst_row + x] = f32::from(frame.rgba[off]);
            raw_g[dst_row + x] = f32::from(frame.rgba[off + 1]);
            raw_b[dst_row + x] = f32::from(frame.rgba[off + 2]);
        }
    }

    // Identify 1 px exterior boundary pixels (4-adjacent to the masked region).
    let mut is_boundary = vec![false; len];
    let mut boundary_indices: Vec<usize> = Vec::new();
    for y in 0..sh {
        for x in 0..sw {
            let idx = y * sw + x;
            if mask[idx] {
                continue;
            }
            let touches_mask = (x > 0 && mask[idx - 1])
                || (x + 1 < sw && mask[idx + 1])
                || (y > 0 && mask[idx - sw])
                || (y + 1 < sh && mask[idx + sw]);
            if touches_mask {
                is_boundary[idx] = true;
                boundary_indices.push(idx);
            }
        }
    }
    if boundary_indices.is_empty() {
        return;
    }

    // Outlier-resistant boundary conditioning: channel-wise median across nearby boundary pixels
    // in a 7x7 window rejects stray 1-3 px text/line strokes grazing an edge while preserving
    // smooth gradients and flat backgrounds cleanly.
    let mut r0 = raw_r.clone();
    let mut g0 = raw_g.clone();
    let mut b0 = raw_b.clone();
    let mut win_r: Vec<f32> = Vec::with_capacity(25);
    let mut win_g: Vec<f32> = Vec::with_capacity(25);
    let mut win_b: Vec<f32> = Vec::with_capacity(25);
    let mut min_r = f32::INFINITY;
    let mut max_r = f32::NEG_INFINITY;
    let mut min_g = f32::INFINITY;
    let mut max_g = f32::NEG_INFINITY;
    let mut min_b = f32::INFINITY;
    let mut max_b = f32::NEG_INFINITY;

    for &idx in &boundary_indices {
        let bx = (idx % sw) as isize;
        let by = (idx / sw) as isize;
        win_r.clear();
        win_g.clear();
        win_b.clear();
        let y_lo = (by - 3).max(0) as usize;
        let y_hi = (by + 3).min(sh as isize - 1) as usize;
        let x_lo = (bx - 3).max(0) as usize;
        let x_hi = (bx + 3).min(sw as isize - 1) as usize;
        for ny in y_lo..=y_hi {
            let row = ny * sw;
            for nx in x_lo..=x_hi {
                let nidx = row + nx;
                if is_boundary[nidx] {
                    win_r.push(raw_r[nidx]);
                    win_g.push(raw_g[nidx]);
                    win_b.push(raw_b[nidx]);
                }
            }
        }
        let (mr, mg, mb) = if win_r.len() >= 3 {
            (
                median_f32(&mut win_r),
                median_f32(&mut win_g),
                median_f32(&mut win_b),
            )
        } else {
            (raw_r[idx], raw_g[idx], raw_b[idx])
        };
        r0[idx] = mr;
        g0[idx] = mg;
        b0[idx] = mb;
        min_r = min_r.min(mr);
        max_r = max_r.max(mr);
        min_g = min_g.min(mg);
        max_g = max_g.max(mg);
        min_b = min_b.min(mb);
        max_b = max_b.max(mb);
    }

    // Fast path: flat filtered boundary (covers most solid UI backgrounds in ~0.02 ms).
    if (max_r - min_r) <= 0.5 && (max_g - min_g) <= 0.5 && (max_b - min_b) <= 0.5 {
        let fr = ((min_r + max_r) * 0.5).round().clamp(0.0, 255.0) as u8;
        let fg = ((min_g + max_g) * 0.5).round().clamp(0.0, 255.0) as u8;
        let fb = ((min_b + max_b) * 0.5).round().clamp(0.0, 255.0) as u8;
        for y in 0..sh {
            let src_row = y * sw;
            let dst_row = (py0 as usize + y) * fwu + px0 as usize;
            for x in 0..sw {
                if mask[src_row + x] {
                    let off = (dst_row + x) * 4;
                    frame.rgba[off] = fr;
                    frame.rgba[off + 1] = fg;
                    frame.rgba[off + 2] = fb;
                    frame.rgba[off + 3] = 255;
                }
            }
        }
        return;
    }

    // Multi-scale pyramidal harmonic solver (`∇²u = 0`) over the unified mask.
    // Only the median-filtered 1 px boundary (`known = is_boundary`) feeds Dirichlet values into
    // coarse levels so unrelated text 2–3 px outside the mask can never leak into the pyramid.
    struct PyramidLevel {
        w: usize,
        h: usize,
        mask: Vec<bool>,
        known: Vec<bool>,
        r: Vec<f32>,
        g: Vec<f32>,
        b: Vec<f32>,
    }

    let mut levels: Vec<PyramidLevel> = Vec::with_capacity(8);
    levels.push(PyramidLevel {
        w: sw,
        h: sh,
        mask,
        known: is_boundary,
        r: r0,
        g: g0,
        b: b0,
    });

    while levels.len() < 7 {
        let prev = levels.last().unwrap();
        if prev.w <= 8 && prev.h <= 8 {
            break;
        }
        let nw = prev.w.div_ceil(2);
        let nh = prev.h.div_ceil(2);
        let nlen = nw * nh;
        let mut nmask = vec![false; nlen];
        let mut nknown = vec![false; nlen];
        let mut nr = vec![0.0f32; nlen];
        let mut ng = vec![0.0f32; nlen];
        let mut nb = vec![0.0f32; nlen];
        for cy in 0..nh {
            let y0 = cy * 2;
            let y1 = (y0 + 1).min(prev.h - 1);
            for cx in 0..nw {
                let x0 = cx * 2;
                let x1 = (x0 + 1).min(prev.w - 1);
                let coords = [(x0, y0), (x1, y0), (x0, y1), (x1, y1)];
                let mut sum_r = 0.0f32;
                let mut sum_g = 0.0f32;
                let mut sum_b = 0.0f32;
                let mut known_count = 0u32;
                let mut has_mask = false;
                for &(fx, fy) in &coords {
                    let fi = fy * prev.w + fx;
                    if prev.known[fi] {
                        sum_r += prev.r[fi];
                        sum_g += prev.g[fi];
                        sum_b += prev.b[fi];
                        known_count += 1;
                    }
                    if prev.mask[fi] {
                        has_mask = true;
                    }
                }
                let ci = cy * nw + cx;
                if known_count > 0 {
                    let inv = 1.0 / known_count as f32;
                    nknown[ci] = true;
                    nr[ci] = sum_r * inv;
                    ng[ci] = sum_g * inv;
                    nb[ci] = sum_b * inv;
                } else if has_mask {
                    nmask[ci] = true;
                }
            }
        }
        levels.push(PyramidLevel {
            w: nw,
            h: nh,
            mask: nmask,
            known: nknown,
            r: nr,
            g: ng,
            b: nb,
        });
    }

    // Initialize coarsest level masked cells to mean boundary value, then solve coarse-to-fine.
    let top_idx = levels.len() - 1;
    {
        let top = &mut levels[top_idx];
        let mut mean_r = 0.0f32;
        let mut mean_g = 0.0f32;
        let mut mean_b = 0.0f32;
        let mut known_n = 0u32;
        for i in 0..(top.w * top.h) {
            if top.known[i] {
                mean_r += top.r[i];
                mean_g += top.g[i];
                mean_b += top.b[i];
                known_n += 1;
            }
        }
        if known_n > 0 {
            let inv = 1.0 / known_n as f32;
            mean_r *= inv;
            mean_g *= inv;
            mean_b *= inv;
        }
        for i in 0..(top.w * top.h) {
            if top.mask[i] {
                top.r[i] = mean_r;
                top.g[i] = mean_g;
                top.b[i] = mean_b;
            }
        }
        relax_harmonic(
            top.w,
            top.h,
            &top.mask,
            &top.known,
            &mut top.r,
            &mut top.g,
            &mut top.b,
            32,
            1.5,
        );
    }

    for lvl in (0..top_idx).rev() {
        let (fine_slice, coarse_slice) = levels.split_at_mut(lvl + 1);
        let fine = &mut fine_slice[lvl];
        let coarse = &coarse_slice[0];
        // Bilinearly upsample coarse active (mask or known) solution into masked fine cells only.
        for fy in 0..fine.h {
            let sy = (fy as f32 * 0.5).clamp(0.0, (coarse.h - 1) as f32);
            let y0 = sy.floor() as usize;
            let y1 = (y0 + 1).min(coarse.h - 1);
            let ty = sy - y0 as f32;
            for fx in 0..fine.w {
                let fi = fy * fine.w + fx;
                if !fine.mask[fi] {
                    continue;
                }
                let sx = (fx as f32 * 0.5).clamp(0.0, (coarse.w - 1) as f32);
                let x0 = sx.floor() as usize;
                let x1 = (x0 + 1).min(coarse.w - 1);
                let tx = sx - x0 as f32;
                let samples = [
                    (y0 * coarse.w + x0, (1.0 - tx) * (1.0 - ty)),
                    (y0 * coarse.w + x1, tx * (1.0 - ty)),
                    (y1 * coarse.w + x0, (1.0 - tx) * ty),
                    (y1 * coarse.w + x1, tx * ty),
                ];
                let mut sr = 0.0f32;
                let mut sg = 0.0f32;
                let mut sb = 0.0f32;
                let mut sw_tot = 0.0f32;
                for (ci, w) in samples {
                    if coarse.mask[ci] || coarse.known[ci] {
                        sr += coarse.r[ci] * w;
                        sg += coarse.g[ci] * w;
                        sb += coarse.b[ci] * w;
                        sw_tot += w;
                    }
                }
                if sw_tot > 0.0 {
                    let inv = 1.0 / sw_tot;
                    fine.r[fi] = sr * inv;
                    fine.g[fi] = sg * inv;
                    fine.b[fi] = sb * inv;
                }
            }
        }
        let (iters, omega) = if lvl == 0 { (24, 1.65) } else { (16, 1.60) };
        relax_harmonic(
            fine.w,
            fine.h,
            &fine.mask,
            &fine.known,
            &mut fine.r,
            &mut fine.g,
            &mut fine.b,
            iters,
            omega,
        );
    }

    let base = &levels[0];
    for y in 0..sh {
        let src_row = y * sw;
        let dst_row = (py0 as usize + y) * fwu + px0 as usize;
        for x in 0..sw {
            let si = src_row + x;
            if base.mask[si] {
                let off = (dst_row + x) * 4;
                frame.rgba[off] = base.r[si].round().clamp(0.0, 255.0) as u8;
                frame.rgba[off + 1] = base.g[si].round().clamp(0.0, 255.0) as u8;
                frame.rgba[off + 2] = base.b[si].round().clamp(0.0, 255.0) as u8;
                frame.rgba[off + 3] = 255;
            }
        }
    }
}

fn median_f32(vals: &mut [f32]) -> f32 {
    let mid = vals.len() / 2;
    vals.select_nth_unstable_by(mid, f32::total_cmp);
    vals[mid]
}

#[allow(clippy::too_many_arguments)]
fn relax_harmonic(
    w: usize,
    h: usize,
    mask: &[bool],
    known: &[bool],
    r: &mut [f32],
    g: &mut [f32],
    b: &mut [f32],
    iters: usize,
    omega: f32,
) {
    for _ in 0..iters {
        for y in 0..h {
            let row = y * w;
            let has_up = y > 0;
            let has_dn = y + 1 < h;
            for x in 0..w {
                let i = row + x;
                if !mask[i] {
                    continue;
                }
                let mut sr = 0.0f32;
                let mut sg = 0.0f32;
                let mut sb = 0.0f32;
                let mut cnt = 0.0f32;
                if x > 0 && (mask[i - 1] || known[i - 1]) {
                    sr += r[i - 1];
                    sg += g[i - 1];
                    sb += b[i - 1];
                    cnt += 1.0;
                }
                if x + 1 < w && (mask[i + 1] || known[i + 1]) {
                    sr += r[i + 1];
                    sg += g[i + 1];
                    sb += b[i + 1];
                    cnt += 1.0;
                }
                if has_up && (mask[i - w] || known[i - w]) {
                    sr += r[i - w];
                    sg += g[i - w];
                    sb += b[i - w];
                    cnt += 1.0;
                }
                if has_dn && (mask[i + w] || known[i + w]) {
                    sr += r[i + w];
                    sg += g[i + w];
                    sb += b[i + w];
                    cnt += 1.0;
                }
                if cnt > 0.0 {
                    let inv = 1.0 / cnt;
                    r[i] = (r[i] + omega * (sr * inv - r[i])).clamp(0.0, 255.0);
                    g[i] = (g[i] + omega * (sg * inv - g[i])).clamp(0.0, 255.0);
                    b[i] = (b[i] + omega * (sb * inv - b[i])).clamp(0.0, 255.0);
                }
            }
        }
    }
}

fn dim_pixel_slice(row_px: &mut [[u8; 4]], factor: u16) {
    for px in row_px {
        if px[3] > 0 {
            px[0] = ((u16::from(px[0]) * factor) / 255) as u8;
            px[1] = ((u16::from(px[1]) * factor) / 255) as u8;
            px[2] = ((u16::from(px[2]) * factor) / 255) as u8;
        }
    }
}

/// Dim every pixel outside the union of `rects` inside `frame` by `dim_opacity` (`0.0..=0.95`).
pub fn apply_spotlights_with_opacity(frame: &mut CaptureFrame, rects: &[RectF], dim_opacity: f32) {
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
    let keep = (1.0 - dim_opacity.clamp(0.0, 0.95)).clamp(0.05, 1.0);
    let factor = (keep * 255.0).round() as u16;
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
            dim_pixel_slice(row_px, factor);
            continue;
        }
        spans.sort_unstable_by_key(|s| s.0);
        let mut cursor = 0usize;
        for &(sx0, sx1) in &spans {
            if sx0 > cursor {
                dim_pixel_slice(&mut row_px[cursor..sx0.min(w)], factor);
            }
            cursor = cursor.max(sx1);
        }
        if cursor < w {
            dim_pixel_slice(&mut row_px[cursor..w], factor);
        }
    }
}

/// Dim every pixel outside the union of `rects` inside `frame` (Spotlight annotation).
pub fn apply_spotlights(frame: &mut CaptureFrame, rects: &[RectF]) {
    apply_spotlights_with_opacity(frame, rects, 0.58);
}

/// High-quality Lanczos3 resize of an RGBA8 frame (supports both enlarging and shrinking).
pub fn resize_frame_high_quality(frame: &CaptureFrame, target_w: u32, target_h: u32) -> CaptureFrame {
    let tw = target_w.max(1);
    let th = target_h.max(1);
    if frame.width == tw && frame.height == th {
        return frame.clone();
    }
    if frame.width == 0 || frame.height == 0 {
        return CaptureFrame {
            width: tw,
            height: th,
            rgba: vec![0u8; (tw as usize) * (th as usize) * 4],
        };
    }
    if let Some(src) = RgbaImage::from_raw(frame.width, frame.height, frame.rgba.clone()) {
        let resized = imageops_resize(&src, tw, th, FilterType::Lanczos3);
        return CaptureFrame {
            width: tw,
            height: th,
            rgba: resized.into_raw(),
        };
    }
    scale_frame_bilinear(frame, tw, th)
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
    let step = ((crop.width.max(crop.height)) / 600).max(1);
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

fn polygon_path(points: &[Pt], closed: bool) -> Option<tiny_skia::Path> {
    let (first, rest) = points.split_first()?;
    let mut pb = PathBuilder::new();
    pb.move_to(first.x, first.y);
    for pt in rest {
        pb.line_to(pt.x, pt.y);
    }
    if closed {
        pb.close();
    }
    pb.finish()
}

fn stroke_segments(pixmap: &mut PixmapMut<'_>, segs: &[(Pt, Pt)], width: f32, color: Rgba8) {
    if segs.is_empty() || color.a == 0 {
        return;
    }
    let mut paint = Paint {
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
    let mut pb = PathBuilder::new();
    for &(a, b) in segs {
        pb.move_to(a.x, a.y);
        pb.line_to(b.x, b.y);
    }
    if let Some(path) = pb.finish() {
        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

fn fill_triangle(pixmap: &mut PixmapMut<'_>, tri: [Pt; 3], paint: &Paint<'_>) {
    let mut hb = PathBuilder::new();
    hb.move_to(tri[0].x, tri[0].y);
    hb.line_to(tri[1].x, tri[1].y);
    hb.line_to(tri[2].x, tri[2].y);
    hb.close();
    if let Some(path) = hb.finish() {
        pixmap.fill_path(&path, paint, FillRule::Winding, Transform::identity(), None);
    }
}

fn draw_vector(pixmap: &mut PixmapMut<'_>, ann: &Annotation, crop: PhysicalRect, opacity: f32) {
    match ann {
        Annotation::Arrow {
            from,
            to,
            color,
            width,
            double_headed,
            dashed,
        } => {
            let a = translate_pt(*from, crop);
            let b = translate_pt(*to, crop);
            let col = scale_alpha(*color, opacity);
            let mut paint = Paint {
                anti_alias: true,
                ..Paint::default()
            };
            paint.set_color(to_skia_color(col));

            if *double_headed {
                let Some((shaft_start, shaft_end, head_a, head_b)) =
                    double_arrow_geometry(a, b, *width)
                else {
                    return;
                };
                if *dashed {
                    let dash = (*width * 2.5).max(8.0);
                    let gap = (*width * 1.8).max(6.0);
                    let segs = dash_polyline(&[shaft_start, shaft_end], false, dash, gap);
                    stroke_segments(pixmap, &segs, *width, col);
                } else {
                    stroke_segments(pixmap, &[(shaft_start, shaft_end)], *width, col);
                }
                fill_triangle(pixmap, head_a, &paint);
                fill_triangle(pixmap, head_b, &paint);
            } else {
                let Some((shaft_end, head)) = arrow_geometry(a, b, *width) else {
                    return;
                };
                if *dashed {
                    let dash = (*width * 2.5).max(8.0);
                    let gap = (*width * 1.8).max(6.0);
                    let segs = dash_polyline(&[a, shaft_end], false, dash, gap);
                    stroke_segments(pixmap, &segs, *width, col);
                } else {
                    stroke_segments(pixmap, &[(a, shaft_end)], *width, col);
                }
                fill_triangle(pixmap, head, &paint);
            }
        }
        Annotation::Rect {
            rect,
            color,
            width,
            fill,
            corner_radius,
            dashed,
            shape,
        } => {
            let r = translate_rect(*rect, crop);
            if r.w < 1.0 || r.h < 1.0 {
                return;
            }
            let poly = match shape {
                ShapeKind::Rect => rounded_rect_polygon(r, *corner_radius),
                ShapeKind::Ellipse => ellipse_polygon(r, 48),
            };
            let Some(path) = polygon_path(&poly, true) else {
                return;
            };
            let mut paint = Paint {
                anti_alias: true,
                ..Paint::default()
            };
            match fill {
                FillStyle::Outline => {}
                FillStyle::Tinted => {
                    let a = (48.0 * opacity).round().clamp(0.0, 255.0) as u8;
                    paint.set_color(Color::from_rgba8(color.r, color.g, color.b, a));
                    pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
                }
                FillStyle::Solid => {
                    let col = scale_alpha(*color, opacity);
                    paint.set_color(to_skia_color(col));
                    pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
                    return;
                }
            }
            let col = scale_alpha(*color, opacity);
            if *dashed {
                let dash = (*width * 2.5).max(8.0);
                let gap = (*width * 1.8).max(6.0);
                let segs = dash_polyline(&poly, true, dash, gap);
                stroke_segments(pixmap, &segs, *width, col);
            } else {
                paint.set_color(to_skia_color(col));
                let join = if *shape == ShapeKind::Rect && *corner_radius <= 0.5 {
                    LineJoin::Miter
                } else {
                    LineJoin::Round
                };
                let stroke = Stroke {
                    width: *width,
                    line_join: join,
                    ..Stroke::default()
                };
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        Annotation::Freehand {
            points,
            color,
            width,
            opacity: stroke_op,
        } => {
            let outline = freehand_outline(points, *width, true);
            let col = scale_alpha(*color, stroke_op * opacity);
            fill_polygon(pixmap, &outline, crop, col, BlendMode::SourceOver);
        }
        Annotation::Highlighter {
            points,
            color,
            width,
            opacity: stroke_op,
        } => {
            let outline = highlighter_outline(points, *width, true);
            let col = scale_alpha(*color, stroke_op * opacity);
            fill_polygon(pixmap, &outline, crop, col, BlendMode::SourceOver);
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
                paint.set_color(to_skia_color(scale_alpha(*color, opacity)));
                pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
            }
        }
        Annotation::Redact { .. }
        | Annotation::Text { .. }
        | Annotation::Spotlight { .. }
        | Annotation::SmartErase { .. }
        | Annotation::Image { .. } => {}
    }
}

fn fill_polygon(
    pixmap: &mut PixmapMut<'_>,
    points: &[Pt],
    crop: PhysicalRect,
    color: Rgba8,
    blend_mode: BlendMode,
) {
    let Some((first, rest)) = points.split_first() else {
        return;
    };
    if rest.len() < 2 {
        return;
    }
    let mut pb = PathBuilder::new();
    let p0 = translate_pt(*first, crop);
    pb.move_to(p0.x, p0.y);
    for pt in rest {
        let p = translate_pt(*pt, crop);
        pb.line_to(p.x, p.y);
    }
    pb.close();
    let Some(path) = pb.finish() else {
        return;
    };
    let mut paint = Paint {
        blend_mode,
        anti_alias: true,
        ..Paint::default()
    };
    paint.set_color(to_skia_color(color));
    pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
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

#[allow(clippy::too_many_arguments)]
fn draw_text_annotation(
    frame: &mut CaptureFrame,
    font: &FontRef<'_>,
    pos: Pt,
    text: &str,
    color: Rgba8,
    size: f32,
    bg: TextBg,
    opacity: f32,
) {
    let scale = PxScale::from(size.max(10.0));
    let scaled = font.as_scaled(scale);
    let ascent = scaled.ascent();
    let line_h = (scaled.height() + scaled.line_gap()).max(size * 1.25);
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        return;
    }

    let ink = match bg {
        TextBg::None | TextBg::DarkPill => scale_alpha(color, opacity),
        TextBg::TintedPill => scale_alpha(contrasting_ink(color), opacity),
    };

    if bg != TextBg::None {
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
        let pill = match bg {
            TextBg::DarkPill => scale_alpha(Rgba8::new(14, 14, 16, 210), opacity),
            TextBg::TintedPill => scale_alpha(color, opacity),
            TextBg::None => unreachable!(),
        };
        for y in box_y..(box_y + box_h) {
            for x in box_x..(box_x + box_w) {
                blend_pixel(frame, x, y, pill, 1.0);
            }
        }
    }

    for (i, line) in lines.iter().enumerate() {
        let baseline = pos.y + ascent + i as f32 * line_h;
        draw_text_line(frame, font, pos.x, baseline, line, ink, scale);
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

/// Wrap `inner` in a Clean Frame presentation card with configurable preset,
/// custom backdrop color, padding, rounded corners, and drop shadow.
pub fn apply_clean_frame(inner: &CaptureFrame, padding: u32) -> CaptureFrame {
    let style = CleanFrameStyle {
        padding,
        ..CleanFrameStyle::default()
    };
    apply_clean_frame_style(inner, &style)
}

pub fn apply_clean_frame_style(inner: &CaptureFrame, style: &CleanFrameStyle) -> CaptureFrame {
    let pad = style.padding.clamp(8, 128);
    let out_w = inner.width + pad * 2;
    let out_h = inner.height + pad * 2;
    let mut out = CaptureFrame {
        width: out_w,
        height: out_h,
        rgba: vec![0u8; (out_w as usize) * (out_h as usize) * 4],
    };

    let radius = (style.corner_radius as f32)
        .min(inner.width as f32 * 0.25)
        .min(inner.height as f32 * 0.25)
        .max(0.0);
    let r_px = radius.ceil() as u32;
    let shadow_r = (pad as f32 * 0.55).clamp(6.0, 24.0);
    let sh_y_off = (pad as f32 * 0.18).clamp(2.0, 8.0);
    let rx0 = pad as f32;
    let ry0 = pad as f32;
    let rx1 = (pad + inner.width) as f32;
    let ry1 = (pad + inner.height) as f32;
    let inv_w = 1.0 / out_w.max(1) as f32;
    let inv_h = 1.0 / out_h.max(1) as f32;

    let transparent_bg = style.preset == FramePreset::None;
    let (tl, br) = match style.preset {
        FramePreset::Custom => {
            let c = style.custom_color;
            (
                [c.r, c.g, c.b],
                [
                    c.r.saturating_sub(14),
                    c.g.saturating_sub(14),
                    c.b.saturating_sub(14),
                ],
            )
        }
        other => other.swatch_rgb(),
    };
    let light_bg = !transparent_bg
        && (0.299 * f32::from(tl[0]) + 0.587 * f32::from(tl[1]) + 0.114 * f32::from(tl[2]))
            > 160.0;
    let hairline = if light_bg {
        Rgba8::rgb(0, 0, 0)
    } else {
        Rgba8::rgb(255, 255, 255)
    };

    let inner_opaque = inner.rgba.as_chunks::<4>().0.iter().all(|px| px[3] == 255);
    let opaque_x0 = pad + r_px;
    let opaque_x1 = (pad + inner.width).saturating_sub(r_px);
    let opaque_y0 = pad + r_px;
    let opaque_y1 = (pad + inner.height).saturating_sub(r_px);

    let paint_backdrop_px = |rgba: &mut [u8], x: u32, y: u32| {
        let fx = x as f32;
        let fy = y as f32 - sh_y_off;
        let dx = (rx0 - fx).max(0.0).max(fx - rx1);
        let dy = (ry0 - fy).max(0.0).max(fy - ry1);
        let dist_sq = dx * dx + dy * dy;
        let shadow_falloff = if style.shadow && dist_sq > 0.0 && dist_sq < shadow_r * shadow_r {
            1.0 - dist_sq.sqrt() / shadow_r
        } else {
            0.0
        };
        let idx = (y as usize * out_w as usize + x as usize) * 4;
        if transparent_bg {
            let sh_alpha = (shadow_falloff * shadow_falloff * 0.45 * 255.0)
                .round()
                .clamp(0.0, 255.0) as u8;
            rgba[idx..idx + 4].copy_from_slice(&[0, 0, 0, sh_alpha]);
            return;
        }
        let u = x as f32 * inv_w;
        let v = y as f32 * inv_h;
        let t = (u * 0.65 + v * 0.35).clamp(0.0, 1.0);
        let mut r = f32::from(tl[0]) + (f32::from(br[0]) - f32::from(tl[0])) * t;
        let mut g = f32::from(tl[1]) + (f32::from(br[1]) - f32::from(tl[1])) * t;
        let mut b = f32::from(tl[2]) + (f32::from(br[2]) - f32::from(tl[2])) * t;
        if shadow_falloff > 0.0 {
            let inv = 1.0 - shadow_falloff * shadow_falloff * 0.52;
            r *= inv;
            g *= inv;
            b *= inv;
        }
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

    let inner_stride = (inner.width as usize) * 4;
    let out_stride = (out_w as usize) * 4;
    for iy in 0..inner.height {
        let in_corner_band = radius > 0.5 && (iy < r_px || iy + r_px >= inner.height);
        if !in_corner_band && inner_opaque {
            let src_start = iy as usize * inner_stride;
            let dst_start = (pad + iy) as usize * out_stride + (pad as usize) * 4;
            out.rgba[dst_start..dst_start + inner_stride]
                .copy_from_slice(&inner.rgba[src_start..src_start + inner_stride]);
            blend_pixel(&mut out, pad as i32, (pad + iy) as i32, hairline, 0.12);
            blend_pixel(
                &mut out,
                (pad + inner.width - 1) as i32,
                (pad + iy) as i32,
                hairline,
                0.12,
            );
            continue;
        }
        for ix in 0..inner.width {
            let cov = if radius <= 0.5 {
                1.0
            } else {
                let fx = ix as f32 + 0.5;
                let fy = iy as f32 + 0.5;
                let cx = fx.clamp(radius, inner.width as f32 - radius);
                let cy = fy.clamp(radius, inner.height as f32 - radius);
                let corner_dist = ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt();
                (radius + 0.5 - corner_dist).clamp(0.0, 1.0)
            };
            if cov <= 0.0 {
                continue;
            }
            let src = inner.sample(ix, iy);
            blend_pixel(&mut out, (pad + ix) as i32, (pad + iy) as i32, src, cov);
            let on_rim = if radius <= 0.5 {
                ix == 0 || iy == 0 || ix + 1 == inner.width || iy + 1 == inner.height
            } else {
                let fx = ix as f32 + 0.5;
                let fy = iy as f32 + 0.5;
                let cx = fx.clamp(radius, inner.width as f32 - radius);
                let cy = fy.clamp(radius, inner.height as f32 - radius);
                let corner_dist = ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt();
                (corner_dist - (radius - 0.8)).abs() <= 0.75
                    || ix == 0
                    || iy == 0
                    || ix + 1 == inner.width
                    || iy + 1 == inner.height
            };
            if on_rim {
                blend_pixel(
                    &mut out,
                    (pad + ix) as i32,
                    (pad + iy) as i32,
                    hairline,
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
    use veil_core::ExportScale;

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
    fn solid_redaction_ignores_layer_and_color_alpha_but_respects_visibility() {
        let base = Arc::new(solid_frame(3, 1, Rgba8::rgb(213, 91, 77)));
        let mut doc = Document::new(base.clone(), PhysicalRect::new(0, 0, 3, 1));
        doc.push(Annotation::Redact {
            rect: RectF::new(1.1, 0.0, 0.8, 1.0),
            kind: RedactKind::Solid {
                color: Rgba8::new(1, 2, 3, 0),
            },
        });
        doc.layers[0].opacity = 0.1;
        let out = render_document(&doc).unwrap();
        assert_eq!(&out.rgba[4..8], &[1, 2, 3, 255]);
        assert_eq!(&out.rgba[..4], &base.rgba[..4]);
        assert_eq!(&out.rgba[8..], &base.rgba[8..]);
        doc.layers[0].visible = false;
        assert_eq!(render_document(&doc).unwrap().rgba, base.rgba);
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
    fn all_tools_and_clean_frame_render_cleanly() {
        let base = CaptureFrame::new(200, 160, vec![20u8; 200 * 160 * 4]).unwrap();
        let mut doc = Document::new(Arc::new(base.clone()), PhysicalRect::new(0, 0, 200, 160));
        doc.push(Annotation::Arrow {
            from: Pt::new(10.0, 20.0),
            to: Pt::new(90.0, 20.0),
            color: Rgba8::rgb(229, 72, 77),
            width: 4.0,
            double_headed: false,
            dashed: false,
        });
        doc.push(Annotation::Rect {
            rect: RectF::new(10.0, 40.0, 60.0, 40.0),
            color: Rgba8::rgb(156, 196, 255),
            width: 3.0,
            fill: FillStyle::Tinted,
            corner_radius: 0.0,
            dashed: false,
            shape: ShapeKind::Rect,
        });
        doc.push(Annotation::Freehand {
            points: vec![Pt::new(10.0, 100.0), Pt::new(40.0, 120.0), Pt::new(80.0, 105.0)],
            color: Rgba8::rgb(61, 188, 128),
            width: 3.0,
            opacity: 1.0,
        });
        doc.push(Annotation::Highlighter {
            points: vec![Pt::new(100.0, 110.0), Pt::new(180.0, 110.0)],
            color: Rgba8::rgb(247, 209, 84),
            width: 14.0,
            opacity: 0.34,
        });
        doc.push(Annotation::Text {
            pos: Pt::new(100.0, 40.0),
            text: "Bug #1".into(),
            color: Rgba8::rgb(242, 242, 242),
            size: 16.0,
            bg: TextBg::DarkPill,
            mono: false,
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
            dim_opacity: 0.58,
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

    #[test]
    fn smart_erase_union_eliminates_overlap_ghosting_and_edge_text_smear() {
        // 1. Dark solid UI background (20, 22, 26) with bright white text inside two overlapping
        //    zones PLUS a 2 px bright text stroke grazing the outer edge of the second erase rect.
        let w = 200u32;
        let h = 120u32;
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for px in rgba.as_chunks_mut::<4>().0 {
            *px = [20, 22, 26, 255];
        }
        let mut frame = CaptureFrame::new(w, h, rgba).unwrap();
        let set_px = |f: &mut CaptureFrame, x: u32, y: u32, c: [u8; 4]| {
            let off = ((y * f.width + x) * 4) as usize;
            f.rgba[off..off + 4].copy_from_slice(&c);
        };
        // Dense white text blocks strictly inside rect 1 [30..110, 30..80] and rect 2 [70..150, 45..95].
        for y in 36..74 {
            for x in 36..104 {
                if (x + y) % 3 == 0 {
                    set_px(&mut frame, x, y, [245, 245, 245, 255]);
                }
            }
        }
        for y in 50..88 {
            for x in 76..144 {
                if (x + y) % 3 == 0 {
                    set_px(&mut frame, x, y, [245, 245, 245, 255]);
                }
            }
        }
        // Stray 2 px white glyph grazing the clean exterior top edge of rect 2 at y=44, x=120..122.
        set_px(&mut frame, 120, 44, [245, 245, 245, 255]);
        set_px(&mut frame, 121, 44, [245, 245, 245, 255]);

        let anns = vec![
            Annotation::SmartErase {
                rect: RectF::new(30.0, 30.0, 80.0, 50.0),
            },
            // Intervening vector annotation must NOT split the consecutive pixel SmartErase union.
            Annotation::Arrow {
                from: Pt::new(10.0, 10.0),
                to: Pt::new(20.0, 20.0),
                color: Rgba8::rgb(255, 0, 0),
                width: 3.0,
                double_headed: false,
                dashed: false,
            },
            Annotation::SmartErase {
                rect: RectF::new(70.0, 45.0, 80.0, 50.0),
            },
        ];
        apply_pixel_annotations(&mut frame, &anns, 0.0, 0.0);

        // Every pixel inside BOTH overlapping erase rects must be clean dark background (no ghost
        // text and no white edge smear).
        for y in 30..80 {
            for x in 30..110 {
                let p = frame.sample(x, y);
                assert!(
                    p.r.abs_diff(20) <= 2 && p.g.abs_diff(22) <= 2 && p.b.abs_diff(26) <= 2,
                    "rect1 pixel ({x},{y}) smeared: {p:?}"
                );
            }
        }
        for y in 45..95 {
            for x in 70..150 {
                let p = frame.sample(x, y);
                assert!(
                    p.r.abs_diff(20) <= 2 && p.g.abs_diff(22) <= 2 && p.b.abs_diff(26) <= 2,
                    "rect2 pixel ({x},{y}) smeared: {p:?}"
                );
            }
        }
        // Exterior grazing pixel itself must remain completely untouched.
        assert_eq!(frame.sample(120, 44), Rgba8::rgb(245, 245, 245));

        // 2. Smooth horizontal gradient background + overlapping SmartErase union solves cleanly.
        let mut grad = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let v = (40 + (x * 160 / w)) as u8;
                let off = ((y * w + x) * 4) as usize;
                grad[off..off + 4].copy_from_slice(&[v, v, v, 255]);
            }
        }
        let mut gframe = CaptureFrame::new(w, h, grad).unwrap();
        // Paint black clutter inside the overlap zone.
        for y in 40..75 {
            for x in 50..130 {
                set_px(&mut gframe, x, y, [0, 0, 0, 255]);
            }
        }
        apply_smart_erase_union(
            &mut gframe,
            &[
                RectF::new(40.0, 30.0, 60.0, 50.0),
                RectF::new(80.0, 40.0, 60.0, 45.0),
            ],
        );
        // Center of overlap (x=90, y=55) should closely match the linear gradient value (40 + 90*160/200 = 112).
        let healed = gframe.sample(90, 55);
        assert!(
            healed.r.abs_diff(112) <= 6,
            "expected smooth harmonic gradient ~112 at overlap center, got {healed:?}"
        );
    }

    fn solid_frame(w: u32, h: u32, c: Rgba8) -> CaptureFrame {
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..(w * h) {
            rgba.extend_from_slice(&[c.r, c.g, c.b, c.a]);
        }
        CaptureFrame::new(w, h, rgba).unwrap()
    }

    #[test]
    fn z_order_image_layers_solid_redact_shapes_transforms_upscale_and_presets() {
        let base = solid_frame(80, 60, Rgba8::rgb(25, 25, 25));
        let red_patch = Arc::new(solid_frame(20, 20, Rgba8::rgb(220, 40, 40)));
        let blue_patch = Arc::new(solid_frame(20, 20, Rgba8::rgb(40, 120, 230)));

        let mut doc = Document::new(Arc::new(base.clone()), PhysicalRect::new(0, 0, 80, 60));
        doc.push(Annotation::Rect {
            rect: RectF::new(10.0, 10.0, 30.0, 30.0),
            color: Rgba8::rgb(245, 166, 35),
            width: 2.0,
            fill: FillStyle::Solid,
            corner_radius: 0.0,
            dashed: false,
            shape: ShapeKind::Rect,
        });
        doc.push(Annotation::Image {
            rect: RectF::new(15.0, 15.0, 20.0, 20.0),
            frame: red_patch,
            opacity: 1.0,
        });
        doc.push(Annotation::Redact {
            rect: RectF::new(20.0, 20.0, 10.0, 10.0),
            kind: RedactKind::Solid {
                color: Rgba8::rgb(12, 12, 14),
            },
        });
        doc.push(Annotation::Image {
            rect: RectF::new(45.0, 10.0, 20.0, 20.0),
            frame: blue_patch,
            opacity: 0.5,
        });
        doc.push(Annotation::Arrow {
            from: Pt::new(10.0, 50.0),
            to: Pt::new(70.0, 50.0),
            color: Rgba8::rgb(61, 188, 128),
            width: 3.0,
            double_headed: true,
            dashed: true,
        });
        doc.push(Annotation::Rect {
            rect: RectF::new(45.0, 32.0, 28.0, 16.0),
            color: Rgba8::rgb(247, 209, 84),
            width: 2.0,
            fill: FillStyle::Outline,
            corner_radius: 6.0,
            dashed: true,
            shape: ShapeKind::Ellipse,
        });
        doc.push(Annotation::Text {
            pos: Pt::new(6.0, 44.0),
            text: "OK".into(),
            color: Rgba8::rgb(245, 166, 35),
            size: 12.0,
            bg: TextBg::TintedPill,
            mono: true,
        });
        let rendered = render_document(&doc).unwrap();
        assert_eq!(rendered.sample(12, 12), Rgba8::rgb(245, 166, 35));
        assert_eq!(rendered.sample(17, 17), Rgba8::rgb(220, 40, 40));
        assert_eq!(rendered.sample(24, 24), Rgba8::rgb(12, 12, 14));
        let blended = rendered.sample(55, 20);
        assert!(blended.b > 110 && blended.b < 145, "{blended:?}");

        let mut xdoc = Document::new(Arc::new(base.clone()), PhysicalRect::new(0, 0, 80, 60));
        xdoc.transform = ImageTransform::IDENTITY
            .compose(veil_core::TransformOp::RotateCw)
            .compose(veil_core::TransformOp::FlipH);
        xdoc.resize = ImageResize::ScalePercent(200);
        xdoc.clean_frame = true;
        xdoc.clean_frame_style = CleanFrameStyle {
            preset: FramePreset::None,
            custom_color: Rgba8::rgb(0, 0, 0),
            padding: 16,
            corner_radius: 8,
            shadow: true,
        };
        let xout = render_document(&xdoc).unwrap();
        assert_eq!((xout.width, xout.height), (152, 192));
        assert_eq!(xout.sample(0, 0).a, 0);
        assert_eq!(xout.sample(40, 40).a, 255);

        let custom = apply_clean_frame_style(
            &base,
            &CleanFrameStyle {
                preset: FramePreset::Paper,
                custom_color: Rgba8::rgb(0, 0, 0),
                padding: 12,
                corner_radius: 6,
                shadow: false,
            },
        );
        assert_eq!((custom.width, custom.height), (104, 84));
        assert!(custom.sample(2, 2).r > 210);
    }
}
