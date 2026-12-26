//! Pictures of the screens, copied with GDI.

use std::ptr::{null, null_mut};
use std::sync::Arc;

use veil_core::{CaptureFrame, MonitorTransform, PhysicalRect, PixelFormat, RawImage};
use windows_sys::Win32::Foundation::POINT;
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush, GetDC, HBITMAP, HDC, HGDIOBJ, ReleaseDC,
    SRCCOPY, SelectObject,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CURSOR_SHOWING, CURSORINFO, DI_NORMAL, DrawIconEx, GetCursorInfo, GetIconInfo, ICONINFO,
};

use super::WinMonitor;
use crate::{MonitorCapture, PlatformError, Which};

/// Capture the ones of `all` that `which` asks for, at the same time. One that fails is left out
/// unless there is no other.
pub(crate) fn capture_outputs(
    all: &[WinMonitor],
    with_pointer: bool,
    which: Which<'_>,
) -> Result<Vec<MonitorCapture>, PlatformError> {
    let wanted: Vec<&WinMonitor> = match which {
        Which::All => all.iter().collect(),
        Which::Named(name) => vec![named(all, name)?],
        Which::InUse => all
            .iter()
            .find(|mon| mon.focused)
            .or(all.first())
            .into_iter()
            .collect(),
    };
    let take = |mon: &WinMonitor| {
        let whole = PhysicalRect::new(0, 0, mon.phys_w, mon.phys_h);
        let canvas = Canvas::new(whole.width, whole.height).map_err(|err| not_taken(mon, err))?;
        let bytes = canvas.copy(mon, whole, with_pointer);
        let frame = upright(bytes.map_err(|err| not_taken(mon, err))?, whole)?;
        Ok(MonitorCapture {
            monitor: mon.to_geometry(),
            frame: Arc::new(frame),
        })
    };
    let taken: Vec<Result<MonitorCapture, PlatformError>> = std::thread::scope(|scope| {
        let (first, others) = wanted.split_first().ok_or(PlatformError::NoOutputs)?;
        let others: Vec<_> = others.iter().map(|mon| scope.spawn(|| take(mon))).collect();
        let first = take(first);
        let others = others.into_iter().filter_map(|other| other.join().ok());
        Ok::<_, PlatformError>(std::iter::once(first).chain(others).collect())
    })?;
    let mut captured = Vec::new();
    let mut failed = None;
    for taken in taken {
        match taken {
            Ok(screen) => captured.push(screen),
            Err(err) => {
                crate::complain!("{err}");
                failed.get_or_insert(err);
            }
        }
    }
    match failed {
        Some(err) if captured.is_empty() => Err(err),
        _ => Ok(captured),
    }
}

fn named<'a>(all: &'a [WinMonitor], name: &str) -> Result<&'a WinMonitor, PlatformError> {
    all.iter()
        .find(|mon| mon.name == name)
        .ok_or_else(|| PlatformError::CaptureFailed {
            output: name.into(),
            reason: "it is not connected".into(),
        })
}

fn not_taken(mon: &WinMonitor, refused: Refused) -> PlatformError {
    PlatformError::CaptureFailed {
        output: mon.name.clone(),
        reason: format!("Windows refused it ({})", refused.0),
    }
}

