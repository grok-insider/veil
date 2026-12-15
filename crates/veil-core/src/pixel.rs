//! Canonical RGBA8 capture frame, DRM/Wayland shm format unpacking (8-bit
//! and 10-bit HDR), hex color sampling, and crisp 11x11 loupe rasterization.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::document::ImageTransform;
use crate::geometry::{MonitorTransform, RectF};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rgba8 {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba8 {
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    pub fn to_hex(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }

    pub fn from_hex(s: &str) -> Option<Self> {
        let hex = s.strip_prefix('#').unwrap_or(s);
        if hex.len() != 6 && hex.len() != 8 {
            return None;
        }
        let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
        let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
        let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
        let a = if hex.len() == 8 {
            u8::from_str_radix(&hex[6..8], 16).ok()?
        } else {
            255
        };
        Some(Self { r, g, b, a })
    }
}

/// Wayland `wl_shm::Format` values supported for capture buffers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelFormat {
    /// `wl_shm::Format::Argb8888` (0) — little-endian `[B, G, R, A]`
    Argb8888,
    /// `wl_shm::Format::Xrgb8888` (1) — little-endian `[B, G, R, X]`
    Xrgb8888,
    /// `wl_shm::Format::Abgr8888` (`AB24`) — little-endian `[R, G, B, A]`
    Abgr8888,
    /// `wl_shm::Format::Xbgr8888` (`XB24`) — little-endian `[R, G, B, X]`
    Xbgr8888,
    /// `wl_shm::Format::Xrgb2101010` (`XR30`) — 10-bit RGB packed in u32 LE: `[31:30]X [29:20]R [19:10]G [9:0]B`
    Xrgb2101010,
    /// `wl_shm::Format::Xbgr2101010` (`XB30`) — 10-bit BGR packed in u32 LE: `[31:30]X [29:20]B [19:10]G [9:0]R`
    Xbgr2101010,
    /// `wl_shm::Format::Argb2101010` (`AR30`) — 10-bit ARGB packed in u32 LE
    Argb2101010,
    /// `wl_shm::Format::Abgr2101010` (`AB30`) — 10-bit ABGR packed in u32 LE
    Abgr2101010,
}

impl PixelFormat {
    /// Map raw `wl_shm::Format` numeric code (DRM fourcc except 0=ARGB8888, 1=XRGB8888).
    pub fn from_wl_shm(raw: u32) -> Option<Self> {
        const fn fourcc(a: u8, b: u8, c: u8, d: u8) -> u32 {
            (a as u32) | ((b as u32) << 8) | ((c as u32) << 16) | ((d as u32) << 24)
        }
        const ABGR8888: u32 = fourcc(b'A', b'B', b'2', b'4');
        const XBGR8888: u32 = fourcc(b'X', b'B', b'2', b'4');
        const XRGB2101010: u32 = fourcc(b'X', b'R', b'3', b'0');
        const XBGR2101010: u32 = fourcc(b'X', b'B', b'3', b'0');
        const ARGB2101010: u32 = fourcc(b'A', b'R', b'3', b'0');
        const ABGR2101010: u32 = fourcc(b'A', b'B', b'3', b'0');

        match raw {
            0 => Some(Self::Argb8888),
            1 => Some(Self::Xrgb8888),
            ABGR8888 => Some(Self::Abgr8888),
            XBGR8888 => Some(Self::Xbgr8888),
            XRGB2101010 => Some(Self::Xrgb2101010),
            XBGR2101010 => Some(Self::Xbgr2101010),
            ARGB2101010 => Some(Self::Argb2101010),
            ABGR2101010 => Some(Self::Abgr2101010),
            _ => None,
        }
    }

    pub const fn bytes_per_pixel(self) -> usize {
        4
    }

    /// Priority when choosing among multiple compositor-advertised shm formats.
    /// Higher is preferred (8-bit native formats first, then 10-bit).
    pub const fn preference(self) -> u8 {
        match self {
            Self::Xbgr8888 | Self::Abgr8888 => 10,
            Self::Xrgb8888 | Self::Argb8888 => 9,
            Self::Xbgr2101010 | Self::Abgr2101010 => 6,
            Self::Xrgb2101010 | Self::Argb2101010 => 5,
        }
    }
}

#[derive(Debug, Error)]
pub enum PixelError {
    #[error("buffer too small: need at least {needed} bytes, got {actual}")]
    BufferTooSmall { needed: usize, actual: usize },
    #[error("invalid dimensions {width}x{height} with stride {stride}")]
    InvalidGeometry { width: u32, height: u32, stride: u32 },
}

/// Immutable upright RGBA8 frame captured from one monitor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CaptureFrame {
    pub width: u32,
    pub height: u32,
    /// Tightly packed RGBA8 (`width * height * 4` bytes, row-major, top-to-bottom).
    pub rgba: Vec<u8>,
}

impl CaptureFrame {
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Result<Self, PixelError> {
        let needed = (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4))
            .ok_or(PixelError::InvalidGeometry {
                width,
                height,
                stride: width.saturating_mul(4),
            })?;
        if rgba.len() < needed {
            return Err(PixelError::BufferTooSmall {
                needed,
                actual: rgba.len(),
            });
        }
        Ok(Self {
            width,
            height,
            rgba,
        })
    }

    pub fn sample(&self, x: u32, y: u32) -> Rgba8 {
        if self.width == 0 || self.height == 0 {
            return Rgba8::rgb(0, 0, 0);
        }
        let x = x.min(self.width - 1) as usize;
        let y = y.min(self.height - 1) as usize;
        let idx = (y * self.width as usize + x) * 4;
        Rgba8 {
            r: self.rgba[idx],
            g: self.rgba[idx + 1],
            b: self.rgba[idx + 2],
            a: self.rgba[idx + 3],
        }
    }
}

#[inline]
fn ten_to_eight(v: u32) -> u8 {
    // Round 10-bit [0..=1023] cleanly to 8-bit [0..=255].
    ((v * 255 + 511) / 1023) as u8
}

#[inline]
fn unpack_pixel(src: [u8; 4], format: PixelFormat) -> [u8; 4] {
    match format {
        PixelFormat::Xrgb8888 => [src[2], src[1], src[0], 255],
        PixelFormat::Argb8888 => [src[2], src[1], src[0], 255],
        PixelFormat::Xbgr8888 => [src[0], src[1], src[2], 255],
        PixelFormat::Abgr8888 => [src[0], src[1], src[2], 255],
        PixelFormat::Xrgb2101010 | PixelFormat::Argb2101010 => {
            let word = u32::from_le_bytes(src);
            let r = ten_to_eight((word >> 20) & 0x3ff);
            let g = ten_to_eight((word >> 10) & 0x3ff);
            let b = ten_to_eight(word & 0x3ff);
            [r, g, b, 255]
        }
        PixelFormat::Xbgr2101010 | PixelFormat::Abgr2101010 => {
            let word = u32::from_le_bytes(src);
            let r = ten_to_eight(word & 0x3ff);
            let g = ten_to_eight((word >> 10) & 0x3ff);
            let b = ten_to_eight((word >> 20) & 0x3ff);
            [r, g, b, 255]
        }
    }
}

/// Unpack a raw Wayland shm buffer into a canonical upright RGBA8 `CaptureFrame`.
/// Handles stride padding, `y_invert`, 8-bit/10-bit pixel formats, and
/// `wl_output` rotation/flip transforms.
pub fn unpack_shm_to_rgba(
    raw: &[u8],
    width: u32,
    height: u32,
    stride: u32,
    format: PixelFormat,
    y_invert: bool,
    transform: MonitorTransform,
) -> Result<CaptureFrame, PixelError> {
    let min_stride = width.checked_mul(4).ok_or(PixelError::InvalidGeometry {
        width,
        height,
        stride,
    })?;
    if width == 0 || height == 0 || stride < min_stride {
        return Err(PixelError::InvalidGeometry {
            width,
            height,
            stride,
        });
    }
    let needed = (stride as usize)
        .checked_mul(height as usize)
        .ok_or(PixelError::InvalidGeometry {
            width,
            height,
            stride,
        })?;
    if raw.len() < needed {
        return Err(PixelError::BufferTooSmall {
            needed,
            actual: raw.len(),
        });
    }

    let (out_w, out_h) = if transform.swaps_axes() {
        (height, width)
    } else {
        (width, height)
    };
    let mut out = vec![0u8; (out_w as usize) * (out_h as usize) * 4];
    let stride_usize = stride as usize;
    let w_usize = width as usize;
    let h_usize = height as usize;
    let out_w_usize = out_w as usize;

    // Fast path for normal upright buffers (the 99% case), parallelized across row bands.
    if transform == MonitorTransform::Normal {
        let row_bytes = out_w_usize * 4;
        let unpack_band = |dst_band: &mut [u8], y_start: usize| {
            for (local_y, dst_row) in dst_band.chunks_exact_mut(row_bytes).enumerate() {
                let y = y_start + local_y;
                let src_y = if y_invert { h_usize - 1 - y } else { y };
                let src_row = &raw[src_y * stride_usize..src_y * stride_usize + w_usize * 4];
                match format {
                    PixelFormat::Xbgr8888 | PixelFormat::Abgr8888 => {
                        for (src_px, dst_px) in src_row
                            .as_chunks::<4>()
                            .0
                            .iter()
                            .zip(dst_row.as_chunks_mut::<4>().0)
                        {
                            *dst_px = [src_px[0], src_px[1], src_px[2], 255];
                        }
                    }
                    PixelFormat::Xrgb8888 | PixelFormat::Argb8888 => {
                        for (src_px, dst_px) in src_row
                            .as_chunks::<4>()
                            .0
                            .iter()
                            .zip(dst_row.as_chunks_mut::<4>().0)
                        {
                            *dst_px = [src_px[2], src_px[1], src_px[0], 255];
                        }
                    }
                    _ => {
                        for (src_px, dst_px) in src_row
                            .as_chunks::<4>()
                            .0
                            .iter()
                            .zip(dst_row.as_chunks_mut::<4>().0)
                        {
                            *dst_px = unpack_pixel(*src_px, format);
                        }
                    }
                }
            }
        };

        let threads = if h_usize >= 256 {
            std::thread::available_parallelism()
                .map(|n| n.get().min(4))
                .unwrap_or(1)
        } else {
            1
        };
        if threads > 1 {
            let rows_per_band = h_usize.div_ceil(threads);
            let band_bytes = rows_per_band * row_bytes;
            std::thread::scope(|scope| {
                for (band_idx, dst_band) in out.chunks_mut(band_bytes).enumerate() {
                    let y_start = band_idx * rows_per_band;
                    scope.spawn(move || unpack_band(dst_band, y_start));
                }
            });
        } else {
            unpack_band(&mut out, 0);
        }

        return Ok(CaptureFrame {
            width: out_w,
            height: out_h,
            rgba: out,
        });
    }

    // General path with output rotation/flip.
    for sy in 0..h_usize {
        let raw_y = if y_invert { h_usize - 1 - sy } else { sy };
        let row_base = raw_y * stride_usize;
        for sx in 0..w_usize {
            let off = row_base + sx * 4;
            let px = unpack_pixel([raw[off], raw[off + 1], raw[off + 2], raw[off + 3]], format);
            let (dx, dy) = match transform {
                MonitorTransform::Normal => (sx, sy),
                MonitorTransform::Rotate90 => (h_usize - 1 - sy, sx),
                MonitorTransform::Rotate180 => (w_usize - 1 - sx, h_usize - 1 - sy),
                MonitorTransform::Rotate270 => (sy, w_usize - 1 - sx),
                MonitorTransform::Flipped => (w_usize - 1 - sx, sy),
                MonitorTransform::Flipped90 => (sy, sx),
                MonitorTransform::Flipped180 => (sx, h_usize - 1 - sy),
                MonitorTransform::Flipped270 => (h_usize - 1 - sy, w_usize - 1 - sx),
            };
            let dst = (dy * out_w_usize + dx) * 4;
            out[dst..dst + 4].copy_from_slice(&px);
        }
    }

    Ok(CaptureFrame {
        width: out_w,
        height: out_h,
        rgba: out,
    })
}

/// Unpack only a sub-rectangle `crop` from a raw Wayland shm buffer into a canonical RGBA8
/// `CaptureFrame`. On normal upright buffers this avoids allocating or touching pixels outside
/// `crop`, making high-FPS scrolling capture nearly zero-overhead.
#[allow(clippy::too_many_arguments)]
pub fn unpack_shm_rect_to_rgba(
    raw: &[u8],
    width: u32,
    height: u32,
    stride: u32,
    format: PixelFormat,
    y_invert: bool,
    transform: MonitorTransform,
    crop: crate::geometry::PhysicalRect,
) -> Result<CaptureFrame, PixelError> {
    if transform != MonitorTransform::Normal {
        let full = unpack_shm_to_rgba(raw, width, height, stride, format, y_invert, transform)?;
        let c = crop.clamped_to(full.width, full.height);
        if c.is_empty() {
            return Err(PixelError::InvalidGeometry {
                width: c.width,
                height: c.height,
                stride: 0,
            });
        }
        let src_stride = (full.width as usize) * 4;
        let dst_stride = (c.width as usize) * 4;
        let mut rgba = vec![0u8; dst_stride * (c.height as usize)];
        for row in 0..c.height as usize {
            let src_start = (c.y as usize + row) * src_stride + (c.x as usize) * 4;
            let dst_start = row * dst_stride;
            rgba[dst_start..dst_start + dst_stride]
                .copy_from_slice(&full.rgba[src_start..src_start + dst_stride]);
        }
        return Ok(CaptureFrame {
            width: c.width,
            height: c.height,
            rgba,
        });
    }

    let min_stride = width.checked_mul(4).ok_or(PixelError::InvalidGeometry {
        width,
        height,
        stride,
    })?;
    if width == 0 || height == 0 || stride < min_stride {
        return Err(PixelError::InvalidGeometry {
            width,
            height,
            stride,
        });
    }
    let needed = (stride as usize)
        .checked_mul(height as usize)
        .ok_or(PixelError::InvalidGeometry {
            width,
            height,
            stride,
        })?;
    if raw.len() < needed {
        return Err(PixelError::BufferTooSmall {
            needed,
            actual: raw.len(),
        });
    }
    let c = crop.clamped_to(width, height);
    if c.is_empty() {
        return Err(PixelError::InvalidGeometry {
            width: c.width,
            height: c.height,
            stride,
        });
    }

    let stride_usize = stride as usize;
    let h_usize = height as usize;
    let cw = c.width as usize;
    let ch = c.height as usize;
    let cx = c.x as usize;
    let cy = c.y as usize;
    let row_bytes = cw * 4;
    let mut out = vec![0u8; ch * row_bytes];

    for (local_y, dst_row) in out.chunks_exact_mut(row_bytes).enumerate() {
        let y = cy + local_y;
        let src_y = if y_invert { h_usize - 1 - y } else { y };
        let src_start = src_y * stride_usize + cx * 4;
        let src_row = &raw[src_start..src_start + row_bytes];
        match format {
            PixelFormat::Xbgr8888 | PixelFormat::Abgr8888 => {
                for (src_px, dst_px) in src_row
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(dst_row.as_chunks_mut::<4>().0)
                {
                    *dst_px = [src_px[0], src_px[1], src_px[2], 255];
                }
            }
            PixelFormat::Xrgb8888 | PixelFormat::Argb8888 => {
                for (src_px, dst_px) in src_row
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(dst_row.as_chunks_mut::<4>().0)
                {
                    *dst_px = [src_px[2], src_px[1], src_px[0], 255];
                }
            }
            _ => {
                for (src_px, dst_px) in src_row
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(dst_row.as_chunks_mut::<4>().0)
                {
                    *dst_px = unpack_pixel(*src_px, format);
                }
            }
        }
    }

    Ok(CaptureFrame {
        width: c.width,
        height: c.height,
        rgba: out,
    })
}

