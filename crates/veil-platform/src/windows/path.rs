//! The folders in which programs are looked for. Every program keeps those it was started with, so
//! Veil would not know what was installed since then.

use std::env::{join_paths, split_paths};
use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW,
};
use windows_sys::core::{PCWSTR, w};

const OF_ALL: PCWSTR = w!(r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment");
const OF_THIS_USER: PCWSTR = w!("Environment");

/// Add the folders that have come since. Whether there were any.
pub fn refresh() -> bool {
    let own = std::env::var_os("PATH").unwrap_or_default();
    let now = [
        read(HKEY_LOCAL_MACHINE, OF_ALL),
        read(HKEY_CURRENT_USER, OF_THIS_USER),
    ];
    let Some(path) = with_new(&own, &now) else {
        return false;
    };
    // SAFETY: on Windows this can be done at any time and on any thread.
    unsafe { std::env::set_var("PATH", path) };
    true
}

/// `own` and then what else is in `now`. `None` when that is nothing.
fn with_new(own: &OsStr, now: &[OsString]) -> Option<OsString> {
    let mut folders: Vec<PathBuf> = split_paths(own).collect();
    let known = folders.len();
    for folder in now.iter().flat_map(split_paths) {
        if !folder.as_os_str().is_empty() && !folders.contains(&folder) {
            folders.push(folder);
        }
    }
    (folders.len() > known)
        .then(|| join_paths(folders).ok())
        .flatten()
}

/// The path that is written down there, with the names of variables in it replaced.
fn read(key: HKEY, place: PCWSTR) -> OsString {
    /// As long as Windows lets a variable be.
    const LONGEST: usize = 32 << 10;
    let mut text = vec![0_u16; LONGEST];
    let mut size = (LONGEST * size_of::<u16>()) as u32;
    // SAFETY: the names end with a zero, and `size` is that of the buffer in bytes.
    let read = unsafe {
        RegGetValueW(
            key,
            place,
            w!("Path"),
            RRF_RT_REG_SZ,
            null_mut(),
            text.as_mut_ptr().cast(),
            &raw mut size,
        )
    };
    if read != ERROR_SUCCESS {
        return OsString::new();
    }
    let end = text.iter().position(|unit| *unit == 0).unwrap_or(LONGEST);
    OsString::from_wide(&text[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_new_is_added() {
        let new = |own: &str, now: &[&str]| {
            let now: Vec<OsString> = now.iter().map(OsString::from).collect();
            with_new(OsStr::new(own), &now)
        };
        assert_eq!(new(r"C:\a;C:\b", &[r"C:\b", r"C:\a;"]), None);
        assert_eq!(new(r"C:\a", &["", ""]), None);
        assert_eq!(
            new(r"C:\own;C:\a", &[r"C:\a;C:\new one", r"C:\new one;D:\x"]),
            Some(r"C:\own;C:\a;C:\new one;D:\x".into())
        );
    }

    #[test]
    fn the_path_of_the_computer_is_read_without_variables_in_it() {
        let path = read(HKEY_LOCAL_MACHINE, OF_ALL);
        let path = path.to_string_lossy().to_lowercase();
        assert!(path.contains(r"\system32") && !path.contains('%'), "{path}");
        assert_eq!(read(HKEY_CURRENT_USER, w!("No such place")), "");
    }
}
