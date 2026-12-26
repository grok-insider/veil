//! Files for another program to read and nobody else, gone as soon as it has done so.

use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// Every folder that is only there for one of them begins like this, and goes on with the process
/// that made it.
const FOLDER: &str = "veil-";

/// A file with a folder of its own, both gone with this.
pub struct PrivateFile(PathBuf);

impl PrivateFile {
    pub fn new(name: &str, bytes: &[u8]) -> io::Result<Self> {
        Self::within(&place(), name, bytes)
    }

    fn within(place: &Path, name: &str, bytes: &[u8]) -> io::Result<Self> {
        static MADE: AtomicU32 = AtomicU32::new(0);
        let mut maker = DirBuilder::new();
        // Takes no folder that is there already, so nobody can have prepared it.
        maker.recursive(false);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut maker, 0o700);
        let folder = loop {
            let number = MADE.fetch_add(1, Ordering::Relaxed);
            let folder = place.join(format!("{FOLDER}{}-{number}", std::process::id()));
            match maker.create(&folder) {
                // Another process had this number once, and left it.
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
                made => break made.map(|()| folder)?,
            }
        };
        let file = Self(folder.join(name));
        let mut opened = OpenOptions::new();
        opened.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut opened, 0o600);
        opened.open(&file.0)?.write_all(bytes)?;
        Ok(file)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for PrivateFile {
    fn drop(&mut self) {
        if let Some(folder) = self.0.parent() {
            let _ = fs::remove_dir_all(folder);
        }
    }
}

/// In memory and out of reach of anybody else, where the system has such a place.
fn place() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|place| place.is_dir())
        .unwrap_or_else(std::env::temp_dir)
}

/// Remove the files of processes that ended without doing so themselves.
pub fn remove_leftovers() {
    remove_leftovers_in(&place());
}

fn remove_leftovers_in(place: &Path) {
    for entry in fs::read_dir(place).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let owner = name
            .to_str()
            .and_then(|name| name.strip_prefix(FOLDER)?.split_once('-'))
            .and_then(|(process, _)| process.parse::<u32>().ok());
        if let Some(owner) = owner
            && !is_running(owner)
        {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

fn is_running(process: u32) -> bool {
    #[cfg(target_os = "windows")]
    {
        crate::windows::program_named(process).is_some()
    }
    #[cfg(not(target_os = "windows"))]
    {
        Path::new("/proc").join(process.to_string()).exists()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn own_place(name: &str) -> PathBuf {
        let place = std::env::temp_dir().join(format!("private-{name}-{}", std::process::id()));
        fs::create_dir(&place).unwrap();
        place
    }

    #[test]
    fn nobody_else_can_read_it_and_it_does_not_stay() {
        let place = own_place("file");
        let one = PrivateFile::within(&place, "my shot.png", b"PNG").unwrap();
        let other = PrivateFile::within(&place, "my shot.png", b"other").unwrap();
        assert_eq!(one.path().file_name().unwrap(), "my shot.png");
        assert_eq!(fs::read(one.path()).unwrap(), b"PNG");
        assert_eq!(fs::read(other.path()).unwrap(), b"other");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(one.path()), 0o600);
            assert_eq!(mode(one.path().parent().unwrap()), 0o700);
        }
        drop((one, other));
        assert_eq!(fs::read_dir(&place).unwrap().count(), 0);
        fs::remove_dir(&place).unwrap();
    }

    #[test]
    fn what_a_dead_process_left_is_removed() {
        let place = own_place("leftovers");
        // No process has the first number: it is over the most there can be.
        let own = format!("veil-{}-leftover", std::process::id());
        let others = [own.as_str(), "veil-notes", "other-4194999-0"];
        for name in others.into_iter().chain(["veil-4194999-0"]) {
            fs::create_dir(place.join(name)).unwrap();
            fs::write(place.join(name).join("x.png"), b"x").unwrap();
        }
        let file = PrivateFile::within(&place, "x.png", b"x").unwrap();
        remove_leftovers_in(&place);
        assert!(!place.join("veil-4194999-0").exists());
        for name in others {
            assert!(place.join(name).join("x.png").exists(), "{name}");
        }
        assert!(file.path().exists());
        fs::remove_dir_all(&place).unwrap();
    }

    #[test]
    fn what_is_in_the_way_is_left_alone() {
        let place = own_place("taken");
        // As a process of the same number, long gone, could have left them.
        let taken = |number| place.join(format!("{FOLDER}{}-{number}", std::process::id()));
        for number in 0..40 {
            fs::create_dir(taken(number)).unwrap();
        }
        let file = PrivateFile::within(&place, "x.png", b"x").unwrap();
        assert_eq!(fs::read(file.path()).unwrap(), b"x");
        drop(file);
        assert!((0..40).all(|number| taken(number).exists()));
        fs::remove_dir_all(&place).unwrap();
    }
}
