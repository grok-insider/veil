//! From a document to a file: draws the capture with its layers, turns, resizes and frames it, and
//! writes it as PNG, WebP or JPEG. The CPU does all of it, without a window or a GPU.

mod area;
mod blend;
mod clean_frame;
mod encode;
mod fill;
mod heal;
mod kept;
mod qr;
mod redact;
mod render;
mod resize;
mod save;
mod shapes;
mod sheet;
mod steps;
mod text;
mod tiles;
mod writing;

use thiserror::Error;

pub use clean_frame::{clean_frame, frame_around};
pub use encode::{encode_image, format_that_fits};
pub use qr::find_qr_codes;
pub use render::{Renderer, render_document, render_document_arc};
pub use resize::resize_frame_high_quality;
pub use save::{claim_name, give_back_name, save_atomic, save_new};
pub use shapes::outlines;
pub use text::{FONT_MONO_MEDIUM, FONT_SEMIBOLD, measure_text};

#[derive(Debug, Error)]
pub enum ExportError {
    #[error("crop region is empty")]
    EmptyCrop,
    #[error(
        "a {format} picture can have at most {longest} pixels on a side, and this one is {width} × {height}"
    )]
    TooLong {
        format: &'static str,
        longest: u32,
        width: u32,
        height: u32,
    },
    #[error("PNG encoding failed: {0}")]
    Png(#[from] png::EncodingError),
    #[error("image encoding failed: {0}")]
    Image(#[from] image::ImageError),
    #[error("could not write {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
}
