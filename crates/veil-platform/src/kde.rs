//! Captures on KDE Plasma 6, whose compositor has no Wayland protocol for them.
//!
//! KWin sends them over D-Bus (`org.kde.KWin.ScreenShot2`) down a pipe. Until Plasma 6.8 it only
//! does that for a program whose `.desktop` file asks for it and names the whole path of the file
//! that is running, as the packages of Veil do. Otherwise it is left to `spectacle`, which writes an
//! uncompressed picture to memory.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, ErrorKind};
use std::os::fd::{AsFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::pipe::{PipeFlags, fcntl_setpipe_size, pipe_with};
use veil_core::{
    CaptureFrame, LogicalRect, MonitorGeometry, MonitorTransform, PhysicalRect, PixelFormat,
    RawImage,
};
use zbus::blocking::Connection;
use zbus::blocking::connection::Builder;
use zbus::zvariant::{DynamicType, Fd, OwnedValue, Value};

use crate::{MonitorCapture, PlatformError, Which};

const KWIN: &str = "org.kde.KWin";
const SCREENSHOTS: &str = "/org/kde/KWin/ScreenShot2";
const SCREENSHOT: &str = "org.kde.KWin.ScreenShot2";
const SPECTACLE: &str = "spectacle";
/// How long KWin may take to answer and send a picture.
const LIMIT: Duration = Duration::from_secs(3);
/// Spectacle has to start first.
const SPECTACLE_LIMIT: Duration = Duration::from_secs(10);

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempFileGuard(PathBuf);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn failed(what: &str, reason: impl Into<String>) -> PlatformError {
    PlatformError::CaptureFailed {
        output: what.into(),
        reason: reason.into(),
    }
}

/// Whether this is a Plasma session.
pub fn is_kde_session() -> bool {
    let set = |name| std::env::var(name).unwrap_or_default().to_ascii_uppercase();
    matches!(set("KDE_FULL_SESSION").as_str(), "TRUE" | "1")
        || set("XDG_CURRENT_DESKTOP").contains("KDE")
}

/// The layout with that number in Qt's `QImage::Format`, on a little-endian machine.
fn pixel_format(qt: u32) -> Option<PixelFormat> {
    Some(match qt {
        // RGB32, ARGB32, ARGB32_Premultiplied
        4 => PixelFormat::Xrgb8888,
        5 | 6 => PixelFormat::Argb8888,
        // RGBX8888, RGBA8888, RGBA8888_Premultiplied
        16 => PixelFormat::Xbgr8888,
        17 | 18 => PixelFormat::Abgr8888,
        // BGR30, A2BGR30_Premultiplied, RGB30, A2RGB30_Premultiplied
        19 => PixelFormat::Xbgr2101010,
        20 => PixelFormat::Abgr2101010,
        21 => PixelFormat::Xrgb2101010,
        22 => PixelFormat::Argb2101010,
        _ => return None,
    })
}

type Options = HashMap<&'static str, Value<'static>>;
type Reply = HashMap<String, OwnedValue>;

fn options(with_pointer: bool) -> Options {
    HashMap::from([
        ("include-cursor", with_pointer.into()),
        ("native-resolution", true.into()),
        // KWin adds it unless told not to, as a wide transparent border.
        ("include-shadow", false.into()),
        ("include-decoration", true.into()),
    ])
}

fn number(reply: &Reply, key: &str) -> Option<u32> {
    let value = reply.get(key)?;
    u32::try_from(value)
        .ok()
        .or_else(|| u32::try_from(i32::try_from(value).ok()?).ok())
}

/// A picture as KWin sent it.
struct Sent<'a> {
    raw: RawImage<'a>,
    /// Pixels to a point.
    scale: Option<f64>,
}

/// Why KWin sent no picture.
#[derive(Debug)]
enum Refusal {
    NoWindowInUse,
    /// It would be the same every time: KWin does not know this program, or cannot be understood.
    Always(String),
    /// The next time may go better.
    ThisTime(String),
}

impl Refusal {
    /// What the error that came instead of an answer means.
    fn told_by(err: &zbus::Error) -> Self {
        let reason = format!("KWin refused: {err}");
        let zbus::Error::MethodError(name, ..) = err else {
            return Self::ThisTime(reason);
        };
        match name.rsplit('.').next().unwrap_or_default() {
            // The first one until Plasma 6.5, and the other one since.
            "InvalidWindow" | "NoActiveWindow" => Self::NoWindowInUse,
            "NoAuthorized" | "AccessDenied" | "ServiceUnknown" | "UnknownObject"
            | "UnknownInterface" | "UnknownMethod" => Self::Always(reason),
            _ => Self::ThisTime(reason),
        }
    }

