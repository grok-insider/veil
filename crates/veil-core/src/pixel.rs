//! Canonical RGBA8 capture frame, DRM/Wayland shm format unpacking (8-bit
//! and 10-bit HDR), hex color sampling, and crisp 11x11 loupe rasterization.

use serde::{Deserialize, Serialize};
use thiserror::Error;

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

    // Check if column `x` forms a straight vertical edge across `[y_start..y_end]`.
    let col_edge_ratio = |x: u32, y_start: u32, y_end: u32, thr: u8| -> f32 {
        if x == 0 || x + 1 >= frame.width || y_end <= y_start + 4 {
            return 0.0;
        }
        let step = ((y_end - y_start) / 48).max(1);
        let mut hits = 0u32;
        let mut total = 0u32;
        let mut y = y_start;
        while y < y_end {
            let cur = frame.sample(x, y);
            let left = frame.sample(x - 1, y);
            let right = frame.sample(x + 1, y);
            if color_diff(cur, left) >= thr || color_diff(cur, right) >= thr {
                hits += 1;
            }
            total += 1;
            y += step;
        }
        if total == 0 {
            0.0
        } else {
            hits as f32 / total as f32
        }
    };

    // Check if row `y` forms a straight horizontal edge across `[x_start..x_end]`.
    let row_edge_ratio = |y: u32, x_start: u32, x_end: u32, thr: u8| -> f32 {
        if y == 0 || y + 1 >= frame.height || x_end <= x_start + 4 {
            return 0.0;
        }
        let step = ((x_end - x_start) / 48).max(1);
        let mut hits = 0u32;
        let mut total = 0u32;
        let mut x = x_start;
        while x < x_end {
            let cur = frame.sample(x, y);
            let up = frame.sample(x, y - 1);
            let down = frame.sample(x, y + 1);
            if color_diff(cur, up) >= thr || color_diff(cur, down) >= thr {
                hits += 1;
            }
            total += 1;
            x += step;
        }
        if total == 0 {
            0.0
        } else {
            hits as f32 / total as f32
        }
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
        let top_ok = y0 <= by0 + 2 || row_edge_ratio(y0, x0 + inset_x, x1 - inset_x, verify_thr) >= 0.68;
        let bot_ok = y1 + 2 >= by1 || row_edge_ratio(y1.saturating_sub(1), x0 + inset_x, x1 - inset_x, verify_thr) >= 0.68;
        let left_ok = x0 <= bx0 + 2 || col_edge_ratio(x0, y0 + inset_y, y1 - inset_y, verify_thr) >= 0.68;
        let right_ok = x1 + 2 >= bx1 || col_edge_ratio(x1.saturating_sub(1), y0 + inset_y, y1 - inset_y, verify_thr) >= 0.68;
        let supported_sides = usize::from(top_ok)
            + usize::from(bot_ok)
            + usize::from(left_ok)
            + usize::from(right_ok);
        if supported_sides < 4 {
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

    for thr in [16u8, 34u8] {
        // Vertical-first search
        if probe_y1 > probe_y0 + 16 {
            let mut left_x = bx0;
            for x in (bx0 + 1..cx.saturating_sub(4)).rev() {
                if col_edge_ratio(x, probe_y0, probe_y1, thr) >= 0.72 {
                    left_x = x;
                    break;
                }
            }
            let mut right_x = bx1;
            for x in (cx + 4)..bx1.saturating_sub(1) {
                if col_edge_ratio(x, probe_y0, probe_y1, thr) >= 0.72 {
                    right_x = x + 1;
                    break;
                }
            }
            if right_x > left_x + 48 {
                let sx0 = left_x + 6;
                let sx1 = right_x.saturating_sub(6);
                let mut top_y = by0;
                for y in (by0 + 1..cy.saturating_sub(4)).rev() {
                    if row_edge_ratio(y, sx0, sx1, thr) >= 0.72 {
                        top_y = y;
                        break;
                    }
                }
                let mut bot_y = by1;
                for y in (cy + 4)..by1.saturating_sub(1) {
                    if row_edge_ratio(y, sx0, sx1, thr) >= 0.72 {
                        bot_y = y + 1;
                        break;
                    }
                }
                try_push(left_x, top_y, right_x, bot_y, thr);
            }
        }

        // Horizontal-first search
        if probe_x1 > probe_x0 + 24 {
            let mut top_y = by0;
            for y in (by0 + 1..cy.saturating_sub(4)).rev() {
                if row_edge_ratio(y, probe_x0, probe_x1, thr) >= 0.72 {
                    top_y = y;
                    break;
                }
            }
            let mut bot_y = by1;
            for y in (cy + 4)..by1.saturating_sub(1) {
                if row_edge_ratio(y, probe_x0, probe_x1, thr) >= 0.72 {
                    bot_y = y + 1;
                    break;
                }
            }
            if bot_y > top_y + 28 {
                let sy0 = top_y + 4;
                let sy1 = bot_y.saturating_sub(4);
                let mut left_x = bx0;
                for x in (bx0 + 1..cx.saturating_sub(4)).rev() {
                    if col_edge_ratio(x, sy0, sy1, thr) >= 0.72 {
                        left_x = x;
                        break;
                    }
                }
                let mut right_x = bx1;
                for x in (cx + 4)..bx1.saturating_sub(1) {
                    if col_edge_ratio(x, sy0, sy1, thr) >= 0.72 {
                        right_x = x + 1;
                        break;
                    }
                }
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

/// Pure-Rust vertical scrolling screenshot stitcher.
/// Detects vertical scroll offset between consecutive frames by correlating a
/// horizontal strip across the middle 60% of the width (ignoring scrollbars),
/// and appends only newly revealed bottom rows.
#[derive(Clone, Debug)]
pub struct ScrollingStitcher {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
    last_frame: CaptureFrame,
    frames: usize,
}

impl ScrollingStitcher {
    pub fn new(first: CaptureFrame) -> Self {
        let width = first.width;
        let height = first.height;
        let rgba = first.rgba.clone();
        Self {
            width,
            height,
            rgba,
            last_frame: first,
            frames: 1,
        }
    }

    pub const fn width(&self) -> u32 {
        self.width
    }

    pub const fn height(&self) -> u32 {
        self.height
    }

    pub const fn frame_count(&self) -> usize {
        self.frames
    }

    /// Attempt to stitch `next` below the accumulated image.
    /// Returns `Some(added_rows)` when downward scroll is detected, or `None` if
    /// the frame did not advance (or dimensions mismatched).
    pub fn push_frame(&mut self, next: CaptureFrame) -> Option<u32> {
        if next.width != self.width || next.height != self.last_frame.height || next.height < 32 {
            return None;
        }
        let footer_h = detect_sticky_footer(&self.last_frame, &next);
        let shift = find_vertical_scroll(&self.last_frame, &next, footer_h)?;
        if shift == 0 {
            return None;
        }
        // Cap stitched height to 16,384 px to stay well within GPU/PNG limits.
        let max_add = 16_384u32.saturating_sub(self.height);
        let add = shift.min(max_add);
        if add == 0 {
            return None;
        }
        let row_bytes = (self.width as usize) * 4;
        let scroll_bottom = (next.height - footer_h) as usize;
        let new_start_row = scroll_bottom.saturating_sub(add as usize);
        if footer_h > 0 {
            // Splice newly revealed rows immediately above the sticky footer.
            let footer_bytes = (footer_h as usize) * row_bytes;
            let keep_len = self.rgba.len().saturating_sub(footer_bytes);
            self.rgba.truncate(keep_len);
            self.rgba
                .extend_from_slice(&next.rgba[new_start_row * row_bytes..scroll_bottom * row_bytes]);
            self.rgba
                .extend_from_slice(&next.rgba[scroll_bottom * row_bytes..]);
        } else {
            self.rgba
                .extend_from_slice(&next.rgba[new_start_row * row_bytes..]);
        }
        self.height += add;
        self.frames += 1;
        self.last_frame = next;
        Some(add)
    }

    pub fn finish(self) -> CaptureFrame {
        CaptureFrame {
            width: self.width,
            height: self.height,
            rgba: self.rgba,
        }
    }
}

/// Detect a stationary sticky footer (e.g. chat composer / browser bottom bar) at the
/// bottom of `prev` and `next`. Returns `0` when bottom rows are merely blank margins.
fn detect_sticky_footer(prev: &CaptureFrame, next: &CaptureFrame) -> u32 {
    let w = prev.width as usize;
    let h = prev.height as usize;
    if w < 32 || h < 96 {
        return 0;
    }
    let x_l = (w / 16).min(24);
    let x_r = w.saturating_sub((w / 12).max(20));
    if x_r <= x_l + 16 {
        return 0;
    }
    let stride = w * 4;
    let max_footer = h / 3;
    let mut identical_rows = 0usize;
    let mut last_textured_offset = 0usize;
    let mut textured_rows = 0usize;

    for offset in 0..max_footer {
        let y = h - 1 - offset;
        let row_off = y * stride;
        let up_off = y.saturating_sub(1) * stride;
        let mut changed = 0usize;
        let mut total = 0usize;
        let mut edge_hits = 0usize;
        let mut x = x_l;
        while x + 2 < x_r {
            let pi = row_off + x * 4;
            let diff = prev.rgba[pi]
                .abs_diff(next.rgba[pi])
                .max(prev.rgba[pi + 1].abs_diff(next.rgba[pi + 1]))
                .max(prev.rgba[pi + 2].abs_diff(next.rgba[pi + 2]));
            if diff > 10 {
                changed += 1;
            }
            let ni = row_off + (x + 2) * 4;
            let ui = up_off + x * 4;
            let gh = prev.rgba[pi]
                .abs_diff(prev.rgba[ni])
                .max(prev.rgba[pi + 1].abs_diff(prev.rgba[ni + 1]))
                .max(prev.rgba[pi + 2].abs_diff(prev.rgba[ni + 2]));
            let gv = prev.rgba[pi]
                .abs_diff(prev.rgba[ui])
                .max(prev.rgba[pi + 1].abs_diff(prev.rgba[ui + 1]))
                .max(prev.rgba[pi + 2].abs_diff(prev.rgba[ui + 2]));
            if gh.max(gv) > 14 {
                edge_hits += 1;
            }
            total += 1;
            x += 3;
        }
        if total == 0 || changed * 100 > total {
            break;
        }
        identical_rows += 1;
        if edge_hits >= 2 {
            textured_rows += 1;
            last_textured_offset = offset + 1;
        }
    }

    if identical_rows >= 12 && textured_rows >= 2 {
        last_textured_offset as u32
    } else {
        0
    }
}

/// Find downward scroll shift `dy` (in rows, `4..scroll_h*0.85`) such that
/// `next[y]` matches `prev[y + dy]`.
///
/// Designed for both light/colorful web pages AND sparse dark-theme UIs (90%+ pure black
/// with thin text strokes): dynamically picks high-gradient-energy anchor bands, uses
/// dense horizontal sampling, coarse-to-fine search, and validates active-pixel agreement.
fn find_vertical_scroll(prev: &CaptureFrame, next: &CaptureFrame, footer_h: u32) -> Option<u32> {
    let w = prev.width as usize;
    let h = prev.height as usize;
    let scroll_h = h.saturating_sub(footer_h as usize);
    if w < 16 || scroll_h < 32 {
        return None;
    }
    let stride = w * 4;
    let x_start = if w >= 96 { (w / 20).min(24) } else { 0 };
    let x_end = if w >= 96 {
        w.saturating_sub((w / 14).max(20))
    } else {
        w
    };
    let (x_start, x_end) = if x_end > x_start + 12 {
        (x_start, x_end)
    } else {
        (0, w)
    };
    let y_top = (scroll_h / 14).min(40);
    let y_bot = scroll_h;

    // Step 1: whole-interior changed-pixel check (immune to sparse dark themes).
    let check_x_step = ((x_end - x_start) / 160).clamp(1, 4);
    let check_y_step = (scroll_h / 160).clamp(1, 4);
    let mut changed_px = 0usize;
    let mut sampled_px = 0usize;
    let mut y = y_top;
    while y < y_bot {
        let off = y * stride;
        let mut x = x_start;
        while x < x_end {
            let i = off + x * 4;
            let d = prev.rgba[i]
                .abs_diff(next.rgba[i])
                .max(prev.rgba[i + 1].abs_diff(next.rgba[i + 1]))
                .max(prev.rgba[i + 2].abs_diff(next.rgba[i + 2]));
            if d > 12 {
                changed_px += 1;
            }
            sampled_px += 1;
            x += check_x_step;
        }
        y += check_y_step;
    }
    if sampled_px == 0 || changed_px * 1000 < sampled_px {
        return Some(0);
    }

    // Step 2: compute per-row contrast energy strictly on rows that actually moved
    // between `prev` and `next` (automatically ignores sticky headers/footers and blank margins).
    let x_step = ((x_end - x_start) / 220).clamp(1, 3);
    let mut row_energy = vec![0u64; scroll_h];
    for (ry, slot) in row_energy.iter_mut().enumerate().take(y_bot).skip(y_top) {
        let off = ry * stride;
        let up_off = ry.saturating_sub(1) * stride;
        let mut e = 0u64;
        let mut moved = false;
        let mut x = x_start;
        while x + x_step < x_end {
            let i = off + x * 4;
            let nx = off + (x + x_step) * 4;
            let up = up_off + x * 4;
            if !moved {
                let d_time = prev.rgba[i]
                    .abs_diff(next.rgba[i])
                    .max(prev.rgba[i + 1].abs_diff(next.rgba[i + 1]))
                    .max(prev.rgba[i + 2].abs_diff(next.rgba[i + 2]));
                if d_time > 12 {
                    moved = true;
                }
            }
            let dh = prev.rgba[i]
                .abs_diff(prev.rgba[nx])
                .max(prev.rgba[i + 1].abs_diff(prev.rgba[nx + 1]))
                .max(prev.rgba[i + 2].abs_diff(prev.rgba[nx + 2]));
            let dv = prev.rgba[i]
                .abs_diff(prev.rgba[up])
                .max(prev.rgba[i + 1].abs_diff(prev.rgba[up + 1]))
                .max(prev.rgba[i + 2].abs_diff(prev.rgba[up + 2]));
            let g = dh.max(dv);
            if g > 12 {
                e += u64::from(g);
            }
            x += x_step;
        }
        *slot = if moved { e } else { 0 };
    }

    // Step 3: pick up to 3 high-energy anchor bands, always prioritizing a lower band
    // (bottom 40% of scrollable area) so large single-frame scroll jumps stay in view!
    let band_h = (scroll_h / 10).clamp(14, 36);
    let max_ay = y_bot.saturating_sub(band_h);
    if max_ay <= y_top + 4 {
        return None;
    }

    let best_in_range = |lo: usize, hi: usize| -> Option<(usize, u64)> {
        let lo = lo.clamp(y_top, max_ay);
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

    let mut anchors: Vec<usize> = Vec::new();
    let lower_lo = y_top + (scroll_h * 55) / 100;
    let mid_lo = y_top + (scroll_h * 25) / 100;
    for (lo, hi) in [
        (lower_lo, max_ay),
        (mid_lo, lower_lo.saturating_sub(band_h / 2).max(mid_lo)),
        (y_top + 4, max_ay),
    ] {
        if let Some((ay, _)) = best_in_range(lo, hi)
            && anchors.iter().all(|&existing| existing.abs_diff(ay) >= band_h / 2)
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
                let pi = p_off + x * 4;
                let ni = n_off + x * 4;
                sum += u64::from(prev.rgba[pi].abs_diff(next.rgba[ni]))
                    + u64::from(prev.rgba[pi + 1].abs_diff(next.rgba[ni + 1]))
                    + u64::from(prev.rgba[pi + 2].abs_diff(next.rgba[ni + 2]));
                x += x_step;
            }
        }
        sum
    };

    let active_match_ratio = |y_prev: usize, y_next: usize| -> (usize, usize) {
        let mut active = 0usize;
        let mut matched = 0usize;
        for row in 0..band_h {
            let p_off = (y_prev + row) * stride;
            let n_off = (y_next + row) * stride;
            let mut x = x_start;
            while x + x_step < x_end {
                let pi = p_off + x * 4;
                let px2 = p_off + (x + x_step) * 4;
                let grad = prev.rgba[pi]
                    .abs_diff(prev.rgba[px2])
                    .max(prev.rgba[pi + 1].abs_diff(prev.rgba[px2 + 1]))
                    .max(prev.rgba[pi + 2].abs_diff(prev.rgba[px2 + 2]));
                if grad > 14 {
                    active += 1;
                    let ni = n_off + x * 4;
                    let d = prev.rgba[pi]
                        .abs_diff(next.rgba[ni])
                        .max(prev.rgba[pi + 1].abs_diff(next.rgba[ni + 1]))
                        .max(prev.rgba[pi + 2].abs_diff(next.rgba[ni + 2]));
                    if d <= 20 {
                        matched += 1;
                    }
                }
                x += x_step;
            }
        }
        (matched, active)
    };

    let samples_per_row = (x_end - x_start).div_ceil(x_step) as u64;
    let total_channels = (band_h as u64) * samples_per_row * 3;
    let lowest_ay = anchors.iter().copied().max().unwrap_or(0);
    let max_shift = lowest_ay.saturating_sub(y_top);
    if max_shift < 4 {
        return None;
    }

    // Score `dy` across all anchor bands that remain in-bounds after shifting up by `dy`.
    let combined_sad = |dy: usize| -> (u64, u64, u64) {
        let mut sad = 0u64;
        let mut zero = 0u64;
        let mut chans = 0u64;
        for &ay in &anchors {
            if ay >= dy + y_top {
                sad += band_sad(ay, ay - dy);
                zero += band_sad(ay, ay);
                chans += total_channels;
            }
        }
        (sad, zero, chans)
    };

    // Coarse pass (step 2) to find top 3 candidate shifts, then exact refinement +/- 2.
    let mut top: [(usize, u64); 3] = [(0, u64::MAX); 3];
    let mut dy = 4usize;
    while dy <= max_shift {
        let (sad, _, chans) = combined_sad(dy);
        if let Some(norm) = sad.saturating_mul(1000).checked_div(chans)
            && norm < top[2].1
        {
            top[2] = (dy, norm);
            top.sort_by_key(|t| t.1);
        }
        dy += 2;
    }

    let mut best_shift = 0usize;
    let mut best_norm = u64::MAX;
    let mut best_sad = u64::MAX;
    let mut best_zero = 0u64;
    let mut best_chans = total_channels;
    for &(cand, score) in &top {
        if score == u64::MAX || cand == 0 {
            continue;
        }
        let lo = cand.saturating_sub(2).max(4);
        let hi = (cand + 2).min(max_shift);
        for d in lo..=hi {
            let (sad, zero, chans) = combined_sad(d);
            if chans == 0 {
                continue;
            }
            let norm = sad.saturating_mul(1000) / chans;
            if norm < best_norm {
                best_norm = norm;
                best_sad = sad;
                best_zero = zero;
                best_chans = chans;
                best_shift = d;
            }
        }
    }

    if best_shift < 4 {
        return None;
    }

    // Require strong global channel match AND high agreement on active textured pixels
    // across the anchor bands that stayed in-bounds for `best_shift`.
    let mut matched_active = 0usize;
    let mut total_active = 0usize;
    for &ay in &anchors {
        if ay >= best_shift + y_top {
            let (m, a) = active_match_ratio(ay, ay - best_shift);
            matched_active += m;
            total_active += a;
        }
    }
    let active_ok = if total_active >= 8 {
        matched_active * 100 >= total_active * 72
    } else {
        true
    };
    let better_than_zero = best_zero == 0 || best_sad * 2 < best_zero;
    if best_sad <= best_chans * 10 && better_than_zero && active_ok {
        Some(best_shift as u32)
    } else {
        None
    }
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
}
