//! Pictures of a screen on their way: what the compositor wants to write them to, and starting
//! over when a screen changes in the middle of it.

use std::fmt::Write;
use std::io;
use std::os::fd::{AsFd, OwnedFd};
use std::sync::Arc;

use memmap2::Mmap;
use rustix::fs::{MemfdFlags, ftruncate, memfd_create};
use veil_core::{MonitorTransform, PixelFormat, RawImage};
use wayland_client::protocol::wl_buffer::WlBuffer;
use wayland_client::protocol::wl_shm::{Format, WlShm};
use wayland_client::protocol::wl_shm_pool::WlShmPool;
use wayland_client::{Connection, Dispatch, QueueHandle, WEnum, delegate_noop};
use wayland_protocols::ext::image_capture_source::v1::client::ext_image_capture_source_v1::ExtImageCaptureSourceV1;
use wayland_protocols::ext::image_copy_capture::v1::client::{
    ext_image_copy_capture_frame_v1::{self, ExtImageCopyCaptureFrameV1, FailureReason},
    ext_image_copy_capture_manager_v1::Options,
    ext_image_copy_capture_session_v1::{self, ExtImageCopyCaptureSessionV1},
};
use wayland_protocols_wlr::screencopy::v1::client::zwlr_screencopy_frame_v1::{
    self, Flags, ZwlrScreencopyFrameV1,
};

use super::state::State;

/// How many times a picture is started before giving up on it.
const MOST_TRIES: u32 = 5;

/// A picture of one output.
pub struct Shot {
    /// Which one of `State::outputs` it is of.
    pub output: usize,
    pub stage: Stage,
    with_pointer: bool,
    /// Which object the events have to be about. One given up on may still say something.
    turn: u32,
    tries: u32,
    offer: Offer,
    buffer: Option<Arc<Buffer>>,
    transform: MonitorTransform,
    y_invert: bool,
    asked: Asked,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stage {
    /// The compositor has to say what it can write to.
    Offered,
    /// It is being written.
    Written,
    Ready,
    Failed(String),
}

/// The objects one is asked with.
#[derive(Default)]
struct Asked {
    source: Option<ExtImageCaptureSourceV1>,
    session: Option<ExtImageCopyCaptureSessionV1>,
    frame: Option<ExtImageCopyCaptureFrameV1>,
    screencopy: Option<ZwlrScreencopyFrameV1>,
}

impl Drop for Asked {
    fn drop(&mut self) {
        self.frame
            .take()
            .inspect(ExtImageCopyCaptureFrameV1::destroy);
        self.session
            .take()
            .inspect(ExtImageCopyCaptureSessionV1::destroy);
        self.source.take().inspect(ExtImageCaptureSourceV1::destroy);
        self.screencopy
            .take()
            .inspect(ZwlrScreencopyFrameV1::destroy);
    }
}

/// What the compositor can write to.
#[derive(Clone, Debug, Default)]
struct Offer {
    size: (u32, u32),
    layouts: Vec<Layout>,
    /// The formats that cannot be read here.
    unknown: Vec<u32>,
    /// It was said in full. What comes next is another offer.
    complete: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Layout {
    size: (u32, u32),
    stride: u32,
    raw: Format,
    format: PixelFormat,
}

impl Offer {
    /// The offer that `self` goes on being, or a new one.
    fn open(&mut self) -> &mut Self {
        if self.complete {
            *self = Self::default();
        }
        self
    }

    /// The newer protocol gives the size apart, and leaves the stride to whoever asks: then both
    /// are 0 here.
    fn add(&mut self, format: WEnum<Format>, size: (u32, u32), stride: u32) {
        let known = PixelFormat::from_wl_shm(u32::from(format));
        let (WEnum::Value(raw), Some(format)) = (format, known) else {
            return self.unknown.push(u32::from(format));
        };
        self.layouts.push(Layout {
            size,
            stride,
            raw,
            format,
        });
    }

