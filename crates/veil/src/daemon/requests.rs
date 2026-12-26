//! What is asked of Veil: by the other `veil` commands, from the tray and with the shortcuts.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use veil_core::{AudioMode, CaptureFrame, RecordKind};
use veil_ipc::{CaptureRequest, CaptureTarget, RecordRequest, Request, Response};

use super::actions::{format_of, name_of};
use super::live::{Area, Before};
use super::outcome::{Outcome, answer};
use super::recording::{Recording, kind_named};
use super::{Daemon, background, images, windows};

impl Daemon {
    /// Do what `request` asks and answer how it went. What goes wrong is told on screen too:
    /// whoever pressed a shortcut has no terminal to read it in. `is_own` says that this process was
    /// started for it. It may do things for other commands as well, for which it does not fail.
    pub fn answer(self: &Arc<Self>, request: Request, is_own: bool) -> Response {
        // Nobody leaves until this is seen to. Whoever was leaving already does not wait for it.
        let _work = self.work();
        let is_over = self.errand.is_some() && self.stay().is_none();
        if is_over || self.leaving.load(Ordering::SeqCst) {
            return self.answer_leaving(&request);
        }
        self.refresh_config();
        let what = what_failed(&request);
        self.attend(request, is_own)
            .unwrap_or_else(|reason| self.failed(is_own, what, reason))
    }

    /// The same once Veil leaves. It does nothing new, and still says how what it was doing ends.
    fn answer_leaving(self: &Arc<Self>, request: &Request) -> Response {
        let left = self.live.left();
        match request {
            Request::Ping => Response::Pong,
            Request::Status => Response::Status(self.status().into()),
            Request::Shutdown | Request::GiveWay => Response::Accepted,
            Request::StepAside => {
                self.step_aside();
                Response::Status(self.status().into())
            }
            Request::StepBack => {
                self.step_back(None);
                Response::Accepted
            }
            // They have come to end it, and not to begin another one.
            Request::Record(_) | Request::StopRecord if left.recording.is_some() => {
                left.recording.map_or(Response::Closing, |ends| ends.wait())
            }
            Request::ScrollCapture { .. } if left.was_scrolling => Response::Cancelled,
            _ => Response::Closing,
        }
    }

