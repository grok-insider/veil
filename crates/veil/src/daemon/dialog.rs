//! Asking under which name a picture is to be saved, with the dialog of the desktop.

use std::ffi::OsStr;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};
use std::time::Duration;

use chrono::Local;
use rune::{FileDialogOptions, FileDialogs, SaveFileChoice};
use veil_core::filename::numbered;
use veil_core::{Config, ImageFormat};

/// The name somebody chose, or `None` when they would rather have none. It waits for them as long
/// as that is `wanted`: not on the UI thread.
pub fn ask_where(
    config: &Config,
    usual: ImageFormat,
    wanted: impl Fn() -> bool,
) -> Result<Option<PathBuf>, String> {
    let formats = with_first(usual);
    let path = config.next_save_path(&veil_platform::folders(), Local::now(), usual);
    let suggested = path.file_name().unwrap_or_default();
    let mut options = FileDialogOptions {
        title: "Save the picture".into(),
        directory: path
            .ancestors()
            .skip(1)
            .find(|folder| folder.is_dir())
            .map(Path::to_path_buf),
        file_name: Some(suggested.to_string_lossy().into_owned()),
        ..FileDialogOptions::default()
    };
    for format in formats {
        let extensions: &[&str] = match format {
            ImageFormat::Jpeg => &["jpg", "jpeg"],
            ImageFormat::Png | ImageFormat::Webp => &[format.extension()],
        };
        options = options.filter(format.label(), extensions);
    }
    match wait_for(FileDialogs::native().save_with_filter(options), wanted) {
        Some(Ok(Some(choice))) => Ok(Some(named(choice, suggested, formats))),
        Some(Ok(None)) | None => Ok(None),
        Some(Err(err)) => Err(err.to_string()),
    }
}

/// All formats, in the order in which the dialog has them.
fn with_first(usual: ImageFormat) -> [ImageFormat; 3] {
    let mut formats = [ImageFormat::Png, ImageFormat::Webp, ImageFormat::Jpeg];
    formats.sort_by_key(|format| *format != usual);
    formats
}

/// What the file is called. The format is the one in a name that somebody typed. A name that says
/// none, or that is still the one `suggested`, gets the extension of the filter. That makes it
/// another name than the dialog has asked about, so it is never one that is taken.
fn named(choice: SaveFileChoice, suggested: &OsStr, formats: [ImageFormat; 3]) -> PathBuf {
    let filter = choice.filter_index.and_then(|at| formats.get(at)).copied();
    let is_typed = choice.path.file_name() != Some(suggested);
    let path = match ImageFormat::from_path(&choice.path) {
        Some(said) if is_typed || filter.is_none_or(|filter| filter == said) => return choice.path,
        Some(_) => choice.path.with_extension(""),
        None => choice.path,
    };
    let mut name = path.into_os_string();
    name.push(".");
    name.push(filter.unwrap_or(formats[0]).extension());
    let path = PathBuf::from(name);
    let free = (1..100)
        .map(|n| numbered(&path, n))
        .find(|path| !path.exists());
    free.unwrap_or(path)
}

struct Unpark(Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

/// What comes of `future`, or `None` when that is not `wanted` any more.
fn wait_for<T>(future: impl Future<Output = T>, wanted: impl Fn() -> bool) -> Option<T> {
    const EVERY: Duration = Duration::from_millis(250);
    let waker = Waker::from(Arc::new(Unpark(thread::current())));
    let mut future = pin!(future);
    while wanted() {
        if let Poll::Ready(done) = future.as_mut().poll(&mut Context::from_waker(&waker)) {
            return Some(done);
        }
        thread::park_timeout(EVERY);
    }
    None
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::fs;

    use super::*;

    fn chosen(path: &Path, filter_index: Option<usize>) -> SaveFileChoice {
        SaveFileChoice {
            path: path.to_path_buf(),
            filter_index,
        }
    }

    #[test]
    fn the_format_that_is_set_comes_first() {
        use ImageFormat::{Jpeg, Png, Webp};
        assert_eq!(with_first(Png), [Png, Webp, Jpeg]);
        assert_eq!(with_first(Webp), [Webp, Png, Jpeg]);
        assert_eq!(with_first(Jpeg), [Jpeg, Png, Webp]);
    }

    #[test]
    fn a_name_without_a_format_gets_one_and_is_never_that_of_another_file() {
        let folder = std::env::temp_dir().join(format!("veil-named-{}", std::process::id()));
        fs::create_dir(&folder).unwrap();
        let formats = with_first(ImageFormat::Webp);
        let of = |name: &str, filter| {
            let choice = chosen(&folder.join(name), filter);
            let path = named(choice, OsStr::new("shot 1.5.webp"), formats);
            assert_eq!(path.parent(), Some(folder.as_path()));
            path.file_name().unwrap().to_str().unwrap().to_string()
        };
        // The dialog has asked whether that one may be replaced.
        fs::write(folder.join("a.PNG"), b"").unwrap();
        assert_eq!(of("a.PNG", Some(0)), "a.PNG");
        assert_eq!(of("a", None), "a.webp");
        assert_eq!(of("a", Some(2)), "a.jpg");
        assert_eq!(of("v1.2", Some(7)), "v1.2.webp");
        fs::write(folder.join("a.webp"), b"").unwrap();
        assert_eq!(of("a", Some(0)), "a (2).webp");

        // Only the filter was changed, in a dialog that leaves the name as it is.
        assert_eq!(of("shot 1.5.webp", Some(1)), "shot 1.5.png");
        assert_eq!(of("shot 1.5.webp", Some(0)), "shot 1.5.webp");
        assert_eq!(of("shot 1.5.webp", None), "shot 1.5.webp");
        fs::write(folder.join("shot 1.5.jpg"), b"").unwrap();
        assert_eq!(of("shot 1.5.webp", Some(2)), "shot 1.5 (2).jpg");
        assert_eq!(of("shot.webp", Some(1)), "shot.webp");
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn it_waits_until_there_is_an_answer_or_nobody_wants_one() {
        let polled = Cell::new(0);
        let answer = std::future::poll_fn(|cx| {
            polled.set(polled.get() + 1);
            if polled.get() == 1 {
                let waker = cx.waker().clone();
                thread::spawn(move || waker.wake());
                return Poll::Pending;
            }
            Poll::Ready("there")
        });
        assert_eq!(wait_for(answer, || true), Some("there"));

        let asked = Cell::new(0);
        let is_wanted = || {
            asked.set(asked.get() + 1);
            asked.get() < 3
        };
        assert_eq!(wait_for(std::future::pending::<()>(), is_wanted), None);
    }
}
