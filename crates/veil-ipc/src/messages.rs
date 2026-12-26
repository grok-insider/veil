//! What is said over the connection. Fields missing from a message take their default, so a
//! command and a daemon of different versions still understand each other.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use veil_core::{AudioMode, LogicalRect, OnRelease, PhysicalRect};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureTarget {
    #[default]
    Region,
    Screen,
    Window,
    Last,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CaptureRequest {
    pub target: CaptureTarget,
    pub delay_ms: u64,
    pub output_path: Option<PathBuf>,
    /// Write it as a PNG to the standard output of the process that does it.
    pub stdout: bool,
    /// The process that asks writes it there, from `output_path`, which is a file of its own.
    /// Nobody else is told about that one.
    pub handed_on: bool,
    /// What to do with the capture, over what the configuration says.
    pub on_release: Option<OnRelease>,
    /// Answer once it has gone where it goes, however long someone takes to choose it.
    pub wait: bool,
    /// The process that does it was started for it, and tells how it went by how it ends.
    #[serde(skip)]
    pub is_own: bool,
}

impl CaptureRequest {
    /// Whether whoever asks is after what comes out of it, and not only after the frozen screens.
    pub fn wants_result(&self) -> bool {
        self.on_release == Some(OnRelease::Copy) || self.wants_file()
    }

    /// Whether nothing will do but a picture in a file, or on the standard output.
    pub fn wants_file(&self) -> bool {
        self.on_release == Some(OnRelease::Save) || self.has_place()
    }

    /// Whether it says where the picture goes.
    pub fn has_place(&self) -> bool {
        self.output_path.is_some() || self.stdout
    }

    /// Whether it goes to the standard output, of this process or of the one that asks.
    pub fn is_printed(&self) -> bool {
        self.stdout || self.handed_on
    }
}

