//! Where captures and recordings are saved.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::variables::fill;

/// The folders of the person at this computer, wherever their system keeps them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Folders {
    pub home: PathBuf,
    pub pictures: PathBuf,
    pub videos: PathBuf,
}

impl Folders {
    /// The usual ones of whoever has `home`.
    pub fn of(home: PathBuf) -> Self {
        Self {
            pictures: home.join("Pictures"),
            videos: home.join("Videos"),
            home,
        }
    }

    /// The folder for captures when the configuration has `written` for it.
    pub fn for_captures(&self, written: &str) -> PathBuf {
        self.chosen(written, self.pictures.join("Screenshots"))
    }

    /// The folder for recordings when the configuration has `written` for it.
    pub fn for_recordings(&self, written: &str) -> PathBuf {
        self.chosen(written, self.videos.join("Recordings"))
    }

    /// `path` the way people write it, with `~` for their home where that is usual.
    pub fn short(&self, path: &Path) -> String {
        match path.strip_prefix(&self.home) {
            Ok(rest) if cfg!(unix) => Path::new("~").join(rest).display().to_string(),
            _ => path.display().to_string(),
        }
    }

    /// How `folder` is written in the configuration, or `None` when it cannot be. A name can have
    /// anything in it, such as a `$`, which stands for something else there.
    pub fn written(&self, folder: &Path) -> Option<String> {
        let text = self.short(folder).replace('$', "${}");
        let read = read(&text, |_| None).ok()??;
        (self.home.join(read) == folder).then_some(text)
    }

    fn chosen(&self, written: &str, usual: PathBuf) -> PathBuf {
        match read(written, |name| std::env::var_os(name)) {
            Ok(Some(folder)) => self.home.join(folder),
            Ok(None) | Err(_) => usual,
        }
    }
}

/// Why `written` is no folder, in words for the person who wrote it.
pub fn folder_problem(written: &str) -> Option<String> {
    read(written, |name| std::env::var_os(name)).err()
}

/// The folder that `written` names, from home on when it is not a whole path, or `None` when it
/// names nothing. `variable` tells what `$NAME` stands for.
fn read(
    written: &str,
    variable: impl Fn(&str) -> Option<OsString>,
) -> Result<Option<PathBuf>, String> {
    let written = written.trim();
    let is_slash = |c: char| c == '/' || (cfg!(windows) && c == '\\');
    let rest = match written.strip_prefix('~') {
        None => written,
        Some("") => ".",
        // Or `~//x` would leave home.
        Some(rest) if rest.starts_with(is_slash) => match rest.trim_start_matches(is_slash) {
            "" => ".",
            rest => rest,
        },
        Some(_) => {
            return Err(format!(
                "Veil does not know where the home of {written} is: write the whole path"
            ));
        }
    };
    if rest.is_empty() {
        return Ok(None);
    }
    fill(rest, variable).map(|folder| Some(folder.into()))
}