/// Build a pixel-perfect 11x11 magnifying loupe RGBA texture centered at
/// physical pixel `(cx, cy)` into a reusable `buf` (zero steady-state allocations).
pub fn build_loupe_rgba_into(
    frame: &CaptureFrame,
    cx: i32,
    cy: i32,
    cell_px: u32,
    buf: &mut Vec<u8>,
) -> (u32, u32) {
    const GRID: i32 = 11;
    const HALF: i32 = GRID / 2; // 5
    const CENTER_RING: [u8; 4] = [156, 196, 255, 255]; // Stormlight (#9cc4ff)

    let cell = cell_px.max(4) as usize;
    let size = (GRID as usize) * cell;
    let needed = size * size * 4;
    buf.resize(needed, 0);
    let fw = frame.width as i32;
    let fh = frame.height as i32;

    for gy in 0..GRID {
        let sy = cy + (gy - HALF);
        let base_y = (gy as usize) * cell;
        for gx in 0..GRID {
            let sx = cx + (gx - HALF);
            let color = if sx >= 0 && sy >= 0 && sx < fw && sy < fh {
                frame.sample(sx as u32, sy as u32)
            } else {
                Rgba8::rgb(10, 10, 10)
            };
            let fill = [color.r, color.g, color.b, 255];
            let grid = [
                ((u16::from(color.r) * 194) / 255) as u8,
                ((u16::from(color.g) * 194) / 255) as u8,
                ((u16::from(color.b) * 194) / 255) as u8,
                255,
            ];
            let is_center = gx == HALF && gy == HALF;
            let base_x = (gx as usize) * cell;

            for py in 0..cell {
                let row_start = ((base_y + py) * size + base_x) * 4;
                let row = &mut buf[row_start..row_start + cell * 4];
                let row_px = row.as_chunks_mut::<4>().0;
                if is_center && (py == 0 || py == cell - 1) {
                    row_px.fill(CENTER_RING);
                } else if py == 0 {
                    row_px.fill(grid);
                } else {
                    row_px.fill(fill);
                    row_px[0] = if is_center { CENTER_RING } else { grid };
                    if is_center {
                        row_px[cell - 1] = CENTER_RING;
                    }
                }
            }
        }
    }
    (size as u32, size as u32)
}

/// Build a raw 11x11 RGBA8 neighborhood (`484 bytes`) centered at physical pixel `(cx, cy)`,
/// intended for GPU nearest-neighbor upscaling (`ImageFilter::Nearest`) so high-refresh-rate
/// pointer moves avoid rasterizing and uploading a large software-upscaled loupe texture.
pub fn build_loupe_raw_11x11_into(
    frame: &CaptureFrame,
    cx: i32,
    cy: i32,
    buf: &mut Vec<u8>,
) -> (u32, u32) {
    const GRID: usize = 11;
    const HALF: i32 = 5;
    buf.resize(GRID * GRID * 4, 0);
    let fw = frame.width as i32;
    let fh = frame.height as i32;
    let stride = (frame.width as usize) * 4;

    for gy in 0..GRID {
        let sy = cy + (gy as i32 - HALF);
        let dst_row = &mut buf[gy * GRID * 4..(gy + 1) * GRID * 4];
        if sy < 0 || sy >= fh {
            for px in dst_row.as_chunks_mut::<4>().0 {
                *px = [10, 10, 10, 255];
            }
            continue;
        }
        let src_row = &frame.rgba[sy as usize * stride..(sy as usize + 1) * stride];
        let x0 = cx - HALF;
        if x0 >= 0 && x0 + GRID as i32 <= fw {
            let s0 = (x0 as usize) * 4;
            dst_row.copy_from_slice(&src_row[s0..s0 + GRID * 4]);
            for px in dst_row.as_chunks_mut::<4>().0 {
                px[3] = 255;
            }
        } else {
            for (gx, px) in dst_row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let sx = x0 + gx as i32;
                if sx >= 0 && sx < fw {
                    let s = (sx as usize) * 4;
                    *px = [src_row[s], src_row[s + 1], src_row[s + 2], 255];
                } else {
                    *px = [10, 10, 10, 255];
                }
            }
        }
    }
    (GRID as u32, GRID as u32)
}

/// Build a pixel-perfect 11x11 magnifying loupe RGBA texture centered at
/// physical pixel `(cx, cy)`. Each source pixel occupies `cell_px x cell_px`
/// with a subtle 1 px dark grid and a Stormlight (`#9CC4FF`) center highlight.
pub fn build_loupe_rgba(frame: &CaptureFrame, cx: i32, cy: i32, cell_px: u32) -> (u32, u32, Vec<u8>) {
    let mut out = Vec::new();
    let (w, h) = build_loupe_rgba_into(frame, cx, cy, cell_px, &mut out);
    (w, h, out)
}

/// 4-way automatic pixel ruler distances measured from `(origin_x, origin_y)` to
/// the nearest contrasting color edges on `CaptureFrame` (Shottr-style).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PixelRuler {
    pub origin_x: u32,
    pub origin_y: u32,
    pub left: u32,
    pub right: u32,
    pub up: u32,
    pub down: u32,
}

impl PixelRuler {
    pub const fn span_x(&self) -> u32 {
        self.left + self.right + 1
    }

    pub const fn span_y(&self) -> u32 {
        self.up + self.down + 1
    }
}

#[inline]
fn color_diff(a: Rgba8, b: Rgba8) -> u8 {
    a.r.abs_diff(b.r)
        .max(a.g.abs_diff(b.g))
        .max(a.b.abs_diff(b.b))
}

/// Cast 4 rays from physical pixel `(cx, cy)` stopping at the first color edge
/// exceeding `threshold` (default 18). Runs in `< 0.1 ms` on 2560x1440 frames.
pub fn measure_pixel_ruler(frame: &CaptureFrame, cx: u32, cy: u32, threshold: u8) -> PixelRuler {
    if frame.width == 0 || frame.height == 0 {
        return PixelRuler {
            origin_x: 0,
            origin_y: 0,
            left: 0,
            right: 0,
            up: 0,
            down: 0,
        };
    }
    let ox = cx.min(frame.width - 1);
    let oy = cy.min(frame.height - 1);
    let seed = frame.sample(ox, oy);

    let mut left = 0u32;
    let mut prev = seed;
    for x in (0..ox).rev() {
        let cur = frame.sample(x, oy);
        if color_diff(cur, seed) > threshold && color_diff(cur, prev) > threshold / 2 {
            break;
        }
        left += 1;
        prev = cur;
    }

    let mut right = 0u32;
    prev = seed;
    for x in (ox + 1)..frame.width {
        let cur = frame.sample(x, oy);
        if color_diff(cur, seed) > threshold && color_diff(cur, prev) > threshold / 2 {
            break;
        }
        right += 1;
        prev = cur;
    }

    let mut up = 0u32;
    prev = seed;
    for y in (0..oy).rev() {
        let cur = frame.sample(ox, y);
        if color_diff(cur, seed) > threshold && color_diff(cur, prev) > threshold / 2 {
            break;
        }
        up += 1;
        prev = cur;
    }

    let mut down = 0u32;
    prev = seed;
    for y in (oy + 1)..frame.height {
        let cur = frame.sample(ox, y);
        if color_diff(cur, seed) > threshold && color_diff(cur, prev) > threshold / 2 {
            break;
        }
        down += 1;
        prev = cur;
    }

    PixelRuler {
        origin_x: ox,
        origin_y: oy,
        left,
        right,
        up,
        down,
    }
}

/// Detect genuine rectangular UI panels/cards around physical pixel `(cx, cy)`
/// inside `bounds` (typically the hovered Hyprland window, or the full frame)
/// using 2D straight-edge continuity projection.
///
/// Unlike naive 4-ray flood casting (which breaks on individual letters/icons),
/// every candidate boundary must exhibit strong continuous straight-line contrast
/// across its span (`>= 68%` edge continuity), eliminating noisy text-hit boxes.
pub fn detect_visual_boxes(
    frame: &CaptureFrame,
    cx: u32,
    cy: u32,
    bounds: Option<crate::geometry::PhysicalRect>,
) -> Vec<RectF> {
    if frame.width < 64 || frame.height < 48 {
        return Vec::new();
    }
    let b = bounds
        .unwrap_or_else(|| crate::geometry::PhysicalRect::new(0, 0, frame.width, frame.height))
        .clamped_to(frame.width, frame.height);
    if b.width < 64 || b.height < 48 {
        return Vec::new();
    }
    let bx0 = b.x;
    let by0 = b.y;
    let bx1 = b.x + b.width;
    let by1 = b.y + b.height;
    if cx < bx0 + 4 || cx + 4 >= bx1 || cy < by0 + 4 || cy + 4 >= by1 {
        return Vec::new();
    }

    let rgba = frame.rgba.as_slice();
    let fw = frame.width as usize;
    let row_bytes = fw * 4;

    #[inline]
    fn px_diff(rgba: &[u8], a: usize, b: usize) -> u8 {
        rgba[a]
            .abs_diff(rgba[b])
            .max(rgba[a + 1].abs_diff(rgba[b + 1]))
            .max(rgba[a + 2].abs_diff(rgba[b + 2]))
    }

    // Check if column `x` forms a straight vertical edge across `[y_start..y_end]`
    // with early-exit once the target ratio becomes unreachable.
    let col_edge_at_least = |x: u32, y_start: u32, y_end: u32, thr: u8, min_ratio: f32| -> bool {
        if x == 0 || x + 1 >= frame.width || y_end <= y_start + 4 {
            return false;
        }
        let span = y_end - y_start;
        let step = (span / 24).max(1);
        let total = span.div_ceil(step);
        if total == 0 {
            return false;
        }
        let needed = (total as f32 * min_ratio).ceil() as u32;
        let max_misses = total.saturating_sub(needed);
        let mut hits = 0u32;
        let mut misses = 0u32;
        let x_off = (x as usize) * 4;
        let mut y = y_start;
        while y < y_end {
            let cur = (y as usize) * row_bytes + x_off;
            if px_diff(rgba, cur, cur - 4) >= thr || px_diff(rgba, cur, cur + 4) >= thr {
                hits += 1;
                if hits >= needed {
                    return true;
                }
            } else {
                misses += 1;
                if misses > max_misses {
                    return false;
                }
            }
            y += step;
        }
        hits >= needed
    };

    // Check if row `y` forms a straight horizontal edge across `[x_start..x_end]`
    // with early-exit once the target ratio becomes unreachable.
    let row_edge_at_least = |y: u32, x_start: u32, x_end: u32, thr: u8, min_ratio: f32| -> bool {
        if y == 0 || y + 1 >= frame.height || x_end <= x_start + 4 {
            return false;
        }
        let span = x_end - x_start;
        let step = (span / 24).max(1);
        let total = span.div_ceil(step);
        if total == 0 {
            return false;
        }
        let needed = (total as f32 * min_ratio).ceil() as u32;
        let max_misses = total.saturating_sub(needed);
        let mut hits = 0u32;
        let mut misses = 0u32;
        let y_off = (y as usize) * row_bytes;
        let mut x = x_start;
        while x < x_end {
            let cur = y_off + (x as usize) * 4;
            if px_diff(rgba, cur, cur - row_bytes) >= thr
                || px_diff(rgba, cur, cur + row_bytes) >= thr
            {
                hits += 1;
                if hits >= needed {
                    return true;
                }
            } else {
                misses += 1;
                if misses > max_misses {
                    return false;
                }
            }
            x += step;
        }
        hits >= needed
    };

    let mut boxes: Vec<RectF> = Vec::new();
    let mut try_push = |x0: u32, y0: u32, x1: u32, y1: u32, thr: u8| {
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let w = x1 - x0;
        let h = y1 - y0;
        if w < 48 || h < 28 {
            return;
        }
        // Reject near-duplicate of the entire containing window/frame.
        if w + 10 >= b.width && h + 10 >= b.height {
            return;
        }
        // Reject extreme thin slivers.
        if w > h * 24 || h > w * 24 {
            return;
        }
        // Validate continuous straight borders along the candidate rectangle itself.
        let inset_x = (w / 10).clamp(3, 12);
        let inset_y = (h / 10).clamp(3, 12);
        let verify_thr = (thr / 2).max(8);
        let top_ok = y0 <= by0 + 2 || row_edge_at_least(y0, x0 + inset_x, x1 - inset_x, verify_thr, 0.68);
        if !top_ok {
            return;
        }
        let bot_ok = y1 + 2 >= by1
            || row_edge_at_least(y1.saturating_sub(1), x0 + inset_x, x1 - inset_x, verify_thr, 0.68);
        if !bot_ok {
            return;
        }
        let left_ok = x0 <= bx0 + 2 || col_edge_at_least(x0, y0 + inset_y, y1 - inset_y, verify_thr, 0.68);
        if !left_ok {
            return;
        }
        let right_ok = x1 + 2 >= bx1
            || col_edge_at_least(x1.saturating_sub(1), y0 + inset_y, y1 - inset_y, verify_thr, 0.68);
        if !right_ok {
            return;
        }

        let rect = RectF::new(x0 as f32, y0 as f32, w as f32, h as f32);
        let duplicate = boxes.iter().any(|existing| {
            (existing.x - rect.x).abs() < 10.0
                && (existing.y - rect.y).abs() < 10.0
                && (existing.w - rect.w).abs() < 14.0
                && (existing.h - rect.h).abs() < 14.0
        });
        if !duplicate {
            boxes.push(rect);
        }
    };

    // Pass 1 (Vertical-first): detect panels/sidebars/cards with clean vertical walls
    // spanning a 48 px probe around `cy`, then locate top/bottom horizontal walls.
    let probe_y0 = cy.saturating_sub(24).max(by0 + 2);
    let probe_y1 = (cy + 24).min(by1.saturating_sub(2));
    // Pass 2 (Horizontal-first): detect wide horizontal cards/toolbars/headers with
    // clean horizontal walls spanning a 64 px probe around `cx`, then locate left/right walls.
    let probe_x0 = cx.saturating_sub(32).max(bx0 + 2);
    let probe_x1 = (cx + 32).min(bx1.saturating_sub(2));

    let find_left_col = |from_x: u32, min_x: u32, y0: u32, y1: u32, thr: u8| -> u32 {
        let mut x = from_x;
        while x > min_x {
            if col_edge_at_least(x, y0, y1, thr, 0.72) {
                // Refine +1 px closer to cursor if coarse step jumped a 1 px border.
                if x < from_x && col_edge_at_least(x + 1, y0, y1, thr, 0.72) {
                    return x + 1;
                }
                return x;
            }
            if x <= min_x + 2 {
                if x > min_x + 1 && col_edge_at_least(min_x + 1, y0, y1, thr, 0.72) {
                    return min_x + 1;
                }
                break;
            }
            x -= 2;
        }
        min_x
    };
    let find_right_col = |from_x: u32, max_x: u32, y0: u32, y1: u32, thr: u8| -> u32 {
        let limit = max_x.saturating_sub(1);
        let mut x = from_x;
        while x < limit {
            if col_edge_at_least(x, y0, y1, thr, 0.72) {
                if x > from_x && col_edge_at_least(x - 1, y0, y1, thr, 0.72) {
                    return x;
                }
                return x + 1;
            }
            x += 2;
        }
        max_x
    };
    let find_top_row = |from_y: u32, min_y: u32, x0: u32, x1: u32, thr: u8| -> u32 {
        let mut y = from_y;
        while y > min_y {
            if row_edge_at_least(y, x0, x1, thr, 0.72) {
                if y < from_y && row_edge_at_least(y + 1, x0, x1, thr, 0.72) {
                    return y + 1;
                }
                return y;
            }
            if y <= min_y + 2 {
                if y > min_y + 1 && row_edge_at_least(min_y + 1, x0, x1, thr, 0.72) {
                    return min_y + 1;
                }
                break;
            }
            y -= 2;
        }
        min_y
    };
    let find_bot_row = |from_y: u32, max_y: u32, x0: u32, x1: u32, thr: u8| -> u32 {
        let limit = max_y.saturating_sub(1);
        let mut y = from_y;
        while y < limit {
            if row_edge_at_least(y, x0, x1, thr, 0.72) {
                if y > from_y && row_edge_at_least(y - 1, x0, x1, thr, 0.72) {
                    return y;
                }
                return y + 1;
            }
            y += 2;
        }
        max_y
    };

    for thr in [16u8, 34u8] {
        // Vertical-first search
        if probe_y1 > probe_y0 + 16 {
            let left_x = find_left_col(cx.saturating_sub(5), bx0, probe_y0, probe_y1, thr);
            let right_x = find_right_col(cx + 4, bx1, probe_y0, probe_y1, thr);
            if right_x > left_x + 48 {
                let sx0 = left_x + 6;
                let sx1 = right_x.saturating_sub(6);
                let top_y = find_top_row(cy.saturating_sub(5), by0, sx0, sx1, thr);
                let bot_y = find_bot_row(cy + 4, by1, sx0, sx1, thr);
                try_push(left_x, top_y, right_x, bot_y, thr);
            }
        }

        // Horizontal-first search
        if probe_x1 > probe_x0 + 24 {
            let top_y = find_top_row(cy.saturating_sub(5), by0, probe_x0, probe_x1, thr);
            let bot_y = find_bot_row(cy + 4, by1, probe_x0, probe_x1, thr);
            if bot_y > top_y + 28 {
                let sy0 = top_y + 4;
                let sy1 = bot_y.saturating_sub(4);
                let left_x = find_left_col(cx.saturating_sub(5), bx0, sy0, sy1, thr);
                let right_x = find_right_col(cx + 4, bx1, sy0, sy1, thr);
                try_push(left_x, top_y, right_x, bot_y, thr);
            }
        }
    }

    boxes.sort_by(|a, b| (a.w * a.h).total_cmp(&(b.w * b.h)));
    boxes.truncate(3);
    boxes
}

