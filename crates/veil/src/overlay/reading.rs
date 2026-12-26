//! Reading the text and the codes in the capture.

use rune::{El, TextEdit, auto_grow, col, row, text, text_input};
use veil_core::document::{Annotation, ImageResize};
use veil_core::{
    Document, ExportScale, ImageFormat, OcrConfig, PhysicalRect, SelectionPhase, SessionAction,
};
use veil_platform::ocr::{self, Reading};
use veil_platform::programs::Stop;

use super::cards::{Card, card, close_button, header};
use super::controls::{mini_pill, rule};
use super::{Copying, OverlayState};
use crate::theme::{self, Palette};

/// Not on the UI thread.
pub fn read_text_in(
    document: &Document,
    config: &OcrConfig,
    stop: &Stop,
) -> Result<Reading, String> {
    let image = veil_export::render_document(&as_read_best(document, config));
    let image = image.map_err(|err| err.to_string())?;
    let png = veil_export::encode_image(&image, ImageFormat::Png, 100);
    ocr::read_text(config, &png.map_err(|err| err.to_string())?, stop)
        .map_err(|err| err.to_string())
}

/// Looks for codes in one capture again and again, as its regions and its layers change.
#[derive(Default)]
pub struct CodeSearch {
    /// What the codes in these regions say when nothing is drawn on them.
    bare: Option<(Vec<PhysicalRect>, Vec<String>)>,
}

impl CodeSearch {
    /// What the codes say that can be seen in `document`. Not on the UI thread.
    pub fn look_through(&mut self, document: &Document) -> Vec<String> {
        let regions = document.all_crops();
        let bare = match self.bare.take() {
            Some((searched, codes)) if searched == regions => codes,
            _ => each_once(
                regions
                    .iter()
                    .flat_map(|region| veil_export::find_qr_codes(&document.source, *region)),
            ),
        };
        let codes = if can_differ(document, !bare.is_empty()) {
            let image = veil_export::render_document(&to_be_read(document));
            let found = image.map(|image| {
                let whole = PhysicalRect::new(0, 0, image.width, image.height);
                veil_export::find_qr_codes(&image, whole)
            });
            // What is covered is not told of by mistake.
            found.unwrap_or_default()
        } else {
            bare.clone()
        };
        self.bare = Some((regions, bare));
        codes
    }
}

/// Whether the layers of `document` can make other codes be seen in it. What is drawn makes none,
/// and hides only one that is there. A picture can bring one along.
fn can_differ(document: &Document, has_codes: bool) -> bool {
    let mut layers = document.layers.iter().filter(|layer| layer.visible);
    layers.any(|layer| has_codes || matches!(layer.annotation, Annotation::Image { .. }))
}

fn each_once(codes: impl Iterator<Item = String>) -> Vec<String> {
    let mut all = Vec::new();
    for code in codes {
        if !all.contains(&code) {
            all.push(code);
        }
    }
    all
}

/// The picture with all its pixels and without a frame around it, whatever the file will be like:
/// small letters are read worse.
fn to_be_read(document: &Document) -> Document {
    Document {
        resize: ImageResize::Original,
        export_scale: ExportScale::Native,
        clean_frame: false,
        ..document.clone()
    }
}

/// That picture as large as the engine of `config` reads it best.
fn as_read_best(document: &Document, config: &OcrConfig) -> Document {
    let times = ocr::enlargement(config, document.source_scale, document.native_pixels());
    Document {
        resize: ImageResize::ScalePercent(100 * times),
        ..to_be_read(document)
    }
}

const WIDTH: f32 = 360.0;

impl OverlayState {
    pub fn trigger_inline_ocr(&mut self) {
        self.commit_inline_text();
        let Some(sess) = &self.session else {
            return;
        };
        if sess.crop.is_none() {
            return;
        }
        self.ocr_drawer_visible = true;
        self.ocr_error = None;
        self.ocr_warning = None;
        self.ocr_copied_flash = false;
        if let Some(read) = self.on_ocr_inline.clone() {
            read(sess.build_document(), self.ocr.ask());
        }
    }

    /// Nothing is copied any more by what is still being read.
    pub fn close_ocr_drawer(&mut self) {
        self.ocr_drawer_visible = false;
        self.ocr_text_edit.focused = false;
        self.ocr.give_up();
    }