    /// What to say of it when it was `what` that had to be captured.
    fn about(self, what: &str) -> PlatformError {
        match self {
            Self::NoWindowInUse => PlatformError::NoActiveWindow,
            Self::Always(reason) | Self::ThisTime(reason) => failed(what, reason),
        }
    }
}

impl From<rustix::io::Errno> for Refusal {
    fn from(err: rustix::io::Errno) -> Self {
        Self::ThisTime(err.to_string())
    }
}

/// KWin, over a connection of its own.
struct Kwin(Connection);

impl Kwin {
    fn connect() -> zbus::Result<Self> {
        Ok(Self(Builder::session()?.method_timeout(LIMIT).build()?))
    }

    /// The name of the screen in use.
    fn screen_in_use(&self) -> Option<String> {
        let reply = self
            .0
            .call_method(Some(KWIN), "/KWin", Some(KWIN), "activeOutputName", &())
            .ok()?;
        reply.body().deserialize().ok()
    }

    /// Call `method`, which writes the picture to the pipe that `arguments` adds last, and read it
    /// into `bytes`.
    fn picture<'a, 'b, A>(
        &self,
        method: &str,
        translucent: bool,
        bytes: &'b mut Vec<u8>,
        arguments: impl FnOnce(Fd<'a>) -> A,
    ) -> Result<Sent<'b>, Refusal>
    where
        A: serde::Serialize + DynamicType,
    {
        let (from, to) = pipe_with(PipeFlags::CLOEXEC | PipeFlags::NONBLOCK)?;
        // KWin writes from a thread that may block, and with this end closed here the pipe ends
        // when KWin is done with it.
        rustix::io::ioctl_fionbio(&to, false)?;
        // The more fits at once, the less often the two have to take turns.
        let _ = fcntl_setpipe_size(&to, 1024 * 1024);
        let arguments = arguments(Fd::from(to));
        let reply = self.0.call_method(
            Some(KWIN),
            SCREENSHOTS,
            Some(SCREENSHOT),
            method,
            &arguments,
        );
        drop(arguments);
        let reply: Reply = reply
            .and_then(|reply| reply.body().deserialize())
            .map_err(|err| Refusal::told_by(&err))?;

        let known = |key: &str| {
            let told = number(&reply, key);
            told.ok_or_else(|| Refusal::Always(format!("KWin did not tell the {key}")))
        };
        let (width, height, stride, format) = (
            known("width")?,
            known("height")?,
            known("stride")?,
            known("format")?,
        );
        let format = pixel_format(format).ok_or_else(|| {
            Refusal::Always(format!(
                "it is sent in a pixel format that Veil cannot read ({format})"
            ))
        })?;
        bytes.resize(stride as usize * height as usize, 0);
        read_all(from, bytes, Instant::now() + LIMIT)
            .map_err(|err| Refusal::ThisTime(format!("KWin did not send it: {err}")))?;
        Ok(Sent {
            raw: RawImage {
                bytes,
                width,
                height,
                stride,
                format,
                y_invert: false,
                transform: MonitorTransform::Normal,
                translucent,
            },
            scale: reply
                .get("scale")
                .and_then(|scale| f64::try_from(scale).ok())
                .filter(|scale| *scale > 0.0),
        })
    }

    fn screen(
        &self,
        screen: &MonitorGeometry,
        with_pointer: bool,
    ) -> Result<MonitorCapture, PlatformError> {
        let mut options = options(with_pointer);
        // Since Plasma 6.6 it leaves out the windows of whoever asks, and with them the pins.
        options.insert("hide-caller-windows", false.into());
        let mut bytes = Vec::new();
        let sent = self
            .picture("CaptureScreen", false, &mut bytes, |pipe| {
                (screen.name.as_str(), options, pipe)
            })
            .map_err(|refusal| refusal.about(&screen.name))?;
        let frame = sent.raw.unpack()?;
        let mut screen = screen.clone();
        fit(&mut screen, &frame, sent.scale);
        Ok(MonitorCapture {
            monitor: screen,
            frame: Arc::new(frame),
        })
    }

    /// The window in use, and its scale.
    fn window(&self, with_pointer: bool) -> Result<(CaptureFrame, Option<f64>), Refusal> {
        let mut bytes = Vec::new();
        let sent = self.picture("CaptureActiveWindow", true, &mut bytes, |pipe| {
            (options(with_pointer), pipe)
        })?;
        let frame = sent.raw.unpack();
        let frame = frame.map_err(|err| Refusal::Always(err.to_string()))?;
        Ok((frame, sent.scale))
    }
}

/// Fill `bytes`, or fail if the other end closes before.
fn read_all(from: OwnedFd, bytes: &mut [u8], until: Instant) -> io::Result<()> {
    let length = bytes.len();
    let mut filled = 0;
    while filled < length {
        match rustix::io::read(&from, &mut bytes[filled..]) {
            Ok(0) => return Err(ErrorKind::UnexpectedEof.into()),
            Ok(read) => filled += read,
            Err(rustix::io::Errno::INTR) => {}
            Err(rustix::io::Errno::AGAIN) => {
                let left = until.saturating_duration_since(Instant::now());
                let limit = Timespec::try_from(left).map_err(io::Error::other)?;
                let mut waiting = [PollFd::from_borrowed_fd(from.as_fd(), PollFlags::IN)];
                if left.is_zero() || poll(&mut waiting, Some(&limit)) == Ok(0) {
                    return Err(ErrorKind::TimedOut.into());
                }
            }
            Err(err) => return Err(err.into()),
        }
    }
    Ok(())
}

/// Make `screen` as large as the picture taken of it.
fn fit(screen: &mut MonitorGeometry, frame: &CaptureFrame, scale: Option<f64>) {
    screen.physical_width = frame.width;
    screen.physical_height = frame.height;
    screen.scale = scale.unwrap_or(f64::from(frame.width) / f64::from(screen.logical.width.max(1)));
}

/// The ones of `screens` that `which` asks for.
fn chosen<'a>(
    which: Which<'_>,
    screens: &'a [MonitorGeometry],
    in_use: impl FnOnce() -> Option<String>,
) -> Result<Vec<&'a MonitorGeometry>, PlatformError> {
    let named = |name: &str| screens.iter().find(|screen| screen.name == name);
    let one = match which {
        Which::All => return Ok(screens.iter().collect()),
        Which::Named(name) => named(name).ok_or_else(|| failed(name, "it is not connected"))?,
        Which::InUse => {
            let in_use = in_use().and_then(|name| named(&name));
            in_use.or(screens.first()).ok_or(PlatformError::NoOutputs)?
        }
    };
    Ok(vec![one])
}