/// What to record.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordTarget {
    /// The screen in use.
    #[default]
    Screen,
    /// The screen with this name.
    Named(String),
    /// The same region as last time.
    Last,
    /// In points, as the screens are arranged.
    Region(LogicalRect),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecordRequest {
    /// `"video"` or `"gif"`.
    pub kind: String,
    /// `"none"`, `"system"`, `"mic"`, or `"both"`.
    pub audio: Option<String>,
    pub fps: Option<u32>,
    pub output_path: Option<PathBuf>,
    pub target: RecordTarget,
    /// How long to count down first, over what the configuration says.
    pub delay_ms: Option<u64>,
    /// Answer once the file is there, and not as soon as it has begun.
    pub wait: bool,
    /// As in a [`CaptureRequest`].
    #[serde(skip)]
    pub is_own: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Request {
    Ping,
    Capture(CaptureRequest),
    Pin {
        path: PathBuf,
    },
    PinClipboard,
    CloseAllPins,
    RestorePins,
    Edit {
        path: Option<PathBuf>,
    },
    /// Begin a recording, or end the one under way, which is answered once its file is there.
    Record(RecordRequest),
    /// End the recording under way, and answer once its file is there.
    StopRecord,
    Trim {
        #[serde(default)]
        path: Option<PathBuf>,
    },
    /// Begin a scrolling capture, or finish the one under way, which is answered once the picture
    /// has gone where it goes.
    ScrollCapture {
        #[serde(default)]
        output_path: Option<PathBuf>,
        /// Throw away the one under way instead.
        #[serde(default)]
        cancel: bool,
        /// Answer once the picture has gone where it goes, and not as soon as it has begun.
        #[serde(default)]
        wait: bool,
    },
    Settings,
    Status,
    /// Leave the screen for a moment, for another process to take a picture of it. The answer is
    /// the status, which tells whether somebody is choosing.
    StepAside,
    /// That picture is taken.
    StepBack,
    /// Leave the daemon's place to one that will be resident. Only one that is not does it.
    GiveWay,
    Shutdown,
}

impl Request {
    /// Whether whoever asks is left with nothing when it is cancelled.
    pub fn wants_result(&self) -> bool {
        match self {
            Self::Capture(request) => request.wants_result(),
            Self::Record(_) | Self::ScrollCapture { cancel: false, .. } => true,
            _ => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Response {
    Pong,
    Accepted,
    /// Done, and this is the file.
    Saved {
        path: PathBuf,
    },
    /// Whoever was to choose it left it.
    Cancelled,
    Status(Box<StatusReport>),
    /// Veil is ending, and it has not been done. Somebody else has to do it.
    Closing,
    /// This Veil is there for something else, and is gone once that is done. Whoever asks can do it
    /// at once.
    Declined,
    Error {
        message: String,
    },
}

/// What the daemon is doing and how it has been doing.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StatusReport {
    pub version: String,
    pub pid: u32,
    pub uptime_secs: u64,
    /// A capture is under way or its overlay is open.
    pub busy: bool,
    /// The overlay is open and takes the pointer and the keyboard.
    pub choosing: bool,
    /// What is being recorded.
    pub recording: Option<RecordingReport>,
    /// A recording is over, and being turned into the file it was to be.
    pub saving: bool,
    /// A scrolling capture is under way.
    pub scrolling: bool,
    /// Screens the overlay can cover.
    pub overlays: usize,
    pub pins: usize,
    /// Memory it has for itself, without what it shares with other programs.
    pub memory_kb: u64,
    pub last_capture: Option<CaptureTimes>,
    pub last_saved: Option<PathBuf>,
    /// What is wrong with `config.toml`.
    pub config_problems: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecordingReport {
    /// `"video"` or `"gif"`.
    pub kind: String,
    pub audio: AudioMode,
    /// The name of the screen.
    pub screen: String,
    /// The part of it, in pixels.
    pub region: PhysicalRect,
    /// When it began, in seconds since 1970.
    pub since: u64,
    /// The file it is going to be.
    pub output_path: PathBuf,
    /// What is wrong with it.
    pub problem: Option<String>,
}

/// How long the last region capture took, from the request.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CaptureTimes {
    pub screens: usize,
    /// Until every screen was read.
    pub read_ms: u32,
    /// Until the frozen screens were showing.
    pub shown_ms: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn older_messages_are_still_understood() {
        let request =
            r#"{"cmd":"capture","target":"last","delay_ms":0,"output_path":null,"stdout":false}"#;
        let expected = CaptureRequest {
            target: CaptureTarget::Last,
            ..Default::default()
        };
        assert_eq!(
            serde_json::from_str::<Request>(request).unwrap(),
            Request::Capture(expected)
        );
        assert_eq!(
            serde_json::from_str::<Request>(r#"{"cmd":"record"}"#).unwrap(),
            Request::Record(RecordRequest::default())
        );
        let record = r#"{"cmd":"record","kind":"gif","target":{"named":"DP-1"},"delay_ms":0}"#;
        let expected = RecordRequest {
            kind: "gif".into(),
            target: RecordTarget::Named("DP-1".into()),
            delay_ms: Some(0),
            ..Default::default()
        };
        assert_eq!(
            serde_json::from_str::<Request>(record).unwrap(),
            Request::Record(expected)
        );
        let scroll = r#"{"cmd":"scroll_capture","output_path":null}"#;
        let expected = Request::ScrollCapture {
            output_path: None,
            cancel: false,
            wait: false,
        };
        assert_eq!(serde_json::from_str::<Request>(scroll).unwrap(), expected);
        let status = r#"{"status":"status","overlays":4,"busy":true}"#;
        let expected = StatusReport {
            overlays: 4,
            busy: true,
            ..Default::default()
        };
        assert_eq!(
            serde_json::from_str::<Response>(status).unwrap(),
            Response::Status(expected.into())
        );
    }

    #[test]
    fn whoever_is_left_with_nothing_is_told() {
        let capture = |on_release| {
            Request::Capture(CaptureRequest {
                on_release,
                ..CaptureRequest::default()
            })
        };
        let scroll = |cancel| Request::ScrollCapture {
            output_path: None,
            cancel,
            wait: false,
        };
        assert!(capture(Some(OnRelease::Save)).wants_result());
        assert!(!capture(Some(OnRelease::Edit)).wants_result());
        assert!(!capture(None).wants_result());
        assert!(Request::Record(RecordRequest::default()).wants_result());
        assert!(scroll(false).wants_result() && !scroll(true).wants_result());
        assert!(!Request::PinClipboard.wants_result());
    }

    #[test]
    fn a_picture_in_the_clipboard_is_no_file() {
        let asked = |on_release, stdout| CaptureRequest {
            on_release,
            stdout,
            ..CaptureRequest::default()
        };
        assert!(!asked(Some(OnRelease::Copy), false).wants_file());
        assert!(asked(Some(OnRelease::Copy), true).wants_file());
        assert!(asked(Some(OnRelease::Save), false).wants_file());
        assert!(!asked(Some(OnRelease::Save), false).has_place());
    }

    #[test]
    fn nobody_can_ask_in_the_name_of_the_process_itself() {
        let request = r#"{"cmd":"capture","is_own":true}"#;
        let asked = serde_json::from_str::<Request>(request).unwrap();
        assert_eq!(asked, Request::Capture(CaptureRequest::default()));
        let own = Request::Capture(CaptureRequest {
            is_own: true,
            ..CaptureRequest::default()
        });
        assert!(!serde_json::to_string(&own).unwrap().contains("is_own"));
    }

    #[test]
    fn newer_messages_are_still_understood() {
        let request = r#"{"cmd":"capture","target":"screen","from_the_future":[1,2]}"#;
        let expected = CaptureRequest {
            target: CaptureTarget::Screen,
            ..Default::default()
        };
        assert_eq!(
            serde_json::from_str::<Request>(request).unwrap(),
            Request::Capture(expected)
        );
    }
}