    /// An error inside a response is not told on screen, or has been already.
    fn attend(self: &Arc<Self>, request: Request, is_own: bool) -> Result<Response, String> {
        match request {
            Request::Ping => return Ok(Response::Pong),
            Request::Status => return Ok(Response::Status(self.status().into())),
            // These stay for as long as somebody likes, and whoever waits for this process would
            // have to wait for that.
            Request::Pin { .. } | Request::PinClipboard | Request::Settings
                if self.is_awaited && !is_own =>
            {
                return Ok(Response::Declined);
            }
            Request::Capture(request) => {
                let request = CaptureRequest { is_own, ..request };
                self.check_name(request.output_path.as_deref())?;
                return if request.target == CaptureTarget::Region {
                    self.choose_region(request)
                } else {
                    self.capture_now(&request)
                };
            }
            Request::Pin { path } => self.pin(images::from_file(&path)?, is_own),
            Request::PinClipboard => match self.copied_image(is_own)? {
                Some(image) => self.pin(image, is_own),
                None => return Ok(Response::Cancelled),
            },
            Request::CloseAllPins => self.close_pins(),
            Request::RestorePins => self.restore_pins(),
            Request::Edit { path: Some(path) } => {
                return self.edit(images::from_file(&path)?, is_own);
            }
            Request::Edit { path: None } => {
                return match self.copied_image(is_own)? {
                    Some(image) => self.edit(image, is_own),
                    None => Ok(Response::Cancelled),
                };
            }
            Request::Record(request) => {
                if let Some(outcome) = self.end_or_call_off_recording() {
                    return Ok(outcome.wait());
                }
                if self.screens.is_covering() || self.screens.is_asking() {
                    return Ok(self.already_open(is_own));
                }
                let waits = request.wait;
                let area = Area::of(&request.target)?;
                let request = RecordRequest { is_own, ..request };
                let wanted = to_record(request, self.config.get().record.audio)?;
                return Ok(answer(self.record(area, wanted)?, waits));
            }
            Request::StopRecord => {
                let outcome = self.end_or_call_off_recording();
                return Ok(outcome.ok_or("nothing is being recorded")?.wait());
            }
            Request::ScrollCapture { cancel: true, .. } => {
                if !self.cancel_or_call_off_scroll() {
                    return Err("there is no scrolling capture under way".into());
                }
            }
            Request::ScrollCapture {
                output_path, wait, ..
            } => {
                self.check_name(output_path.as_deref())?;
                if output_path.is_some() && self.scrolls_to_stdout() {
                    let command = "the command that began it";
                    return Err(format!(
                        "the picture goes to the standard output of {command}"
                    ));
                }
                if let Some(outcome) = self.finish_or_call_off_scroll(output_path.clone()) {
                    return Ok(outcome.wait());
                }
                if self.screens.is_covering() || self.screens.is_asking() {
                    return Ok(self.already_open(is_own));
                }
                let to = CaptureRequest {
                    output_path,
                    is_own,
                    ..CaptureRequest::default()
                };
                return Ok(answer(self.scroll(Area::screen_in_use()?, to)?, wait));
            }
            Request::Trim { path } => windows::start_trimmer(path.as_deref())?,
            Request::Settings => self.show_settings(),
            Request::StepAside => {
                self.step_aside();
                return Ok(Response::Status(self.status().into()));
            }
            Request::StepBack => self.step_back(None),
            Request::GiveWay if self.errand.is_none() => {
                return Ok(Response::Error {
                    message: "the Veil daemon is already running".into(),
                });
            }
            // These two go after the answer, which has to arrive first.
            Request::GiveWay => {
                let daemon = Arc::clone(self);
                background(move || {
                    // Nobody will be able to ask for either of them any more.
                    daemon.restore_pins();
                    daemon.show_how_to_end();
                    daemon.leave_place();
                });
            }
            Request::Shutdown => {
                let daemon = Arc::clone(self);
                background(move || daemon.quit());
            }
        }
        Ok(Response::Accepted)
    }

    /// The image in the clipboard, which the program it was copied in may take long to give. `None`
    /// when whoever asked for it has given up.
    fn copied_image(self: &Arc<Self>, is_own: bool) -> Result<Option<Arc<CaptureFrame>>, String> {
        let stop = self.last_call.part();
        let read = self.patiently("Reading the clipboard…", &stop, is_own, || {
            images::from_clipboard(&stop)
        });
        if stop.is_called_off() {
            return Ok(None);
        }
        read.map(Some)
    }

    /// End the recording under way, or the countdown to it, which is then all there was to do.
    /// `None` when there is neither.
    fn end_or_call_off_recording(self: &Arc<Self>) -> Option<Arc<Outcome>> {
        if self.live.call_off(Some(Before::Recording)) {
            return Some(Outcome::of(Response::Accepted));
        }
        self.stop_recording()
    }

    /// The same for a scrolling capture, whose picture goes to `name` when there is one.
    fn finish_or_call_off_scroll(self: &Arc<Self>, name: Option<PathBuf>) -> Option<Arc<Outcome>> {
        if self.live.call_off(Some(Before::Scrolling)) {
            return Some(Outcome::of(Response::Accepted));
        }
        self.finish_scroll(name, None)
    }

    pub fn cancel_or_call_off_scroll(self: &Arc<Self>) -> bool {
        self.live.call_off(Some(Before::Scrolling)) || self.cancel_scroll()
    }

    /// End whatever goes on for a while. `false` when there is nothing.
    pub fn end_what_goes_on(self: &Arc<Self>) -> bool {
        self.end_or_call_off_recording()
            .or_else(|| self.finish_or_call_off_scroll(None))
            .is_some()
    }

