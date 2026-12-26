//! The clipboard, which one program at a time can have open.

use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::null_mut;
use std::thread;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{GlobalFree, HGLOBAL};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData, GetOpenClipboardWindow,
    OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{GHND, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
use windows_sys::Win32::System::Ole::{CF_DIB, CF_DIBV5, CF_HDROP, CF_UNICODETEXT};
use windows_sys::core::w;

use super::open_windows::program_of;
use crate::PlatformError;
use crate::clip_formats::{dib_len, file_list, image_file, write_dib};

const DIB: u32 = CF_DIB as u32;
const DIB_V5: u32 = CF_DIBV5 as u32;

pub fn put_text(text: &str) -> Result<(), PlatformError> {
    let text: Vec<u8> = text
        .encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect();
    put(vec![(CF_UNICODETEXT.into(), Block::of(&text)?)])
}

/// Put a picture there twice: as `png`, and as the bitmap that every program takes, which is made
/// from its pixels.
pub fn put_picture(png: &[u8], width: u32, height: u32, rgba: &[u8]) -> Result<(), PlatformError> {
    let mut blocks = vec![(png_format(), Block::of(png)?)];
    // A picture beyond what a bitmap can describe is still there as PNG.
    if let Some(len) = dib_len(width, height) {
        blocks.push((
            DIB,
            Block::new(len, |out| write_dib(width, height, rgba, out))?,
        ));
    }
    put(blocks)
}

/// Put the file at `path` there, to be pasted as Explorer would after a copy of it.
pub fn put_file(path: &Path) -> Result<(), PlatformError> {
    const COPY: u32 = 1;
    // SAFETY: the name is a constant that ends in a zero.
    let effect = unsafe { RegisterClipboardFormatW(w!("Preferred DropEffect")) };
    put(vec![
        (
            CF_HDROP.into(),
            Block::of(&file_list(path.as_os_str().encode_wide()))?,
        ),
        (effect, Block::of(&COPY.to_le_bytes())?),
    ])
}

/// The picture that is there, as an image file.
pub fn picture() -> Result<Vec<u8>, PlatformError> {
    let clipboard = Clipboard::open()?;
    let png = png_format();
    if let Some(png) = clipboard.get(png) {
        return Ok(png);
    }
    // What a program put there comes before what Windows makes of it, which may have lost its alpha.
    let bitmap = clipboard
        .formats()
        .find(|format| [DIB, DIB_V5].contains(format));
    let bitmap = bitmap.and_then(|format| clipboard.get(format));
    drop(clipboard);
    let bitmap = bitmap.ok_or_else(|| failed("there is no picture in it"))?;
    image_file(&bitmap).ok_or_else(|| failed("the picture in it cannot be read"))
}

/// The one that browsers, Office and image editors know.
fn png_format() -> u32 {
    // SAFETY: the name is a constant that ends in a zero.
    unsafe { RegisterClipboardFormatW(w!("PNG")) }
}

/// Have `blocks`, and nothing else, in the clipboard.
fn put(blocks: Vec<(u32, Block)>) -> Result<(), PlatformError> {
    let clipboard = Clipboard::open()?;
    clipboard.clear()?;
    blocks
        .into_iter()
        .try_for_each(|(format, block)| clipboard.put(format, block))
}

/// Open until dropped. Nobody else can use the clipboard meanwhile.
struct Clipboard;

impl Clipboard {
    /// Wait for whoever has it open. Clipboard managers, remote desktops and Office look at every
    /// copy, some for a good while.
    fn open() -> Result<Self, PlatformError> {
        const PATIENCE: Duration = Duration::from_secs(1);
        const PAUSE: Duration = Duration::from_millis(10);
        let started = Instant::now();
        // SAFETY: a null window stands for this thread.
        while unsafe { OpenClipboard(null_mut()) } == 0 {
            if started.elapsed() > PATIENCE {
                // SAFETY: no arguments.
                let holder = program_of(unsafe { GetOpenClipboardWindow() });
                let holder = holder.unwrap_or_else(|| "another program".into());
                return Err(failed(&format!("{holder} is still using it")));
            }
            thread::sleep(PAUSE);
        }
        Ok(Self)
    }

    fn clear(&self) -> Result<(), PlatformError> {
        // SAFETY: the clipboard is open.
        if unsafe { EmptyClipboard() } == 0 {
            return Err(system_error());
        }
        Ok(())
    }

    fn put(&self, format: u32, block: Block) -> Result<(), PlatformError> {
        // SAFETY: the clipboard is open, and the block is unlocked.
        if unsafe { SetClipboardData(format, block.0) }.is_null() {
            return Err(system_error());
        }
        // It is Windows' from here on.
        std::mem::forget(block);
        Ok(())
    }

    /// Everything there is, in the order it was put there, and what Windows makes of it last.
    fn formats(&self) -> impl Iterator<Item = u32> {
        // SAFETY: the clipboard is open.
        let after = |format| unsafe { EnumClipboardFormats(format) };
        std::iter::successors(Some(after(0)), move |format| Some(after(*format)))
            .take_while(|format| *format != 0)
    }

    fn get(&self, format: u32) -> Option<Vec<u8>> {
        // SAFETY: the clipboard is open, and stays so while its memory is read.
        unsafe {
            let handle = GetClipboardData(format);
            if handle.is_null() {
                return None;
            }
            let bytes = GlobalLock(handle).cast::<u8>();
            if bytes.is_null() {
                return None;
            }
            let copy = std::slice::from_raw_parts(bytes, GlobalSize(handle)).to_vec();
            GlobalUnlock(handle);
            (!copy.is_empty()).then_some(copy)
        }
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        // SAFETY: it is open.
        unsafe { CloseClipboard() };
    }
}

/// Memory of the kind the clipboard takes.
struct Block(HGLOBAL);

impl Block {
    fn new(len: usize, fill: impl FnOnce(&mut [u8])) -> Result<Self, PlatformError> {
        // SAFETY: the memory is `len` bytes long, all of them zero, and nobody else has it.
        unsafe {
            let block = Self(GlobalAlloc(GHND, len));
            if block.0.is_null() {
                return Err(system_error());
            }
            let bytes = GlobalLock(block.0).cast::<u8>();
            if bytes.is_null() {
                return Err(system_error());
            }
            fill(std::slice::from_raw_parts_mut(bytes, len));
            GlobalUnlock(block.0);
            Ok(block)
        }
    }

    fn of(bytes: &[u8]) -> Result<Self, PlatformError> {
        Self::new(bytes.len(), |out| out.copy_from_slice(bytes))
    }
}

impl Drop for Block {
    fn drop(&mut self) {
        // SAFETY: nobody has taken it.
        unsafe { GlobalFree(self.0) };
    }
}

fn system_error() -> PlatformError {
    failed(&std::io::Error::last_os_error().to_string())
}

fn failed(reason: &str) -> PlatformError {
    PlatformError::Clipboard(reason.into())
}

/// These take the clipboard there is, so they only run when asked for.
#[cfg(test)]
mod tests {
    use std::sync::{Mutex, MutexGuard, PoisonError, mpsc};
    use std::thread::JoinHandle;

    use windows_sys::Win32::UI::Shell::DragQueryFileW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, HWND_MESSAGE,
    };

    use super::*;

    fn alone() -> MutexGuard<'static, ()> {
        static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
        ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Have the clipboard open for `time`, in a window of its own, as another program would.
    fn hold(time: Duration) -> JoinHandle<()> {
        let (tell, told) = mpsc::channel();
        let holding = thread::spawn(move || {
            // SAFETY: the class is one that Windows brings, and the window goes at the end.
            unsafe {
                let nothing = null_mut();
                let window = CreateWindowExW(
                    0,
                    w!("STATIC"),
                    w!(""),
                    0,
                    0,
                    0,
                    0,
                    0,
                    HWND_MESSAGE,
                    nothing,
                    nothing,
                    nothing,
                );
                // Windows itself looks at what was copied a moment before.
                let open = || {
                    thread::sleep(Duration::from_millis(5));
                    OpenClipboard(window) != 0
                };
                assert!((0..200).any(|_| open()));
                tell.send(()).unwrap();
                thread::sleep(time);
                CloseClipboard();
                DestroyWindow(window);
            }
        });
        told.recv().unwrap();
        holding
    }

    fn text() -> String {
        let bytes = Clipboard::open()
            .unwrap()
            .get(CF_UNICODETEXT.into())
            .unwrap();
        let units = bytes
            .as_chunks()
            .0
            .iter()
            .map(|unit| u16::from_le_bytes(*unit));
        let units: Vec<u16> = units.take_while(|unit| *unit != 0).collect();
        String::from_utf16(&units).unwrap()
    }

    #[test]
    #[ignore = "changes what is in the clipboard"]
    fn a_copy_waits_for_whoever_has_the_clipboard() {
        let _alone = alone();
        let holding = hold(Duration::from_millis(300));
        put_text("after a while, ñ 語").unwrap();
        assert_eq!(text(), "after a while, ñ 語");
        holding.join().unwrap();

        // What was there stays when it takes too long, and whoever has it is named.
        let holding = hold(Duration::from_millis(1800));
        let started = Instant::now();
        let err = put_text("too late").unwrap_err().to_string();
        assert!(started.elapsed() < Duration::from_millis(1600));
        assert!(err.contains("veil_platform-"), "{err}");
        holding.join().unwrap();
        assert_eq!(text(), "after a while, ñ 語");
    }

    #[test]
    #[ignore = "changes what is in the clipboard"]
    fn a_picture_comes_back_from_the_clipboard() {
        let _alone = alone();
        let rgba = [229, 72, 77, 255, 156, 196, 255, 255];
        put_picture(b"stands for a PNG", 2, 1, &rgba).unwrap();
        assert!(picture().unwrap().starts_with(b"stands for a PNG"));

        // Without a PNG, the bitmap is read.
        let bitmap = Block::new(dib_len(2, 1).unwrap(), |out| write_dib(2, 1, &rgba, out));
        put(vec![(DIB, bitmap.unwrap())]).unwrap();
        let read = image::load_from_memory(&picture().unwrap()).unwrap();
        assert_eq!(read.into_rgba8().into_raw(), rgba);

        put_text("no picture").unwrap();
        assert!(picture().is_err());
    }

    #[test]
    #[ignore = "changes what is in the clipboard"]
    fn a_file_is_copied_as_a_file() {
        let _alone = alone();
        let path = Path::new("C:\\Videos\\a b #1 ñ.mp4");
        put_file(path).unwrap();
        let clipboard = Clipboard::open().unwrap();
        assert_eq!(clipboard.formats().next(), Some(CF_HDROP.into()));
        let mut name = [0; 260];
        // SAFETY: the clipboard is open, and the length is the room there is for the name.
        let len = unsafe {
            let files = GetClipboardData(CF_HDROP.into());
            assert_eq!(DragQueryFileW(files, u32::MAX, null_mut(), 0), 1);
            DragQueryFileW(files, 0, name.as_mut_ptr(), name.len() as u32)
        };
        assert_eq!(
            String::from_utf16(&name[..len as usize]).unwrap(),
            path.to_str().unwrap()
        );
    }
}