    /// The layout that takes the least work.
    fn best(&self) -> Result<Layout, String> {
        let layout = self
            .layouts
            .iter()
            .max_by_key(|layout| layout.format.preference())
            .copied();
        let mut layout = layout.ok_or_else(|| {
            let mut formats = String::new();
            for raw in &self.unknown {
                let code = raw.to_le_bytes();
                let _ = match std::str::from_utf8(&code) {
                    Ok(code) if code.bytes().all(|letter| letter.is_ascii_graphic()) => {
                        write!(formats, " {code}")
                    }
                    _ => write!(formats, " {raw:#x}"),
                };
            }
            format!("it is sent in a pixel format that Veil cannot read (offered:{formats})")
        })?;
        if layout.stride == 0 {
            layout.size = self.size;
            // A row ends on a whole word of memory, and wlroots wants it to end on a whole pixel.
            let pixel = layout.format.bytes_per_pixel();
            let step = if pixel == 3 { 12 } else { 4 };
            let row = (self.size.0 as usize * pixel).next_multiple_of(step);
            layout.stride = u32::try_from(row).unwrap_or(u32::MAX);
        }
        if layout.size.0 == 0 || layout.size.1 == 0 {
            return Err("it has no size".into());
        }
        Ok(layout)
    }
}

/// Memory shared with the compositor for it to write a picture to.
pub struct Buffer {
    layout: Layout,
    bytes: Mmap,
    proxy: WlBuffer,
    pool: WlShmPool,
    file: OwnedFd,
}

impl Buffer {
    fn new(shm: &WlShm, layout: Layout, handle: &QueueHandle<State>) -> io::Result<Self> {
        let too_large = || io::Error::new(io::ErrorKind::InvalidInput, "the picture is too large");
        let [width, height, stride] = [layout.size.0, layout.size.1, layout.stride]
            .map(|side| i32::try_from(side).map_err(|_| too_large()));
        let (width, height, stride) = (width?, height?, stride?);
        let length = stride.checked_mul(height).ok_or_else(too_large)?;
        let file = memfd_create("veil-capture", MemfdFlags::CLOEXEC)?;
        ftruncate(&file, length as u64)?;
        // SAFETY: nobody else has the file but the compositor, which writes to it only between the
        // request for a picture and its answer.
        #[allow(unsafe_code)]
        let bytes = unsafe { Mmap::map(&file)? };
        let pool = shm.create_pool(file.as_fd(), length, handle, ());
        let proxy = pool.create_buffer(0, width, height, stride, layout.raw, handle, ());
        Ok(Self {
            layout,
            bytes,
            proxy,
            pool,
            file,
        })
    }

    /// Something to show that cannot be seen.
    pub fn clear_pixel(shm: &WlShm, handle: &QueueHandle<State>) -> io::Result<Self> {
        let layout = Layout {
            size: (1, 1),
            stride: 4,
            raw: Format::Argb8888,
            format: PixelFormat::Argb8888,
        };
        Self::new(shm, layout, handle)
    }

    /// Black, and `opacity` of it from 0 to 1.
    pub fn dark_pixel(shm: &WlShm, opacity: f32, handle: &QueueHandle<State>) -> io::Result<Self> {
        let buffer = Self::clear_pixel(shm, handle)?;
        let alpha = (opacity.clamp(0.0, 1.0) * 255.0).round() as u32;
        rustix::io::pwrite(&buffer.file, &(alpha << 24).to_ne_bytes(), 0)?;
        Ok(buffer)
    }

    pub fn proxy(&self) -> &WlBuffer {
        &self.proxy
    }

    pub fn format(&self) -> Format {
        self.layout.raw
    }

    /// In pixels, as they were written.
    pub fn size(&self) -> (u32, u32) {
        self.layout.size
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        self.proxy.destroy();
        self.pool.destroy();
    }
}

impl Shot {
    pub fn is_over(&self) -> bool {
        matches!(self.stage, Stage::Ready | Stage::Failed(_))
    }