    /// Better to find out that an image cannot be written before taking it.
    fn check_name(&self, asked: Option<&Path>) -> Result<(), String> {
        let usual = self.config.get().general.format;
        asked.map_or(Ok(()), |path| format_of(path, usual).map(drop))
    }
}

/// The title over the reason `request` could not be done.
fn what_failed(request: &Request) -> &'static str {
    match request {
        Request::Capture(_) => "Capture failed",
        Request::Pin { .. } | Request::PinClipboard => "Could not pin",
        Request::Edit { .. } => "Could not edit",
        Request::Record(_) => "Recording failed",
        Request::StopRecord => "Nothing to stop",
        Request::ScrollCapture { cancel: true, .. } => "Nothing to cancel",
        Request::ScrollCapture { .. } => "Scrolling capture failed",
        Request::Trim { .. } => "Could not open the trimmer",
        _ => "Veil",
    }
}

/// The recording `request` describes. The name of the file decides its kind, and `usual_audio` is
/// what it sounds like unless it says so.
fn to_record(request: RecordRequest, usual_audio: AudioMode) -> Result<Recording, String> {
    let gif = request.kind.eq_ignore_ascii_case("gif");
    let kind = match request
        .output_path
        .as_deref()
        .map(|path| (path, kind_named(path)))
    {
        None if gif => RecordKind::Gif,
        None => RecordKind::Video,
        Some((_, Some(RecordKind::Video))) if gif => {
            return Err("a GIF needs a name that ends in .gif".into());
        }
        Some((_, Some(kind))) => kind,
        Some((path, None)) => {
            let name = name_of(path);
            return Err(format!(
                "a recording is a .mp4 or a .gif file, and {name:?} is neither"
            ));
        }
    };
    let audio = request
        .audio
        .as_deref()
        .map_or(Ok(usual_audio), audio_named)?;
    Ok(Recording {
        kind,
        audio,
        fps: request.fps,
        output: request.output_path,
        countdown: request.delay_ms.map(Duration::from_millis),
        is_own: request.is_own,
    })
}

fn audio_named(name: &str) -> Result<AudioMode, String> {
    match name.trim().to_ascii_lowercase().as_str() {
        "none" | "mute" | "off" => Ok(AudioMode::None),
        "system" | "sys" | "desktop" => Ok(AudioMode::System),
        "mic" | "input" => Ok(AudioMode::Mic),
        "both" | "all" => Ok(AudioMode::Both),
        _ => Err(format!(
            "no audio source is called {name:?}: use none, system, mic or both"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(
        kind: &str,
        output: Option<&str>,
        audio: Option<&str>,
    ) -> Result<(RecordKind, AudioMode), String> {
        let request = RecordRequest {
            kind: kind.into(),
            audio: audio.map(Into::into),
            output_path: output.map(Into::into),
            ..RecordRequest::default()
        };
        to_record(request, AudioMode::System).map(|recording| (recording.kind, recording.audio))
    }

    #[test]
    fn the_name_of_a_recording_decides_what_it_is() {
        let (video, gif, usual) = (RecordKind::Video, RecordKind::Gif, AudioMode::System);
        assert_eq!(asked("video", None, None), Ok((video, usual)));
        assert_eq!(asked("", None, Some("off")), Ok((video, AudioMode::None)));
        assert_eq!(asked("gif", None, None), Ok((gif, usual)));
        assert_eq!(asked("video", Some("/a/b.gif"), None), Ok((gif, usual)));
        assert_eq!(asked("video", Some("/a/b.MP4"), None), Ok((video, usual)));
        assert_eq!(asked("gif", Some("b.gif"), None), Ok((gif, usual)));
        assert!(asked("gif", Some("b.mp4"), None).is_err());
        assert!(asked("video", Some("b.webm"), None).is_err());
        assert!(asked("video", Some("b"), None).is_err());
        assert!(asked("video", None, Some("loud")).is_err());
    }
}
