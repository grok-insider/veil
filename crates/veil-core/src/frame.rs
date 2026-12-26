//! A picture in memory, and how copies of it come about: as they are, turned or mirrored, and from
//! whatever pixel layout they arrive in.

use std::fmt;
use std::ops::{Deref, DerefMut};
use std::sync::{Arc, OnceLock};
use std::thread;

use thiserror::Error;

use crate::document::ImageTransform;
use crate::geometry::{MonitorTransform, PhysicalRect};
use crate::pixel::Rgba8;

/// The bytes of a picture: RGBA8 from the top left, row after row, with nothing in between.
///
/// A clone only holds on to the same bytes. Writing to them takes a copy first when somebody else
/// holds them too.
#[derive(Clone)]
pub struct RgbaBuf(Bytes);

#[derive(Clone)]
enum Bytes {
    Shared(Arc<[u8]>),
    /// What came as a `Vec` stays one: moving it would take the same memory again.
    Grown(Arc<Vec<u8>>),
}

impl RgbaBuf {
    /// `len` transparent black bytes. Memory comes zeroed from the system, so none is touched yet.
    pub fn zeroed(len: usize) -> Self {
        // SAFETY: zeroed memory is valid for any number of `u8`.
        #[allow(unsafe_code)]
        let bytes = unsafe { Arc::<[u8]>::new_zeroed_slice(len).assume_init() };
        Self(Bytes::Shared(bytes))
    }

    /// `len` bytes that `fill` writes.
    pub fn build(len: usize, fill: impl FnOnce(&mut [u8])) -> Self {
        let mut bytes = Self::zeroed(len);
        fill(&mut bytes);
        bytes
    }

    /// The same bytes for somebody else to hold.
    pub fn share(&self) -> Arc<[u8]> {
        match &self.0 {
            Bytes::Shared(bytes) => Arc::clone(bytes),
            Bytes::Grown(bytes) => Arc::from(bytes.as_slice()),
        }
    }
}

impl Deref for RgbaBuf {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        match &self.0 {
            Bytes::Shared(bytes) => bytes,
            Bytes::Grown(bytes) => bytes,
        }
    }
}

/// Takes a look at who else holds the bytes, so a loop is better off borrowing them once.
impl DerefMut for RgbaBuf {
    fn deref_mut(&mut self) -> &mut [u8] {
        match &mut self.0 {
            Bytes::Shared(bytes) => Arc::make_mut(bytes),
            Bytes::Grown(bytes) => Arc::make_mut(bytes).as_mut_slice(),
        }
    }
}

impl From<Vec<u8>> for RgbaBuf {
    fn from(bytes: Vec<u8>) -> Self {
        Self(Bytes::Grown(Arc::new(bytes)))
    }
}

impl PartialEq for RgbaBuf {
    fn eq(&self, other: &Self) -> bool {
        self[..] == other[..]
    }
}

impl Eq for RgbaBuf {}

impl fmt::Debug for RgbaBuf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RgbaBuf({} bytes)", self.len())
    }
}

#[derive(Debug, Error)]
pub enum PixelError {
    #[error("the picture takes {needed} bytes, and there are {actual}")]
    WrongLength { needed: usize, actual: usize },
    #[error("invalid dimensions {width}x{height} with stride {stride}")]
    InvalidGeometry {
        width: u32,
        height: u32,
        stride: u32,
    },
}

/// An upright RGBA8 picture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CaptureFrame {
    pub width: u32,
    pub height: u32,
    /// `width * height * 4` bytes.
    pub rgba: RgbaBuf,
}

