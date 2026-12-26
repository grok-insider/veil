//! By itself in a program of its own, because nobody else may be drawing a text meanwhile.

use std::sync::Arc;

use rune_text::fonts::system_fonts::blobs::mapped_file_bytes;
use veil_core::{Annotation, CaptureFrame, Document, PhysicalRect, Pt, Rgba8, TextBg};
use veil_export::{measure_text, render_document};

/// A file with every Chinese letter takes thirty megabytes, for as long as the program runs.
#[test]
fn the_fonts_of_the_system_are_let_go_after_a_text() {
    let ground = Arc::new(CaptureFrame::blank(300, 60));
    for words in ["Veil", "\u{1f389}", "\u{8fd9}\u{91cc}", "\u{0645}\u{0631}"] {
        measure_text(words, 20.0, false, None, 1.0);
        assert_eq!(mapped_file_bytes(), 0, "{words:?} was measured");
        let mut doc = Document::new(Arc::clone(&ground), PhysicalRect::new(0, 0, 300, 60));
        doc.push(Annotation::Text {
            pos: Pt::new(10.0, 10.0),
            text: words.into(),
            color: Rgba8::rgb(0, 0, 0),
            size: 20.0,
            bg: TextBg::None,
            mono: false,
            wrap: None,
            extent: None,
        });
        render_document(&doc).unwrap();
        assert_eq!(mapped_file_bytes(), 0, "{words:?} was drawn");
    }
}
