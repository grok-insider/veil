//! Pictures of the screens of any Wayland compositor, over `ext-image-copy-capture-v1` or the
//! older `zwlr-screencopy-v1`. KWin has neither, and there `kde` takes over.
//!
//! Nothing here waits for ever: a screen that is asleep, unplugged or broken is left out, and the
//! others are captured without it.

mod cover;
mod in_use;
mod link;
mod shots;
mod state;

use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use veil_core::{CaptureFrame, MonitorGeometry, PhysicalRect};

pub use self::cover::Cover;
use self::link::Link;
use self::shots::{Shot, Stage};
use self::state::State;
use crate::desktop::Screen;
use crate::{CoverStyle, MonitorCapture, PlatformError, Which, hyprland, kde};

/// How long a picture may take.
const PICTURE_LIMIT: Duration = Duration::from_secs(2);
/// How long it may take when Hyprland first asks somebody whether Veil may have it. A command that
/// waits for the capture gives up a little later.
const PERMISSION_LIMIT: Duration = Duration::from_secs(15);
/// How much longer than the first one the others may take. All of them are asked at once.
const OTHERS_LIMIT: Duration = Duration::from_millis(500);
/// How long to wait for something to change on a screen that is being followed.
const CHANGE_LIMIT: Duration = Duration::from_millis(250);

/// The pictures, and what is over the screens they are of.
pub type Covered = (Vec<MonitorCapture>, Option<Cover>);

/// Capture the screens `which` asks for, and cover them with what they looked like if `style` says
/// how. `told` is what the compositor says about them over its own socket, if it has one.
pub fn capture_outputs(
    with_pointer: bool,
    which: Which<'_>,
    told: &[Screen],
    style: Option<CoverStyle<'_>>,
) -> Result<Covered, PlatformError> {
    match capture_once(with_pointer, which, told, style) {
        // Unplugging a screen in the middle of it can take the whole connection down.
        Err(PlatformError::WaylandDispatch(_)) => capture_once(with_pointer, which, told, style),
        captured => captured,
    }
}

fn capture_once(
    with_pointer: bool,
    which: Which<'_>,
    told: &[Screen],
    style: Option<CoverStyle<'_>>,
) -> Result<Covered, PlatformError> {
    let mut link = Link::open(told.is_empty())?;
    if !link.state.can_capture() {
        if !kde::is_kde_session() {
            return Err(PlatformError::UnsupportedCompositor);
        }
        let captured = kde::capture_outputs(with_pointer, which, &link.geometries(told))?;
        return Ok((captured, None));
    }
    let wanted = link.wanted(which, told)?;
    let in_use = link.in_use(told);
    if let Some(style) = style {
        let handle = link.handle();
        link.state.lay_out(&wanted, in_use, style, &handle);
    }
    let pictures = link.take(&wanted, with_pointer)?;
    let screens = pictures.into_iter().map(|(at, picture)| {
        let output = &link.state.outputs[at];
        let screen = picture.map(|frame| {
            let told = told
                .iter()
                .find(|screen| screen.geometry.name == output.name);
            MonitorCapture {
                monitor: MonitorGeometry {
                    focused: at == in_use,
                    ..output.geometry(Some((frame.width, frame.height)), told)
                },
                frame: Arc::new(frame),
            }
        });
        (output.name.as_str(), screen)
    });
    let captured = those_there(screens)?;
    Ok((captured, Cover::over(link)))
}

type Picture = Result<CaptureFrame, String>;

/// The `screens` there is a picture of. One without is no reason to lose the others, and when there
/// is none at all the first one says why.
fn those_there<'a>(
    screens: impl Iterator<Item = (&'a str, Result<MonitorCapture, String>)>,
) -> Result<Vec<MonitorCapture>, PlatformError> {
    let mut there = Vec::new();
    let mut failed = None;
    for (name, screen) in screens {
        match screen {
            Ok(screen) => there.push(screen),
            Err(reason) => {
                crate::complain!("{name} was not captured: {reason}");
                failed.get_or_insert(PlatformError::CaptureFailed {
                    output: name.into(),
                    reason,
                });
            }
        }
    }
    match failed {
        Some(err) if there.is_empty() => Err(err),
        _ => Ok(there),
    }
}