impl CaptureFrame {
    pub fn new(width: u32, height: u32, rgba: impl Into<RgbaBuf>) -> Result<Self, PixelError> {
        let rgba = rgba.into();
        let needed = byte_len(width, height).ok_or(PixelError::InvalidGeometry {
            width,
            height,
            stride: width.saturating_mul(4),
        })?;
        if rgba.len() != needed {
            return Err(PixelError::WrongLength {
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

    /// A transparent picture to draw on.
    pub fn blank(width: u32, height: u32) -> Self {
        let len = byte_len(width, height).expect("a picture that fits in memory");
        Self {
            width,
            height,
            rgba: RgbaBuf::zeroed(len),
        }
    }

    pub fn sample(&self, x: u32, y: u32) -> Rgba8 {
        if self.width == 0 || self.height == 0 {
            return Rgba8::rgb(0, 0, 0);
        }
        let x = x.min(self.width - 1) as usize;
        let y = y.min(self.height - 1) as usize;
        let at = (y * self.width as usize + x) * 4;
        let [r, g, b, a] = [0, 1, 2, 3].map(|channel| self.rgba[at + channel]);
        Rgba8 { r, g, b, a }
    }

    /// The part of the picture inside `rect`, or `None` when they have nothing in common.
    pub fn crop(&self, rect: PhysicalRect) -> Option<Self> {
        let area = rect.clamped_to(self.width, self.height);
        (!area.is_empty()).then(|| self.turned(Turn::NONE, area))
    }

    /// The picture inside `rect` turned by `transform`, or as much of it as is in `part`. `None`
    /// when that is nothing.
    pub fn crop_turned(
        &self,
        rect: PhysicalRect,
        transform: ImageTransform,
        part: PhysicalRect,
    ) -> Option<Self> {
        let turn = Turn::of(transform);
        let rect = rect.clamped_to(self.width, self.height);
        // Where the picture is in one that is all of this one turned.
        let x = if turn.from_right {
            self.width - rect.x - rect.width
        } else {
            rect.x
        };
        let y = if turn.from_bottom {
            self.height - rect.y - rect.height
        } else {
            rect.y
        };
        let (x, y, width, height) = if turn.swapped {
            (y, x, rect.height, rect.width)
        } else {
            (x, y, rect.width, rect.height)
        };
        let part = part.clamped_to(width, height);
        let area = PhysicalRect::new(x + part.x, y + part.y, part.width, part.height);
        (!part.is_empty()).then(|| self.turned(turn, area))
    }

    /// A smaller copy, each of its pixels the mean of those it stands for. No side comes out
    /// longer than it was.
    pub fn shrunk(&self, width: u32, height: u32) -> Self {
        let (width, height) = (
            width.clamp(1, self.width.max(1)),
            height.clamp(1, self.height.max(1)),
        );
        if self.rgba.is_empty() || (width, height) == (self.width, self.height) {
            return self.clone();
        }
        let part = |at: usize, of: u32, whole: u32| at * whole as usize / of as usize;
        let columns: Vec<_> = (0..width as usize)
            .map(|x| part(x, width, self.width) * 4..part(x + 1, width, self.width) * 4)
            .collect();
        let work = self.rgba.len();
        let rgba = in_bands(
            width as usize * 4,
            height as usize,
            work,
            |first_row, out| {
                for (row, out) in out.chunks_exact_mut(width as usize * 4).enumerate() {
                    let y = first_row + row;
                    let rows = part(y, height, self.height)..part(y + 1, height, self.height);
                    for (columns, out) in columns.iter().zip(out.as_chunks_mut::<4>().0) {
                        let lines = rows.clone().map(|row| {
                            let line = row * self.width as usize * 4;
                            &self.rgba[line + columns.start..line + columns.end]
                        });
                        *out = mean(lines.flat_map(|line| line.as_chunks::<4>().0));
                    }
                }
            },
        );
        Self {
            width,
            height,
            rgba,
        }
    }

    fn turned(&self, turn: Turn, area: PhysicalRect) -> Self {
        let rgba = turned(self.source(), turn, area, |pixel: [u8; 4]| pixel);
        Self {
            width: area.width,
            height: area.height,
            rgba,
        }
    }

    fn source(&self) -> Source<'_> {
        Source {
            bytes: &self.rgba,
            width: self.width as usize,
            height: self.height as usize,
            stride: self.width as usize * 4,
        }
    }

    fn whole_turned(&self, turn: Turn) -> Self {
        let (width, height) = if turn.swapped {
            (self.height, self.width)
        } else {
            (self.width, self.height)
        };
        self.turned(turn, PhysicalRect::new(0, 0, width, height))
    }
}

fn byte_len(width: u32, height: u32) -> Option<usize> {
    (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(4)
}

/// Mirror a picture left to right if `transform` says so, and then turn it clockwise.
pub fn apply_image_transform(frame: &CaptureFrame, transform: ImageTransform) -> CaptureFrame {
    if transform.is_identity() {
        return frame.clone();
    }
    frame.whole_turned(Turn::of(transform))
}

/// Rotate a picture 90 degrees clockwise.
pub fn rotate_90_cw(frame: &CaptureFrame) -> CaptureFrame {
    frame.whole_turned(Turn {
        swapped: true,
        from_right: false,
        from_bottom: true,
    })
}

/// Rotate a picture 90 degrees counter-clockwise.
pub fn rotate_90_ccw(frame: &CaptureFrame) -> CaptureFrame {
    frame.whole_turned(Turn {
        swapped: true,
        from_right: true,
        from_bottom: false,
    })
}

pub fn rotate_180(frame: &CaptureFrame) -> CaptureFrame {
    frame.whole_turned(Turn {
        swapped: false,
        from_right: true,
        from_bottom: true,
    })
}

/// Mirror a picture, left to right.
pub fn flip_horizontal(frame: &CaptureFrame) -> CaptureFrame {
    frame.whole_turned(Turn {
        from_right: true,
        ..Turn::NONE
    })
}

/// Mirror a picture, top to bottom.
pub fn flip_vertical(frame: &CaptureFrame) -> CaptureFrame {
    frame.whole_turned(Turn {
        from_bottom: true,
        ..Turn::NONE
    })
}

/// The order in which the pixels of a picture are read.
#[derive(Clone, Copy)]
struct Turn {
    /// A row of the result is a column of the source.
    swapped: bool,
    /// The columns of the source are read from the last to the first.
    from_right: bool,
    /// The rows of the source are read from the last to the first.
    from_bottom: bool,
}

impl Turn {
    const NONE: Self = Self {
        swapped: false,
        from_right: false,
        from_bottom: false,
    };

    const fn of(transform: ImageTransform) -> Self {
        let quarters = transform.quarter_turns % 4;
        Self {
            swapped: quarters % 2 == 1,
            from_right: (quarters >= 2) != transform.flip_h,
            from_bottom: matches!(quarters, 1 | 2),
        }
    }

    /// What makes a picture taken from a screen with `transform` upright.
    fn upright(transform: MonitorTransform, y_invert: bool) -> Self {
        use MonitorTransform as T;
        Self {
            swapped: transform.swaps_axes(),
            from_right: matches!(
                transform,
                T::Rotate180 | T::Rotate270 | T::Flipped | T::Flipped270
            ),
            from_bottom: matches!(
                transform,
                T::Rotate90 | T::Rotate180 | T::Flipped180 | T::Flipped270
            ) != y_invert,
        }
    }
}

#[derive(Clone, Copy)]
struct Source<'a> {
    bytes: &'a [u8],
    width: usize,
    height: usize,
    stride: usize,
}

/// `area` of the turned `source`, with every pixel of `B` bytes gone through `convert`.
fn turned<const B: usize>(
    source: Source<'_>,
    turn: Turn,
    area: PhysicalRect,
    convert: impl Fn([u8; B]) -> [u8; 4] + Copy + Send + Sync,
) -> RgbaBuf {
    let (row, rows) = (area.width as usize * 4, area.height as usize);
    in_bands(row, rows, row * rows, |first_row, out| {
        fill(source, turn, area, first_row, out, convert);
    })
}

/// Build `rows` rows of `row` bytes with a few threads, each of which is told the first of its rows
/// and given a place for them. `work` is how many bytes there are to go through.
fn in_bands(
    row: usize,
    rows: usize,
    work: usize,
    fill: impl Fn(usize, &mut [u8]) + Sync,
) -> RgbaBuf {
    if row == 0 || rows == 0 {
        return RgbaBuf::zeroed(0);
    }
    RgbaBuf::build(row * rows, |out| {
        let each = rows.div_ceil(workers(work)).max(1);
        let mut bands = out.chunks_mut(each * row).enumerate();
        let first = bands.next();
        let fill = &fill;
        thread::scope(|scope| {
            for (band, out) in bands {
                scope.spawn(move || fill(band * each, out));
            }
            if let Some((_, out)) = first {
                fill(0, out);
            }
        });
    })
}

/// The colour that `pixels` make together. Those that can be seen through count for less.
fn mean<'a>(pixels: impl Iterator<Item = &'a [u8; 4]>) -> [u8; 4] {
    let (mut sum, mut opacity, mut count) = ([0u64; 3], 0u64, 0u64);
    for [r, g, b, a] in pixels {
        let a = u64::from(*a);
        for (sum, channel) in sum.iter_mut().zip([r, g, b]) {
            *sum += u64::from(*channel) * a;
        }
        opacity += a;
        count += 1;
    }
    let [r, g, b] = sum.map(|sum| ((sum + opacity / 2) / opacity.max(1)) as u8);
    [r, g, b, ((opacity + count / 2) / count.max(1)) as u8]
}

/// How many threads to share out `bytes` of work between.
fn workers(bytes: usize) -> usize {
    const WORTH_A_THREAD: usize = 1024 * 1024;
    static MOST: OnceLock<usize> = OnceLock::new();
    let most =
        *MOST.get_or_init(|| thread::available_parallelism().map_or(1, |cores| cores.get().min(4)));
    (bytes / WORTH_A_THREAD).clamp(1, most)
}

/// Write the rows of `area` from `first_row` on into `out`, as many as fit.
fn fill<const B: usize>(
    source: Source<'_>,
    turn: Turn,
    area: PhysicalRect,
    first_row: usize,
    out: &mut [u8],
    convert: impl Fn([u8; B]) -> [u8; 4],
) {
    const TILE: usize = 32;
    let width = area.width as usize;
    // Where the pixel for that column and row of the result starts in the source.
    let place = |column: usize, row: usize| {
        let (column, row) = (area.x as usize + column, area.y as usize + first_row + row);
        let (x, y) = if turn.swapped {
            (row, column)
        } else {
            (column, row)
        };
        let x = if turn.from_right {
            source.width - 1 - x
        } else {
            x
        };
        let y = if turn.from_bottom {
            source.height - 1 - y
        } else {
            y
        };
        y * source.stride + x * B
    };

    if !turn.swapped {
        for (row, out) in out.chunks_exact_mut(width * 4).enumerate() {
            let (first, last) = (place(0, row), place(width - 1, row));
            let pixels = &source.bytes[first.min(last)..first.max(last) + B];
            let (pixels, out) = (pixels.as_chunks::<B>().0, out.as_chunks_mut::<4>().0);
            if turn.from_right {
                for (to, from) in out.iter_mut().zip(pixels.iter().rev()) {
                    *to = convert(*from);
                }
            } else {
                for (to, from) in out.iter_mut().zip(pixels) {
                    *to = convert(*from);
                }
            }
        }
        return;
    }

    // A row of the result goes down the whole source. In small tiles, the few rows of it in use
    // stay in the cache.
    let rows = out.len() / (width * 4);
    for top in (0..rows).step_by(TILE) {
        for left in (0..width).step_by(TILE) {
            let right = (left + TILE).min(width);
            for row in top..(top + TILE).min(rows) {
                let first = place(left, row);
                let out = &mut out[(row * width + left) * 4..(row * width + right) * 4];
                for (step, to) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    let step = step * source.stride;
                    let at = if turn.from_bottom {
                        first - step
                    } else {
                        first + step
                    };
                    let pixel = source.bytes[at..].first_chunk::<B>();
                    *to = convert(*pixel.expect("every pixel is inside the source"));
                }
            }
        }
    }
}

/// How a pixel is laid out in a `wl_shm` buffer, by the name `wl_shm` gives it: the channels of a
/// little-endian word from the highest bits to the lowest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelFormat {
    Argb8888,
    Xrgb8888,
    Abgr8888,
    Xbgr8888,
    Rgba8888,
    Rgbx8888,
    Bgra8888,
    Bgrx8888,
    Argb2101010,
    Xrgb2101010,
    Abgr2101010,
    Xbgr2101010,
    Rgb888,
    Bgr888,
    Rgb565,
    Bgr565,
}

