//! Pictures brought in from outside, to be put on the capture.

use std::path::PathBuf;
use std::sync::Arc;

use rune::{El, row, text};
use veil_core::CaptureFrame;
use veil_core::geometry::Pt;
use veil_platform::programs::Stop;

use super::controls::keycap;
use super::{OverlayState, lifted};
use crate::theme::{self, Palette};

/// Where a picture to be put on the capture comes from.
#[derive(Clone, Debug, PartialEq)]
pub enum PasteFrom {
    Clipboard,
    Files(Vec<PathBuf>),
}

impl OverlayState {
    /// Put `frame` on the capture, around `at` or in the middle of the region.
    fn insert_image_layer(&mut self, frame: Arc<CaptureFrame>, at: Option<Pt>) {
        if let Some(session) = &mut self.session
            && session.paste_image_layer(frame, at)
        {
            self.follow_session();
            self.layers_panel_open = true;
        }
    }

    /// Put pictures on the capture, around `at` or in the middle of the region, once they are read.
    pub fn paste(&mut self, from: PasteFrom, at: Option<Pt>) {
        self.hush();
        self.paste_at = at;
        if let Some(ask) = self.on_paste_image.clone() {
            ask(from, self.pasting.ask());
        }
    }

    pub fn receive_paste(&mut self, asked: &Stop, images: Vec<Result<Arc<CaptureFrame>, String>>) {
        if !self.pasting.answered(asked) {
            return;
        }
        let mut at = self.paste_at.take();
        for image in images {
            match image {
                Ok(frame) => self.insert_image_layer(frame, at),
                Err(reason) => self.trouble = Some(format!("Could not paste: {reason}")),
            }
            at = at.map(|at| Pt::new(at.x + 16.0, at.y + 16.0));
        }
    }

    pub fn receive_ditox_image(&mut self, asked: &Stop, image: Result<Arc<CaptureFrame>, String>) {
        if !self.ditox.answered(asked) {
            return;
        }
        match image {
            Ok(frame) => {
                // From now on the keys are for the image on the capture.
                self.ditox_marked = None;
                self.insert_image_layer(frame, None);
            }
            Err(reason) => self.ditox_error = Some(reason),
        }
    }
}

/// What is waited for, what went wrong or what was done, at the top of the screen.
pub(super) fn note(state: &OverlayState, p: Palette) -> Option<El> {
    // Most of the time the image is there before anybody could read this.
    const SHOWN_AFTER: f32 = 0.3;
    let waits = state.pasting.is_open();
    let (said, colour, key) = match (&state.trouble, &state.said) {
        (Some(trouble), _) => (trouble.as_str(), p.danger, Some("Esc")),
        _ if waits => ("Reading the image…", p.ink, Some("Esc to stop")),
        (None, Some(said)) => (said.as_str(), p.ink, None),
        (None, None) => return None,
    };
    let mut pill = lifted(
        row()
            .key("overlay-note")
            .role("status")
            .label(said)
            .max_w(520.0)
            .px(10.0)
            .py(7.0)
            .gap(8.0)
            .center_y()
            .radius(theme::RADIUS_BAR)
            .fill(p.surface)
            .border(1.0, p.border)
            .child(
                text(said)
                    .font(theme::LABEL)
                    .color(colour)
                    .wrap()
                    .shrink()
                    .min_w(0.0),
            )
            .children(key.map(|key| keycap(key, p))),
        p,
    );
    if state.trouble.is_none() && waits {
        pill = pill.enter_in_instant().enter_delay(SHOWN_AFTER);
    }
    Some(
        row()
            .key("note-room")
            .pin(Some(0.0), Some(24.0), Some(0.0), None)
            .center()
            .child(pill),
    )
}