    /// The pixels once it is ready, as the compositor left them.
    pub fn raw(&self) -> Option<RawImage<'_>> {
        let buffer = self
            .buffer
            .as_ref()
            .filter(|_| self.stage == Stage::Ready)?;
        let Layout {
            size,
            stride,
            format,
            ..
        } = buffer.layout;
        Some(RawImage {
            bytes: &buffer.bytes,
            width: size.0,
            height: size.1,
            stride,
            format,
            y_invert: self.y_invert,
            transform: self.transform,
            translucent: false,
        })
    }

    /// The very memory the compositor wrote once it is ready, and how it turned what is there.
    /// `None` when it is also upside down.
    pub fn as_written(&self) -> Option<(&Arc<Buffer>, MonitorTransform)> {
        let buffer = self.buffer.as_ref()?;
        (self.stage == Stage::Ready && !self.y_invert).then_some((buffer, self.transform))
    }

    fn fail(&mut self, reason: impl Into<String>) {
        self.stage = Stage::Failed(reason.into());
        self.asked = Asked::default();
    }
}

impl State {
    /// Ask for a picture of one of `outputs`, and return its place among `shots`.
    pub fn shoot(
        &mut self,
        output: usize,
        with_pointer: bool,
        handle: &QueueHandle<Self>,
    ) -> usize {
        self.shots.push(Some(Shot {
            output,
            stage: Stage::Offered,
            with_pointer,
            turn: 0,
            tries: 0,
            offer: Offer::default(),
            buffer: None,
            transform: MonitorTransform::Normal,
            y_invert: false,
            asked: Asked::default(),
        }));
        let at = self.shots.len() - 1;
        self.start(at, handle);
        at
    }

    /// Ask for the picture that comes after the one at `at`. The compositor may leave it until
    /// something changes on the screen.
    pub fn shoot_again(&mut self, at: usize, handle: &QueueHandle<Self>) {
        let Some(Some(shot)) = self.shots.get_mut(at) else {
            return;
        };
        shot.tries = 0;
        if shot.asked.session.is_some() && shot.offer.complete {
            self.write(at, handle);
        } else {
            self.start(at, handle);
        }
    }

    /// Start over with the pictures that are still to come.
    pub fn shoot_the_rest_again(&mut self, handle: &QueueHandle<Self>) {
        for at in 0..self.shots.len() {
            if self.shots[at].as_ref().is_some_and(|shot| !shot.is_over()) {
                self.start(at, handle);
            }
        }
    }

    /// Start from the beginning, unless it has been too many times already.
    fn start(&mut self, at: usize, handle: &QueueHandle<Self>) {
        let Some(Some(shot)) = self.shots.get_mut(at) else {
            return;
        };
        let output = &self.outputs[shot.output];
        shot.asked = Asked::default();
        shot.offer = Offer::default();
        shot.y_invert = false;
        shot.stage = Stage::Offered;
        shot.turn += 1;
        shot.tries += 1;
        if output.gone {
            return shot.fail("it was unplugged");
        }
        let id = (at, shot.turn);
        if let (Some(sources), Some(copies)) = (&self.sources, &self.copies) {
            let options = if shot.with_pointer {
                Options::PaintCursors
            } else {
                Options::empty()
            };
            let source = sources.create_source(&output.proxy, handle, ());
            shot.asked.session = Some(copies.create_session(&source, options, handle, id));
            shot.asked.source = Some(source);
        } else if let Some(screencopy) = &self.screencopy {
            let frame =
                screencopy.capture_output(shot.with_pointer.into(), &output.proxy, handle, id);
            shot.asked.screencopy = Some(frame);
        } else {
            shot.fail("the compositor has no way to do it");
        }
    }

