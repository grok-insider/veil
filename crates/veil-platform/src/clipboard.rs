//! The clipboard: `wl-copy` and `wl-paste` on Wayland, and Win32 itself on Windows.
//!
//! With `VEIL_CLIPBOARD_MOCK=<file>` it is that file instead, so that no test touches the real one.

use std::fs;
use std::path::{Path, PathBuf};

use crate::PlatformError;
use crate::programs::Stop;
#[cfg(target_os = "windows")]
use crate::windows::clipboard as win32_clip;

fn mock() -> Option<PathBuf> {
    std::env::var_os("VEIL_CLIPBOARD_MOCK")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
}

pub fn is_mocked() -> bool {
    mock().is_some()
}

pub fn copy_text(text: &str) -> Result<(), PlatformError> {
    if let Some(mock) = mock() {
        return Ok(fs::write(mock, text)?);
    }
    #[cfg(target_os = "windows")]
    {
        win32_clip::put_text(text)
    }
    #[cfg(not(target_os = "windows"))]
    {
        wayland_clip::copy("wl-copy", "text/plain;charset=utf-8", text.as_bytes())
    }
}

/// Copy the file at `path` itself, to be pasted into a folder, a chat or a mail.
pub fn copy_file(path: &Path) -> Result<(), PlatformError> {
    let address = format!("{}\r\n", crate::file_uri(path));
    if let Some(mock) = mock() {
        return Ok(fs::write(mock, address)?);
    }
    #[cfg(target_os = "windows")]
    {
        win32_clip::put_file(path)
    }
    #[cfg(not(target_os = "windows"))]
    {
        wayland_clip::copy("wl-copy", "text/uri-list", address.as_bytes())
    }
}