/// Rotate an RGBA8 frame 90 degrees clockwise (for floating pins).
pub fn rotate_90_cw(frame: &CaptureFrame) -> CaptureFrame {
    let w = frame.width as usize;
    let h = frame.height as usize;
    let mut out = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let src = (y * w + x) * 4;
            let dst_x = h - 1 - y;
            let dst_y = x;
            let dst = (dst_y * h + dst_x) * 4;
            out[dst..dst + 4].copy_from_slice(&frame.rgba[src..src + 4]);
        }
    }
    CaptureFrame {
        width: frame.height,
        height: frame.width,
        rgba: out,
    }
}

/// Mirror an RGBA8 frame horizontally (left <-> right).
pub fn flip_horizontal(frame: &CaptureFrame) -> CaptureFrame {
    let w = frame.width as usize;
    let h = frame.height as usize;
    let mut out = vec![0u8; w * h * 4];
    for y in 0..h {
        let src_row = &frame.rgba[y * w * 4..(y + 1) * w * 4];
        let dst_row = &mut out[y * w * 4..(y + 1) * w * 4];
        for x in 0..w {
            let s = x * 4;
            let d = (w - 1 - x) * 4;
            dst_row[d..d + 4].copy_from_slice(&src_row[s..s + 4]);
        }
    }
    CaptureFrame {
        width: frame.width,
        height: frame.height,
        rgba: out,
    }
}

/// Mirror an RGBA8 frame vertically (top <-> bottom).
pub fn flip_vertical(frame: &CaptureFrame) -> CaptureFrame {
    let w = frame.width as usize;
    let h = frame.height as usize;
    let stride = w * 4;
    let mut out = vec![0u8; h * stride];
    for y in 0..h {
        let src = (h - 1 - y) * stride;
        let dst = y * stride;
        out[dst..dst + stride].copy_from_slice(&frame.rgba[src..src + stride]);
    }
    CaptureFrame {
        width: frame.width,
        height: frame.height,
        rgba: out,
    }
}

/// Rotate an RGBA8 frame 90 degrees counter-clockwise.
pub fn rotate_90_ccw(frame: &CaptureFrame) -> CaptureFrame {
    let w = frame.width as usize;
    let h = frame.height as usize;
    let mut out = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let src = (y * w + x) * 4;
            let dst_x = y;
            let dst_y = w - 1 - x;
            let dst = (dst_y * h + dst_x) * 4;
            out[dst..dst + 4].copy_from_slice(&frame.rgba[src..src + 4]);
        }
    }
    CaptureFrame {
        width: frame.height,
        height: frame.width,
        rgba: out,
    }
}

/// Rotate an RGBA8 frame 180 degrees.
pub fn rotate_180(frame: &CaptureFrame) -> CaptureFrame {
    let w = frame.width as usize;
    let h = frame.height as usize;
    let total = w * h;
    let mut out = vec![0u8; total * 4];
    for i in 0..total {
        let src = i * 4;
        let dst = (total - 1 - i) * 4;
        out[dst..dst + 4].copy_from_slice(&frame.rgba[src..src + 4]);
    }
    CaptureFrame {
        width: frame.width,
        height: frame.height,
        rgba: out,
    }
}

/// Apply canonical D4 `ImageTransform` (`flip_h` first, then `quarter_turns * 90°` CW).
pub fn apply_image_transform(frame: &CaptureFrame, transform: ImageTransform) -> CaptureFrame {
    if transform.is_identity() {
        return frame.clone();
    }
    let flipped;
    let src = if transform.flip_h {
        flipped = flip_horizontal(frame);
        &flipped
    } else {
        frame
    };
    match transform.quarter_turns % 4 {
        0 => src.clone(),
        1 => rotate_90_cw(src),
        2 => rotate_180(src),
        3 => rotate_90_ccw(src),
        _ => unreachable!(),
    }
}

