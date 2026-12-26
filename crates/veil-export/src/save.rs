//! Writing finished images to disk: whole files only, and never over a capture already there
//! unless its name was asked for.

use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use veil_core::filename::numbered;

use crate::ExportError;

/// Write `bytes` to `path`, over whatever is there, creating its folder. The file changes in one
/// step, so nobody ever reads half of it.
pub fn save_atomic(path: &Path, bytes: &[u8]) -> Result<(), ExportError> {
    // A link keeps pointing where it did, and a pipe or a device is written to, not replaced.
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if fs::metadata(path).is_ok_and(|m| !m.is_file() && !m.is_dir()) {
        return fs::write(path, bytes).map_err(|err| failed(path, err));
    }
    let there = fs::metadata(&target).ok();
    let tmp = write_beside(&target, bytes, there.map(|there| there.permissions()))?;
    move_onto(&tmp, &target)
}

/// Write `bytes` to `path`, or to `name (2).png` and so on when that name is taken, and return
/// where they went. Two saves at once never end up in the same file.
pub fn save_new(path: &Path, bytes: &[u8]) -> Result<PathBuf, ExportError> {
    let tmp = write_beside(path, bytes, None)?;
    let claimed = claim_name(path).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })?;
    move_onto(&tmp, &claimed).inspect_err(|_| {
        let _ = fs::remove_file(&claimed);
    })?;
    Ok(claimed)
}

/// Create an empty file at `path`, or at the first numbered name that is free, for another
/// program to fill in.
pub fn claim_name(path: &Path) -> Result<PathBuf, ExportError> {
    create_folder(path)?;
    let mut n = 1;
    loop {
        let name = numbered(path, n);
        match OpenOptions::new().write(true).create_new(true).open(&name) {
            Ok(_) => return Ok(name),
            Err(err) if err.kind() == ErrorKind::AlreadyExists => n += 1,
            Err(err) => return Err(failed(&name, err)),
        }
    }
}

/// Remove the file at `path` if it is still the empty one that kept its name.
pub fn give_back_name(path: &Path) {
    if fs::metadata(path).is_ok_and(|file| file.len() == 0) {
        let _ = fs::remove_file(path);
    }
}

/// Write `bytes` to a new file in the folder of `path`, which only those can read who have
/// `permissions` to.
fn write_beside(
    path: &Path,
    bytes: &[u8],
    permissions: Option<Permissions>,
) -> Result<PathBuf, ExportError> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    create_folder(path)?;
    let mut name = path
        .file_name()
        .unwrap_or(OsStr::new("veil"))
        .to_os_string();
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    name.push(format!(".tmp-{}-{seq}", std::process::id()));
    let tmp = path.with_file_name(name);
    let written = File::create(&tmp).and_then(|mut file| {
        // On Windows they say nothing but whether a file can be written to.
        if let Some(permissions) = permissions.filter(|_| cfg!(unix)) {
            file.set_permissions(permissions)?;
        }
        file.write_all(bytes)
    });
    written.map_err(|err| {
        let _ = fs::remove_file(&tmp);
        failed(path, err)
    })?;
    Ok(tmp)
}

fn move_onto(tmp: &Path, path: &Path) -> Result<(), ExportError> {
    fs::rename(tmp, path).map_err(|err| {
        let _ = fs::remove_file(tmp);
        failed(path, err)
    })
}

fn create_folder(path: &Path) -> Result<(), ExportError> {
    match path.parent().filter(|p| !p.as_os_str().is_empty()) {
        Some(parent) => fs::create_dir_all(parent).map_err(|err| failed(parent, err)),
        None => Ok(()),
    }
}

fn failed(path: &Path, source: io::Error) -> ExportError {
    ExportError::Io {
        path: path.display().to_string(),
        source,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder this test made, so it is this test's to remove.
    struct Folder(PathBuf);

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    impl std::ops::Deref for Folder {
        type Target = Path;

        fn deref(&self) -> &Path {
            &self.0
        }
    }

    fn folder(name: &str) -> Folder {
        let dir = std::env::temp_dir().join(format!("veil-save-{}-{name}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Folder(dir)
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_taken_name_gets_a_number_and_the_first_file_stays() {
        let dir = folder("numbered");
        let shot = dir.join("sub/shot.png");
        assert_eq!(save_new(&shot, b"one").unwrap(), shot);
        assert_eq!(
            save_new(&shot, b"two").unwrap(),
            dir.join("sub/shot (2).png")
        );
        assert_eq!(fs::read(&shot).unwrap(), b"one");
        assert_eq!(names(&dir.join("sub")), ["shot (2).png", "shot.png"]);
    }

    #[test]
    fn saves_at_the_same_time_all_survive() {
        let dir = folder("together");
        let shot = dir.join("shot.png");
        let written: Vec<PathBuf> = std::thread::scope(|scope| {
            let saves: Vec<_> = (0..16u8)
                .map(|n| {
                    scope.spawn({
                        let shot = &shot;
                        move || save_new(shot, &[n; 4096]).unwrap()
                    })
                })
                .collect();
            saves.into_iter().map(|save| save.join().unwrap()).collect()
        });
        for (n, path) in written.iter().enumerate() {
            assert_eq!(fs::read(path).unwrap(), [n as u8; 4096]);
        }
        assert_eq!(names(&dir).len(), 16);
    }

    #[test]
    fn an_asked_for_name_is_replaced_whole() {
        let dir = folder("replaced");
        let shot = dir.join("shot.tar.png");
        save_atomic(&shot, b"a longer first version").unwrap();
        save_atomic(&shot, b"second").unwrap();
        assert_eq!(fs::read(&shot).unwrap(), b"second");
        assert_eq!(names(&dir), ["shot.tar.png"]);
    }

    #[cfg(unix)]
    #[test]
    fn what_only_its_owner_can_read_stays_so() {
        use std::os::unix::fs::PermissionsExt;
        let dir = folder("private");
        let path = dir.join("config.toml");
        fs::write(&path, b"old").unwrap();
        fs::set_permissions(&path, Permissions::from_mode(0o600)).unwrap();
        save_atomic(&path, b"new").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new");
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn a_failed_save_leaves_nothing_behind() {
        let dir = folder("failed");
        fs::create_dir(dir.join("shot.png")).unwrap();
        assert!(save_atomic(&dir.join("shot.png"), b"x").is_err());
        assert_eq!(names(&dir), ["shot.png"]);
        fs::write(dir.join("file"), b"").unwrap();
        assert!(save_new(&dir.join("file/shot.png"), b"x").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn links_are_followed_and_devices_are_written_to() {
        let dir = folder("links");
        fs::write(dir.join("real.png"), b"old").unwrap();
        std::os::unix::fs::symlink("real.png", dir.join("link.png")).unwrap();
        save_atomic(&dir.join("link.png"), b"new").unwrap();
        assert!(
            fs::symlink_metadata(dir.join("link.png"))
                .unwrap()
                .is_symlink()
        );
        assert_eq!(fs::read(dir.join("real.png")).unwrap(), b"new");
        save_atomic(Path::new("/dev/null"), b"gone").unwrap();
        assert!(!fs::metadata("/dev/null").unwrap().is_file());
    }
}