impl PixelFormat {
    /// The format with that number in `wl_shm`: its DRM code, but for the first two.
    pub fn from_wl_shm(raw: u32) -> Option<Self> {
        match raw {
            0 => return Some(Self::Argb8888),
            1 => return Some(Self::Xrgb8888),
            _ => {}
        }
        Some(match &raw.to_le_bytes() {
            b"AB24" => Self::Abgr8888,
            b"XB24" => Self::Xbgr8888,
            b"RA24" => Self::Rgba8888,
            b"RX24" => Self::Rgbx8888,
            b"BA24" => Self::Bgra8888,
            b"BX24" => Self::Bgrx8888,
            b"AR30" => Self::Argb2101010,
            b"XR30" => Self::Xrgb2101010,
            b"AB30" => Self::Abgr2101010,
            b"XB30" => Self::Xbgr2101010,
            b"RG24" => Self::Rgb888,
            b"BG24" => Self::Bgr888,
            b"RG16" => Self::Rgb565,
            b"BG16" => Self::Bgr565,
            _ => return None,
        })
    }

    pub const fn bytes_per_pixel(self) -> usize {
        match self {
            Self::Rgb888 | Self::Bgr888 => 3,
            Self::Rgb565 | Self::Bgr565 => 2,
            _ => 4,
        }
    }

