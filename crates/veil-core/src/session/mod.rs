//! What a person does with one frozen monitor: choosing regions, drawing on them, changing it and
//! undoing it, and what comes out in the end. It knows nothing of windows or toolkits.

use std::ops::Deref;
use std::sync::Arc;

use crate::config::{AudioMode, Config, ExportScale, ImageFormat, OnRelease};
use crate::document::{
    Annotation, AspectPreset, CleanFrameStyle, Document, ImageResize, ImageTransform, Layer,
    MultiLayout, RecordKind, Tool,
};
use crate::frame::CaptureFrame;
use crate::geometry::{
    Affine, AnnotationHandle, Handle, LogicalRect, MonitorGeometry, PhysicalRect, Pt, RectF,
    WindowCandidate,
};
use crate::pixel::Rgba8;

mod choices;
mod finished;
mod history;
mod layers;
mod output;
mod pointer;
mod snap;
mod timeline;
mod tools;
mod view;
mod zoom;

pub use choices::Choices;
pub use finished::{Changing, Finished};
use history::History;
use pointer::Press;
pub use pointer::Target;
use snap::Boxes;
pub use timeline::{Timeline, Travel};
use tools::OptionsEdit;
pub use tools::ToolChoices;
pub use view::{Turned, ViewState};
pub use zoom::Zoom;

/// How far the pointer goes, in points, before a press is a drag that makes a region.
pub const MIN_CROP_PT: f32 = 4.0;
/// Hit radius in logical points around resize handles.
pub const HANDLE_HIT_RADIUS: f32 = 9.0;
/// Hit tolerance for selecting an existing annotation with `V`.
pub const ANNOTATION_HIT_TOLERANCE: f32 = 10.0;

#[derive(Clone, Debug, PartialEq)]
pub enum SelectionPhase {
    /// No region selected yet; hovering with crosshair, window snap, and 11x11 loupe.
    Idle,
    /// Dragging out a new region. Until the pointer has gone far enough for one, the phase is still
    /// the one before.
    DraggingNew,
    /// A region is selected; handles, annotations, and floating toolbar are visible.
    Selected,
    /// Resizing or moving the region.
    Adjusting { handle: Handle },
    /// Drawing a new annotation: it is the draft.
    Drawing,
    /// Moving the layer with this id.
    MovingAnnotation { id: u64 },
    /// Resizing it, or aiming an arrow.
    ResizingAnnotation { id: u64, handle: AnnotationHandle },
    /// Swiping across layers with the eraser. Those in `pending` go when the button is let go.
    Erasing { trail: Vec<Pt>, pending: Vec<u64> },
    /// Moving an opened picture that is larger than the screen.
    Panning,
}

/// Exact monitor + position metadata for spawning a floating pin right over its captured region.
#[derive(Clone, Debug)]
pub struct PinTarget {
    pub doc: Document,
    pub monitor_display_id: i64,
    /// How large that screen is.
    pub screen: (f32, f32),
    pub logical_pos: (f32, f32),
    pub scale: f32,
}

/// Terminal or side-effect action emitted by the pure session state machine.
#[derive(Clone, Debug)]
pub enum SessionAction {
    /// Export annotated document to PNG and copy to clipboard, then close overlay.
    CopyPng(Document),
    /// Export annotated document to disk (`save_dir` or CLI `--output`), then close overlay.
    SavePng(Document),
    /// Ask where to save the document and under which name, then close overlay.
    SaveAs(Document),
    /// Open one floating pin overlay at its captured monitor & position.
    Pin(PinTarget),
    /// Open multiple independent floating pins (one per selected region).
    PinMultiple(Vec<PinTarget>),
    /// Upload rendered annotated crop to configured endpoint and copy URL.
    Upload(Document),
    /// Copy decoded QR code text found inside the selection.
    CopyQr(String),
    /// Start live MP4 video or animated GIF recording of the selected region.
    StartRecording {
        rect: PhysicalRect,
        logical_rect: RectF,
        monitor_name: String,
        monitor_display_id: i64,
        monitor_logical: LogicalRect,
        monitor_scale: f32,
        kind: RecordKind,
        audio: AudioMode,
    },
    /// Start live vertical scrolling screenshot capture on the selected region.
    StartScrolling {
        rect: PhysicalRect,
        logical_rect: RectF,
        monitor_name: String,
        monitor_display_id: i64,
        monitor_logical: LogicalRect,
        monitor_scale: f32,
    },
    /// Copy `#RRGGBB` under cursor to clipboard, then close overlay.
    CopyHex(String),
    /// Cancel and close overlay without exporting.
    Cancel,
}

/// A text being typed: where it goes, and which layer it was when it is not a new one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Editing {
    pub pos: Pt,
    /// Where it is seen, and stays: it is moved to stay in its region while it grows.
    pub seen_at: Pt,
    pub layer: Option<u64>,
}

/// What a session shows. Everybody can read it, and only the functions of the session change it:
/// regions, layers and history have to stay in step.
#[derive(Clone, Debug)]
pub struct Shown {
    pub monitor: MonitorGeometry,
    pub frame: Arc<CaptureFrame>,
    pub phase: SelectionPhase,
    /// The region with the handles, in points of the monitor. When it is turned, where it is shown.
    pub crop: Option<RectF>,
    /// The other regions, in the order they were chosen.
    pub extra_crops: Vec<RectF>,
    pub transform: ImageTransform,
    /// How several regions are put together.
    pub multi_layout: MultiLayout,
    /// The size of the file as it was asked for. A custom one is in the shape that the picture has
    /// now.
    pub resize: ImageResize,
    pub aspect_preset: AspectPreset,
    /// The region is what a click took. A second click can take all of the screen.
    pub last_crop_from_snap: bool,
    /// From the bottom to the top, in points of the monitor. How strong a redaction is stays in
    /// pixels of the picture.
    pub layers: Vec<Layer>,
    /// The selected layer.
    pub selected: Option<u64>,
    /// What is being drawn, in points of the monitor.
    pub draft: Option<Annotation>,
    pub editing: Option<Editing>,
    /// The tool in hand and its options, for whatever is drawn next.
    pub tools: ToolChoices,
    /// Goes up whenever a layer looks different or is somewhere else.
    pub annotations_rev: u64,
    /// Goes up when the picture is turned, mirrored, or turned back.
    pub transform_rev: u64,
    /// Goes up whenever a finished layer looks different or is somewhere else. One that is being
    /// dragged is not finished before the button is let go.
    finished_rev: u64,
}