/// `text` with `home` in the place of the `~` it begins with.
pub fn from_home(text: &str, home: Option<&Path>) -> PathBuf {
    match (text.strip_prefix('~'), home) {
        (Some(""), Some(home)) => home.to_path_buf(),
        (Some(rest), Some(home)) if rest.starts_with(['/', '\\']) => {
            home.join(rest.trim_start_matches(['/', '\\']))
        }
        _ => text.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_with(written: &str) -> Result<Option<PathBuf>, String> {
        read(written, |name| match name {
            "HOME" => Some("/home/me".into()),
            "SHOTS_2" => Some("shots".into()),
            _ => None,
        })
    }

    #[test]
    fn folders_are_read_the_way_people_write_them() {
        let home = Path::new("/home/me");
        for (written, folder) in [
            ("~", "/home/me"),
            ("~/", "/home/me"),
            (" ~/Pictures ", "/home/me/Pictures"),
            ("~//x", "/home/me/x"),
            ("Pictures/a b", "/home/me/Pictures/a b"),
            ("$HOME/x", "/home/me/x"),
            ("${HOME}/x", "/home/me/x"),
            ("~/$SHOTS_2/${SHOTS_2}s", "/home/me/shots/shotss"),
            ("/mnt/5$/x", "/mnt/5$/x"),
            ("/mnt/~x", "/mnt/~x"),
        ] {
            let read = home.join(read_with(written).unwrap().unwrap());
            // Without the `.` that stands for home itself.
            let read: PathBuf = read.components().collect();
            assert_eq!(read, Path::new(folder), "{written:?}");
        }
        assert_eq!(read_with(""), Ok(None));
        assert_eq!(read_with("  "), Ok(None));
    }

    #[test]
    fn what_leads_nowhere_is_explained() {
        assert_eq!(
            read_with("~other/x").unwrap_err(),
            "Veil does not know where the home of ~other/x is: write the whole path"
        );
        assert_eq!(
            read_with("$SHOTS/x").unwrap_err(),
            "nothing says what $SHOTS is"
        );
        assert_eq!(
            read_with("${HOME/x").unwrap_err(),
            "there is a { without its } in ${HOME/x"
        );
        assert!(folder_problem("~/x").is_none());
        assert!(folder_problem("~other").is_some());
    }

    #[test]
    fn nothing_written_is_the_folder_of_the_system() {
        let folders = Folders {
            pictures: "/home/me/Imágenes".into(),
            ..Folders::of("/home/me".into())
        };
        let captures = Path::new("/home/me/Imágenes/Screenshots");
        assert_eq!(folders.for_captures(""), captures);
        // Better there than in a folder nobody asked for.
        assert_eq!(folders.for_captures("~other/x"), captures);
        assert_eq!(
            folders.for_recordings(" "),
            Path::new("/home/me/Videos/Recordings")
        );
        assert_eq!(folders.for_captures("shots"), Path::new("/home/me/shots"));
    }

    #[cfg(unix)]
    #[test]
    fn a_path_in_home_is_shown_the_way_it_can_be_written() {
        let folders = Folders::of("/home/me".into());
        for (path, short) in [
            ("/home/me/Pictures/a b", "~/Pictures/a b"),
            ("/home/me", "~/"),
            ("/home/meme/x", "/home/meme/x"),
            ("/mnt/x", "/mnt/x"),
        ] {
            assert_eq!(folders.short(Path::new(path)), short);
            assert_eq!(folders.for_captures(short), Path::new(path));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_that_was_picked_is_written_so_that_it_is_found() {
        use std::os::unix::ffi::OsStrExt;

        let folders = Folders::of("/home/me".into());
        for (path, written) in [
            ("/home/me", Some("~/")),
            ("/home/me/Music/A$AP", Some("~/Music/A${}AP")),
            ("/mnt/${HOME}", Some("/mnt/${}{HOME}")),
            ("/~x", Some("/~x")),
            ("/", Some("/")),
            ("/home/me/ends in a space ", None),
        ] {
            assert_eq!(folders.written(Path::new(path)).as_deref(), written);
            if let Some(written) = written {
                assert_eq!(folders.for_captures(written), Path::new(path));
            }
        }
        let old = std::ffi::OsStr::from_bytes(b"/mnt/a\xf1o");
        assert_eq!(folders.written(Path::new(old)), None);
    }

    #[test]
    fn a_tilde_is_home_only_at_the_beginning() {
        let home = Some(Path::new("/home/me"));
        assert_eq!(from_home("~", home), Path::new("/home/me"));
        assert_eq!(from_home("~/bin/x", home), Path::new("/home/me/bin/x"));
        assert_eq!(from_home("~//bin/x", home), Path::new("/home/me/bin/x"));
        for text in ["~me/x", "a~/b", "/x", "x"] {
            assert_eq!(from_home(text, home), Path::new(text));
        }
        assert_eq!(from_home("~/x", None), Path::new("~/x"));
    }
}