/// Capture the ones of `screens` that `which` asks for.
pub fn capture_outputs(
    with_pointer: bool,
    which: Which<'_>,
    screens: &[MonitorGeometry],
) -> Result<Vec<MonitorCapture>, PlatformError> {
    let kwin = Kwin::connect().ok();
    let in_use = kwin.as_ref().and_then(Kwin::screen_in_use);
    let wanted = chosen(which, screens, || in_use.clone())?;
    let mut captured = kwin
        .map(|kwin| capture_with(&kwin, &wanted, with_pointer))
        .unwrap_or_default();
    if captured.is_empty() {
        let desktop = run_spectacle(SPECTACLE, Subject::Desktop, with_pointer)?;
        captured = cut_up(&desktop, screens);
        captured.retain(|screen| {
            wanted
                .iter()
                .any(|wanted| wanted.name == screen.monitor.name)
        });
    }
    if captured.is_empty() {
        return Err(PlatformError::NoOutputs);
    }
    if let Some(name) = in_use {
        for screen in &mut captured {
            screen.monitor.focused = screen.monitor.name == name;
        }
    }
    Ok(captured)
}

/// All at once. One that cannot be captured is left out.
fn capture_with(
    kwin: &Kwin,
    screens: &[&MonitorGeometry],
    with_pointer: bool,
) -> Vec<MonitorCapture> {
    thread::scope(|scope| {
        let taken: Vec<_> = screens
            .iter()
            .map(|screen| scope.spawn(move || kwin.screen(screen, with_pointer)))
            .collect();
        taken
            .into_iter()
            .filter_map(|taken| match taken.join().ok()? {
                Ok(screen) => Some(screen),
                Err(err) => {
                    crate::complain!("{err}");
                    None
                }
            })
            .collect()
    })
}

/// Read an uncompressed picture: `P6`, its width, height and largest value, and then its pixels.
fn parse_ppm_p6(bytes: &[u8]) -> Result<CaptureFrame, PlatformError> {
    let wrong = || failed("spectacle", "it wrote something that is not a picture");
    let mut rest = bytes;
    let mut word = || {
        loop {
            rest = rest.trim_ascii_start();
            if !rest.starts_with(b"#") {
                break;
            }
            let end = rest
                .iter()
                .position(|byte| *byte == b'\n')
                .unwrap_or(rest.len());
            rest = &rest[end..];
        }
        let end = rest.iter().position(u8::is_ascii_whitespace)?;
        let (word, after) = rest.split_at(end);
        // A single space ends each one, and whatever comes after the last are pixels.
        rest = &after[1..];
        std::str::from_utf8(word).ok()
    };
    let (kind, width, height, most) = (word(), word(), word(), word());
    let [width, height, most] =
        [width, height, most].map(|number| number.and_then(|number| number.parse::<u32>().ok()));
    let (Some("P6"), Some(width), Some(height), Some(255)) = (kind, width, height, most) else {
        return Err(wrong());
    };
    let raw = RawImage {
        bytes: rest,
        width,
        height,
        stride: width.checked_mul(3).ok_or_else(wrong)?,
        // Red comes first, which is what it is called when it is read as a number.
        format: PixelFormat::Bgr888,
        y_invert: false,
        transform: MonitorTransform::Normal,
        translucent: false,
    };
    Ok(raw.unpack()?)
}

