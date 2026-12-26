//! What a person has chosen that has nothing to do with one screen. It goes along to another one.

use super::tools::ToolChoices;
use super::view::ViewState;
use super::{SelectionPhase, SelectionSession};
use crate::config::{AudioMode, ExportScale, ImageFormat};
use crate::document::{AspectPreset, CleanFrameStyle, MultiLayout, Tool};

/// The tool in hand and its options, how regions are made, and what the file will be like.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Choices {
    tools: ToolChoices,
    previous_tool: Tool,
    window_snap: bool,
    ruler: bool,
    more_regions: bool,
    aspect: AspectPreset,
    layout: MultiLayout,
    format: ImageFormat,
    jpeg_quality: u8,
    scale: ExportScale,
    frame: (bool, CleanFrameStyle),
    audio: AudioMode,
}

impl SelectionSession {
    pub fn choices(&self) -> Choices {
        Choices {
            tools: self.tools,
            previous_tool: self.previous_tool,
            window_snap: self.window_snap_enabled,
            ruler: self.ruler_active,
            more_regions: self.multi_region_mode,
            aspect: self.aspect_preset,
            layout: self.multi_layout,
            format: self.export_format,
            jpeg_quality: self.jpeg_quality,
            scale: self.export_scale,
            frame: (self.clean_frame, self.clean_frame_style),
            audio: self.record_audio,
        }
    }

    /// Goes on with what was chosen on another screen. Regions and layers stay as they are, and
    /// something that is being drawn or moved is not disturbed.
    pub fn take_over(&mut self, choices: Choices) {
        let working = self.press.is_some()
            && self.crop.is_some()
            && self.phase != SelectionPhase::DraggingNew;
        if working {
            return;
        }
        self.shown.tools = choices.tools;
        self.previous_tool = choices.previous_tool;
        self.window_snap_enabled = choices.window_snap;
        self.ruler_active = choices.ruler;
        self.multi_region_mode = choices.more_regions;
        self.export_format = choices.format;
        self.jpeg_quality = choices.jpeg_quality;
        self.export_scale = choices.scale;
        (self.clean_frame, self.clean_frame_style) = choices.frame;
        self.record_audio = choices.audio;
        self.set_multi_layout(choices.layout);
        // A region that is there or being made has the shape that was asked for before it.
        if self.view.regions.is_empty() && self.press.is_none() {
            self.show(ViewState {
                aspect: choices.aspect,
                ..self.view.clone()
            });
        }
    }
}