impl Link {
    /// The output in use, as well as it can be told.
    fn in_use(&self, told: &[Screen]) -> usize {
        told.iter()
            .find(|screen| screen.geometry.focused)
            .and_then(|screen| self.state.named(&screen.geometry.name))
            .or(self.state.in_use)
            .unwrap_or(0)
    }

    fn wanted(&self, which: Which<'_>, told: &[Screen]) -> Result<Vec<usize>, PlatformError> {
        match which {
            Which::Named(name) => Ok(vec![self.state.named(name).ok_or_else(|| not_there(name))?]),
            Which::InUse => Ok(vec![self.in_use(told)]),
            Which::All => {
                let asleep = |at: &usize| {
                    let name = &self.state.outputs[*at].name;
                    told.iter()
                        .any(|screen| screen.asleep && screen.geometry.name == *name)
                };
                let all: Vec<usize> = (0..self.state.outputs.len()).collect();
                let awake: Vec<usize> = all.iter().copied().filter(|at| !asleep(at)).collect();
                Ok(if awake.is_empty() { all } else { awake })
            }
        }
    }

    /// Take a picture of each of `outputs` at once. Those that are there first are made ready while
    /// the others are still to come.
    fn take(
        &mut self,
        outputs: &[usize],
        with_pointer: bool,
    ) -> Result<Vec<(usize, Picture)>, PlatformError> {
        let handle = self.handle();
        for output in outputs {
            self.state.shoot(*output, with_pointer, &handle);
        }
        let none_came = self.first_picture()?;
        let until = Instant::now() + OTHERS_LIMIT;
        let unpacked = |shot: Shot| {
            let late = none_came.as_deref().unwrap_or(TOO_LATE);
            (shot.output, picture(&shot, WHOLE, late))
        };
        thread::scope(|scope| {
            let mut pictures = Vec::new();
            let mut under_way = Vec::new();
            loop {
                let in_time = none_came.is_none()
                    && self.wait(until, |state| {
                        state.shots.iter().flatten().any(Shot::is_over)
                    })?;
                let over =
                    |shot: &mut Option<Shot>| shot.take_if(|shot| shot.is_over() || !in_time);
                let mut done: Vec<Shot> = self.state.shots.iter_mut().filter_map(over).collect();
                if done.iter().any(|shot| shot.stage == Stage::Ready) {
                    done.iter().for_each(|shot| self.state.cover(shot));
                    self.send();
                }
                let last = self.state.shots.iter().all(Option::is_none);
                let mine = if last { done.pop() } else { None };
                for shot in done {
                    under_way.push(scope.spawn(move || unpacked(shot)));
                }
                pictures.extend(mine.map(unpacked));
                if last {
                    break;
                }
            }
            for picture in under_way {
                pictures.push(
                    picture
                        .join()
                        .expect("a picture is unpacked without a panic"),
                );
            }
            pictures.sort_by_key(|(output, _)| *output);
            Ok(pictures)
        })
    }