    /// Which one to ask for when there is a choice: the higher, the faster to read and the closer
    /// to what is on screen.
    pub const fn preference(self) -> u8 {
        match self {
            Self::Xbgr8888 | Self::Abgr8888 => 6,
            Self::Xrgb8888 | Self::Argb8888 => 5,
            Self::Rgbx8888 | Self::Rgba8888 | Self::Bgrx8888 | Self::Bgra8888 => 4,
            Self::Bgr888 | Self::Rgb888 => 3,
            Self::Xbgr2101010 | Self::Abgr2101010 | Self::Xrgb2101010 | Self::Argb2101010 => 2,
            Self::Rgb565 | Self::Bgr565 => 1,
        }
    }
}

/// A picture the way a compositor or a driver hands it over: whatever the pixel layout, with
/// padding after each row, and turned like the screen it comes from.
#[derive(Clone, Copy)]
pub struct RawImage<'a> {
    pub bytes: &'a [u8],
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub format: PixelFormat,
    /// Whether the bottom row comes first.
    pub y_invert: bool,
    pub transform: MonitorTransform,
    /// Whether what can be seen through stays that way. Screens cannot, and say so with any alpha.
    pub translucent: bool,
}

impl RawImage<'_> {
    /// The whole picture, upright.
    pub fn unpack(&self) -> Result<CaptureFrame, PixelError> {
        self.unpack_rect(PhysicalRect::new(0, 0, u32::MAX, u32::MAX))
    }

    /// Only what is inside `rect` once upright. Nothing else is read.
    pub fn unpack_rect(&self, rect: PhysicalRect) -> Result<CaptureFrame, PixelError> {
        use PixelFormat as F;

        let (width, height) = if self.transform.swaps_axes() {
            (self.height, self.width)
        } else {
            (self.width, self.height)
        };
        let area = rect.clamped_to(width, height);
        let invalid = PixelError::InvalidGeometry {
            width: self.width,
            height: self.height,
            stride: self.stride,
        };
        let row = self.width as usize * self.format.bytes_per_pixel();
        if area.is_empty() || (self.stride as usize) < row {
            return Err(invalid);
        }
        let Some(needed) = (self.stride as usize).checked_mul(self.height as usize) else {
            return Err(invalid);
        };
        if self.bytes.len() < needed {
            return Err(PixelError::WrongLength {
                needed,
                actual: self.bytes.len(),
            });
        }

        let source = Source {
            bytes: self.bytes,
            width: self.width as usize,
            height: self.height as usize,
            stride: self.stride as usize,
        };
        let turn = Turn::upright(self.transform, self.y_invert);
        let rgba = match self.format {
            F::Argb8888 if self.translucent => {
                turned(source, turn, area, |[b, g, r, a]| straight([r, g, b, a]))
            }
            F::Abgr8888 if self.translucent => turned(source, turn, area, straight),
            F::Argb8888 | F::Xrgb8888 => turned(source, turn, area, |[b, g, r, _]| [r, g, b, 255]),
            F::Abgr8888 | F::Xbgr8888 => turned(source, turn, area, |[r, g, b, _]| [r, g, b, 255]),
            F::Rgba8888 | F::Rgbx8888 => turned(source, turn, area, |[_, b, g, r]| [r, g, b, 255]),
            F::Bgra8888 | F::Bgrx8888 => turned(source, turn, area, |[_, r, g, b]| [r, g, b, 255]),
            F::Argb2101010 | F::Xrgb2101010 => turned(source, turn, area, |pixel| {
                let [low, mid, high] = tens(pixel);
                [high, mid, low, 255]
            }),
            F::Abgr2101010 | F::Xbgr2101010 => turned(source, turn, area, |pixel| {
                let [low, mid, high] = tens(pixel);
                [low, mid, high, 255]
            }),
            F::Rgb888 => turned(source, turn, area, |[b, g, r]| [r, g, b, 255]),
            F::Bgr888 => turned(source, turn, area, |[r, g, b]| [r, g, b, 255]),
            F::Rgb565 => turned(source, turn, area, |pixel| {
                let [low, mid, high] = five_six_five(pixel);
                [high, mid, low, 255]
            }),
            F::Bgr565 => turned(source, turn, area, |pixel| {
                let [low, mid, high] = five_six_five(pixel);
                [low, mid, high, 255]
            }),
        };
        Ok(CaptureFrame {
            width: area.width,
            height: area.height,
            rgba,
        })
    }
}

