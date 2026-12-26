//! Where this system keeps the pictures and the videos of whoever uses it, and where Veil keeps what
//! is its own.

use std::path::PathBuf;

use veil_core::Folders;
use veil_core::config::user_home_dir;

/// Where Veil keeps what it can do without.
pub fn cache_folder() -> PathBuf {
    let set = |name| std::env::var_os(name).filter(|path| !path.is_empty());
    let cache = set("XDG_CACHE_HOME").or_else(|| set("LOCALAPPDATA").filter(|_| cfg!(windows)));
    let usual = || {
        user_home_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join(".cache")
    };
    cache.map_or_else(usual, PathBuf::from).join("veil")
}

pub fn folders() -> Folders {
    let home = user_home_dir().unwrap_or_else(std::env::temp_dir);
    #[cfg(target_os = "linux")]
    {
        user_dirs::folders(home)
    }
    #[cfg(target_os = "windows")]
    {
        known_folders::folders(home)
    }
}

#[cfg(target_os = "linux")]
mod user_dirs {
    use std::path::PathBuf;

    use veil_core::Folders;

    /// They have a name in the language of the system, which is in a file every desktop reads.
    pub fn folders(home: PathBuf) -> Folders {
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|path| !path.is_empty())
            .map_or_else(|| home.join(".config"), PathBuf::from);
        let named = std::fs::read_to_string(config.join("user-dirs.dirs")).unwrap_or_default();
        read(&named, home)
    }

    fn read(named: &str, home: PathBuf) -> Folders {
        let mut folders = Folders::of(home);
        for line in named.lines() {
            let Some((name, value)) = line.trim().split_once('=') else {
                continue;
            };
            let folder = match name.trim() {
                "XDG_PICTURES_DIR" => &mut folders.pictures,
                "XDG_VIDEOS_DIR" => &mut folders.videos,
                _ => continue,
            };
            let value = value.trim().trim_matches('"');
            let (within, path) = match value.strip_prefix("$HOME") {
                Some(rest) => (true, rest.trim_start_matches('/')),
                None => (false, value),
            };
            let path = unescaped(path);
            if within {
                *folder = folders.home.join(path);
            } else if path.starts_with('/') {
                *folder = path.into();
            }
        }
        folders
    }

    fn unescaped(text: &str) -> String {
        let mut chars = text.chars();
        std::iter::from_fn(|| match chars.next()? {
            '\\' => chars.next(),
            c => Some(c),
        })
        .collect()
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn folders_have_the_name_the_desktop_gave_them() {
            let text = concat!(
                "# This file is written by xdg-user-dirs-update\n",
                "#XDG_VIDEOS_DIR=\"$HOME/no\"\n",
                "XDG_DESKTOP_DIR=\"$HOME/Escritorio\"\n",
                "XDG_PICTURES_DIR=\"$HOME/Imágenes \\\"y\\\" fotos\"\n",
                " XDG_VIDEOS_DIR = \"/mnt/data/Vídeos\" \n",
            );
            let folders = read(text, "/home/me".into());
            assert_eq!(folders.home, PathBuf::from("/home/me"));
            assert_eq!(
                folders.pictures,
                PathBuf::from("/home/me/Imágenes \"y\" fotos")
            );
            assert_eq!(folders.videos, PathBuf::from("/mnt/data/Vídeos"));
        }

        #[test]
        fn without_a_name_they_have_the_usual_one() {
            let home = PathBuf::from("/home/me");
            for text in [
                "",
                "XDG_PICTURES_DIR=\nXDG_VIDEOS_DIR=\"relative\"",
                "XDG_PICTURES_DIR",
            ] {
                assert_eq!(
                    read(text, home.clone()),
                    Folders::of(home.clone()),
                    "{text}"
                );
            }
            // Whoever points it at home does not want one.
            let none = read("XDG_PICTURES_DIR=\"$HOME/\"", home.clone());
            assert_eq!(none.pictures, home.join(""));
        }
    }
}

#[cfg(target_os = "windows")]
mod known_folders {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::path::PathBuf;
    use std::ptr::null_mut;

    use veil_core::Folders;
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{FOLDERID_Pictures, FOLDERID_Videos, SHGetKnownFolderPath};
    use windows_sys::core::GUID;

    /// They may have been moved, as OneDrive does with them.
    pub fn folders(home: PathBuf) -> Folders {
        let usual = Folders::of(home);
        Folders {
            pictures: known(&FOLDERID_Pictures).unwrap_or(usual.pictures),
            videos: known(&FOLDERID_Videos).unwrap_or(usual.videos),
            home: usual.home,
        }
    }

    #[allow(unsafe_code)]
    fn known(id: &GUID) -> Option<PathBuf> {
        let mut path = null_mut();
        // SAFETY: on success it is a text that ends in 0, and in any case it is ours to give back.
        unsafe {
            let found = SHGetKnownFolderPath(id, 0, null_mut(), &mut path) >= 0;
            let text = (found && !path.is_null()).then(|| {
                let length = (0..).take_while(|&at| *path.add(at) != 0).count();
                OsString::from_wide(std::slice::from_raw_parts(path, length))
            });
            CoTaskMemFree(path.cast_const().cast());
            text.filter(|text| !text.is_empty()).map(PathBuf::from)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn windows_tells_where_they_are() {
            let folders = folders("C:\\nobody".into());
            assert!(folders.pictures.is_absolute());
            assert!(!folders.pictures.starts_with("C:\\nobody"));
        }
    }
}