    /// Wait until one of the pictures asked for is there, or none can be any more. When that takes
    /// too long, the answer is why.
    fn first_picture(&mut self) -> Result<Option<String>, PlatformError> {
        let is_over = |state: &State| state.shots.iter().flatten().all(Shot::is_over);
        let is_there = |state: &State| {
            let mut shots = state.shots.iter().flatten();
            shots.any(|shot| shot.stage == Stage::Ready) || is_over(state)
        };
        let began = Instant::now();
        if self.wait(began + PICTURE_LIMIT, is_there)? {
            return Ok(None);
        }
        let shots = self.state.shots.iter().flatten();
        let awaited = shots.filter(|shot| !shot.is_over());
        let screens: Vec<&str> = awaited
            .map(|shot| self.state.outputs[shot.output].name.as_str())
            .collect();
        let Some(line) = hyprland::permission_line(&screens) else {
            return Ok(Some(TOO_LATE.into()));
        };
        // Its question goes with this connection, so starting over would only bring up another one.
        self.wait(began + PERMISSION_LIMIT, is_there)?;
        // It has kept what was there before the question, and sends it when something changes on
        // the screen. Where nothing does, only a new request brings a picture.
        if !self.wait(Instant::now() + CHANGE_LIMIT, is_over)? {
            let handle = self.handle();
            self.state.shoot_the_rest_again(&handle);
        }
        if self.wait(Instant::now() + OTHERS_LIMIT, is_there)? {
            return Ok(None);
        }
        Ok(Some(format!(
            "Hyprland asks before a program may see the screen. Allow it, or add `{line}` to its \
             configuration and start it again"
        )))
    }

    fn geometries(&self, told: &[Screen]) -> Vec<MonitorGeometry> {
        let in_use = self.in_use(told);
        let outputs = self.state.outputs.iter().enumerate();
        outputs
            .map(|(at, output)| {
                let told = told
                    .iter()
                    .find(|screen| screen.geometry.name == output.name);
                MonitorGeometry {
                    focused: at == in_use,
                    ..output.geometry(None, told)
                }
            })
            .collect()
    }
}

/// What `shot` has inside `rect`, or why it has nothing. That is `late` when it was still to come.
fn picture(shot: &Shot, rect: PhysicalRect, late: &str) -> Picture {
    match (&shot.stage, shot.raw()) {
        (Stage::Failed(reason), _) => Err(reason.clone()),
        (_, Some(raw)) => raw.unpack_rect(rect).map_err(|err| err.to_string()),
        (_, None) => Err(late.into()),
    }
}

const WHOLE: PhysicalRect = PhysicalRect::new(0, 0, u32::MAX, u32::MAX);
const TOO_LATE: &str = "its picture did not come in time (is it asleep?)";

fn not_there(name: &str) -> PlatformError {
    PlatformError::CaptureFailed {
        output: name.into(),
        reason: "it is not connected".into(),
    }
}

/// Every screen there is.
pub fn monitors(told: &[Screen]) -> Vec<MonitorGeometry> {
    match Link::open(told.is_empty()) {
        Ok(link) => link.geometries(told),
        Err(err) => {
            crate::complain!("{err}");
            Vec::new()
        }
    }
}

/// Whether programs that capture over Wayland can do it here: those that know both protocols, and
/// those that only know the older one.
pub fn others_can_capture() -> (bool, bool) {
    Link::open(false).map_or((false, false), |link| {
        (link.state.can_capture(), link.state.screencopy.is_some())
    })
}

/// Follows one part of a screen from one picture to the next, over one connection and with one
/// buffer.
pub struct OutputCapturer {
    name: String,
    with_pointer: bool,
    display_id: i64,
    /// `None` after something went wrong. The next picture then starts over, since the screen may
    /// have been unplugged and be back as another.
    source: Option<Source>,
}

enum Source {
    Wayland(Box<Followed>),
    Kde(Box<kde::KdeCapturer>),
}

impl OutputCapturer {
    pub fn new(name: &str, with_pointer: bool) -> Result<Self, PlatformError> {
        let mut capturer = Self {
            name: name.into(),
            with_pointer,
            display_id: 0,
            source: None,
        };
        capturer.source = Some(capturer.open()?);
        Ok(capturer)
    }

    pub fn display_id(&self) -> i64 {
        self.display_id
    }