/// One monitor, frozen, with everything a person has done to it.
#[derive(Clone, Debug)]
pub struct SelectionSession {
    shown: Shown,
    /// Where the pointer is, or the nearest place on the picture.
    pub cursor: Option<Pt>,
    pub shift_held: bool,
    pub alt_held: bool,
    /// When `true`, dragging outside the regions adds one instead of replacing them.
    pub multi_region_mode: bool,
    pub window_snap_enabled: bool,
    /// How far up from the window or panel under the pointer the wheel has gone, before there is a
    /// region.
    pub snap_level: usize,
    /// When `true` (or while `alt_held` in `Idle`), displays the 4-way auto pixel ruler.
    pub ruler_active: bool,
    /// Decoded QR payload detected in the current crop (populated lazily by UI/worker).
    pub detected_qr: Option<String>,
    /// The colour the eyedropper took last, to be shown.
    pub picked_color_feedback: Option<(String, Rgba8)>,
    /// Optional export resolution scaling (`Native`, `@1x`, `50%`).
    pub export_scale: ExportScale,
    pub export_format: ImageFormat,
    pub jpeg_quality: u8,
    pub clean_frame: bool,
    pub clean_frame_style: CleanFrameStyle,
    /// A custom size keeps the shape of the picture.
    pub resize_lock_aspect: bool,
    /// Recording audio source preference (for quick Record Video button).
    pub record_audio: AudioMode,
    pub escape_always_cancels: bool,
    on_release: OnRelease,

    /// Where the pointer really is.
    pointer: Pt,
    windows: Vec<WindowCandidate>,
    boxes: Option<Boxes>,
    view: ViewState,
    /// The layers in pixels of the picture as it is turned now. They are what is exported, and what
    /// is shown is made from them, so nothing drifts when the view changes.
    kept: Vec<Layer>,
    /// The boxes around what each of them draws, in points of the monitor.
    bounds: Vec<RectF>,
    /// From those pixels to points on the monitor.
    to_view: Affine,
    /// How many pixels a point of the tools is. A line of 3 points is as thick in the file whatever
    /// the zoom was when it was drawn.
    unit: f32,
    /// Where an opened picture is when it is not zoomed.
    home: Option<RectF>,
    next_layer_id: u64,
    /// Steps are counted from the layer with this id.
    step_series_from: u64,
    history: History,
    /// The history of all screens, and the number of this one in it.
    shared: Option<(Timeline, usize)>,
    press: Option<Press>,
    /// The space bar is held: what is being drawn moves with the pointer.
    holding: bool,
    previous_tool: Tool,
    options_edit: Option<OptionsEdit>,
    /// Where a new text is being typed, in pixels of the picture.
    typing_at: Pt,
}

impl Deref for SelectionSession {
    type Target = Shown;

    fn deref(&self) -> &Shown {
        &self.shown
    }
}

impl SelectionSession {
    pub fn new(monitor: MonitorGeometry, frame: Arc<CaptureFrame>, config: &Config) -> Self {
        let to_view = monitor.to_pixels().back();
        Self {
            unit: zoom::pixels_per_tool_point(&monitor),
            home: monitor.picture,
            shown: Shown {
                monitor,
                frame,
                phase: SelectionPhase::Idle,
                crop: None,
                extra_crops: Vec::new(),
                transform: ImageTransform::IDENTITY,
                multi_layout: MultiLayout::Spatial,
                resize: ImageResize::Original,
                aspect_preset: AspectPreset::Free,
                last_crop_from_snap: false,
                layers: Vec::new(),
                selected: None,
                draft: None,
                editing: None,
                tools: ToolChoices::from_config(config),
                annotations_rev: 0,
                transform_rev: 0,
                finished_rev: 0,
            },
            cursor: None,
            shift_held: false,
            alt_held: false,
            multi_region_mode: false,
            window_snap_enabled: config.capture.window_snap,
            snap_level: 0,
            ruler_active: false,
            detected_qr: None,
            picked_color_feedback: None,
            export_scale: config.general.export_scale,
            export_format: config.general.format,
            jpeg_quality: config.general.jpeg_quality,
            clean_frame: config.appearance.clean_frame,
            clean_frame_style: config.appearance.clean_frame_style(),
            resize_lock_aspect: true,
            record_audio: config.record.audio,
            escape_always_cancels: config.general.escape_always_cancels,
            on_release: config.capture.on_release,
            pointer: Pt::default(),
            windows: Vec::new(),
            boxes: None,
            view: ViewState::default(),
            kept: Vec::new(),
            bounds: Vec::new(),
            to_view,
            next_layer_id: 1,
            step_series_from: 1,
            history: History::default(),
            shared: None,
            press: None,
            holding: false,
            previous_tool: Tool::Select,
            options_edit: None,
            typing_at: Pt::default(),
        }
    }
}

#[cfg(test)]
mod tests;