/// The three ten-bit channels of a word, from the lowest bits up, rounded to eight.
#[inline]
fn tens(pixel: [u8; 4]) -> [u8; 3] {
    let word = u32::from_le_bytes(pixel);
    // The nearest to `channel * 255 / 1023`, for every channel there is.
    [0, 10, 20].map(|shift| ((((word >> shift) & 0x3ff) * 1021 + 2048) >> 12) as u8)
}

/// The channels of a 16-bit word, from the lowest bits up, stretched to eight.
#[inline]
fn five_six_five(pixel: [u8; 2]) -> [u8; 3] {
    let word = u16::from_le_bytes(pixel);
    let five = |bits: u16| ((bits << 3) | (bits >> 2)) as u8;
    let six = |bits: u16| ((bits << 2) | (bits >> 4)) as u8;
    [five(word & 31), six((word >> 5) & 63), five(word >> 11)]
}

/// A colour that is not multiplied by its alpha, from one that is.
#[inline]
fn straight([r, g, b, a]: [u8; 4]) -> [u8; 4] {
    if a == 0 {
        return [0; 4];
    }
    let undo = |channel: u8| {
        let channel = (u32::from(channel) * 255 + u32::from(a) / 2) / u32::from(a);
        channel.min(255) as u8
    };
    [undo(r), undo(g), undo(b), a]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_smaller_copy_has_the_colours_of_the_whole() {
        let squares = |width: u32, height: u32| {
            let rgba = (0..height).flat_map(|y| {
                (0..width).flat_map(move |x| {
                    if (x + y) % 2 == 0 {
                        [200, 100, 0, 255]
                    } else {
                        [0, 100, 50, 255]
                    }
                })
            });
            CaptureFrame::new(width, height, rgba.collect::<Vec<u8>>()).unwrap()
        };
        let small = squares(1200, 900).shrunk(300, 90);
        assert_eq!(
            (small.width, small.height, small.rgba.len()),
            (300, 90, 300 * 90 * 4)
        );
        assert!(
            small
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| *pixel == [100, 100, 25, 255])
        );

        let uneven = squares(7, 5).shrunk(3, 2);
        assert_eq!((uneven.width, uneven.height), (3, 2));
        assert_eq!(squares(7, 5).shrunk(90, 5), squares(7, 5));
        assert_eq!(squares(7, 5).shrunk(0, 0).rgba.len(), 4);
        assert_eq!(
            CaptureFrame::blank(0, 0).shrunk(3, 3),
            CaptureFrame::blank(0, 0)
        );

        // What cannot be seen lends no colour.
        let faint = CaptureFrame::new(2, 1, vec![255, 0, 0, 0, 0, 0, 80, 200]).unwrap();
        assert_eq!(faint.shrunk(1, 1).rgba[..], [0, 0, 80, 100]);
    }

    #[test]
    fn a_picture_without_pixels_can_be_turned() {
        assert_eq!(
            rotate_90_cw(&CaptureFrame::blank(0, 0)),
            CaptureFrame::blank(0, 0)
        );
        assert_eq!(
            flip_vertical(&CaptureFrame::blank(3, 0)),
            CaptureFrame::blank(3, 0)
        );
    }

    type Picture = Vec<Vec<[u8; 3]>>;

    fn picture(width: usize, height: usize) -> Picture {
        let pixel = |x: usize, y: usize| [(x * 7 + y) as u8, (x + y * 13) as u8, (x ^ y) as u8];
        (0..height)
            .map(|y| (0..width).map(|x| pixel(x, y)).collect())
            .collect()
    }

    fn mirrored(picture: &Picture) -> Picture {
        picture
            .iter()
            .map(|row| row.iter().rev().copied().collect())
            .collect()
    }

    /// Turned a quarter clockwise.
    fn quarter(picture: &Picture) -> Picture {
        let (width, height) = (picture[0].len(), picture.len());
        (0..width)
            .map(|x| (0..height).rev().map(|y| picture[y][x]).collect())
            .collect()
    }

    /// What a screen turned like that is sent for `picture` to be seen upright. `wl_output` turns
    /// count counter-clockwise, and mirroring comes first.
    fn as_sent(picture: &Picture, transform: u32) -> Picture {
        let mut sent = if transform >= 4 {
            mirrored(picture)
        } else {
            picture.clone()
        };
        for _ in 0..(4 - transform % 4) % 4 {
            sent = quarter(&sent);
        }
        sent
    }

    fn encoded([r, g, b]: [u8; 3], format: PixelFormat) -> Vec<u8> {
        use PixelFormat as F;
        let ten = |high: u8, mid: u8, low: u8| {
            let ten = |channel: u8| (u32::from(channel) * 1023 + 127) / 255;
            (ten(high) << 20 | ten(mid) << 10 | ten(low))
                .to_le_bytes()
                .to_vec()
        };
        let short = |high: u8, mid: u8, low: u8| {
            let word = u16::from(high >> 3) << 11 | u16::from(mid >> 2) << 5 | u16::from(low >> 3);
            word.to_le_bytes().to_vec()
        };
        match format {
            F::Argb8888 | F::Xrgb8888 => vec![b, g, r, 17],
            F::Abgr8888 | F::Xbgr8888 => vec![r, g, b, 17],
            F::Rgba8888 | F::Rgbx8888 => vec![17, b, g, r],
            F::Bgra8888 | F::Bgrx8888 => vec![17, r, g, b],
            F::Argb2101010 | F::Xrgb2101010 => ten(r, g, b),
            F::Abgr2101010 | F::Xbgr2101010 => ten(b, g, r),
            F::Rgb888 => vec![b, g, r],
            F::Bgr888 => vec![r, g, b],
            F::Rgb565 => short(r, g, b),
            F::Bgr565 => short(b, g, r),
        }
    }

    const FORMATS: [PixelFormat; 16] = [
        PixelFormat::Argb8888,
        PixelFormat::Xrgb8888,
        PixelFormat::Abgr8888,
        PixelFormat::Xbgr8888,
        PixelFormat::Rgba8888,
        PixelFormat::Rgbx8888,
        PixelFormat::Bgra8888,
        PixelFormat::Bgrx8888,
        PixelFormat::Argb2101010,
        PixelFormat::Xrgb2101010,
        PixelFormat::Abgr2101010,
        PixelFormat::Xbgr2101010,
        PixelFormat::Rgb888,
        PixelFormat::Bgr888,
        PixelFormat::Rgb565,
        PixelFormat::Bgr565,
    ];

    fn raw(bytes: &[u8], size: (u32, u32), stride: u32) -> RawImage<'_> {
        RawImage {
            bytes,
            width: size.0,
            height: size.1,
            stride,
            format: PixelFormat::Xrgb8888,
            y_invert: false,
            transform: MonitorTransform::Normal,
            translucent: false,
        }
    }

    #[test]
    fn every_layout_and_turn_comes_out_upright() {
        // The last one is large enough to be shared out between threads.
        for (width, height) in [(7, 5), (1, 9), (67, 40), (700, 800)] {
            let upright = picture(width, height);
            let want: Vec<u8> = upright
                .iter()
                .flatten()
                .flat_map(|[r, g, b]| [*r, *g, *b, 255])
                .collect();
            let formats = if width < 100 {
                &FORMATS[..]
            } else {
                &[PixelFormat::Xrgb8888, PixelFormat::Rgb888]
            };
            for transform in 0..8 {
                let sent = as_sent(&upright, transform);
                for (format, padding, y_invert) in formats
                    .iter()
                    .flat_map(|format| [(*format, 0, false), (*format, 12, true)])
                {
                    let mut rows: Vec<Vec<u8>> = sent
                        .iter()
                        .map(|row| {
                            let mut bytes: Vec<u8> = row
                                .iter()
                                .flat_map(|pixel| encoded(*pixel, format))
                                .collect();
                            bytes.extend(std::iter::repeat_n(0xEE, padding));
                            bytes
                        })
                        .collect();
                    if y_invert {
                        rows.reverse();
                    }
                    let bytes = rows.concat();
                    let raw = RawImage {
                        format,
                        y_invert,
                        transform: MonitorTransform::from_wl_value(transform),
                        ..raw(
                            &bytes,
                            (sent[0].len() as u32, sent.len() as u32),
                            rows[0].len() as u32,
                        )
                    };
                    let what = format!(
                        "{width}x{height} {format:?} transform {transform} inverted {y_invert}"
                    );
                    let frame = raw.unpack().unwrap();
                    assert_eq!(
                        (frame.width as usize, frame.height as usize),
                        (width, height),
                        "{what}"
                    );
                    if format.bytes_per_pixel() == 2 {
                        let off = frame
                            .rgba
                            .iter()
                            .zip(&want)
                            .map(|(seen, want)| seen.abs_diff(*want))
                            .max();
                        assert!(off <= Some(7), "{what}: off by {off:?}");
                    } else {
                        assert!(frame.rgba[..] == want[..], "{what}");
                    }

                    let part = PhysicalRect::new(
                        width as u32 / 3,
                        height as u32 / 4,
                        width as u32,
                        height as u32 / 2 + 1,
                    );
                    let part = raw.unpack_rect(part).unwrap();
                    let same = frame.crop(PhysicalRect::new(
                        width as u32 / 3,
                        height as u32 / 4,
                        part.width,
                        part.height,
                    ));
                    assert!(same.as_ref() == Some(&part), "part of {what}");
                }
            }
        }
    }

    #[test]
    fn ten_bits_round_to_the_nearest_eight() {
        for value in 0..1024u32 {
            let nearest = ((value * 255 + 511) / 1023) as u8;
            assert_eq!(
                tens((value << 20 | value << 10 | value).to_le_bytes()),
                [nearest; 3],
                "{value}"
            );
        }
    }

    #[test]
    fn a_window_keeps_what_can_be_seen_through_it() {
        // Half transparent red, premultiplied; fully transparent; opaque.
        let bytes = [0, 0, 128, 128, 0, 0, 0, 0, 10, 20, 30, 255];
        let window = RawImage {
            format: PixelFormat::Argb8888,
            translucent: true,
            ..raw(&bytes, (3, 1), 12)
        };
        assert_eq!(
            window.unpack().unwrap().rgba[..],
            [255, 0, 0, 128, 0, 0, 0, 0, 30, 20, 10, 255]
        );
        let screen = RawImage {
            translucent: false,
            ..window
        };
        assert_eq!(screen.unpack().unwrap().sample(0, 0), Rgba8::rgb(128, 0, 0));
    }

    #[test]
    fn nonsense_is_an_error_and_not_a_panic() {
        for transform in 0..8 {
            let transform = MonitorTransform::from_wl_value(transform);
            for (width, height, stride, len) in [
                (0, 0, 0, 0),
                (10, 10, 39, 400),
                (10, 10, 40, 399),
                (u32::MAX, 2, u32::MAX, 16),
                (2, u32::MAX, 8, 16),
                (10, 0, 40, 400),
            ] {
                let bytes = vec![0; len];
                let raw = RawImage {
                    transform,
                    y_invert: true,
                    ..raw(&bytes, (width, height), stride)
                };
                assert!(raw.unpack().is_err());
                assert!(raw.unpack_rect(PhysicalRect::new(0, 0, 5, 5)).is_err());
            }
            let bytes = [0; 400];
            let raw = RawImage {
                transform,
                ..raw(&bytes, (10, 10), 40)
            };
            for rect in [
                PhysicalRect::new(10, 0, 5, 5),
                PhysicalRect::new(0, 0, 0, 0),
                PhysicalRect::new(u32::MAX, u32::MAX, u32::MAX, u32::MAX),
            ] {
                assert!(raw.unpack_rect(rect).is_err());
            }
        }
    }

    #[test]
    fn writing_to_a_shared_picture_leaves_the_other_alone() {
        for start in [RgbaBuf::zeroed(8), RgbaBuf::from(vec![0; 8])] {
            let mut mine = start.clone();
            mine[3] = 9;
            assert_eq!(start[..], [0; 8]);
            assert_eq!(mine[..], [0, 0, 0, 9, 0, 0, 0, 0]);
            assert_eq!(mine.share()[..], mine[..]);
        }
        let frame = CaptureFrame::new(1, 2, RgbaBuf::zeroed(8)).unwrap();
        assert!(
            Arc::ptr_eq(&frame.rgba.share(), &frame.clone().rgba.share()),
            "a clone copies nothing"
        );
    }

    #[test]
    fn turns_and_mirrors_undo_each_other() {
        let bytes: Vec<u8> = picture(45, 33)
            .concat()
            .iter()
            .flat_map(|[r, g, b]| [*r, *g, *b, r ^ b])
            .collect();
        let frame = CaptureFrame::new(45, 33, bytes).unwrap();
        let turned = rotate_90_cw(&frame);
        assert_eq!((turned.width, turned.height), (33, 45));
        assert_eq!(turned.sample(32, 0), frame.sample(0, 0));
        assert_eq!(turned.sample(0, 0), frame.sample(0, 32));
        assert_eq!(rotate_90_ccw(&turned), frame);
        assert_eq!(rotate_90_cw(&turned), rotate_180(&frame));
        assert_eq!(flip_vertical(&flip_horizontal(&frame)), rotate_180(&frame));
        assert_eq!(flip_horizontal(&frame).sample(44, 5), frame.sample(0, 5));
    }
}