    /// Have the picture written, now that it is known to what.
    fn write(&mut self, at: usize, handle: &QueueHandle<Self>) {
        let (Some(Some(shot)), Some(shm)) = (self.shots.get_mut(at), &self.shm) else {
            return;
        };
        let layout = match shot.offer.best() {
            Ok(layout) => layout,
            Err(reason) => return shot.fail(reason),
        };
        if shot
            .buffer
            .as_ref()
            .is_none_or(|buffer| buffer.layout != layout)
        {
            // The old one first, so that there are never two of them.
            shot.buffer = None;
            match Buffer::new(shm, layout, handle) {
                Ok(buffer) => shot.buffer = Some(Arc::new(buffer)),
                Err(err) => {
                    return shot.fail(format!("no memory to share with the compositor: {err}"));
                }
            }
        }
        let Some(buffer) = &shot.buffer else { return };
        // The newer protocol says it anew with every picture.
        shot.transform = self.outputs[shot.output].transform_of(layout.size);
        shot.stage = Stage::Written;
        if let Some(session) = &shot.asked.session {
            shot.asked
                .frame
                .take()
                .inspect(ExtImageCopyCaptureFrameV1::destroy);
            shot.turn += 1;
            let frame = session.create_frame(handle, (at, shot.turn));
            frame.attach_buffer(&buffer.proxy);
            frame.damage_buffer(0, 0, layout.size.0 as i32, layout.size.1 as i32);
            frame.capture();
            shot.asked.frame = Some(frame);
        } else if let Some(frame) = &shot.asked.screencopy {
            frame.copy(&buffer.proxy);
        }
    }

    /// The shot an event is about, unless it has moved on since.
    fn shot(&mut self, (at, turn): (usize, u32)) -> Option<&mut Shot> {
        self.shots
            .get_mut(at)?
            .as_mut()
            .filter(|shot| shot.turn == turn)
    }

