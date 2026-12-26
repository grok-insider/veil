//! What the desktop of Windows does when another program asks.

use std::ffi::{OsStr, OsString};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;
use std::ptr::{null, null_mut};

use windows_sys::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
};
use windows_sys::Win32::UI::Shell::{
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    MB_ICONWARNING, MB_OK, MB_SETFOREGROUND, MB_TOPMOST, MessageBoxW, SW_SHOWNORMAL,
};
use windows_sys::core::w;

/// Say something in a box, and wait until it is closed.
pub fn say(title: &str, text: &str) -> io::Result<()> {
    let text: Vec<u16> = format!("{title}\n\n{text}\0").encode_utf16().collect();
    let looks = MB_OK | MB_ICONWARNING | MB_SETFOREGROUND | MB_TOPMOST;
    // SAFETY: both texts end in a zero and outlive the call.
    match unsafe { MessageBoxW(null_mut(), text.as_ptr(), w!("Veil"), looks) } {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

/// Open an address or a folder with whatever is there for it. No command line is made of `target`,
/// so nothing in it can be taken for a command.
pub fn open(target: &OsStr) -> io::Result<()> {
    let target: Vec<u16> = target.encode_wide().chain([0]).collect();
    let mut order = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        // All done when it returns, since this thread may end right after, and no dialogs.
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: w!("open"),
        lpFile: target.as_ptr(),
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };
    // SAFETY: the order and its texts outlive the call. COM, which some of what the shell calls
    // needs, is given back when it was this that started it.
    unsafe {
        let model = COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE;
        let started = CoInitializeEx(null(), model as u32) >= 0;
        let opened = match ShellExecuteExW(&mut order) {
            0 => Err(io::Error::last_os_error()),
            _ => Ok(()),
        };
        if started {
            CoUninitialize();
        }
        opened
    }
}

/// Show `path` in Explorer.
pub fn show_in_folder(path: &Path) -> io::Result<()> {
    crate::start_detached(Command::new("explorer").raw_arg(selecting(path)))
}

/// What Explorer is told to point at `path`. A comma outside the quotes would end the path.
fn selecting(path: &Path) -> OsString {
    let mut argument = OsString::from("/select,\"");
    argument.push(path);
    argument.push("\"");
    argument
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_nothing_opens_is_told() {
        assert!(open(OsStr::new("veil-test-of-nothing:a&b=c,d")).is_err());
    }

    #[test]
    fn a_file_with_a_comma_in_its_name_is_pointed_at() {
        let argument = selecting(Path::new("C:\\a b\\one, two.png"));
        assert_eq!(argument, "/select,\"C:\\a b\\one, two.png\"");
    }
}