/// What spectacle can be asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Subject {
    /// All the screens in one picture.
    Desktop,
    WindowInUse,
}

impl Subject {
    fn options(self) -> &'static [&'static str] {
        match self {
            Self::Desktop => &["-f"],
            Self::WindowInUse => &["-a", "--no-shadow"],
        }
    }

    /// The kind of file it is written to. Spectacle does not compress a `.ppm`, which on the other
    /// hand cannot be see-through, as the corners of a window are.
    const fn extension(self) -> &'static str {
        match self {
            Self::Desktop => "ppm",
            Self::WindowInUse => "png",
        }
    }
}

/// Have spectacle, which is `program`, capture `subject` into memory.
fn run_spectacle(
    program: impl AsRef<OsStr>,
    subject: Subject,
    with_pointer: bool,
) -> Result<CaptureFrame, PlatformError> {
    // In memory, and nobody else gets to look into it.
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").filter(|dir| Path::new(dir).is_dir());
    let folder = runtime.map_or_else(std::env::temp_dir, PathBuf::from);
    let turn = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let name = format!(
        "veil-kde-{}-{turn}.{}",
        std::process::id(),
        subject.extension()
    );
    let file = TempFileGuard(folder.join(name));

    let mut spectacle = Command::new(program)
        // One that is open already would do it in its place, and first end its recording or close
        // the picture it has.
        .args(["-b", "-n", "--new-instance"])
        .args(subject.options())
        .args(with_pointer.then_some("-p"))
        .arg("-o")
        .arg(&file.0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|err| failed("spectacle", format!("it could not be started: {err}")))?;
    let until = Instant::now() + SPECTACLE_LIMIT;
    let status = loop {
        if let Some(status) = spectacle.try_wait()? {
            break status;
        }
        if Instant::now() >= until {
            let _ = spectacle.kill();
            let _ = spectacle.wait();
            return Err(failed("spectacle", "it took too long"));
        }
        thread::sleep(Duration::from_millis(5));
    };
    if !status.success() {
        return Err(failed("spectacle", format!("it ended with {status}")));
    }
    let bytes = fs::read(&file.0).map_err(|err| match err.kind() {
        // Its status does not tell that it failed.
        ErrorKind::NotFound => failed("spectacle", "it took no picture"),
        _ => err.into(),
    })?;
    if bytes.starts_with(b"P6") {
        return parse_ppm_p6(&bytes);
    }
    let image = image::load_from_memory(&bytes)
        .map_err(|err| failed("spectacle", err.to_string()))?
        .to_rgba8();
    let (width, height) = image.dimensions();
    Ok(CaptureFrame::new(width, height, image.into_raw())?)
}

/// Cut a picture of the whole desktop up into its screens.
fn cut_up(desktop: &CaptureFrame, screens: &[MonitorGeometry]) -> Vec<MonitorCapture> {
    let edges = |low: fn(&LogicalRect) -> (i32, u32)| {
        let sides = screens.iter().map(|screen| low(&screen.logical));
        let first = sides.clone().map(|(at, _)| at).min().unwrap_or(0);
        let last = sides
            .map(|(at, length)| at.saturating_add_unsigned(length))
            .max()
            .unwrap_or(1);
        (first, f64::from(last.saturating_sub(first).max(1)))
    };
    let (left, width) = edges(|logical| (logical.x, logical.width));
    let (top, height) = edges(|logical| (logical.y, logical.height));
    let (across, down) = (
        f64::from(desktop.width) / width,
        f64::from(desktop.height) / height,
    );
    let pixels = |points: f64, each: f64| (points * each).round().max(0.0) as u32;
    screens
        .iter()
        .filter_map(|screen| {
            let LogicalRect {
                x,
                y,
                width,
                height,
            } = screen.logical;
            let frame = desktop.crop(PhysicalRect::new(
                pixels(f64::from(x) - f64::from(left), across),
                pixels(f64::from(y) - f64::from(top), down),
                pixels(f64::from(width), across),
                pixels(f64::from(height), down),
            ))?;
            let mut monitor = screen.clone();
            fit(&mut monitor, &frame, None);
            Some(MonitorCapture {
                monitor,
                frame: Arc::new(frame),
            })
        })
        .collect()
}