/// The call that Windows refused.
#[derive(Debug)]
struct Refused(&'static str);

/// Something in memory for GDI to draw on, and the screen to copy from.
///
/// Device contexts belong to the thread that asked for them, and the raw handles keep this there.
struct Canvas {
    screen: HDC,
    memory: HDC,
    bitmap: HBITMAP,
    /// What `memory` came with, which it has to have again before it goes.
    before: HGDIOBJ,
    pixels: *const u8,
    width: u32,
    height: u32,
}

impl Canvas {
    fn new(width: u32, height: u32) -> Result<Self, Refused> {
        let layout = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                // From the top down.
                biHeight: -(height as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut canvas = Self {
            screen: null_mut(),
            memory: null_mut(),
            bitmap: null_mut(),
            before: null_mut(),
            pixels: null(),
            width,
            height,
        };
        // SAFETY: every handle is checked before the next call needs it, and `drop` gives back
        // those there are.
        unsafe {
            canvas.screen = GetDC(null_mut());
            if canvas.screen.is_null() {
                return Err(Refused("GetDC"));
            }
            canvas.memory = CreateCompatibleDC(canvas.screen);
            if canvas.memory.is_null() {
                return Err(Refused("CreateCompatibleDC"));
            }
            let mut pixels = null_mut();
            canvas.bitmap = CreateDIBSection(
                canvas.screen,
                &layout,
                DIB_RGB_COLORS,
                &mut pixels,
                null_mut(),
                0,
            );
            if canvas.bitmap.is_null() || pixels.is_null() {
                return Err(Refused("CreateDIBSection"));
            }
            canvas.pixels = pixels.cast();
            canvas.before = SelectObject(canvas.memory, canvas.bitmap);
        }
        Ok(canvas)
    }

    /// What is on `mon` now, inside `area` of the size of the canvas: blue, green, red and a byte
    /// that means nothing for every pixel, from the top down.
    fn copy(
        &self,
        mon: &WinMonitor,
        area: PhysicalRect,
        with_pointer: bool,
    ) -> Result<&[u8], Refused> {
        let (x, y) = (mon.phys_x + area.x as i32, mon.phys_y + area.y as i32);
        // SAFETY: the canvas has both contexts, and a bitmap of its size to read once GDI is done.
        unsafe {
            let copied = BitBlt(
                self.memory,
                0,
                0,
                self.width as i32,
                self.height as i32,
                self.screen,
                x,
                y,
                SRCCOPY | CAPTUREBLT,
            );
            if copied == 0 {
                return Err(Refused("BitBlt"));
            }
            if with_pointer {
                self.draw_pointer(x, y);
            }
            GdiFlush();
            let len = self.width as usize * self.height as usize * 4;
            Ok(std::slice::from_raw_parts(self.pixels, len))
        }
    }

    /// Draw the pointer where it is, on a picture whose corner is at `x`, `y` of the desktop.
    fn draw_pointer(&self, x: i32, y: i32) {
        // SAFETY: the structures are the ones the calls fill, and the two bitmaps `GetIconInfo`
        // makes are given back.
        unsafe {
            let mut pointer = CURSORINFO {
                cbSize: size_of::<CURSORINFO>() as u32,
                ..Default::default()
            };
            if GetCursorInfo(&mut pointer) == 0 || pointer.flags & CURSOR_SHOWING == 0 {
                return;
            }
            let mut shape = ICONINFO::default();
            if GetIconInfo(pointer.hCursor, &mut shape) == 0 {
                return;
            }
            DeleteObject(shape.hbmMask);
            DeleteObject(shape.hbmColor);
            let POINT { x: at_x, y: at_y } = pointer.ptScreenPos;
            DrawIconEx(
                self.memory,
                at_x - x - shape.xHotspot as i32,
                at_y - y - shape.yHotspot as i32,
                pointer.hCursor,
                0,
                0,
                0,
                null_mut(),
                DI_NORMAL,
            );
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: each handle is null or this canvas's own, and null ones are left alone.
        unsafe {
            if !self.before.is_null() {
                SelectObject(self.memory, self.before);
            }
            if !self.bitmap.is_null() {
                DeleteObject(self.bitmap);
            }
            if !self.memory.is_null() {
                DeleteDC(self.memory);
            }
            if !self.screen.is_null() {
                ReleaseDC(null_mut(), self.screen);
            }
        }
    }
}

/// The picture in the bytes of a canvas of the size of `area`.
fn upright(bytes: &[u8], area: PhysicalRect) -> Result<CaptureFrame, PlatformError> {
    let raw = RawImage {
        bytes,
        width: area.width,
        height: area.height,
        stride: area.width.saturating_mul(4),
        format: PixelFormat::Xrgb8888,
        y_invert: false,
        transform: MonitorTransform::Normal,
        translucent: false,
    };
    Ok(raw.unpack()?)
}

/// Follows one part of a screen from one picture to the next, with one canvas.
pub struct OutputCapturer {
    monitor: WinMonitor,
    with_pointer: bool,
    /// `None` after something went wrong. The next picture then starts over.
    canvas: Option<Canvas>,
    /// What the last picture was made from.
    last: Vec<u8>,
}

impl OutputCapturer {
    pub fn new(name: &str, with_pointer: bool) -> Result<Self, PlatformError> {
        Ok(Self {
            monitor: named(&super::enumerate_win_monitors(), name)?.clone(),
            with_pointer,
            canvas: None,
            last: Vec::new(),
        })
    }

    pub fn display_id(&self) -> i64 {
        self.monitor.hmon as i64
    }

    /// What is inside `rect` now, or `None` when it is the same as the last time.
    pub fn capture_rect(
        &mut self,
        rect: PhysicalRect,
    ) -> Result<Option<CaptureFrame>, PlatformError> {
        let area = rect.clamped_to(self.monitor.phys_w, self.monitor.phys_h);
        let not_taken = |refused| not_taken(&self.monitor, refused);
        let same_size =
            |canvas: &Canvas| (canvas.width, canvas.height) == (area.width, area.height);
        let canvas = match self.canvas.take().filter(same_size) {
            Some(canvas) => canvas,
            None => Canvas::new(area.width, area.height).map_err(not_taken)?,
        };
        let bytes = canvas
            .copy(&self.monitor, area, self.with_pointer)
            .map_err(not_taken)?;
        let frame = if bytes == self.last {
            None
        } else {
            self.last.clear();
            self.last.extend_from_slice(bytes);
            Some(upright(bytes, area)?)
        };
        self.canvas = Some(canvas);
        Ok(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fourth_byte_of_a_screen_means_nothing() {
        let bytes = [77, 72, 229, 0, 255, 196, 156, 42];
        let frame = upright(&bytes, PhysicalRect::new(0, 0, 2, 1)).unwrap();
        assert_eq!(frame.rgba[..], [229, 72, 77, 255, 156, 196, 255, 255]);
    }

    /// Whether there is a desktop to take pictures of. There is none in a service or in a Wine
    /// without a display.
    fn on_screen(mon: &WinMonitor) -> bool {
        Canvas::new(1, 1).is_ok_and(|canvas| {
            canvas
                .copy(mon, PhysicalRect::new(0, 0, 1, 1), false)
                .is_ok()
        })
    }

    #[test]
    fn a_part_of_a_screen_is_followed_with_one_canvas() {
        let monitors = super::super::enumerate_win_monitors();
        let Some(mon) = monitors.first().filter(|mon| on_screen(mon)) else {
            return;
        };
        let mut capturer = OutputCapturer::new(&mon.name, false).unwrap();
        let rect = PhysicalRect::new(1, 2, 60, 40);
        let first = capturer.capture_rect(rect).unwrap().unwrap();
        assert_eq!((first.width, first.height), (60, 40));
        let bitmap = capturer.canvas.as_ref().unwrap().bitmap;
        for _ in 0..10 {
            capturer.capture_rect(rect).unwrap();
        }
        assert_eq!(capturer.canvas.as_ref().unwrap().bitmap, bitmap);
        let other = PhysicalRect::new(1, 2, 30, 40);
        let smaller = capturer.capture_rect(other).unwrap().unwrap();
        assert_eq!((smaller.width, smaller.height), (30, 40));
    }

    #[test]
    fn a_screen_that_is_not_there_is_named() {
        let err = OutputCapturer::new("DISPLAY99", false).err().unwrap();
        assert_eq!(
            err.to_string(),
            "DISPLAY99 could not be captured: it is not connected"
        );
    }
}