    /// Copy the text with what was changed in it, and with its end where that is not shown.
    pub(super) fn copy_read_text(&mut self) {
        self.copy_as_read(format!("{}{}", self.ocr_text_edit.text, self.ocr_rest));
    }

    fn copy_as_read(&mut self, text: String) {
        if !text.is_empty() {
            self.copy_text_keep_open(text, Copying::ReadText);
        }
    }

    pub fn receive_ocr_result(&mut self, asked: &Stop, read: Result<Reading, String>) {
        if !self.ocr.answered(asked) {
            return;
        }
        match read {
            Ok(Reading { text, warning }) => {
                let (shown, rest) = split_for_field(&text);
                self.ocr_text_edit = TextEdit::new(shown);
                self.ocr_rest = rest.to_string();
                self.ocr_warning = warning;
                self.copy_as_read(text);
            }
            Err(reason) => self.ocr_error = Some(reason),
        }
    }

    /// Look for codes in the regions, unless they were looked through as they are now. There is a
    /// button to copy what they say.
    pub(super) fn look_for_codes(&mut self) {
        let Some(session) = &mut self.session else {
            return;
        };
        if !matches!(
            session.phase,
            SelectionPhase::Idle | SelectionPhase::Selected
        ) {
            // Nothing is final before the button is let go.
            return;
        }
        let now = session.has_region().then(|| session.finished_state());
        if now == self.looked_through {
            return;
        }
        self.looked_through = now;
        if self.looked_through.is_none() {
            self.codes.give_up();
            session.detected_qr = None;
            return;
        }
        let (document, asked) = (session.finished(), self.codes.ask());
        if let Some(find) = self.on_find_codes.clone() {
            find(document, asked);
        } else {
            let codes = CodeSearch::default().look_through(&document);
            self.receive_codes(&asked, &codes);
        }
    }

    /// Returns whether that changes what is shown.
    pub fn receive_codes(&mut self, asked: &Stop, codes: &[String]) -> bool {
        let Some(session) = self.session.as_mut().filter(|_| self.codes.answered(asked)) else {
            return false;
        };
        let found = (!codes.is_empty()).then(|| codes.join("\n"));
        let changed = session.detected_qr != found;
        session.detected_qr = found;
        changed
    }

    /// Copy what the codes say. The capture is done with then, unless something is drawn on it.
    pub(super) fn copy_codes(&mut self) -> bool {
        self.take_typed();
        let Some(session) = &self.session else {
            return false;
        };
        let Some(codes) = session.detected_qr.clone() else {
            return false;
        };
        if session.layers.is_empty() {
            self.emit(SessionAction::CopyQr(codes));
        } else {
            let told = format!("Copied {}", first_line(&codes));
            self.copy_text_keep_open(codes, Copying::Telling(told));
        }
        true
    }
}

/// As much of a text as there is room for where something is told.
fn first_line(text: &str) -> String {
    const MOST: usize = 60;
    let line = text.lines().next().unwrap_or_default();
    let mut shown: String = line.chars().take(MOST).collect();
    if shown.len() < text.len() {
        shown.push('…');
    }
    shown
}

/// What of a text can be shown and changed, and the rest of it.
fn split_for_field(text: &str) -> (&str, &str) {
    // The field lays all of its text out with every key.
    const MOST: usize = 32 * 1024;
    if text.len() <= MOST {
        return (text, "");
    }
    text.split_at(text.floor_char_boundary(MOST))
}