/// Capture the window in use by itself, with its rounded corners see-through. `screens` are only
/// asked for when they have to tell how large a point is.
pub fn capture_active_window(
    with_pointer: bool,
    screens: impl FnOnce() -> Vec<MonitorGeometry>,
) -> Result<MonitorCapture, PlatformError> {
    let taken = Kwin::connect().ok().map(|kwin| kwin.window(with_pointer));
    let (frame, scale) = match taken {
        Some(Ok(taken)) => taken,
        // Spectacle would find none either.
        Some(Err(Refusal::NoWindowInUse)) => return Err(PlatformError::NoActiveWindow),
        _ => {
            let frame = run_spectacle(SPECTACLE, Subject::WindowInUse, with_pointer)?;
            (frame, None)
        }
    };
    let scale = scale.or_else(|| {
        screens()
            .iter()
            .find(|screen| screen.focused)
            .map(|screen| screen.scale)
    });
    let scale = scale.unwrap_or(1.0);
    let points = |pixels: u32| (f64::from(pixels) / scale).round().max(1.0) as u32;
    Ok(MonitorCapture {
        monitor: MonitorGeometry {
            display_id: 0,
            name: "window".into(),
            logical: LogicalRect {
                x: 0,
                y: 0,
                width: points(frame.width),
                height: points(frame.height),
            },
            physical_width: frame.width,
            physical_height: frame.height,
            scale,
            transform: MonitorTransform::Normal,
            focused: true,
            picture: None,
        },
        frame: Arc::new(frame),
    })
}

/// Follows one part of a screen from one picture to the next.
pub struct KdeCapturer {
    /// The name of the screen.
    screen: String,
    /// Every one there was at the beginning.
    screens: Vec<MonitorGeometry>,
    with_pointer: bool,
    /// `None` once KWin has refused for good.
    kwin: Option<Kwin>,
    /// The last picture of the whole screen, for the next one to take its place.
    bytes: Vec<u8>,
}

impl KdeCapturer {
    pub fn new(screen: String, screens: Vec<MonitorGeometry>, with_pointer: bool) -> Self {
        Self {
            screen,
            screens,
            with_pointer,
            kwin: Kwin::connect().ok(),
            bytes: Vec::new(),
        }
    }

    /// What is inside `rect` now, in the pixels of a picture of the whole screen. That is what KWin
    /// is asked for: it takes one of an area in whole points, and as large as it is on the screen
    /// with the largest scale of all. `screens` are only asked for where spectacle has to do it.
    ///
    /// After an error the screens may be other ones, and it takes another `KdeCapturer` to go on.
    pub fn capture_rect(
        &mut self,
        rect: PhysicalRect,
        screens: impl FnOnce() -> Result<Vec<MonitorGeometry>, PlatformError>,
    ) -> Result<CaptureFrame, PlatformError> {
        if let Some(kwin) = &self.kwin {
            let options = options(self.with_pointer);
            let sent = kwin.picture("CaptureScreen", false, &mut self.bytes, |pipe| {
                (self.screen.as_str(), options, pipe)
            });
            match sent {
                Ok(sent) => {
                    if rect.clamped_to(sent.raw.width, sent.raw.height).is_empty() {
                        return Err(self.nothing());
                    }
                    return Ok(sent.raw.unpack_rect(rect)?);
                }
                Err(Refusal::Always(_)) => self.kwin = None,
                Err(refusal) => return Err(refusal.about(&self.screen)),
            }
        }
        let desktop = run_spectacle(SPECTACLE, Subject::Desktop, self.with_pointer)?;
        self.part_of(&desktop, &screens()?, rect)
    }

    /// What is inside `rect` on the screen that is followed, out of a picture of the whole
    /// `desktop`. That does not say which screens are in it, so they have to be the ones of the
    /// beginning still: `now` is how they are after it was taken.
    fn part_of(
        &self,
        desktop: &CaptureFrame,
        now: &[MonitorGeometry],
        rect: PhysicalRect,
    ) -> Result<CaptureFrame, PlatformError> {
        if now != self.screens {
            return Err(failed(&self.screen, "the screens have changed"));
        }
        let screens = cut_up(desktop, &self.screens);
        let screen = screens
            .iter()
            .find(|screen| screen.monitor.name == self.screen);
        screen
            .and_then(|screen| screen.frame.crop(rect))
            .ok_or_else(|| self.nothing())
    }

