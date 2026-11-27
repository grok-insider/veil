//! Canonical RGBA8 capture frame, DRM/Wayland shm format unpacking (8-bit
//! and 10-bit HDR), hex color sampling, and crisp 11x11 loupe rasterization.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::geometry::MonitorTransform;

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
}