pub(super) fn text_card(state: &OverlayState, width: f32, p: Palette) -> El {
    let copied = state.ocr_copied_flash && !state.ocr.is_open() && state.ocr_error.is_none();
    let copied = copied.then(|| {
        row()
            .h(16.0)
            .px(5.0)
            .center()
            .radius(theme::RADIUS_KEYCAP)
            .fill(p.active)
            .role("status")
            .child(text("Copied").font(theme::KEYCAP).color(p.stormlight))
    });
    let header = header(Card::ReadText, &theme::ICON_OCR, "Text", p)
        .children(copied)
        .child(mini_pill(
            "ocr-rerun",
            "Read again",
            "Read the text in the region as it is now",
            false,
            p,
            |s, _| s.trigger_inline_ocr(),
        ))
        .child(mini_pill(
            "ocr-copy-btn",
            "Copy",
            "Copy the text as it is here",
            true,
            p,
            |s, _| s.copy_read_text(),
        ))
        .child(close_button("ocr-close-btn", "Close (Esc)", p, |s| {
            s.close_ocr_drawer();
        }));

    let body = if state.ocr.is_open() {
        let reading = text("Reading the text…")
            .font(theme::LABEL)
            .color(p.ink_muted);
        row().w_full().h(72.0).center().child(reading)
    } else {
        let field = auto_grow(
            text_input(&state.ocr_text_edit, theme::MONO_READOUT)
                .key("ocr-text-input")
                .label("Text that was read")
                .color(p.ink)
                .on_edit(|s: &mut OverlayState| &mut s.ocr_text_edit)
                .on_input_change(|s: &mut OverlayState, _| s.ocr_copied_flash = false),
            4,
            8,
        );
        let problem = state.ocr_error.as_ref().map(|problem| {
            text(problem.as_str())
                .font(theme::NOTE)
                .color(p.danger)
                .wrap()
        });
        let rest = (!state.ocr_rest.is_empty()).then(|| {
            let count = state.ocr_rest.chars().count();
            format!("{count} more characters are not shown here. Copy takes them too.")
        });
        let notes = [state.ocr_warning.clone(), rest].into_iter().flatten();
        col()
            .w_full()
            .padding(8.0)
            .radius(theme::RADIUS_CONTROL)
            .fill(p.well)
            .border(1.0, p.border)
            .children(problem)
            .child(field)
            .children(notes.map(|note| text(note).font(theme::NOTE).color(p.ink_muted).wrap()))
    };

    card(Card::ReadText, p)
        .w(WIDTH.min(width - 16.0))
        .child(header)
        .child(rule(p))
        .child(col().w_full().padding(8.0).child(body))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use veil_core::{CaptureFrame, OcrEngine, PhysicalRect};

    use super::*;

    #[test]
    fn all_pixels_are_read_however_small_the_file_will_be() {
        let frame = Arc::new(CaptureFrame::blank(80, 60));
        let mut document = Document::new(frame, PhysicalRect::new(10, 10, 40, 30));
        document.resize = ImageResize::ScalePercent(50);
        document.export_scale = ExportScale::Half;
        document.clean_frame = true;
        let read = veil_export::render_document(&to_be_read(&document)).unwrap();
        assert_eq!((read.width, read.height), (40, 30));
    }

    #[test]
    fn far_apart_regions_do_not_enlarge_a_whole_screen() {
        let frame = Arc::new(CaptureFrame::blank(2560, 1440));
        let mut doc = Document::new(frame, PhysicalRect::new(0, 0, 40, 30));
        doc.extra_crops.push(PhysicalRect::new(2520, 1410, 40, 30));
        assert_eq!(doc.native_pixels(), 2560 * 1440);
        assert_eq!(
            as_read_best(&doc, &OcrConfig::default()).resize,
            ImageResize::ScalePercent(100)
        );
    }

    #[test]
    fn small_letters_are_enlarged_for_who_reads_them_better_so() {
        let frame = Arc::new(CaptureFrame::blank(2560, 1440));
        let is_enlarged = |engine, scale, (width, height)| {
            let config = OcrConfig {
                engine,
                ..OcrConfig::default()
            };
            let region = PhysicalRect::new(10, 10, width, height);
            let mut document = Document::new(Arc::clone(&frame), region);
            document.source_scale = scale;
            as_read_best(&document, &config).resize == ImageResize::ScalePercent(200)
        };
        let small = (400, 300);
        if cfg!(not(target_os = "windows")) {
            assert!(is_enlarged(OcrEngine::System, 1.0, small));
            assert!(is_enlarged(OcrEngine::System, 1.25, small));
        }
        assert!(!is_enlarged(OcrEngine::System, 1.5, small));
        assert!(!is_enlarged(OcrEngine::System, 2.0, small));
        // It takes long as it is.
        assert!(!is_enlarged(OcrEngine::System, 1.0, (2500, 1400)));
        // What the program of somebody else gets is what the screen has.
        assert!(!is_enlarged(OcrEngine::Command, 1.0, small));
    }
}