/// Put an image in the clipboard as a PNG file. `rgba` is what it shows: on Windows many programs
/// only take it without compression.
pub fn copy_png_with_rgba(
    png: &[u8],
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Result<(), PlatformError> {
    if let Some(mock) = mock() {
        return Ok(fs::write(mock, png)?);
    }
    #[cfg(target_os = "windows")]
    {
        win32_clip::put_picture(png, width, height, rgba)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (width, height, rgba);
        wayland_clip::copy("wl-copy", "image/png", png)
    }
}

/// Have a program that stays hand out `bytes` as `mime` from here on. On Windows the system does
/// that with whatever is copied.
pub fn hand_over(mime: &str, bytes: &[u8]) -> Result<(), PlatformError> {
    #[cfg(target_os = "windows")]
    {
        let _ = (mime, bytes);
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        wayland_clip::copy("wl-copy", mime, bytes)
    }
}

/// The image in the clipboard, in whatever format it is there. It comes from the program it was
/// copied in, which may be stuck: `stop` gives up on it, and it has a few seconds at most.
pub fn read_image(stop: &Stop) -> Result<Vec<u8>, PlatformError> {
    if let Some(mock) = mock() {
        return Ok(fs::read(mock)?);
    }
    #[cfg(target_os = "windows")]
    {
        let _ = stop;
        win32_clip::picture()
    }
    #[cfg(not(target_os = "windows"))]
    {
        wayland_clip::read_image("wl-paste", stop)
    }
}

#[cfg(not(target_os = "windows"))]
mod wayland_clip {
    use std::ffi::OsStr;
    use std::time::Duration;

    use crate::PlatformError;
    use crate::programs::{Run, RunError, Stop};

    /// What Veil can read, the best first.
    const IMAGES: [&str; 4] = ["image/png", "image/webp", "image/jpeg", "image/gif"];
    const LARGEST_IMAGE: usize = 256 << 20;
    const COPY_LIMIT: Duration = Duration::from_secs(10);
    pub const PASTE_LIMIT: Duration = Duration::from_secs(3);

    pub fn copy(wl_copy: impl AsRef<OsStr>, mime: &str, bytes: &[u8]) -> Result<(), PlatformError> {
        Run::new(wl_copy)
            .args(["--type", mime])
            .input(bytes)
            .limit(COPY_LIMIT)
            .output()?;
        Ok(())
    }

    pub fn read_image(wl_paste: impl AsRef<OsStr>, stop: &Stop) -> Result<Vec<u8>, PlatformError> {
        let paste = |args: &[&str]| {
            Run::new(&wl_paste)
                .args(args)
                .limit(PASTE_LIMIT)
                .at_most(LARGEST_IMAGE)
                .unless(stop)
                .output()
        };
        let nothing = || PlatformError::Clipboard("there is no image in the clipboard".into());
        let offered = paste(&["--list-types"]).map_err(|err| match &err {
            RunError::Failed { reason, .. } if reason == "Nothing is copied" => nothing(),
            _ => err.into(),
        })?;
        let offered = String::from_utf8_lossy(&offered);
        let mime = IMAGES
            .into_iter()
            .find(|mime| offered.lines().any(|line| line.trim() == *mime))
            .ok_or_else(nothing)?;
        paste(&["--no-newline", "--type", mime]).map_err(|err| match err {
            RunError::TooSlow { .. } => PlatformError::Clipboard(
                "the program the image was copied in does not answer".into(),
            ),
            err => err.into(),
        })
    }

    #[cfg(test)]
    mod tests {
        use std::time::Instant;

        use super::*;
        use crate::fake::Fake;

        fn read(wl_paste: &Fake, stop: &Stop) -> Result<Vec<u8>, String> {
            read_image(wl_paste, stop).map_err(|err| err.to_string())
        }

        #[test]
        fn the_best_image_there_is_gets_read() {
            let paste = Fake::new(
                r#"case "$*" in
                    --list-types) printf 'text/html\nimage/jpeg\nimage/webp\n';;
                    *) printf '%s' "$*";;
                esac"#,
            );
            assert_eq!(
                read(&paste, &Stop::default()).unwrap(),
                b"--no-newline --type image/webp"
            );
        }

        #[test]
        fn a_clipboard_without_an_image_says_so() {
            for script in [
                "echo Nothing is copied >&2; exit 1",
                "echo text/plain",
                "exit 0",
            ] {
                let paste = Fake::new(script);
                assert_eq!(
                    read(&paste, &Stop::default()).unwrap_err(),
                    "there is no image in the clipboard"
                );
            }
            let paste = Fake::new("echo no compositor >&2; exit 1");
            let reason = read(&paste, &Stop::default()).unwrap_err();
            assert!(reason.ends_with(": no compositor"), "{reason}");
        }

        #[test]
        fn a_stuck_program_is_given_up_on() {
            let paste =
                Fake::new(r#"[ "$1" = --list-types ] && { echo image/png; exit; }; sleep 60"#);
            let started = Instant::now();
            assert_eq!(
                read(&paste, &Stop::default()).unwrap_err(),
                "the program the image was copied in does not answer"
            );
            assert!(started.elapsed() < PASTE_LIMIT * 3);

            let stop = Stop::default();
            let caller = stop.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(60));
                caller.call_off();
            });
            let started = Instant::now();
            assert!(read(&paste, &stop).is_err());
            assert!(started.elapsed() < PASTE_LIMIT);
        }

        #[test]
        fn a_copy_that_fails_says_why() {
            let copy = Fake::new("cat >/dev/null; echo 'no seat' >&2; exit 1");
            let reason = super::copy(&copy, "image/png", b"x")
                .unwrap_err()
                .to_string();
            assert!(reason.ends_with(": no seat"), "{reason}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(unsafe_code)]
    fn tests_have_a_clipboard_of_their_own() {
        let mock = std::env::temp_dir().join(format!("veil-clip-mock-{}", std::process::id()));
        // SAFETY: no other test of this program reads or writes it.
        unsafe { std::env::set_var("VEIL_CLIPBOARD_MOCK", &mock) };
        copy_text("#9CC4FF").unwrap();
        assert_eq!(read_image(&Stop::default()).unwrap(), b"#9CC4FF");
        // A file goes as its address.
        copy_file(Path::new("/tmp/a b#ñ%.mp4")).unwrap();
        let address = fs::read_to_string(&mock).unwrap();
        assert!(
            address.ends_with("/tmp/a%20b%23%C3%B1%25.mp4\r\n"),
            "{address}"
        );
        unsafe { std::env::remove_var("VEIL_CLIPBOARD_MOCK") };
        fs::remove_file(&mock).unwrap();
    }
}
