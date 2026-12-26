//! The console Veil was started from. veil.exe is a program with windows, for which Windows opens
//! none and shells do not wait, so what it prints would go nowhere.

use std::fs::File;
use std::os::windows::io::IntoRawHandle;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{FILE_TYPE_UNKNOWN, GetFileType};
use windows_sys::Win32::System::Console::{
    ATTACH_PARENT_PROCESS, AttachConsole, FreeConsole, GetConsoleMode, GetStdHandle,
    STD_ERROR_HANDLE, STD_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle,
};

const OUTPUTS: [STD_HANDLE; 2] = [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE];

/// Print to that console, if there is one. What goes to a file or to another program stays so.
pub fn attach() {
    let given = OUTPUTS.map(output);
    if given.iter().all(Option::is_some) {
        return;
    }
    // SAFETY: it takes a constant, and fails when there is no console to attach to.
    if unsafe { AttachConsole(ATTACH_PARENT_PROCESS) } == 0 {
        return;
    }
    for (which, given) in OUTPUTS.into_iter().zip(given) {
        set(which, given.or_else(console));
    }
}

/// Let go of it. Closing a console ends every program that is attached to it, as Ctrl+C there does.
pub fn leave() {
    let written: Vec<STD_HANDLE> = OUTPUTS
        .into_iter()
        .filter(|which| is_console(*which))
        .collect();
    // SAFETY: it takes nothing, and fails when there is no console.
    if unsafe { FreeConsole() } != 0 {
        for which in written {
            set(which, None);
        }
    }
}

/// Where this output goes, if it goes anywhere.
fn output(which: STD_HANDLE) -> Option<HANDLE> {
    // SAFETY: any handle may be asked for its type. A program with windows can get the number of
    // one that it was never given, which is of no type.
    unsafe {
        let handle = GetStdHandle(which);
        let real = !handle.is_null()
            && handle != INVALID_HANDLE_VALUE
            && GetFileType(handle) != FILE_TYPE_UNKNOWN;
        real.then_some(handle)
    }
}

fn is_console(which: STD_HANDLE) -> bool {
    let mut mode = 0;
    // SAFETY: `mode` can be written, and a handle that is no console is refused.
    output(which).is_some_and(|handle| unsafe { GetConsoleMode(handle, &raw mut mode) } != 0)
}

/// The console this program is attached to, open for as long as the program lasts.
fn console() -> Option<HANDLE> {
    let screen = File::options()
        .read(true)
        .write(true)
        .open("CONOUT$")
        .ok()?;
    Some(screen.into_raw_handle())
}

fn set(which: STD_HANDLE, handle: Option<HANDLE>) {
    // SAFETY: the handle stays open. Without one, what is printed is thrown away.
    unsafe { SetStdHandle(which, handle.unwrap_or(null_mut())) };
}