    fn try_again(&mut self, at: usize, reason: &str, handle: &QueueHandle<Self>) {
        let Some(Some(shot)) = self.shots.get_mut(at) else {
            return;
        };
        if shot.tries < MOST_TRIES {
            self.start(at, handle);
        } else {
            shot.fail(reason);
        }
    }
}

impl Dispatch<ExtImageCopyCaptureSessionV1, (usize, u32)> for State {
    fn event(
        state: &mut Self,
        session: &ExtImageCopyCaptureSessionV1,
        event: ext_image_copy_capture_session_v1::Event,
        &(at, _): &(usize, u32),
        _: &Connection,
        handle: &QueueHandle<Self>,
    ) {
        let Some(Some(shot)) = state.shots.get_mut(at) else {
            return;
        };
        if shot.asked.session.as_ref() != Some(session) {
            return;
        }
        match event {
            ext_image_copy_capture_session_v1::Event::BufferSize { width, height } => {
                shot.offer.open().size = (width, height);
            }
            ext_image_copy_capture_session_v1::Event::ShmFormat { format } => {
                shot.offer.open().add(format, (0, 0), 0);
            }
            ext_image_copy_capture_session_v1::Event::Done => {
                shot.offer.complete = true;
                if shot.stage == Stage::Offered {
                    state.write(at, handle);
                }
            }
            // What was ready stays good.
            ext_image_copy_capture_session_v1::Event::Stopped if shot.is_over() => {
                shot.asked = Asked::default();
            }
            ext_image_copy_capture_session_v1::Event::Stopped => {
                state.try_again(at, "the compositor stopped it", handle);
            }
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureFrameV1, (usize, u32)> for State {
    fn event(
        state: &mut Self,
        _: &ExtImageCopyCaptureFrameV1,
        event: ext_image_copy_capture_frame_v1::Event,
        &id: &(usize, u32),
        _: &Connection,
        handle: &QueueHandle<Self>,
    ) {
        let Some(shot) = state.shot(id) else { return };
        match event {
            ext_image_copy_capture_frame_v1::Event::Transform { transform } => {
                shot.transform = MonitorTransform::from_wl_value(transform.into());
            }
            ext_image_copy_capture_frame_v1::Event::Ready => shot.stage = Stage::Ready,
            ext_image_copy_capture_frame_v1::Event::Failed { reason } => {
                let reason = match reason {
                    WEnum::Value(FailureReason::BufferConstraints) => {
                        "it changed while it was being captured"
                    }
                    WEnum::Value(FailureReason::Stopped) => "the compositor stopped it",
                    _ => "the compositor could not do it",
                };
                state.try_again(id.0, reason, handle);
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwlrScreencopyFrameV1, (usize, u32)> for State {
    fn event(
        state: &mut Self,
        frame: &ZwlrScreencopyFrameV1,
        event: zwlr_screencopy_frame_v1::Event,
        &id: &(usize, u32),
        _: &Connection,
        handle: &QueueHandle<Self>,
    ) {
        use wayland_client::Proxy;

        let Some(shot) = state.shot(id) else { return };
        match event {
            zwlr_screencopy_frame_v1::Event::Buffer {
                format,
                width,
                height,
                stride,
            } => {
                shot.offer.add(format, (width, height), stride);
                // Before the third version there is one of these, and nothing after it.
                if frame.version() < 3 {
                    state.write(id.0, handle);
                }
            }
            zwlr_screencopy_frame_v1::Event::BufferDone => state.write(id.0, handle),
            zwlr_screencopy_frame_v1::Event::Flags {
                flags: WEnum::Value(flags),
            } => {
                shot.y_invert = flags.contains(Flags::YInvert);
            }
            zwlr_screencopy_frame_v1::Event::Ready { .. } => shot.stage = Stage::Ready,
            zwlr_screencopy_frame_v1::Event::Failed => {
                state.try_again(id.0, "the compositor could not do it", handle);
            }
            _ => {}
        }
    }
}

delegate_noop!(State: ignore WlBuffer);
delegate_noop!(State: ignore WlShmPool);
delegate_noop!(State: ignore ExtImageCaptureSourceV1);

#[cfg(test)]
mod tests {
    use super::*;

    fn offer(formats: &[u32]) -> Offer {
        let mut offer = Offer {
            size: (1366, 768),
            ..Offer::default()
        };
        for format in formats {
            let format = Format::try_from(*format).map_or(WEnum::Unknown(*format), WEnum::Value);
            offer.add(format, (0, 0), 0);
        }
        offer
    }

    #[test]
    fn the_layout_with_the_least_work_is_chosen() {
        let best = offer(&[
            1,
            u32::from_le_bytes(*b"XB24"),
            u32::from_le_bytes(*b"RG16"),
        ])
        .best()
        .unwrap();
        assert_eq!(
            (best.format, best.stride),
            (PixelFormat::Xbgr8888, 1366 * 4)
        );
        let packed = offer(&[u32::from_le_bytes(*b"RG24")]).best().unwrap();
        assert_eq!(
            packed.stride, 4104,
            "a row of 4098 bytes ends on a whole word and a whole pixel"
        );
    }

    #[test]
    fn what_cannot_be_read_is_named() {
        let reason = offer(&[u32::from_le_bytes(*b"XB4H"), 7])
            .best()
            .unwrap_err();
        assert!(reason.contains("XB4H 0x7"), "{reason}");
        assert_eq!(
            Offer {
                size: (0, 0),
                ..offer(&[1])
            }
            .best()
            .unwrap_err(),
            "it has no size"
        );
    }

    #[test]
    fn a_new_offer_does_not_mix_with_the_last() {
        let mut offer = offer(&[1]);
        offer.complete = true;
        offer.open().size = (100, 50);
        assert!(offer.layouts.is_empty());
        offer.open().add(WEnum::Value(Format::Xbgr8888), (0, 0), 0);
        assert_eq!(offer.best().unwrap().size, (100, 50));
    }
}
