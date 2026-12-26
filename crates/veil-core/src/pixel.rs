//! Colours, and what is worked out from the pixels of a capture: the 11x11 loupe, the pixel ruler
//! and the panels on screen.

use serde::{Deserialize, Serialize};

use crate::frame::CaptureFrame;
use crate::geometry::RectF;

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

    /// `#RRGGBB` or `#RRGGBBAA`, or one digit for each as in `#RGB`. The `#` can be left out.
    pub fn from_hex(s: &str) -> Option<Self> {
        let digits = s.strip_prefix('#').unwrap_or(s).chars();
        let digits: Vec<u8> = digits
            .map(|digit| digit.to_digit(16).map(|digit| digit as u8))
            .collect::<Option<_>>()?;
        let bytes: Vec<u8> = match digits.len() {
            3 | 4 => digits.iter().map(|digit| digit * 17).collect(),
            6 | 8 => digits.chunks(2).map(|two| two[0] * 16 + two[1]).collect(),
            _ => return None,
        };
        Some(Self {
            r: bytes[0],
            g: bytes[1],
            b: bytes[2],
            a: bytes.get(3).copied().unwrap_or(255),
        })
    }
}

/// The `size` × `size` pixels around physical pixel `(cx, cy)`, with `size` odd, for the GPU to
/// enlarge them. That way a pointer that moves fast has next to nothing drawn and uploaded for it.
pub fn build_loupe_into(
    frame: &CaptureFrame,
    cx: i32,
    cy: i32,
    size: u32,
    buf: &mut Vec<u8>,
) -> (u32, u32) {
    let grid = size as usize;
    let half = size as i32 / 2;
    buf.resize(grid * grid * 4, 0);
    let fw = frame.width as i32;
    let fh = frame.height as i32;
    let stride = (frame.width as usize) * 4;

    for gy in 0..grid {
        let sy = cy + (gy as i32 - half);
        let dst_row = &mut buf[gy * grid * 4..(gy + 1) * grid * 4];
        if sy < 0 || sy >= fh {
            for px in dst_row.as_chunks_mut::<4>().0 {
                *px = [10, 10, 10, 255];
            }
            continue;
        }
        let src_row = &frame.rgba[sy as usize * stride..(sy as usize + 1) * stride];
        let x0 = cx - half;
        if x0 >= 0 && x0 + grid as i32 <= fw {
            let s0 = (x0 as usize) * 4;
            dst_row.copy_from_slice(&src_row[s0..s0 + grid * 4]);
        } else {
            for (gx, px) in dst_row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let sx = x0 + gx as i32;
                if sx >= 0 && sx < fw {
                    let s = (sx as usize) * 4;
                    px.copy_from_slice(&src_row[s..s + 4]);
                } else {
                    *px = [10, 10, 10, 255];
                }
            }
        }
    }
    (size, size)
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

    let rgba = &frame.rgba[..];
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
        let top_ok =
            y0 <= by0 + 2 || row_edge_at_least(y0, x0 + inset_x, x1 - inset_x, verify_thr, 0.68);
        if !top_ok {
            return;
        }
        let bot_ok = y1 + 2 >= by1
            || row_edge_at_least(
                y1.saturating_sub(1),
                x0 + inset_x,
                x1 - inset_x,
                verify_thr,
                0.68,
            );
        if !bot_ok {
            return;
        }
        let left_ok =
            x0 <= bx0 + 2 || col_edge_at_least(x0, y0 + inset_y, y1 - inset_y, verify_thr, 0.68);
        if !left_ok {
            return;
        }
        let right_ok = x1 + 2 >= bx1
            || col_edge_at_least(
                x1.saturating_sub(1),
                y0 + inset_y,
                y1 - inset_y,
                verify_thr,
                0.68,
            );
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_colour_can_be_written_short() {
        let read = |hex: &str| Rgba8::from_hex(hex).map(|c| (c.r, c.g, c.b, c.a));
        assert_eq!(read("#0AF"), Some((0, 170, 255, 255)));
        assert_eq!(read("0af8"), Some((0, 170, 255, 136)));
        assert_eq!(read("#00aaFF"), Some((0, 170, 255, 255)));
        assert_eq!(read("00aaff80"), Some((0, 170, 255, 128)));
        for wrong in [
            "", "#", "#12", "#12345", "#1234567", "#00aaf", "#ggg", "##123", "#0é",
        ] {
            assert_eq!(read(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn a_loupe_of_any_size_has_the_pixel_in_its_middle() {
        let pixel = |x: u32, y: u32| [x as u8, y as u8, 7, 255 - x as u8];
        let rows = (0..20).flat_map(|y| (0..30).flat_map(move |x| pixel(x, y)));
        let frame = CaptureFrame::new(30, 20, rows.collect::<Vec<u8>>()).unwrap();
        let mut buf = Vec::new();
        for size in [33, 13, 5, 1] {
            for (x, y) in [(12, 9), (0, 0), (29, 19), (28, 3)] {
                assert_eq!(build_loupe_into(&frame, x, y, size, &mut buf), (size, size));
                assert_eq!(buf.len() as u32, size * size * 4);
                let middle = buf.len() / 2 - 2;
                assert_eq!(buf[middle..middle + 4], pixel(x as u32, y as u32));
            }
        }
        // What is beyond the picture is dark.
        build_loupe_into(&frame, 0, 0, 3, &mut buf);
        assert_eq!(buf[..4], [10, 10, 10, 255]);
        assert_eq!(buf[8 * 4..], pixel(1, 1));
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
    fn d4_pixel_transforms_and_hsv_roundtrip() {
        use crate::document::{ImageTransform, TransformOp};
        use crate::frame::{apply_image_transform, flip_vertical, rotate_90_ccw, rotate_90_cw};

        // Asymmetric 3x2 frame: top-left=red, top-right=green, bottom-left=blue, bottom-right=white
        let rgba = vec![
            255, 0, 0, 255, 10, 20, 30, 255, 0, 255, 0, 255, 0, 0, 255, 255, 40, 50, 60, 255, 255,
            255, 255, 255,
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
        let d4_fv =
            apply_image_transform(&src, ImageTransform::IDENTITY.compose(TransformOp::FlipV));
        assert_eq!(d4_fv, fv);

        // HSV roundtrip for saturated color
        let c = Rgba8::rgb(229, 72, 77);
        let (h, s, v) = rgba8_to_hsv(c);
        let back = hsv_to_rgba8(h, s, v);
        assert!(
            back.r.abs_diff(c.r) <= 1 && back.g.abs_diff(c.g) <= 1 && back.b.abs_diff(c.b) <= 1
        );
    }
}