    fn nothing(&self) -> PlatformError {
        failed(&self.screen, "nothing of the region is on it any more")
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::os::unix::net::UnixStream;
    use std::sync::Mutex;

    use zbus::zvariant;

    use super::*;
    use crate::fake::Fake;

    type Answer = HashMap<String, Value<'static>>;

    /// What `ScreenShot2` answers: a red screen with the pointer in green, one where every pixel
    /// says where it is, or a window with see-through corners. It refuses once for each of these
    /// first, from the last to the first.
    struct FakeKwin(Mutex<Vec<KwinError>>);

    #[derive(Debug, zbus::DBusError)]
    #[zbus(prefix = "org.kde.KWin.ScreenShot2.Error")]
    enum KwinError {
        #[zbus(error)]
        ZBus(zbus::Error),
        NoAuthorized,
        Cancelled,
        InvalidWindow,
        NoActiveWindow,
        InvalidScreen,
    }

    impl FakeKwin {
        fn refuse(&self) -> Result<(), KwinError> {
            self.0.lock().unwrap().pop().map_or(Ok(()), Err)
        }

        fn send(
            pixels: &[[u8; 4]],
            width: u32,
            format: u32,
            scale: f64,
            pipe: zvariant::OwnedFd,
        ) -> Answer {
            let bytes = pixels.concat();
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(20));
                fs::File::from(OwnedFd::from(pipe))
                    .write_all(&bytes)
                    .unwrap();
            });
            HashMap::from([
                ("type".into(), "raw".into()),
                ("width".into(), width.into()),
                ("height".into(), (pixels.len() as u32 / width).into()),
                ("stride".into(), (width * 4).into()),
                ("format".into(), format.into()),
                ("scale".into(), scale.into()),
            ])
        }
    }

    /// As wide and as high as the screen where every pixel says where it is.
    const MARKED: (u32, u32) = (16, 9);

    #[zbus::interface(name = "org.kde.KWin.ScreenShot2")]
    impl FakeKwin {
        fn capture_screen(
            &self,
            name: &str,
            options: HashMap<String, OwnedValue>,
            pipe: zvariant::OwnedFd,
        ) -> Result<Answer, KwinError> {
            self.refuse()?;
            let on = |key: &str| bool::try_from(&options[key]).unwrap();
            assert!(on("native-resolution") && !on("include-shadow"));
            match name {
                "DP-1" => {
                    assert!(!on("hide-caller-windows"), "the pins are on the screen");
                    let pixel = if on("include-cursor") {
                        [0, 200, 0, 0]
                    } else {
                        [0, 0, 200, 0]
                    };
                    Ok(Self::send(&[pixel; 3], 3, 4, 1.5, pipe))
                }
                "DP-2" => {
                    assert!(
                        !options.contains_key("hide-caller-windows"),
                        "the bar is no part of a page"
                    );
                    let (width, height) = MARKED;
                    let pixels: Vec<_> = (0..width * height)
                        .map(|at| [0, (at / width) as u8, (at % width) as u8, 0])
                        .collect();
                    Ok(Self::send(&pixels, width, 4, 1.25, pipe))
                }
                // Says that it is on its way, and never sends it.
                "DP-3" => {
                    drop(pipe);
                    let sizes = [
                        ("width", 4u32),
                        ("height", 4),
                        ("stride", 16),
                        ("format", 4),
                    ];
                    Ok(sizes
                        .into_iter()
                        .map(|(name, size)| (name.into(), size.into()))
                        .collect())
                }
                _ => Err(KwinError::InvalidScreen),
            }
        }

        fn capture_active_window(
            &self,
            _options: HashMap<String, OwnedValue>,
            pipe: zvariant::OwnedFd,
        ) -> Result<Answer, KwinError> {
            self.refuse()?;
            let pixels = [[0, 0, 0, 0], [0, 0, 64, 128], [9, 9, 9, 255]];
            Ok(Self::send(&pixels, 3, 6, 2.0, pipe))
        }
    }

    fn kwin() -> (Kwin, Connection) {
        kwin_refusing(Vec::new())
    }

    /// The other side has to be held on to for as long as this one is used.
    #[expect(
        deprecated,
        reason = "its replacement takes a type of a crate that is not used here"
    )]
    fn kwin_refusing(refusals: Vec<KwinError>) -> (Kwin, Connection) {
        let (here, there) = UnixStream::pair().unwrap();
        let server = thread::spawn(move || {
            let guid = zbus::Guid::generate();
            let server = Builder::unix_stream(there).server(guid).unwrap().p2p();
            server
                .serve_at(SCREENSHOTS, FakeKwin(Mutex::new(refusals)))
                .unwrap()
                .build()
                .unwrap()
        });
        let client = Builder::unix_stream(here)
            .p2p()
            .method_timeout(LIMIT)
            .build()
            .unwrap();
        (Kwin(client), server.join().unwrap())
    }

    fn screen(name: &str, x: i32, width: u32) -> MonitorGeometry {
        MonitorGeometry {
            display_id: 1,
            name: name.into(),
            logical: LogicalRect {
                x,
                y: 0,
                width,
                height: 50,
            },
            physical_width: width * 2,
            physical_height: 100,
            scale: 2.0,
            transform: MonitorTransform::Normal,
            focused: false,
            picture: None,
        }
    }

    /// Follows DP-2, which is beside one with a larger scale.
    fn following(kwin: Option<Kwin>) -> KdeCapturer {
        KdeCapturer {
            screen: "DP-2".into(),
            screens: vec![screen("DP-1", 0, 100), screen("DP-2", 100, 13)],
            with_pointer: false,
            kwin,
            bytes: Vec::new(),
        }
    }

    fn not_asked() -> Result<Vec<MonitorGeometry>, PlatformError> {
        panic!("this is only for spectacle")
    }

    #[test]
    fn a_screen_comes_with_its_scale_and_the_pointer_only_when_wanted() {
        let (kwin, _server) = kwin();
        let (there, gone) = (screen("DP-1", 0, 2), screen("DP-9", 0, 2));
        let captured = capture_with(&kwin, &[&there, &gone], false);
        let [captured] = &captured[..] else {
            panic!("one of them does not exist")
        };
        assert_eq!(captured.monitor.name, "DP-1");
        assert_eq!(
            (captured.monitor.physical_width, captured.monitor.scale),
            (3, 1.5)
        );
        assert_eq!(captured.frame.rgba[..4], [200, 0, 0, 255]);
        assert_eq!(
            kwin.screen(&there, true).unwrap().frame.rgba[..4],
            [0, 200, 0, 255]
        );
    }

    #[test]
    fn a_window_stays_see_through() {
        let (kwin, _server) = kwin();
        let (frame, scale) = kwin.window(false).unwrap();
        assert_eq!(frame.rgba[..], [0, 0, 0, 0, 128, 0, 0, 128, 9, 9, 9, 255]);
        assert_eq!(scale, Some(2.0));
    }

    #[test]
    fn without_a_window_in_use_there_is_nothing_else_to_try() {
        let refusals = vec![KwinError::InvalidWindow, KwinError::NoActiveWindow];
        let (kwin, _server) = kwin_refusing(refusals);
        for _ in 0..2 {
            let refusal = kwin.window(false).unwrap_err();
            assert!(matches!(refusal, Refusal::NoWindowInUse), "{refusal:?}");
        }
        assert!(kwin.window(false).is_ok());
    }

    #[test]
    fn only_what_kwin_refuses_every_time_is_for_good() {
        let refusals = vec![KwinError::Cancelled, KwinError::NoAuthorized];
        let (kwin, _server) = kwin_refusing(refusals);
        let refusal = kwin.window(false).unwrap_err();
        assert!(matches!(refusal, Refusal::Always(_)), "{refusal:?}");
        let refusal = kwin.window(false).unwrap_err();
        assert!(matches!(refusal, Refusal::ThisTime(_)), "{refusal:?}");

        let mut bytes = Vec::new();
        let unknown = kwin.picture("CaptureTheFlag", false, &mut bytes, |pipe| (pipe,));
        assert!(matches!(unknown, Err(Refusal::Always(_))));
    }

    #[test]
    fn a_page_is_followed_pixel_by_pixel_whatever_the_scale() {
        let (kwin, _server) = kwin();
        let mut capturer = following(Some(kwin));
        for rect in [
            PhysicalRect::new(3, 1, 5, 4),
            PhysicalRect::new(0, 0, 16, 9),
            PhysicalRect::new(11, 7, 1, 1),
        ] {
            let frame = capturer.capture_rect(rect, not_asked).unwrap();
            assert_eq!((frame.width, frame.height), (rect.width, rect.height));
            let here =
                |x: u32, y: u32| veil_core::Rgba8::rgb((rect.x + x) as u8, (rect.y + y) as u8, 0);
            let last = (rect.width - 1, rect.height - 1);
            assert_eq!(frame.sample(0, 0), here(0, 0));
            assert_eq!(frame.sample(last.0, last.1), here(last.0, last.1));
        }
        let cut = capturer
            .capture_rect(PhysicalRect::new(10, 5, 100, 100), not_asked)
            .unwrap();
        assert_eq!((cut.width, cut.height), (6, 4), "the screen ends there");
        assert!(
            capturer
                .capture_rect(PhysicalRect::new(16, 0, 5, 5), not_asked)
                .is_err()
        );
        assert!(capturer.kwin.is_some(), "KWin did what it was asked for");
    }

    #[test]
    fn a_page_is_followed_on_once_its_screen_is_back() {
        let refusals = vec![KwinError::Cancelled, KwinError::InvalidScreen];
        let (kwin, _server) = kwin_refusing(refusals);
        let mut capturer = following(Some(kwin));
        let rect = PhysicalRect::new(3, 1, 5, 4);
        for _ in 0..2 {
            let err = capturer.capture_rect(rect, not_asked).unwrap_err();
            let err = err.to_string();
            let expected = "DP-2 could not be captured: KWin refused";
            assert!(err.starts_with(expected), "{err}");
        }
        assert!(capturer.capture_rect(rect, not_asked).is_ok());
    }

    #[test]
    fn a_page_is_never_followed_on_another_screen() {
        let capturer = following(None);
        let both = capturer.screens.clone();
        let rect = PhysicalRect::new(1, 1, 5, 5);
        let desktop = CaptureFrame::blank(226, 100);
        assert!(capturer.part_of(&desktop, &both, rect).is_ok());

        let without_it = CaptureFrame::blank(200, 100);
        assert!(capturer.part_of(&without_it, &both[..1], rect).is_err());
        let mut plugged_in_again = both;
        plugged_in_again[1].display_id = 7;
        let back = capturer.part_of(&desktop, &plugged_in_again, rect);
        assert!(back.is_err(), "it may be anywhere by now");
    }

    #[test]
    fn a_spectacle_that_is_open_is_left_alone() {
        // Without the option it has the open one do it, and ends well at once.
        let spectacle = Fake::new(
            r#"for file in "$@"; do :; done
            case " $* " in *" --new-instance "*) printf 'P6 1 1 255 abc' >"$file" ;; esac"#,
        );
        let frame = run_spectacle(&spectacle, Subject::Desktop, false).unwrap();
        assert_eq!(frame.rgba[..], [97, 98, 99, 255]);

        let does_nothing = Fake::new("");
        let err = run_spectacle(&does_nothing, Subject::Desktop, false).unwrap_err();
        assert!(err.to_string().ends_with("it took no picture"), "{err}");
    }

    #[test]
    fn a_picture_that_never_comes_is_an_error() {
        let (kwin, _server) = kwin();
        assert!(kwin.screen(&screen("DP-3", 0, 2), false).is_err());

        let (from, _to) = pipe_with(PipeFlags::CLOEXEC | PipeFlags::NONBLOCK).unwrap();
        let err = read_all(
            from,
            &mut [0; 10],
            Instant::now() + Duration::from_millis(50),
        )
        .unwrap_err();
        assert_eq!(err.kind(), ErrorKind::TimedOut);
    }

    #[test]
    fn a_window_is_not_written_to_a_file_that_cannot_be_see_through() {
        assert_eq!(
            (
                Subject::Desktop.extension(),
                Subject::WindowInUse.extension()
            ),
            ("ppm", "png")
        );
        assert!(Subject::WindowInUse.options().contains(&"--no-shadow"));
    }

    #[test]
    fn a_screen_is_never_taken_for_another() {
        let screens = [screen("DP-1", 0, 100), screen("DP-2", 100, 100)];
        let names = |which, in_use: Option<&str>| {
            let chosen = chosen(which, &screens, || in_use.map(String::from))?;
            Ok::<_, PlatformError>(
                chosen
                    .iter()
                    .map(|screen| screen.name.as_str())
                    .collect::<Vec<_>>(),
            )
        };
        assert_eq!(names(Which::All, None).unwrap(), ["DP-1", "DP-2"]);
        assert_eq!(names(Which::Named("DP-2"), None).unwrap(), ["DP-2"]);
        assert!(names(Which::Named("DP-9"), Some("DP-1")).is_err());
        assert_eq!(names(Which::InUse, Some("DP-2")).unwrap(), ["DP-2"]);
        assert_eq!(names(Which::InUse, None).unwrap(), ["DP-1"]);
    }

    #[test]
    fn a_picture_of_the_desktop_is_cut_up_into_its_screens() {
        let mut desktop = CaptureFrame::blank(400, 100);
        for (at, pixel) in desktop.rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            *pixel = if at % 400 < 200 {
                [229, 72, 77, 255]
            } else {
                [156, 196, 255, 255]
            };
        }
        let cut = cut_up(
            &desktop,
            &[screen("DP-1", -100, 100), screen("DP-2", 0, 100)],
        );
        let [left, right] = &cut[..] else {
            panic!("both are in it")
        };
        assert_eq!((left.frame.width, left.frame.height), (200, 100));
        assert_eq!(
            left.frame.sample(10, 10),
            veil_core::Rgba8::rgb(229, 72, 77)
        );
        assert_eq!(
            right.frame.sample(10, 10),
            veil_core::Rgba8::rgb(156, 196, 255)
        );
        assert_eq!(right.monitor.scale, 2.0);
        assert!(cut_up(&desktop, &[]).is_empty());
    }

    #[test]
    fn a_ppm_with_comments_is_read() {
        let mut ppm = b"P6\n# generated by spectacle\n2 1\n255\n".to_vec();
        ppm.extend_from_slice(&[229, 72, 77, 156, 196, 255]);
        let frame = parse_ppm_p6(&ppm).unwrap();
        assert_eq!((frame.width, frame.height), (2, 1));
        assert_eq!(frame.rgba[..], [229, 72, 77, 255, 156, 196, 255, 255]);
        for wrong in [
            &b"P6\n2 1\n255\n123"[..],
            b"P5\n2 1\n255\n",
            b"P6\n4294967295 4294967295\n255\n1",
            b"P6",
            b"",
        ] {
            assert!(parse_ppm_p6(wrong).is_err());
        }
    }
}