/// Convert HSV (`h_deg` in `0..360`, `s` and `v` in `0..=1`) to opaque `Rgba8`.
pub fn hsv_to_rgba8(h_deg: f32, s: f32, v: f32) -> Rgba8 {
    let h = h_deg.rem_euclid(360.0);
    let s = s.clamp(0.0, 1.0);
    let v = v.clamp(0.0, 1.0);
    let c = v * s;
    let hp = h / 60.0;
    let x = c * (1.0 - ((hp % 2.0) - 1.0).abs());
    let (r1, g1, b1) = if hp < 1.0 {
        (c, x, 0.0)
    } else if hp < 2.0 {
        (x, c, 0.0)
    } else if hp < 3.0 {
        (0.0, c, x)
    } else if hp < 4.0 {
        (0.0, x, c)
    } else if hp < 5.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };
    let m = v - c;
    Rgba8::rgb(
        ((r1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((g1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((b1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
    )
}

/// Convert `Rgba8` to `(h_deg, s, v)`.
pub fn rgba8_to_hsv(c: Rgba8) -> (f32, f32, f32) {
    let r = f32::from(c.r) / 255.0;
    let g = f32::from(c.g) / 255.0;
    let b = f32::from(c.b) / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let h = if delta < 1e-5 {
        0.0
    } else if (max - r).abs() < 1e-5 {
        60.0 * (((g - b) / delta).rem_euclid(6.0))
    } else if (max - g).abs() < 1e-5 {
        60.0 * (((b - r) / delta) + 2.0)
    } else {
        60.0 * (((r - g) / delta) + 4.0)
    };
    let s = if max <= 1e-5 { 0.0 } else { delta / max };
    (h, s, max)
}

/// Build an `size x size` RGBA8 Saturation-Value square for `hue_deg` (X = saturation, Y = value).
pub fn build_sv_square_rgba(hue_deg: f32, size: u32) -> Vec<u8> {
    let n = size.max(1);
    let mut out = vec![0u8; (n as usize) * (n as usize) * 4];
    let denom = (n - 1).max(1) as f32;
    for y in 0..n {
        let v = 1.0 - (y as f32 / denom);
        for x in 0..n {
            let s = x as f32 / denom;
            let c = hsv_to_rgba8(hue_deg, s, v);
            let off = ((y * n + x) * 4) as usize;
            out[off..off + 4].copy_from_slice(&[c.r, c.g, c.b, 255]);
        }
    }
    out
}

/// Build a horizontal `w x h` RGBA8 hue spectrum bar (`0..360°`).
pub fn build_hue_bar_rgba(w: u32, h: u32) -> Vec<u8> {
    let w = w.max(1);
    let h = h.max(1);
    let mut out = vec![0u8; (w as usize) * (h as usize) * 4];
    let denom = (w - 1).max(1) as f32;
    for x in 0..w {
        let c = hsv_to_rgba8((x as f32 / denom) * 360.0, 1.0, 1.0);
        for y in 0..h {
            let off = ((y * w + x) * 4) as usize;
            out[off..off + 4].copy_from_slice(&[c.r, c.g, c.b, 255]);
        }
    }
    out
}

/// Pure-Rust vertical scrolling screenshot stitcher.
///
/// Separates accumulated scrolling `body` rows from any sticky `footer` (e.g. chat composer,
/// browser bottom bar, floating cookie banner, corner FAB, or toggling "Scroll to end" pill)
/// AND cleans fixed left/right sidebars (e.g. navigation rails, TOC panels, ads, scrollbars)
/// so neither footers nor sidebars are ever duplicated inside the stitched output.
#[derive(Clone, Debug)]
pub struct ScrollingStitcher {
    width: u32,
    /// Accumulated rows from top of first frame down to `view_h - footer_h`.
    /// Empty until the first real downward scroll commits (until then `finish` returns `last_frame`).
    body: Vec<u8>,
    body_rows: u32,
    /// Height in rows of the detected sticky footer (kept separately and appended once on `finish`).
    footer_h: u32,
    /// Latest accepted frame (also supplies the final sticky footer rows on `finish`).
    last_frame: CaptureFrame,
    frames: usize,
}

impl ScrollingStitcher {
    pub fn new(first: CaptureFrame) -> Self {
        let width = first.width;
        Self {
            width,
            body: Vec::new(),
            body_rows: 0,
            footer_h: 0,
            last_frame: first,
            frames: 1,
        }
    }

    pub const fn width(&self) -> u32 {
        self.width
    }

    pub const fn height(&self) -> u32 {
        if self.body_rows == 0 {
            self.last_frame.height
        } else {
            self.body_rows + self.footer_h
        }
    }

    pub const fn frame_count(&self) -> usize {
        self.frames
    }

    pub const fn footer_height(&self) -> u32 {
        self.footer_h
    }

    /// Attempt to stitch `next` below the accumulated image.
    /// Returns `Some(added_rows)` when downward scroll is detected, or `None` if
    /// the frame did not advance, scrolled upward, or failed overlap verification.
    pub fn push_frame(&mut self, next: CaptureFrame) -> Option<u32> {
        let view_h = self.last_frame.height;
        if next.width != self.width || next.height != view_h || view_h < 32 {
            return None;
        }
        let analysis = analyze_vertical_scroll(&self.last_frame, &next, self.footer_h)?;
        let shift = analysis.shift;
        if shift == 0 {
            return None;
        }

        // Cap stitched height to 16,384 px to stay well within GPU/PNG limits.
        let current_h = self.height();
        let max_add = 16_384u32.saturating_sub(current_h);
        let add = shift.min(max_add);
        if add == 0 {
            return None;
        }

        let row_bytes = (self.width as usize) * 4;
        // Clamp sticky footer height so at least 50% of the viewport remains scrollable.
        let max_footer = (view_h * 50) / 100;
        let new_footer_h = self.footer_h.max(analysis.footer_h).min(max_footer);
        let cut_y = view_h.saturating_sub(new_footer_h);
        // Never slice into the sticky header (or floating HUD) at the top of the frame.
        let max_splice = cut_y.saturating_sub(analysis.header_h);
        let add = add.min(max_splice);
        if add == 0 {
            return None;
        }

        if self.body_rows == 0 {
            // First committed scroll: initialize `body` with `last_frame[0..cut_y]`.
            self.body
                .reserve((cut_y as usize + add as usize) * row_bytes);
            self.body
                .extend_from_slice(&self.last_frame.rgba[..(cut_y as usize) * row_bytes]);
            self.body_rows = cut_y;
            self.footer_h = new_footer_h;
        } else if new_footer_h > self.footer_h {
            // Sticky footer grew (e.g. a floating "Scroll to end" pill appeared above the
            // composer on the previous frame): trim the newly-discovered sticky overlap off
            // the tail of `body` so the pill is cleanly overwritten by real scrolled content.
            let trim_rows = (new_footer_h - self.footer_h).min(self.body_rows);
            self.body_rows -= trim_rows;
            self.body.truncate((self.body_rows as usize) * row_bytes);
            self.footer_h = new_footer_h;
        }

        let scroll_bottom = view_h.saturating_sub(self.footer_h) as usize;
        let new_start_row = scroll_bottom.saturating_sub(add as usize);
        let dst_start_row = self.body_rows as usize;
        self.body
            .extend_from_slice(&next.rgba[new_start_row * row_bytes..scroll_bottom * row_bytes]);

        // Replace static left/right sidebar columns in the newly appended slice with clean
        // panel background (preserving vertical dividers) so fixed sidebars never tile/repeat.
        if analysis.left_sidebar_w > 0 || analysis.right_sidebar_w > 0 {
            let fill_row = build_sidebar_fill_row(
                &next,
                analysis.header_h as usize,
                scroll_bottom,
                analysis.left_sidebar_w,
                analysis.right_sidebar_w,
            );
            let left_bytes = analysis.left_sidebar_w * 4;
            let right_start_bytes = (self.width as usize - analysis.right_sidebar_w) * 4;
            for r in 0..(add as usize) {
                let row_off = (dst_start_row + r) * row_bytes;
                if left_bytes > 0 {
                    self.body[row_off..row_off + left_bytes]
                        .copy_from_slice(&fill_row[..left_bytes]);
                }
                if analysis.right_sidebar_w > 0 {
                    self.body[row_off + right_start_bytes..row_off + row_bytes]
                        .copy_from_slice(&fill_row[right_start_bytes..row_bytes]);
                }
            }
        }

        self.body_rows += add;
        self.frames += 1;
        self.last_frame = next;
        Some(add)
    }

    pub fn finish(mut self) -> CaptureFrame {
        if self.body_rows == 0 {
            return self.last_frame;
        }
        let row_bytes = (self.width as usize) * 4;
        if self.footer_h > 0 {
            let footer_start =
                (self.last_frame.height.saturating_sub(self.footer_h) as usize) * row_bytes;
            self.body
                .extend_from_slice(&self.last_frame.rgba[footer_start..]);
        }
        let height = self.body_rows + self.footer_h;
        CaptureFrame {
            width: self.width,
            height,
            rgba: self.body,
        }
    }
}

struct ScrollAnalysis {
    shift: u32,
    header_h: u32,
    footer_h: u32,
    left_sidebar_w: usize,
    right_sidebar_w: usize,
}

#[inline]
fn rgb_max_diff(a: &[u8], i: usize, b: &[u8], j: usize) -> u8 {
    a[i].abs_diff(b[j])
        .max(a[i + 1].abs_diff(b[j + 1]))
        .max(a[i + 2].abs_diff(b[j + 2]))
}

#[inline]
fn rgb_sum_diff(a: &[u8], i: usize, b: &[u8], j: usize) -> u32 {
    u32::from(a[i].abs_diff(b[j]))
        + u32::from(a[i + 1].abs_diff(b[j + 1]))
        + u32::from(a[i + 2].abs_diff(b[j + 2]))
}

/// Build a 1-row RGBA template for filling static left/right sidebar bands:
/// uses the dominant background color of each sidebar panel while preserving any vertically
/// constant divider/border columns (e.g. 1-2 px separator lines between sidebar and content).
fn build_sidebar_fill_row(
    frame: &CaptureFrame,
    y0: usize,
    y1: usize,
    left_w: usize,
    right_w: usize,
) -> Vec<u8> {
    let w = frame.width as usize;
    let h = frame.height as usize;
    let stride = w * 4;
    let mut row = vec![0u8; stride];
    let y_start = y0.min(h);
    let y_end = y1.min(h);
    if y_end <= y_start + 8 {
        return row;
    }
    let y_step = ((y_end - y_start) / 48).max(1);

    let fill_panel = |row_buf: &mut [u8], px0: usize, px1: usize| {
        if px1 <= px0 {
            return;
        }
        // Quantized RGB histogram (16 bins per channel = 4096 buckets) to find exact panel bg.
        let mut counts = vec![0u32; 4096];
        let mut sum_r = vec![0u64; 4096];
        let mut sum_g = vec![0u64; 4096];
        let mut sum_b = vec![0u64; 4096];
        let x_step = ((px1 - px0) / 48).max(1);
        let mut y = y_start;
        while y < y_end {
            let off = y * stride;
            let mut x = px0;
            while x < px1 {
                let i = off + x * 4;
                let r = frame.rgba[i];
                let g = frame.rgba[i + 1];
                let b = frame.rgba[i + 2];
                let bucket = ((usize::from(r >> 4)) << 8)
                    | ((usize::from(g >> 4)) << 4)
                    | usize::from(b >> 4);
                counts[bucket] += 1;
                sum_r[bucket] += u64::from(r);
                sum_g[bucket] += u64::from(g);
                sum_b[bucket] += u64::from(b);
                x += x_step;
            }
            y += y_step;
        }
        let best = counts
            .iter()
            .enumerate()
            .max_by_key(|&(_, &c)| c)
            .map(|(i, _)| i)
            .unwrap_or(0);
        let c = counts[best].max(1);
        let bg = [
            (sum_r[best] / u64::from(c)) as u8,
            (sum_g[best] / u64::from(c)) as u8,
            (sum_b[best] / u64::from(c)) as u8,
            255u8,
        ];

        for x in px0..px1 {
            // Check if column `x` is a vertically constant line (e.g. a 1px divider border).
            let ref_y = y_start + (y_end - y_start) / 2;
            let ref_i = ref_y * stride + x * 4;
            let ref_px = [
                frame.rgba[ref_i],
                frame.rgba[ref_i + 1],
                frame.rgba[ref_i + 2],
                255u8,
            ];
            let mut same = 0usize;
            let mut total = 0usize;
            let mut y = y_start;
            while y < y_end {
                let i = y * stride + x * 4;
                if rgb_max_diff(&frame.rgba, i, &ref_px, 0) <= 5 {
                    same += 1;
                }
                total += 1;
                y += y_step;
            }
            let color = if total > 0 && same * 100 >= total * 88 {
                ref_px
            } else {
                bg
            };
            row_buf[x * 4..x * 4 + 4].copy_from_slice(&color);
        }
    };

    fill_panel(&mut row, 0, left_w.min(w));
    fill_panel(&mut row, w.saturating_sub(right_w), w);
    row
}

/// Locate the primary horizontal scrolling column `[x_start..x_end)` by profiling per-column
/// motion between `prev` and `next`. Automatically isolates centered content panes (e.g. chat
/// apps / editors with fixed left & right sidebars) and trims moving scrollbars.
fn detect_active_x_range(prev: &CaptureFrame, next: &CaptureFrame) -> Option<(usize, usize)> {
    let w = prev.width as usize;
    let h = prev.height as usize;
    if w < 16 || h < 32 {
        return None;
    }
    let stride = w * 4;
    let bins = w.min(128);
    let bin_w = (w / bins).max(1);
    let y_step = (h / 120).clamp(1, 6);
    let mut bin_hits = vec![0u32; bins];
    let mut total_hits = 0u32;

    for (b, slot) in bin_hits.iter_mut().enumerate() {
        let x = (b * bin_w + bin_w / 2).min(w - 1);
        let mut hits = 0u32;
        let mut y = 0usize;
        while y < h {
            let i = y * stride + x * 4;
            if rgb_max_diff(&prev.rgba, i, &next.rgba, i) > 12 {
                hits += 1;
            }
            y += y_step;
        }
        *slot = hits;
        total_hits += hits;
    }
    if total_hits < 4 {
        return None;
    }

    let max_gap = (bins / 8).clamp(2, 12);
    let mut best_seg = (0usize, 0usize, 0u32);
    let mut cur_start: Option<usize> = None;
    let mut cur_end = 0usize;
    let mut cur_score = 0u32;
    let mut gap = 0usize;

    for (b, &hits) in bin_hits.iter().enumerate() {
        if hits >= 2 {
            if cur_start.is_none() {
                cur_start = Some(b);
                cur_score = 0;
            }
            cur_end = b + 1;
            cur_score += hits;
            gap = 0;
        } else if cur_start.is_some() {
            gap += 1;
            if gap > max_gap {
                if let Some(s) = cur_start
                    && cur_score > best_seg.2
                {
                    best_seg = (s, cur_end, cur_score);
                }
                cur_start = None;
                cur_score = 0;
                gap = 0;
            }
        }
    }
    if let Some(s) = cur_start
        && cur_score > best_seg.2
    {
        best_seg = (s, cur_end, cur_score);
    }

    let (sb, eb, score) = best_seg;
    let fallback_l = if w >= 96 { (w / 20).min(24) } else { 0 };
    let fallback_r = if w >= 96 {
        w.saturating_sub((w / 14).max(20))
    } else {
        w
    };
    if score < 4 || eb <= sb {
        return Some((fallback_l, fallback_r.max(fallback_l + 12).min(w)));
    }

    let mut x0 = sb * bin_w;
    let mut x1 = (eb * bin_w).min(w);
    if x1 - x0 >= 160 {
        let trim = ((x1 - x0) / 36).clamp(8, 20);
        x1 = x1.saturating_sub(trim);
    }
    if x1 <= x0 + 24 {
        x0 = fallback_l;
        x1 = fallback_r.max(x0 + 12).min(w);
    }
    Some((x0, x1))
}

#[derive(Clone, Copy)]
struct RowScan {
    stride: usize,
    x0: usize,
    x1: usize,
    x_step: usize,
}

/// Robust per-row mean channel difference between `a[y_a]` and `b[y_b]` across `scan`,
/// trimming up to ~4% worst outlier samples (immune to mouse cursor or blinking caret).
fn trimmed_row_diff(
    a: &[u8],
    y_a: usize,
    b: &[u8],
    y_b: usize,
    scan: RowScan,
    scratch: &mut Vec<u16>,
) -> f32 {
    scratch.clear();
    let off_a = y_a * scan.stride;
    let off_b = y_b * scan.stride;
    let mut x = scan.x0;
    while x < scan.x1 {
        let ia = off_a + x * 4;
        let ib = off_b + x * 4;
        scratch.push(rgb_sum_diff(a, ia, b, ib) as u16);
        x += scan.x_step;
    }
    let n = scratch.len();
    if n == 0 {
        return 0.0;
    }
    let trim = (n / 25).min(6);
    let keep = n.saturating_sub(trim).max(1);
    if trim > 0 && keep < n {
        scratch.select_nth_unstable(keep);
    }
    let sum: u32 = scratch[..keep].iter().map(|&v| u32::from(v)).sum();
    sum as f32 / (keep as f32 * 3.0)
}

/// Untrimmed per-row mean diff AND textured-edge mismatch rate between `next[y_next]` and
/// `prev[y_prev]`. Unlike per-row outlier trimming, this preserves small unique character
/// differences (e.g. `#4` vs `#7` on repetitive list rows) so row-level trimming can discard
/// parked cursors without blinding the stitcher to list item numbers.
fn row_untrimmed_and_edge_diff(
    prev: &[u8],
    y_prev: usize,
    next: &[u8],
    y_next: usize,
    scan: RowScan,
) -> (f32, usize, usize) {
    let p_off = y_prev * scan.stride;
    let p_up = y_prev.saturating_sub(1) * scan.stride;
    let n_off = y_next * scan.stride;
    let mut sum = 0u32;
    let mut samples = 0usize;
    let mut edge_total = 0usize;
    let mut edge_bad = 0usize;
    let mut x = scan.x0;
    while x + scan.x_step < scan.x1 {
        let pi = p_off + x * 4;
        let ni = n_off + x * 4;
        sum += rgb_sum_diff(prev, pi, next, ni);
        samples += 1;
        let g = rgb_max_diff(prev, pi, prev, p_off + (x + scan.x_step) * 4)
            .max(rgb_max_diff(prev, pi, prev, p_up + x * 4));
        if g > 16 {
            edge_total += 1;
            if rgb_max_diff(prev, pi, next, ni) > 22 {
                edge_bad += 1;
            }
        }
        x += scan.x_step;
    }
    let mean = if samples > 0 {
        sum as f32 / (samples as f32 * 3.0)
    } else {
        0.0
    };
    (mean, edge_bad, edge_total)
}

/// Check whether row `a[y_a]` vs `b[y_b]` has a wide contiguous horizontal cluster of
/// mismatched pixels (`>= min_span_px`, allowing brief glyph gaps). Catches narrow floating
/// UI pills, cookie banners, or corner FABs while ignoring 16-24 px cursors or carets.
fn row_has_wide_mismatch(
    a: &[u8],
    y_a: usize,
    b: &[u8],
    y_b: usize,
    scan: RowScan,
    min_span_px: usize,
    thresh: u8,
) -> bool {
    let off_a = y_a * scan.stride;
    let off_b = y_b * scan.stride;
    let max_gap_px = 10usize;
    let mut run_start: Option<usize> = None;
    let mut last_hit = 0usize;
    let mut hit_px = 0usize;
    let mut x = scan.x0;
    while x < scan.x1 {
        let ia = off_a + x * 4;
        let ib = off_b + x * 4;
        if rgb_max_diff(a, ia, b, ib) > thresh {
            if let Some(start) = run_start {
                if x - last_hit <= max_gap_px {
                    last_hit = x;
                    hit_px += scan.x_step;
                    if (last_hit - start + scan.x_step) >= min_span_px
                        && hit_px * 3 >= min_span_px
                    {
                        return true;
                    }
                } else {
                    run_start = Some(x);
                    last_hit = x;
                    hit_px = scan.x_step;
                }
            } else {
                run_start = Some(x);
                last_hit = x;
                hit_px = scan.x_step;
            }
        }
        x += scan.x_step;
    }
    false
}

/// Check if row `y` contains a wide (`>= min_span_px`) cluster of textured pixels that stayed
/// statically pinned in place (`prev[y] ≈ next[y]`) while failing to shift (`prev[y] != next[y-d]`).
fn row_has_wide_static_overlay(
    prev: &[u8],
    y_prev: usize,
    next: &[u8],
    y_next: usize,
    scan: RowScan,
    min_span_px: usize,
) -> bool {
    let p_off = y_prev * scan.stride;
    let p_up = y_prev.saturating_sub(1) * scan.stride;
    let n_same = y_prev * scan.stride;
    let n_shift = y_next * scan.stride;
    let max_gap_px = 12usize;
    let mut run_start: Option<usize> = None;
    let mut last_hit = 0usize;
    let mut textured_hits = 0usize;
    let mut x = scan.x0;
    while x + scan.x_step < scan.x1 {
        let pi = p_off + x * 4;
        let ni_same = n_same + x * 4;
        let ni_shift = n_shift + x * 4;
        let is_static = rgb_max_diff(prev, pi, next, ni_same) <= 5;
        let failed_shift = rgb_max_diff(prev, pi, next, ni_shift) > 12;
        if is_static && failed_shift {
            let g = rgb_max_diff(prev, pi, prev, p_off + (x + scan.x_step) * 4)
                .max(rgb_max_diff(prev, pi, prev, p_up + x * 4));
            if let Some(start) = run_start {
                if x - last_hit <= max_gap_px {
                    last_hit = x;
                    if g > 10 {
                        textured_hits += 1;
                    }
                    if (last_hit - start + scan.x_step) >= min_span_px && textured_hits >= 2 {
                        return true;
                    }
                } else {
                    run_start = Some(x);
                    last_hit = x;
                    textured_hits = usize::from(g > 10);
                }
            } else {
                run_start = Some(x);
                last_hit = x;
                textured_hits = usize::from(g > 10);
            }
        }
        x += scan.x_step;
    }
    false
}

struct ShiftCandidate {
    shift: usize,
    score: f32,
    move_top: usize,
    search_bot: usize,
}

/// Search for the exact downward vertical shift `dy` inside horizontal probe `[x_start..x_end)`
/// using multi-anchor coarse correlation + non-maximum-suppressed local minima + full-overlap
/// row-trimmed edge-aware verification.
fn search_shift_in_band(
    prev: &CaptureFrame,
    next: &CaptureFrame,
    x_start: usize,
    x_end: usize,
    known_footer_h: u32,
) -> Option<ShiftCandidate> {
    let w = prev.width as usize;
    let h = prev.height as usize;
    let stride = w * 4;
    if x_end <= x_start + 12 {
        return None;
    }
    let x_step = ((x_end - x_start) / 220).clamp(1, 3);
    let samples_per_row = (x_end - x_start).div_ceil(x_step);
    if samples_per_row < 4 {
        return None;
    }
    let scan = RowScan {
        stride,
        x0: x_start,
        x1: x_end,
        x_step,
    };

    let mut row_changed = vec![0usize; h];
    let mut row_energy = vec![0u64; h];
    let mut total_changed_rows = 0usize;

    for ry in 0..h {
        let off = ry * stride;
        let up_off = ry.saturating_sub(1) * stride;
        let mut changed = 0usize;
        let mut e = 0u64;
        let mut x = x_start;
        while x + x_step < x_end {
            let i = off + x * 4;
            if rgb_max_diff(&prev.rgba, i, &next.rgba, i) > 12 {
                changed += 1;
            }
            let nx = off + (x + x_step) * 4;
            let up = up_off + x * 4;
            let g = rgb_max_diff(&prev.rgba, i, &prev.rgba, nx)
                .max(rgb_max_diff(&prev.rgba, i, &prev.rgba, up));
            if g > 12 {
                e += u64::from(g);
            }
            x += x_step;
        }
        row_changed[ry] = changed;
        if changed >= 2 {
            total_changed_rows += 1;
            row_energy[ry] = e;
        }
    }
    if total_changed_rows < 6 {
        return None;
    }

    let is_moving_row = |y: usize| -> bool {
        let lo = y.saturating_sub(1);
        let hi = (y + 1).min(h - 1);
        row_changed[lo..=hi].iter().filter(|&&c| c >= 2).count() >= 2
    };

    let move_top = (0..h).find(|&y| is_moving_row(y))?;
    let move_bot_raw = (0..h).rev().find(|&y| is_moving_row(y))? + 1;
    let known_bot = h.saturating_sub(known_footer_h as usize);
    let search_bot = move_bot_raw.min(known_bot).max(move_top + 32).min(h);
    let scroll_h = search_bot.saturating_sub(move_top);
    if scroll_h < 28 {
        return None;
    }

    let band_h = (scroll_h / 10).clamp(12, 32);
    let safe_bot = if scroll_h > 140 {
        search_bot.saturating_sub(24)
    } else {
        search_bot
    };
    let max_ay = safe_bot.saturating_sub(band_h);
    if max_ay <= move_top + 4 {
        return None;
    }

    let best_in_range = |lo: usize, hi: usize| -> Option<(usize, u64)> {
        let lo = lo.clamp(move_top, max_ay);
        let hi = hi.clamp(lo, max_ay);
        let mut best_y = lo;
        let mut best_e = 0u64;
        let mut running: u64 = row_energy[lo..lo + band_h].iter().sum();
        if running > best_e {
            best_e = running;
            best_y = lo;
        }
        for ay in (lo + 1)..=hi {
            running = running - row_energy[ay - 1] + row_energy[ay + band_h - 1];
            if running >= best_e {
                best_e = running;
                best_y = ay;
            }
        }
        (best_e > 0).then_some((best_y, best_e))
    };

    let mut anchors: Vec<usize> = Vec::with_capacity(4);
    let q70 = move_top + (scroll_h * 68) / 100;
    let q45 = move_top + (scroll_h * 42) / 100;
    let q20 = move_top + (scroll_h * 18) / 100;
    for (lo, hi) in [
        (q70, max_ay),
        (q45, q70.saturating_sub(band_h / 2).max(q45)),
        (q20, q45.saturating_sub(band_h / 2).max(q20)),
        (move_top + 4, max_ay),
    ] {
        if let Some((ay, _)) = best_in_range(lo, hi)
            && anchors
                .iter()
                .all(|&existing| existing.abs_diff(ay) >= band_h / 2)
        {
            anchors.push(ay);
        }
    }
    if anchors.is_empty() {
        return None;
    }

    let band_sad = |y_prev: usize, y_next: usize| -> u64 {
        let mut sum = 0u64;
        for row in 0..band_h {
            let p_off = (y_prev + row) * stride;
            let n_off = (y_next + row) * stride;
            let mut x = x_start;
            while x < x_end {
                sum += u64::from(rgb_sum_diff(
                    &prev.rgba,
                    p_off + x * 4,
                    &next.rgba,
                    n_off + x * 4,
                ));
                x += x_step;
            }
        }
        sum
    };

    let total_channels = (band_h as u64) * (samples_per_row as u64) * 3;
    let lowest_ay = anchors.iter().copied().max().unwrap_or(0);
    let max_shift = lowest_ay
        .saturating_sub(move_top)
        .min((scroll_h * 88) / 100);
    if max_shift < 4 {
        return None;
    }

    let combined_sad = |dy: usize| -> (u64, u64, u64) {
        let mut sad = 0u64;
        let mut zero = 0u64;
        let mut chans = 0u64;
        for &ay in &anchors {
            if ay >= dy + move_top {
                sad += band_sad(ay, ay - dy);
                zero += band_sad(ay, ay);
                chans += total_channels;
            }
        }
        (sad, zero, chans)
    };

    // Build full coarse cost curve (step 2) using the best-matching in-bounds anchors (ignoring
    // at most 1 outlier anchor if a newly-appeared sticky header or cursor covers it), then
    // extract up to 12 DISTINCT local minima separated by >= 14 px.
    let robust_anchor_norm = |dy: usize| -> u64 {
        let mut vals = [u64::MAX; 4];
        let mut cnt = 0usize;
        for &ay in &anchors {
            if ay >= dy + move_top {
                let s = band_sad(ay, ay - dy);
                vals[cnt] = s.saturating_mul(1000) / total_channels.max(1);
                cnt += 1;
            }
        }
        if cnt == 0 {
            return u64::MAX;
        }
        vals[..cnt].sort_unstable();
        // If >= 3 anchors are in bounds, drop the single worst anchor (e.g. hit by a mid-scroll
        // sticky header or parked cursor) so true shifts are never drowned out.
        let use_n = if cnt >= 3 { cnt - 1 } else { cnt };
        vals[..use_n].iter().sum::<u64>() / use_n as u64
    };

    let mut coarse: Vec<(usize, u64)> = Vec::with_capacity(max_shift / 2 + 1);
    let mut dy = 4usize;
    while dy <= max_shift {
        coarse.push((dy, robust_anchor_norm(dy)));
        dy += 2;
    }
    if coarse.is_empty() {
        return None;
    }

    let mut minima: Vec<(usize, u64)> = Vec::new();
    for i in 0..coarse.len() {
        let v = coarse[i].1;
        let left_ok = i == 0 || v <= coarse[i - 1].1;
        let right_ok = i + 1 == coarse.len() || v <= coarse[i + 1].1;
        if left_ok && right_ok && v < 24_000 {
            minima.push(coarse[i]);
        }
    }
    minima.sort_by_key(|&(_, score)| score);
    let mut candidates: Vec<usize> = Vec::with_capacity(12);
    for (cand_dy, _) in minima {
        if candidates.iter().all(|&existing| existing.abs_diff(cand_dy) >= 14) {
            candidates.push(cand_dy);
            if candidates.len() >= 12 {
                break;
            }
        }
    }
    if candidates.is_empty()
        && let Some(&(best_dy, _)) = coarse.iter().min_by_key(|&&(_, s)| s)
    {
        candidates.push(best_dy);
    }

    let mut best_shift = 0usize;
    let mut best_score = f32::INFINITY;
    let mut best_sad = u64::MAX;
    let mut best_zero = 0u64;
    let mut row_diffs: Vec<f32> = Vec::with_capacity(104);
    let mut edge_rates: Vec<f32> = Vec::with_capacity(104);

    // Evaluate each refined candidate over the FULL scrollable overlap using row-level trimming
    // + untrimmed edge mismatch (catches unique item digits/labels on repetitive lists while
    // cleanly skipping any newly-appeared top sticky header and parked mouse cursor).
    for cand in candidates {
        let lo = cand.saturating_sub(2).max(4);
        let hi = (cand + 2).min(max_shift);
        for d in lo..=hi {
            let (sad, zero, chans) = combined_sad(d);
            if chans == 0 {
                continue;
            }
            let robust_mean = robust_anchor_norm(d) as f32 / 1000.0;
            if robust_mean > 20.0 {
                continue;
            }
            let overlap_h = search_bot.saturating_sub(move_top + d);
            if overlap_h < 24 {
                continue;
            }
            // Skip any top sticky/mid-scroll header prefix (up to 18% of scroll_h, max 80 px)
            // AND any bottom newly-appeared floating pill suffix (up to 16% of scroll_h, max 48 px)
            // before scoring the pure scrollable interior with tight 12% row trimming.
            let max_top_skip = (scroll_h * 18 / 100).min(80).min(overlap_h.saturating_sub(24));
            let mut ov_start = move_top;
            let mut clean_streak = 0usize;
            for ty in move_top..(move_top + max_top_skip) {
                let (rm, _, _) =
                    row_untrimmed_and_edge_diff(&prev.rgba, ty + d, &next.rgba, ty, scan);
                if rm <= 7.5 {
                    clean_streak += 1;
                    if clean_streak >= 3 {
                        ov_start = ty.saturating_sub(2);
                        break;
                    }
                } else {
                    clean_streak = 0;
                    ov_start = ty + 1;
                }
            }
            let raw_end = search_bot.saturating_sub(d);
            let max_bot_skip = (scroll_h * 16 / 100)
                .min(48)
                .min(raw_end.saturating_sub(ov_start + 24));
            let mut ov_end = raw_end;
            let mut bot_streak = 0usize;
            for ty in (raw_end.saturating_sub(max_bot_skip)..raw_end).rev() {
                let (rm, _, _) =
                    row_untrimmed_and_edge_diff(&prev.rgba, ty + d, &next.rgba, ty, scan);
                if rm <= 7.5 {
                    bot_streak += 1;
                    if bot_streak >= 3 {
                        ov_end = (ty + 3).min(raw_end);
                        break;
                    }
                } else {
                    bot_streak = 0;
                    ov_end = ty;
                }
            }
            let eff_overlap = ov_end.saturating_sub(ov_start);
            if eff_overlap < 24 {
                continue;
            }
            let ov_step = (eff_overlap / 96).max(1);
            row_diffs.clear();
            edge_rates.clear();
            let mut inliers = 0usize;
            let mut y = ov_start;
            while y < ov_end {
                let (rmean, edge_bad, edge_total) =
                    row_untrimmed_and_edge_diff(&prev.rgba, y + d, &next.rgba, y, scan);
                row_diffs.push(rmean);
                if rmean <= 7.5 {
                    inliers += 1;
                }
                if edge_total >= 4 {
                    edge_rates.push(edge_bad as f32 / edge_total as f32);
                }
                y += ov_step;
            }
            let n_rows = row_diffs.len();
            if n_rows == 0 || inliers * 100 < n_rows * 72 {
                continue;
            }
            // Tight row-level trim (~12%, max 10 rows): drops a parked mouse cursor while
            // catching +/-1-2px misalignments and repetitive-list mismatches.
            let trim_r = (n_rows * 12 / 100).clamp(1, 10).min(n_rows.saturating_sub(1));
            let keep_r = n_rows - trim_r;
            row_diffs.sort_unstable_by(|a, b| a.total_cmp(b));
            let trimmed_mean = row_diffs[..keep_r].iter().sum::<f32>() / keep_r as f32;
            if trimmed_mean > 8.5 {
                continue;
            }

            let trimmed_edge = if !edge_rates.is_empty() {
                let ne = edge_rates.len();
                let trim_e = (ne * 12 / 100).clamp(0, 8).min(ne.saturating_sub(1));
                let keep_e = ne - trim_e;
                edge_rates.sort_unstable_by(|a, b| a.total_cmp(b));
                edge_rates[..keep_e].iter().sum::<f32>() / keep_e as f32
            } else {
                0.0
            };
            if trimmed_edge > 0.22 {
                continue;
            }

            // Combine full-overlap row/edge metrics with robust anchor mean (breaks +/-1px
            // sub-glyph ties cleanly without being fooled by a sticky header or cursor).
            let overlap_tiebreak = 0.08 * (d as f32 / scroll_h as f32);
            let combined =
                trimmed_mean + trimmed_edge * 36.0 + robust_mean * 0.25 + overlap_tiebreak;
            if combined < best_score {
                best_score = combined;
                best_shift = d;
                best_sad = sad;
                best_zero = zero;
            }
        }
    }

    if best_shift < 4 || best_score > 10.5 {
        return None;
    }

    let robust_final = robust_anchor_norm(best_shift) as f32 / 1000.0;
    let better_than_zero = best_zero == 0 || best_sad * 2 < best_zero;
    if !(robust_final <= 14.0 && better_than_zero) {
        return None;
    }

    Some(ShiftCandidate {
        shift: best_shift,
        score: best_score,
        move_top,
        search_bot,
    })
}

/// Detect fixed/sticky left & right sidebar widths (and outer browser scrollbars) using
/// per-column textured-edge consensus against the verified vertical shift `d`.
/// Measuring edge-pixel mismatch rate (rather than whole-column average) cleanly isolates
/// sparse light/dark sidebars AND scroll-to-sticky sidebars on Frame 0->1, while uniform
/// blank margins have zero edges and are NEVER marked as sidebars.
fn detect_static_sidebars(
    prev: &CaptureFrame,
    next: &CaptureFrame,
    d: usize,
    y_top: usize,
    y_bot: usize,
) -> (usize, usize) {
    let w = prev.width as usize;
    let h = prev.height as usize;
    let stride = w * 4;
    if w < 120 || y_bot <= y_top + d + 24 {
        return (0, 0);
    }

    let bin_w = 4usize;
    let n_bins = w / bin_w;
    if n_bins < 20 {
        return (0, 0);
    }

    // Skip any top sticky/scroll-to-sticky header band AND any bottom corner-FAB zone when
    // classifying vertical sidebars (when enough overlap remains) so top banners never mask
    // sidebars and bottom corner FABs stay in `content_scan` to be handled by `footer_h`.
    let want_side_bot = y_bot.saturating_sub((h / 5).clamp(76, 150));
    let side_bot = if want_side_bot >= y_top + d + 140 {
        want_side_bot
    } else {
        y_bot
    };
    let y_start = (y_top + (h / 8).clamp(32, 110)).min(side_bot.saturating_sub(d + 24));
    let ov_end = side_bot.saturating_sub(d).min(h);
    if ov_end <= y_start + 16 {
        return (0, 0);
    }
    let y_step = ((ov_end - y_start) / 72).max(1);
    let full_step = ((side_bot - y_start) / 84).max(1);

    let mut is_fixed = vec![false; n_bins];
    let mut is_scrolling = vec![false; n_bins];

    for b in 0..n_bins {
        let x = b * bin_w + bin_w / 2;
        let x_r = (x + 2).min(w - 1);

        // 1. Over the overlap `[y_start..ov_end)`, count textured edge pixels that matched
        //    vs failed the verified shift `next[y] == prev[y + d]`. Compare both sides of
        //    each vertical step (`y` and `y - y_step`) so both top and bottom borders of
        //    static sidebar cards/bars register cleanly as mismatched.
        let mut edge_total = 0usize;
        let mut edge_bad = 0usize;
        let mut edge_moved = 0usize;
        let mut y = y_start;
        while y < ov_end {
            let ni = y * stride + x * 4;
            let pi = (y + d) * stride + x * 4;
            let p_up = (y + d).saturating_sub(y_step) * stride + x * 4;
            let p_rt = (y + d) * stride + x_r * 4;
            let n_up = y.saturating_sub(y_step) * stride + x * 4;
            let n_rt = y * stride + x_r * 4;
            let g_p = rgb_max_diff(&prev.rgba, pi, &prev.rgba, p_up)
                .max(rgb_max_diff(&prev.rgba, pi, &prev.rgba, p_rt));
            let g_n = rgb_max_diff(&next.rgba, ni, &next.rgba, n_up)
                .max(rgb_max_diff(&next.rgba, ni, &next.rgba, n_rt));
            if g_p > 12 || g_n > 12 {
                edge_total += 1;
                if rgb_max_diff(&next.rgba, ni, &prev.rgba, pi) > 20
                    || rgb_max_diff(&next.rgba, n_up, &prev.rgba, p_up) > 20
                {
                    edge_bad += 1;
                }
                if rgb_max_diff(&next.rgba, ni, &prev.rgba, ni) > 14 {
                    edge_moved += 1;
                }
            }
            y += y_step;
        }

        // 2. Also scan `[y_start..side_bot)` to catch static sidebar cards sitting below `ov_end`.
        let mut full_edges = 0usize;
        let mut full_static_edges = 0usize;
        let mut y = y_start;
        while y < side_bot {
            let i = y * stride + x * 4;
            let up = y.saturating_sub(full_step) * stride + x * 4;
            let rt = y * stride + x_r * 4;
            let g = rgb_max_diff(&prev.rgba, i, &prev.rgba, up)
                .max(rgb_max_diff(&prev.rgba, i, &prev.rgba, rt));
            if g > 12 {
                full_edges += 1;
                if rgb_max_diff(&prev.rgba, i, &next.rgba, i) <= 4 {
                    full_static_edges += 1;
                }
            }
            y += full_step;
        }

        let min_edges = if ov_end - y_start >= 260 { 5 } else { 3 };
        if edge_total >= min_edges {
            let bad_pct = (edge_bad * 100) / edge_total;
            let strictly_static = edge_moved == 0
                && full_edges >= min_edges
                && full_static_edges * 100 >= full_edges * 95;
            if bad_pct >= 55 || strictly_static {
                is_fixed[b] = true;
            } else if bad_pct <= 22 && edge_moved >= 3 {
                is_scrolling[b] = true;
            }
        } else if edge_total == 0
            && full_edges >= 6
            && full_static_edges * 100 >= full_edges * 90
        {
            is_fixed[b] = true;
        }
    }

    // Walk inward from left/right edges up to 42% of width, stopping at the first sustained
    // scrolling region OR a wide empty gutter (>64 px) after a confirmed sidebar panel.
    // Also never jump across >16% of viewport width of empty outer margin before entering a
    // sidebar panel (handles centered desktop layouts like Wikipedia/MDN while preventing
    // wide-margin articles with no sidebars from grabbing centered text edges).
    let max_side_bins = (n_bins * 42) / 100;
    let outer_edge_bins = (24 / bin_w).max(6);
    let max_outer_margin_bins = ((w * 16 / 100) / bin_w).max(outer_edge_bins + 4).min(max_side_bins);
    let max_panel_gap_bins = 64 / bin_w; // 16 bins = 64 px
    let mut left_last_fixed: Option<usize> = None;
    let mut left_in_panel = false;
    let mut left_gap = 0usize;
    let mut first_scroll_l = max_side_bins;
    for b in 0..max_side_bins {
        let scroll_ahead = is_scrolling[b..(b + 8).min(n_bins)]
            .iter()
            .filter(|&&v| v)
            .count();
        if scroll_ahead >= 3 {
            first_scroll_l = b;
            break;
        }
        if !left_in_panel && b > max_outer_margin_bins {
            break;
        }
        if is_fixed[b] {
            left_last_fixed = Some(b);
            if b >= outer_edge_bins {
                left_in_panel = true;
            }
            left_gap = 0;
        } else if left_in_panel {
            left_gap += 1;
            if left_gap > max_panel_gap_bins {
                break;
            }
        }
    }

    let mut right_first_fixed: Option<usize> = None;
    let mut right_in_panel = false;
    let mut right_gap = 0usize;
    let mut first_scroll_r = n_bins.saturating_sub(max_side_bins);
    for b in (n_bins.saturating_sub(max_side_bins)..n_bins).rev() {
        let lo = b.saturating_sub(7);
        let scroll_ahead = is_scrolling[lo..=b].iter().filter(|&&v| v).count();
        if scroll_ahead >= 3 {
            first_scroll_r = b + 1;
            break;
        }
        let dist_from_right = n_bins - 1 - b;
        if !right_in_panel && dist_from_right > max_outer_margin_bins {
            break;
        }
        if is_fixed[b] {
            right_first_fixed = Some(b);
            if dist_from_right >= outer_edge_bins {
                right_in_panel = true;
            }
            right_gap = 0;
        } else if right_in_panel {
            right_gap += 1;
            if right_gap > max_panel_gap_bins {
                break;
            }
        }
    }

    // Pad slightly past the last fixed bin (clamped strictly before scrolling bins) so
    // anti-aliased edge characters (e.g. ellipsis or pill borders) never leak.
    let left_w = left_last_fixed
        .map(|b| ((b + 4).min(first_scroll_l) * bin_w).min(w * 42 / 100))
        .unwrap_or(0);
    let right_w = right_first_fixed
        .map(|b| {
            let start_bin = b.saturating_sub(3).max(first_scroll_r);
            w.saturating_sub(start_bin * bin_w).min(w * 42 / 100)
        })
        .unwrap_or(0);

    // Ensure at least 30% of width remains as the active scrolling pane.
    if left_w + right_w > (w * 70) / 100 {
        return (0, 0);
    }
    (left_w, right_w)
}

/// Detect downward scroll shift `dy`, exact sticky header/footer heights, and fixed sidebars:
/// 1. Active horizontal pane + central-core fallback (handles scroll-to-sticky sidebars/headers).
/// 2. Multi-anchor coarse-to-fine correlation with distinct local minima + row-trimmed edge check.
/// 3. Per-column consensus isolating static left/right sidebars & scrollbars without clipping
///    blank margins where wide content may scroll in later.
/// 4. Full-bottom-zone & top-zone boundary scans catching composers, floating pills, cookie
///    banners, corner FABs, frosted headers, and floating HUD overlays.
fn analyze_vertical_scroll(
    prev: &CaptureFrame,
    next: &CaptureFrame,
    known_footer_h: u32,
) -> Option<ScrollAnalysis> {
    let w = prev.width as usize;
    let h = prev.height as usize;
    if w < 16 || h < 32 {
        return None;
    }
    let stride = w * 4;
    let (act_x0, act_x1) = detect_active_x_range(prev, next)?;

    // Try active moving span first; only fall back to narrower standard layout bands
    // (3-col center, 2-col right-main, 2-col left-main) when the primary probe failed or
    // produced a noisy fit (>2.5, e.g. scroll-to-sticky sidebars or TOC highlight changes) so
    // a narrow probe never overrides a clean full-width match by cropping left-aligned IDs.
    let mut best = search_shift_in_band(prev, next, act_x0, act_x1, known_footer_h);
    let need_probes = best.as_ref().is_none_or(|b| b.score > 2.5);
    if need_probes && w >= 320 {
        let probes = [
            ((w * 24) / 100, (w * 76) / 100), // 3-column center pane (MDN, T3 Code, Slack)
            ((w * 34) / 100, (w * 88) / 100), // wide left sidebar + main pane (Docs, ChatGPT)
            ((w * 10) / 100, (w * 66) / 100), // main pane + wide right sidebar
        ];
        for (px0, px1) in probes {
            if let Some(cand) = search_shift_in_band(prev, next, px0, px1, known_footer_h) {
                let take = match &best {
                    None => true,
                    Some(b) => cand.score + 0.8 < b.score,
                };
                if take {
                    best = Some(cand);
                }
            }
        }
    }

    let cand = best?;
    let d = cand.shift;

    // Step 3: Per-column consensus to isolate fixed left/right sidebars (and browser scrollbars).
    let (left_sidebar_w, right_sidebar_w) =
        detect_static_sidebars(prev, next, d, cand.move_top, cand.search_bot);

    // Scan the full non-sidebar horizontal span (including blank margins where floating corner
    // FABs or cookie banners sit!) to locate sticky headers and footers.
    let content_x0 = left_sidebar_w;
    let content_x1 = w.saturating_sub(right_sidebar_w);
    let (cx0, cx1) = if content_x1 > content_x0 + 32 {
        (content_x0, content_x1)
    } else {
        (act_x0, act_x1)
    };
    let cx_step = ((cx1 - cx0) / 240).clamp(1, 3);
    let content_scan = RowScan {
        stride,
        x0: cx0,
        x1: cx1,
        x_step: cx_step,
    };

    let mut scratch = Vec::with_capacity((cx1 - cx0).div_ceil(cx_step));

    // Step 4a: Full-bottom-zone sticky footer / floating pill / cookie banner / corner FAB scan.
    // Scans completely through the bottom 20% (120-220 px) without stopping early on clean
    // scrolling rows below floating `bottom: 16-24px` widgets.
    let max_footer = (h * 45) / 100;
    let scan_top = (cand.move_top + d).max(h.saturating_sub(max_footer));
    let mut row_bad = vec![false; h];
    for (y_prev, bad_slot) in row_bad.iter_mut().enumerate().take(h).skip(scan_top) {
        let y_next = y_prev - d;
        let rd_shift =
            trimmed_row_diff(&next.rgba, y_next, &prev.rgba, y_prev, content_scan, &mut scratch);
        let wide_mis =
            row_has_wide_mismatch(&next.rgba, y_next, &prev.rgba, y_prev, content_scan, 34, 12);
        let wide_static =
            row_has_wide_static_overlay(&prev.rgba, y_prev, &next.rgba, y_next, content_scan, 34);
        *bad_slot = rd_shift > 5.5 || wide_mis || wide_static;
    }

    let min_bottom_scan_y = h.saturating_sub((h / 5).clamp(120, 220)).max(scan_top);
    let mut footer_cut = h;
    let mut clean_run = 0usize;
    for y in (scan_top..h).rev() {
        let lo = y.saturating_sub(2).max(scan_top);
        let hi = (y + 2).min(h - 1);
        let bad_neighbors = row_bad[lo..=hi].iter().filter(|&&b| b).count();
        if bad_neighbors >= 3 {
            footer_cut = y.saturating_sub(2);
            clean_run = 0;
        } else {
            clean_run += 1;
            if y < min_bottom_scan_y && clean_run >= 32 {
                break;
            }
        }
    }
    // If a sticky footer / floating widget was detected, walk upward up to 24 px through any
    // narrower connected cap (e.g. the rounded top dome of a circular FAB or pill shadow).
    if footer_cut < h {
        let cap_floor = footer_cut.saturating_sub(24).max(scan_top);
        let mut y = footer_cut;
        while y > cap_floor {
            let py = y - 1;
            let ny = py - d;
            if row_has_wide_mismatch(&next.rgba, ny, &prev.rgba, py, content_scan, 8, 12) {
                footer_cut = py.saturating_sub(1);
                y = py;
            } else {
                break;
            }
        }
    }
    let footer_h = h.saturating_sub(footer_cut) as u32;

    // Step 4b: Top-zone sticky header / translucent glass bar / floating HUD pill scan.
    // Always scans past the top `min(96, h/8)` rows so a HUD with a top margin (y = 12..50)
    // is never missed.
    let max_header = (h / 3).min(footer_cut.saturating_sub(d));
    let min_top_scan_y = (h / 8).clamp(48, 110).min(max_header);
    let mut header_h = 0u32;
    let mut top_clean_run = 0usize;
    for y_next in 0..max_header {
        let rd_shift = trimmed_row_diff(
            &next.rgba,
            y_next,
            &prev.rgba,
            y_next + d,
            content_scan,
            &mut scratch,
        );
        let wide_mis = row_has_wide_mismatch(
            &next.rgba,
            y_next,
            &prev.rgba,
            y_next + d,
            content_scan,
            34,
            12,
        );
        if rd_shift > 5.5 || wide_mis {
            header_h = (y_next + 2).min(max_header) as u32;
            top_clean_run = 0;
        } else {
            top_clean_run += 1;
            if y_next >= min_top_scan_y && top_clean_run >= 16 {
                break;
            }
        }
    }

    Some(ScrollAnalysis {
        shift: d as u32,
        header_h,
        footer_h,
        left_sidebar_w,
        right_sidebar_w,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unpacks_xrgb8888_and_xbgr8888_correctly() {
        // One pixel: R=0xAA, G=0x55, B=0x11
        let xrgb = [0x11, 0x55, 0xAA, 0x00];
        let f = unpack_shm_to_rgba(&xrgb, 1, 1, 4, PixelFormat::Xrgb8888, false, MonitorTransform::Normal)
            .unwrap();
        assert_eq!(f.sample(0, 0), Rgba8::rgb(0xAA, 0x55, 0x11));

        let xbgr = [0xAA, 0x55, 0x11, 0x00];
        let f2 = unpack_shm_to_rgba(&xbgr, 1, 1, 4, PixelFormat::Xbgr8888, false, MonitorTransform::Normal)
            .unwrap();
        assert_eq!(f2.sample(0, 0), Rgba8::rgb(0xAA, 0x55, 0x11));
    }

    #[test]
    fn unpacks_10bit_hdr_formats_without_channel_swap() {
        // R=1023 (255), G=512 (~128), B=0 (0)
        let xr30_word: u32 = (1023 << 20) | (512 << 10);
        let f = unpack_shm_to_rgba(
            &xr30_word.to_le_bytes(),
            1,
            1,
            4,
            PixelFormat::Xrgb2101010,
            false,
            MonitorTransform::Normal,
        )
        .unwrap();
        assert_eq!(f.sample(0, 0), Rgba8::rgb(255, 128, 0));

        let xb30_word: u32 = (512 << 10) | 1023;
        let f2 = unpack_shm_to_rgba(
            &xb30_word.to_le_bytes(),
            1,
            1,
            4,
            PixelFormat::Xbgr2101010,
            false,
            MonitorTransform::Normal,
        )
        .unwrap();
        assert_eq!(f2.sample(0, 0), Rgba8::rgb(255, 128, 0));
    }

    #[test]
    fn unpacks_y_invert_and_90_degree_rotation() {
        // 2x1 raw: [left=Red, right=Blue]
        let raw = [0, 0, 255, 255, 255, 0, 0, 255];
        let rotated = unpack_shm_to_rgba(&raw, 2, 1, 8, PixelFormat::Xrgb8888, false, MonitorTransform::Rotate90)
            .unwrap();
        assert_eq!((rotated.width, rotated.height), (1, 2));
        assert_eq!(rotated.sample(0, 0), Rgba8::rgb(255, 0, 0));
        assert_eq!(rotated.sample(0, 1), Rgba8::rgb(0, 0, 255));

        // 1x2 raw with y_invert: top=Red, bottom=Green -> becomes top=Green, bottom=Red
        let raw2 = [0, 0, 255, 255, 0, 255, 0, 255];
        let flipped = unpack_shm_to_rgba(&raw2, 1, 2, 4, PixelFormat::Xrgb8888, true, MonitorTransform::Normal)
            .unwrap();
        assert_eq!(flipped.sample(0, 0), Rgba8::rgb(0, 255, 0));
        assert_eq!(flipped.sample(0, 1), Rgba8::rgb(255, 0, 0));
    }

    #[test]
    fn loupe_builds_expected_dimensions_and_center_reticle() {
        let frame = CaptureFrame::new(16, 16, vec![20u8; 16 * 16 * 4]).unwrap();
        let (w, h, rgba) = build_loupe_rgba(&frame, 8, 8, 12);
        assert_eq!((w, h), (132, 132));
        assert_eq!(rgba.len(), 132 * 132 * 4);
        // Top-left corner of center cell (5, 5) must be Stormlight (#9cc4ff).
        let cx = 5 * 12;
        let cy = 5 * 12;
        let idx = (cy * 132 + cx) * 4;
        assert_eq!(&rgba[idx..idx + 4], &[156, 196, 255, 255]);
    }

    #[test]
    fn visual_box_detector_finds_real_panel_and_ignores_scattered_text() {
        let w = 400u32;
        let h = 300u32;
        let mut rgba = vec![12u8; (w * h * 4) as usize];
        for px in rgba.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
        // Scatter fake "text glyphs" (thin 2x10 strokes spaced every 14 px) across dark bg.
        for row in (20..280).step_by(24) {
            for col in (20..360).step_by(14) {
                for dy in 0..10 {
                    for dx in 0..2 {
                        let idx = (((row + dy) * w + (col + dx)) * 4) as usize;
                        rgba[idx..idx + 4].copy_from_slice(&[220, 220, 220, 255]);
                    }
                }
            }
        }
        let text_frame = CaptureFrame::new(w, h, rgba.clone()).unwrap();
        // Text strokes must NOT trigger bogus visual boxes.
        assert!(
            detect_visual_boxes(&text_frame, 150, 140, None).is_empty(),
            "scattered text should not produce visual snap boxes"
        );

        // Now paint a real rectangular UI card (60..240, 50..180) with clean contrasting fill.
        for y in 50..180 {
            for x in 60..240 {
                let idx = ((y * w + x) * 4) as usize;
                rgba[idx..idx + 4].copy_from_slice(&[48, 54, 68, 255]);
            }
        }
        let card_frame = CaptureFrame::new(w, h, rgba).unwrap();
        let boxes = detect_visual_boxes(&card_frame, 140, 110, None);
        assert!(!boxes.is_empty(), "real UI card should be detected");
        let card = boxes[0];
        assert!((card.x - 60.0).abs() <= 2.0, "card.x={}", card.x);
        assert!((card.y - 50.0).abs() <= 2.0, "card.y={}", card.y);
        assert!((card.w - 180.0).abs() <= 4.0, "card.w={}", card.w);
        assert!((card.h - 130.0).abs() <= 4.0, "card.h={}", card.h);
    }

    #[test]
    fn scrolling_stitcher_handles_sparse_dark_theme_text_and_sticky_footer() {
        // Build a tall 90%-black document (400 x 900) with sparse thin white text rows.
        let w = 400u32;
        let doc_h = 900u32;
        let view_h = 300u32;
        let footer_h = 36u32;
        let mut full = vec![0u8; (w * doc_h * 4) as usize];
        for px in full.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
        // Distinct pseudo-text lines every 22 px with unique horizontal bit patterns per line.
        for line_idx in 0..(doc_h / 22) {
            let y0 = line_idx * 22 + 6;
            let pattern = (line_idx.wrapping_mul(2654435761)) ^ 0xA5A5_5A5A;
            for seg in 0..24u32 {
                if (pattern >> (seg % 32)) & 1 == 1 {
                    let x0 = 32 + seg * 12;
                    for dy in 0..6 {
                        for dx in 0..7 {
                            let y = y0 + dy;
                            let x = x0 + dx;
                            if y < doc_h && x < w - 32 {
                                let idx = ((y * w + x) * 4) as usize;
                                full[idx..idx + 4].copy_from_slice(&[225, 225, 230, 255]);
                            }
                        }
                    }
                }
            }
        }

        let viewport_at = |scroll_y: u32, with_footer: bool| -> CaptureFrame {
            let mut rgba = vec![0u8; (w * view_h * 4) as usize];
            let content_h = if with_footer { view_h - footer_h } else { view_h };
            let stride = (w as usize) * 4;
            for row in 0..content_h as usize {
                let src = (scroll_y as usize + row) * stride;
                let dst = row * stride;
                rgba[dst..dst + stride].copy_from_slice(&full[src..src + stride]);
            }
            if with_footer {
                for row in (view_h - footer_h)..view_h {
                    for x in 0..w {
                        let idx = ((row * w + x) * 4) as usize;
                        let is_border = row == view_h - footer_h || (x > 40 && x < 200 && row % 4 == 0);
                        let c = if is_border { [90, 96, 110, 255] } else { [24, 24, 28, 255] };
                        rgba[idx..idx + 4].copy_from_slice(&c);
                    }
                }
            }
            CaptureFrame::new(w, view_h, rgba).unwrap()
        };

        // 1. Standard sparse dark UI scroll (no sticky footer).
        let mut st = ScrollingStitcher::new(viewport_at(0, false));
        assert_eq!(st.push_frame(viewport_at(0, false)), None);
        assert_eq!(st.push_frame(viewport_at(88, false)), Some(88));
        assert_eq!(st.push_frame(viewport_at(196, false)), Some(108));
        assert_eq!(st.frame_count(), 3);
        let out = st.finish();
        assert_eq!(out.height, view_h + 196);

        // 2. Sparse dark UI WITH sticky bottom composer footer.
        let mut st2 = ScrollingStitcher::new(viewport_at(0, true));
        assert_eq!(st2.push_frame(viewport_at(72, true)), Some(72));
        assert_eq!(st2.push_frame(viewport_at(160, true)), Some(88));
        assert_eq!(st2.frame_count(), 3);
        let out2 = st2.finish();
        assert_eq!(out2.height, view_h + 160);
    }

    #[test]
    fn scrolling_stitcher_handles_app_layout_with_sidebars_toggling_pill_and_cursor() {
        // Reproduces real T3 Code / Slack / Discord layout:
        // - 800x420 viewport
        // - Sticky top header (0..32)
        // - Fixed left sidebar (0..120) and fixed right sidebar (660..800)
        // - Centered scrolling dark chat pane (120..650) with scrollbar at x=654..658
        // - Tall sticky composer footer (340..420)
        // - Floating "Scroll to end" pill (316..334) that toggles ON on frames 2 & 3, OFF on 1 & 4
        // - Blinking caret inside composer + 16x16 moving cursor inside content
        let w = 800u32;
        let view_h = 420u32;
        let header_h = 32u32;
        let composer_y = 340u32;
        let doc_h = 1200u32;
        let pane_x0 = 120u32;
        let pane_x1 = 650u32;

        // Build full dark chat content with uniquely fingerprinted lines every 20 px.
        let mut content = vec![10u8; (w * doc_h * 4) as usize];
        for px in content.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
        for line_idx in 0..(doc_h / 20) {
            let y0 = line_idx * 20 + 5;
            let pattern = (line_idx.wrapping_mul(2654435761)) ^ 0x5A3C_9E17;
            for seg in 0..28u32 {
                if (pattern >> (seg % 32)) & 1 == 1 {
                    let x0 = pane_x0 + 20 + seg * 17;
                    for dy in 0..7 {
                        for dx in 0..10 {
                            let y = y0 + dy;
                            let x = x0 + dx;
                            if y < doc_h && x + 16 < pane_x1 {
                                let idx = ((y * w + x) * 4) as usize;
                                content[idx..idx + 4].copy_from_slice(&[215, 220, 230, 255]);
                            }
                        }
                    }
                }
            }
        }

        let make_frame = |scroll_y: u32, show_pill: bool, caret_on: bool, cursor_pos: (u32, u32)| {
            let mut rgba = vec![10u8; (w * view_h * 4) as usize];
            for px in rgba.as_chunks_mut::<4>().0 {
                px[3] = 255;
            }
            // Copy visible scrolling pane rows [header_h .. composer_y).
            for y in header_h..composer_y {
                let src_y = (scroll_y + (y - header_h)).min(doc_h - 1);
                for x in pane_x0..pane_x1 {
                    let s = ((src_y * w + x) * 4) as usize;
                    let d = ((y * w + x) * 4) as usize;
                    rgba[d..d + 4].copy_from_slice(&content[s..s + 4]);
                }
            }
            // Fixed left & right sidebars with distinct UI chrome.
            for y in 0..view_h {
                for x in 0..pane_x0 {
                    let idx = ((y * w + x) * 4) as usize;
                    let c = if y % 28 < 8 && x > 16 && x < 92 {
                        [110, 118, 130, 255]
                    } else {
                        [16, 17, 22, 255]
                    };
                    rgba[idx..idx + 4].copy_from_slice(&c);
                }
                for x in 660..w {
                    let idx = ((y * w + x) * 4) as usize;
                    let c = if y % 34 < 10 && x > 680 && x < 775 {
                        [120, 135, 155, 255]
                    } else {
                        [16, 17, 22, 255]
                    };
                    rgba[idx..idx + 4].copy_from_slice(&c);
                }
            }
            // Moving scrollbar thumb at x = 654..658.
            let thumb_y = header_h + (scroll_y / 4).min(220);
            for y in thumb_y..(thumb_y + 40).min(composer_y) {
                for x in 654..658 {
                    let idx = ((y * w + x) * 4) as usize;
                    rgba[idx..idx + 4].copy_from_slice(&[95, 102, 116, 255]);
                }
            }
            // Sticky top header.
            for y in 0..header_h {
                for x in 0..w {
                    let idx = ((y * w + x) * 4) as usize;
                    let c = if y == header_h - 1 {
                        [50, 56, 68, 255]
                    } else {
                        [18, 20, 26, 255]
                    };
                    rgba[idx..idx + 4].copy_from_slice(&c);
                }
            }
            // Optional narrow subtle floating "Scroll to end" pill (80 px wide on 800 px viewport)
            // at y = 316..334, x = 350..430 — tests detection even when row-mean diff is tiny!
            if show_pill {
                for y in 316..334 {
                    for x in 350..430 {
                        let idx = ((y * w + x) * 4) as usize;
                        rgba[idx..idx + 4].copy_from_slice(&[34, 38, 46, 255]);
                    }
                }
            }
            // Sticky composer footer (340..420) with bright magenta sentinel row at y=365
            // so we can assert it appears EXACTLY ONCE in the final stitched image!
            for y in composer_y..view_h {
                for x in (pane_x0 + 10)..(pane_x1 - 10) {
                    let idx = ((y * w + x) * 4) as usize;
                    let c = if y == composer_y || y == view_h - 4 {
                        [82, 92, 112, 255]
                    } else if y == 365 && x > 200 && x < 420 {
                        [240, 40, 220, 255] // unique composer signature
                    } else if caret_on && (355..375).contains(&y) && (150..153).contains(&x) {
                        [255, 255, 255, 255] // blinking caret
                    } else {
                        [28, 30, 38, 255]
                    };
                    rgba[idx..idx + 4].copy_from_slice(&c);
                }
            }
            // 12x12 white mouse cursor inside content.
            for dy in 0..12 {
                for dx in 0..12 {
                    let x = (cursor_pos.0 + dx).min(w - 1);
                    let y = (cursor_pos.1 + dy).min(view_h - 1);
                    let idx = ((y * w + x) * 4) as usize;
                    rgba[idx..idx + 4].copy_from_slice(&[255, 255, 255, 255]);
                }
            }
            CaptureFrame::new(w, view_h, rgba).unwrap()
        };

        let mut st = ScrollingStitcher::new(make_frame(0, false, true, (220, 140)));
        // Stationary frame -> ignored.
        assert_eq!(st.push_frame(make_frame(0, false, false, (225, 145))), None);
        // Scroll down 90 px, "Scroll to end" pill turns ON.
        assert_eq!(st.push_frame(make_frame(90, true, false, (225, 145))), Some(90));
        // Upward bounce (-30 px) -> rejected without corrupting state.
        assert_eq!(st.push_frame(make_frame(60, true, true, (225, 145))), None);
        // Scroll down further to 230 px (+140 px), pill stays ON.
        assert_eq!(st.push_frame(make_frame(230, true, true, (230, 150))), Some(140));
        // Scroll down to 350 px (+120 px), pill turns OFF at bottom.
        assert_eq!(st.push_frame(make_frame(350, false, false, (230, 150))), Some(120));

        assert_eq!(st.frame_count(), 4);
        let final_footer_h = st.footer_height();
        let out = st.finish();
        assert_eq!(out.height, view_h + 350);

        // Count how many rows contain the unique composer magenta signature [240, 40, 220]:
        // MUST appear on EXACTLY 1 row (at the very bottom, NEVER repeated in the middle!).
        let mut composer_rows = Vec::new();
        for y in 0..out.height {
            let px = out.sample(300, y);
            if px.r > 220 && px.g < 60 && px.b > 200 {
                composer_rows.push(y);
            }
        }
        assert_eq!(
            composer_rows,
            vec![out.height - (view_h - 365)],
            "sticky composer must appear exactly once at the bottom, got rows: {composer_rows:?}"
        );

        // Verify the subtle floating "Scroll to end" pill color [34, 38, 46] NEVER leaked into body!
        for y in header_h..(out.height - (view_h - composer_y)) {
            let px = out.sample(390, y);
            assert_ne!(
                (px.r, px.g, px.b),
                (34, 38, 46),
                "floating pill leaked into stitched body at row {y}"
            );
        }

        // Verify pixel-exact content continuity across all 4 frames (zero eaten or duplicated lines):
        // check every stitched chat line against ground-truth `content` away from the 12x12 cursor.
        let stitched_content_h = out.height - header_h - (view_h - composer_y);
        assert_eq!(stitched_content_h, 350 + (composer_y - header_h));
        let mut exact_matches = 0usize;
        let mut checked = 0usize;
        for dy in 0..stitched_content_h {
            let out_y = header_h + dy;
            // Sample across x=260..600 (away from the cursor at x=220..242).
            for x in (260..600).step_by(17) {
                let got = out.sample(x, out_y);
                let src_idx = ((dy * w + x) * 4) as usize;
                let want = Rgba8::new(
                    content[src_idx],
                    content[src_idx + 1],
                    content[src_idx + 2],
                    255,
                );
                if got == want {
                    exact_matches += 1;
                }
                checked += 1;
            }
        }
        assert_eq!(
            exact_matches, checked,
            "stitched content diverged from ground truth ({exact_matches}/{checked})"
        );

        // Verify fixed left & right sidebars were cleaned in the appended body slices (not tiled/repeated).
        let mut left_bar_rows_below = 0usize;
        for y in (composer_y + 20)..(out.height - final_footer_h) {
            let px = out.sample(50, y);
            if px.r > 80 {
                left_bar_rows_below += 1;
            }
        }
        assert_eq!(
            left_bar_rows_below, 0,
            "fixed left sidebar chrome should not repeat in appended rows"
        );
    }

    #[test]
    fn scrolling_stitcher_handles_repetitive_list_with_mid_scroll_header_and_cursor() {
        // Reproduces real web lists (Article Block #1..#20) where every row looks nearly identical
        // except for a narrow unique marker, plus a sticky header appearing mid-scroll and a parked cursor.
        let w = 640u32;
        let view_h = 400u32;
        let doc_h = 1600u32;
        let item_h = 64u32;

        let mut doc = vec![248u8; (w * doc_h * 4) as usize];
        for px in doc.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
        for idx in 0..(doc_h / item_h) {
            let y0 = idx * item_h;
            // Identical horizontal divider and template bar across every item.
            for x in 60..(w - 60) {
                let off = ((y0 * w + x) * 4) as usize;
                doc[off..off + 4].copy_from_slice(&[215, 218, 224, 255]);
            }
            for dy in 28..36 {
                for x in 80..480 {
                    if (x / 10) % 2 == 0 {
                        let off = (((y0 + dy) * w + x) * 4) as usize;
                        doc[off..off + 4].copy_from_slice(&[90, 96, 108, 255]);
                    }
                }
            }
            // Narrow unique item ID glyph pattern (only ~36 px wide!) distinguishing item #idx.
            let bits = (idx.wrapping_mul(2654435761)) ^ 0x3C5A_A5C3;
            for bit in 0..12u32 {
                if (bits >> bit) & 1 == 1 {
                    let bx = 80 + bit * 4;
                    for dy in 10..22 {
                        for dx in 0..3 {
                            let off = (((y0 + dy) * w + bx + dx) * 4) as usize;
                            doc[off..off + 4].copy_from_slice(&[24, 26, 32, 255]);
                        }
                    }
                }
            }
        }

        let make_view = |scroll_y: u32| -> CaptureFrame {
            let mut rgba = vec![248u8; (w * view_h * 4) as usize];
            let stride = (w as usize) * 4;
            for y in 0..view_h as usize {
                let src = (scroll_y as usize + y) * stride;
                rgba[y * stride..(y + 1) * stride].copy_from_slice(&doc[src..src + stride]);
            }
            // Mid-scroll sticky dark header appears once scroll_y > 180.
            if scroll_y > 180 {
                for y in 0..40u32 {
                    for x in 0..w {
                        let off = ((y * w + x) * 4) as usize;
                        rgba[off..off + 4].copy_from_slice(&[24, 28, 36, 255]);
                    }
                }
            }
            // Parked 16x20 black cursor right over the scrolling list.
            for dy in 0..20u32 {
                for dx in 0..16u32 {
                    let off = (((190 + dy) * w + 260 + dx) * 4) as usize;
                    rgba[off..off + 4].copy_from_slice(&[10, 10, 10, 255]);
                }
            }
            CaptureFrame::new(w, view_h, rgba).unwrap()
        };

        let mut st = ScrollingStitcher::new(make_view(0));
        assert_eq!(st.push_frame(make_view(140)), Some(140));
        assert_eq!(st.push_frame(make_view(280)), Some(140)); // sticky header activates here
        assert_eq!(st.push_frame(make_view(430)), Some(150));
        assert_eq!(st.push_frame(make_view(570)), Some(140));
        let out = st.finish();
        assert_eq!(out.height, view_h + 570);
    }

    #[test]
    fn scrolling_stitcher_handles_corner_fab_with_bottom_margin_and_wide_bleed_content() {
        // 1. Floating bottom-right circular FAB with bottom: 20px margin (clean scrolling rows below it)
        //    must be detected into footer_h and never stamped repeatedly into the body.
        let w = 640u32;
        let view_h = 360u32;
        let doc_h = 1000u32;
        let mut doc = vec![18u8; (w * doc_h * 4) as usize];
        for px in doc.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
        // Narrow centered content at top, followed by a FULL-BLEED wide banner at y=420..520.
        for line in 0..(doc_h / 24) {
            let y0 = line * 24 + 6;
            let pat = (line.wrapping_mul(1664525)) ^ 0x55AA_33CC;
            for seg in 0..16u32 {
                if (pat >> (seg % 32)) & 1 == 1 {
                    let x0 = 180 + seg * 16;
                    for dy in 0..6 {
                        for dx in 0..10 {
                            let off = (((y0 + dy) * w + x0 + dx) * 4) as usize;
                            doc[off..off + 4].copy_from_slice(&[200, 206, 220, 255]);
                        }
                    }
                }
            }
        }
        // Full-bleed red-orange banner spanning x=24..616 at y=420..520.
        for y in 420..520u32 {
            for x in 24..616u32 {
                let off = ((y * w + x) * 4) as usize;
                doc[off..off + 4].copy_from_slice(&[220, 80, 40, 255]);
            }
        }

        let make_view = |scroll_y: u32, with_fab: bool| -> CaptureFrame {
            let mut rgba = vec![18u8; (w * view_h * 4) as usize];
            let stride = (w as usize) * 4;
            for y in 0..view_h as usize {
                let src = (scroll_y as usize + y) * stride;
                rgba[y * stride..(y + 1) * stride].copy_from_slice(&doc[src..src + stride]);
            }
            if with_fab {
                // 44x44 bright blue circular FAB at bottom: 20px, right: 20px (center 598, 318).
                for y in 296..340i32 {
                    for x in 576..620i32 {
                        let dx = x - 598;
                        let dy = y - 318;
                        if dx * dx + dy * dy <= 22 * 22 {
                            let off = ((y as u32 * w + x as u32) * 4) as usize;
                            rgba[off..off + 4].copy_from_slice(&[60, 120, 255, 255]);
                        }
                    }
                }
            }
            CaptureFrame::new(w, view_h, rgba).unwrap()
        };

        // Test A: Wide full-bleed banner entering previously-blank margins is 100% preserved.
        let mut st_wide = ScrollingStitcher::new(make_view(0, false));
        assert_eq!(st_wide.push_frame(make_view(120, false)), Some(120));
        assert_eq!(st_wide.push_frame(make_view(260, false)), Some(140));
        let out_wide = st_wide.finish();
        assert_eq!(out_wide.height, view_h + 260);
        // Check far-left edge (x=40) and far-right edge (x=600) of the full-bleed banner at y=460.
        assert_eq!(out_wide.sample(40, 460), Rgba8::rgb(220, 80, 40));
        assert_eq!(out_wide.sample(600, 460), Rgba8::rgb(220, 80, 40));

        // Test B: Floating corner FAB with 20px bottom margin is never duplicated in body.
        let mut st_fab = ScrollingStitcher::new(make_view(0, true));
        assert_eq!(st_fab.push_frame(make_view(120, true)), Some(120));
        assert_eq!(st_fab.push_frame(make_view(240, true)), Some(120));
        assert_eq!(st_fab.push_frame(make_view(360, true)), Some(120));
        let out_fab = st_fab.finish();
        assert_eq!(out_fab.height, view_h + 360);
        // Count how many rows above the final footer contain the bright blue FAB center at x=598.
        let mut leaked_fab_rows = 0usize;
        for y in 0..(out_fab.height - 72) {
            let px = out_fab.sample(598, y);
            if px.b > 200 && px.r < 90 {
                leaked_fab_rows += 1;
            }
        }
        assert_eq!(
            leaked_fab_rows, 0,
            "floating corner FAB leaked {leaked_fab_rows} rows into stitched body"
        );
    }

    #[test]
    fn unpack_shm_rect_matches_full_unpack_and_crop() {
        let w = 16u32;
        let h = 12u32;
        let stride = w * 4 + 8; // padded stride
        let mut raw = vec![0u8; (stride * h) as usize];
        for y in 0..h {
            for x in 0..w {
                let off = (y * stride + x * 4) as usize;
                // XRGB8888 LE: [B, G, R, X]
                raw[off] = (x * 13) as u8;
                raw[off + 1] = (y * 19) as u8;
                raw[off + 2] = ((x + y) * 7) as u8;
                raw[off + 3] = 0;
            }
        }
        let crop = crate::geometry::PhysicalRect::new(3, 2, 9, 7);
        for y_invert in [false, true] {
            let full = unpack_shm_to_rgba(
                &raw,
                w,
                h,
                stride,
                PixelFormat::Xrgb8888,
                y_invert,
                MonitorTransform::Normal,
            )
            .unwrap();
            let sub = unpack_shm_rect_to_rgba(
                &raw,
                w,
                h,
                stride,
                PixelFormat::Xrgb8888,
                y_invert,
                MonitorTransform::Normal,
                crop,
            )
            .unwrap();
            assert_eq!((sub.width, sub.height), (crop.width, crop.height));
            for y in 0..crop.height {
                for x in 0..crop.width {
                    assert_eq!(sub.sample(x, y), full.sample(crop.x + x, crop.y + y));
                }
            }
        }
    }

    #[test]
    fn d4_pixel_transforms_and_hsv_roundtrip() {
        use crate::document::TransformOp;

        // Asymmetric 3x2 frame: top-left=red, top-right=green, bottom-left=blue, bottom-right=white
        let rgba = vec![
            255, 0, 0, 255, 10, 20, 30, 255, 0, 255, 0, 255,
            0, 0, 255, 255, 40, 50, 60, 255, 255, 255, 255, 255,
        ];
        let src = CaptureFrame::new(3, 2, rgba).unwrap();

        // RotateCw 4x == identity
        let r1 = rotate_90_cw(&src);
        assert_eq!((r1.width, r1.height), (2, 3));
        assert_eq!(r1.sample(1, 0), src.sample(0, 0));
        let r4 = apply_image_transform(
            &src,
            ImageTransform::IDENTITY
                .compose(TransformOp::RotateCw)
                .compose(TransformOp::RotateCw)
                .compose(TransformOp::RotateCw)
                .compose(TransformOp::RotateCw),
        );
        assert_eq!(r4, src);

        // RotateCw then RotateCcw == identity
        let ccw = rotate_90_ccw(&r1);
        assert_eq!(ccw, src);

        // FlipV == FlipH + Rotate180 via D4 transform
        let fv = flip_vertical(&src);
        let d4_fv = apply_image_transform(&src, ImageTransform::IDENTITY.compose(TransformOp::FlipV));
        assert_eq!(d4_fv, fv);

        // HSV roundtrip for saturated color
        let c = Rgba8::rgb(229, 72, 77);
        let (h, s, v) = rgba8_to_hsv(c);
        let back = hsv_to_rgba8(h, s, v);
        assert!(back.r.abs_diff(c.r) <= 1 && back.g.abs_diff(c.g) <= 1 && back.b.abs_diff(c.b) <= 1);
    }
}
