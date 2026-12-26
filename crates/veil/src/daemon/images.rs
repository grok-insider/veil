//! Pictures that come from outside: a file or the clipboard.

use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use veil_core::CaptureFrame;
use veil_platform::clipboard;
use veil_platform::programs::Stop;

use crate::picture::{MOST_PIXELS, decode, read};

pub fn from_file(path: &Path) -> Result<Arc<CaptureFrame>, String> {
    read_up_to(path, MOST_PIXELS)
}

/// Several files that were dropped together, until nobody wants them any more. All of them may be
/// as large as one alone.
pub fn from_files(paths: &[PathBuf], stop: &Stop) -> Vec<Result<Arc<CaptureFrame>, String>> {
    let mut left = MOST_PIXELS;
    let wanted = paths.iter().take_while(|_| !stop.is_called_off());
    wanted
        .map(|path| {
            let image = read_up_to(path, left)?;
            left -= u64::from(image.width) * u64::from(image.height);
            Ok(image)
        })
        .collect()
}

fn read_up_to(path: &Path, pixels: u64) -> Result<Arc<CaptureFrame>, String> {
    let failed = |why: String| format!("could not read {}: {why}", path.display());
    let file = File::open(path).map_err(|err| failed(err.to_string()))?;
    read(BufReader::new(file), pixels).map_err(failed)
}

pub fn from_clipboard(stop: &Stop) -> Result<Arc<CaptureFrame>, String> {
    decode(&clipboard::read_image(stop).map_err(|err| err.to_string())?)
}

#[cfg(test)]
mod tests {
    use veil_core::ImageFormat;

    use super::*;

    /// A PNG in a folder of its own for each test.
    fn png(folder: &Path, name: &str, width: u32, height: u32) -> PathBuf {
        let frame = CaptureFrame::blank(width, height);
        let bytes = veil_export::encode_image(&frame, ImageFormat::Png, 92).unwrap();
        std::fs::create_dir_all(folder).unwrap();
        let path = folder.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn files_that_are_dropped_together_are_read_until_nobody_wants_them() {
        let folder = std::env::temp_dir().join(format!("veil-dropped-{}", std::process::id()));
        let png = |name, width| png(&folder, name, width, 10);
        let small = [png("1.png", 20), folder.join("none"), png("2.png", 30)];
        let read = from_files(&small, &Stop::default());
        let wide = |image: &Result<Arc<CaptureFrame>, String>| image.as_ref().map(|i| i.width).ok();
        assert_eq!(
            read.iter().map(wide).collect::<Vec<_>>(),
            [Some(20), None, Some(30)]
        );

        let stop = Stop::default();
        stop.call_off();
        assert!(from_files(&small, &stop).is_empty());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    /// The head of a file tells how large it is, so nothing of it has to be read for that.
    #[test]
    fn files_that_are_too_large_together_are_left_out() {
        let folder = std::env::temp_dir().join(format!("veil-large-{}", std::process::id()));
        let path = png(&folder, "page.png", 200, 100);
        assert!(read_up_to(&path, 20_000).is_ok());
        let why = read_up_to(&path, 19_999).unwrap_err();
        assert!(why.contains("128 megapixels at once"), "{why}");
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