    fn open(&mut self) -> Result<Source, PlatformError> {
        let mut link = Link::open(false)?;
        let at = link
            .state
            .named(&self.name)
            .ok_or_else(|| not_there(&self.name))?;
        self.display_id = i64::from(link.state.outputs[at].id);
        if !link.state.can_capture() {
            if !kde::is_kde_session() {
                return Err(PlatformError::UnsupportedCompositor);
            }
            let screens = link.geometries(&[]);
            let name = link.state.outputs[at].name.clone();
            let capturer = kde::KdeCapturer::new(name, screens, self.with_pointer);
            return Ok(Source::Kde(Box::new(capturer)));
        }
        let handle = link.handle();
        link.state.shoot(at, self.with_pointer, &handle);
        Ok(Source::Wayland(Box::new(Followed { link, seen: false })))
    }

    /// What is inside `rect` now, or `None` when nothing has changed on the screen since the last
    /// time.
    pub fn capture_rect(
        &mut self,
        rect: PhysicalRect,
    ) -> Result<Option<CaptureFrame>, PlatformError> {
        let mut source = match self.source.take() {
            Some(source) => source,
            None => self.open()?,
        };
        let captured = match &mut source {
            Source::Wayland(followed) => followed.next(rect).map_err(|err| match err {
                Trouble::Picture(reason) => PlatformError::CaptureFailed {
                    output: self.name.clone(),
                    reason,
                },
                Trouble::Link(err) => err,
            })?,
            Source::Kde(kde) => {
                let screens = || Ok(Link::open(false)?.geometries(&[]));
                Some(kde.capture_rect(rect, screens)?)
            }
        };
        self.source = Some(source);
        Ok(captured)
    }
}

/// The one shot of `link`, taken again and again.
struct Followed {
    link: Link,
    /// There has been a picture already.
    seen: bool,
}

enum Trouble {
    Picture(String),
    Link(PlatformError),
}

impl Followed {
    fn next(&mut self, rect: PhysicalRect) -> Result<Option<CaptureFrame>, Trouble> {
        let over = |state: &State| state.shots.iter().flatten().any(Shot::is_over);
        if over(&self.link.state) {
            let handle = self.link.handle();
            self.link.state.shoot_again(0, &handle);
        }
        if self.seen {
            let until = Instant::now() + CHANGE_LIMIT;
            if !self.link.wait(until, over).map_err(Trouble::Link)? {
                return Ok(None);
            }
        } else if let Some(why) = self.link.first_picture().map_err(Trouble::Link)? {
            return Err(Trouble::Picture(why));
        }
        self.seen = true;
        let shot = self.link.state.shots.iter().flatten().next();
        let frame = shot.map(|shot| picture(shot, rect, TOO_LATE));
        frame.transpose().map_err(Trouble::Picture)
    }
}

#[cfg(test)]
mod tests {
    use veil_core::{LogicalRect, MonitorTransform};

    use super::*;

    fn screen(name: &str) -> MonitorCapture {
        MonitorCapture {
            monitor: MonitorGeometry {
                display_id: 1,
                name: name.into(),
                logical: LogicalRect {
                    x: 0,
                    y: 0,
                    width: 4,
                    height: 2,
                },
                physical_width: 4,
                physical_height: 2,
                scale: 1.0,
                transform: MonitorTransform::Normal,
                focused: false,
                picture: None,
            },
            frame: Arc::new(CaptureFrame::blank(4, 2)),
        }
    }

    #[test]
    fn a_screen_that_cannot_be_read_does_not_take_the_others_away() {
        let broken = |why: &str| Err(why.to_owned());
        let there = those_there(
            [
                ("DP-1", broken("no")),
                ("DP-2", Ok(screen("DP-2"))),
                ("DP-3", broken("neither")),
            ]
            .into_iter(),
        );
        let there = there.unwrap();
        assert_eq!(there.len(), 1);
        assert_eq!(there[0].monitor.name, "DP-2");

        let none = [("DP-1", broken("no")), ("DP-3", broken("neither"))];
        let why = those_there(none.into_iter()).unwrap_err().to_string();
        assert_eq!(why, "DP-1 could not be captured: no");
    }
}
