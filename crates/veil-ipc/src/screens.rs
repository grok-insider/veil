//! Who has the screens. The daemon and the commands that run beside it are processes of their own.
//! Whoever covers the screens says so here and whoever reads them finds out, so that nobody takes a
//! picture of the frozen screens of another one.

use std::fs::{File, TryLockError};
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use crate::{server, transport};

/// The screens, for as long as this is kept. It ends with the process, however that ends.
pub struct Screens(Option<File>);

/// Whoever leaves the screens, or only asks whether it can have them, is soon out of the way.
const LEAVING: Duration = Duration::from_millis(300);
/// So is whoever reads them, which takes a little longer.
const READING: Duration = Duration::from_secs(1);
const TRY_EVERY: Duration = Duration::from_millis(10);

impl Screens {
    /// Have them to cover. `None` when somebody else covers them.
    pub fn cover(path: &Path) -> Option<Self> {
        let Some(file) = open(path) else {
            return Some(Self(None));
        };
        let began = Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return Some(Self(Some(file))),
                Err(TryLockError::Error(_)) => return Some(Self(None)),
                Err(TryLockError::WouldBlock) => {}
            }
            let is_only_read = file.try_lock_shared().is_ok();
            let _ = file.unlock();
            let limit = if is_only_read { READING } else { LEAVING };
            if began.elapsed() >= limit {
                // One who takes that long to read them does not keep everybody else from them.
                return is_only_read.then_some(Self(None));
            }
            thread::sleep(TRY_EVERY);
        }
    }

    /// Have them to read, with others who do the same. `None` when somebody covers them.
    pub fn read(path: &Path) -> Option<Self> {
        let Some(file) = open(path) else {
            return Some(Self(None));
        };
        let began = Instant::now();
        loop {
            match file.try_lock_shared() {
                Ok(()) => return Some(Self(Some(file))),
                Err(TryLockError::Error(_)) => return Some(Self(None)),
                Err(TryLockError::WouldBlock) if began.elapsed() >= LEAVING => return None,
                Err(TryLockError::WouldBlock) => thread::sleep(TRY_EVERY),
            }
        }
    }
}

impl Drop for Screens {
    fn drop(&mut self) {
        // Closing it does so too, but Windows takes its time.
        if let Some(file) = &self.0 {
            let _ = file.unlock();
        }
    }
}

/// What is locked, beside the place of the daemon at `path`. Without it everybody goes on as if
/// they were alone.
fn open(path: &Path) -> Option<File> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty());
    if let Some(parent) = parent {
        transport::create_private_folder(parent).ok()?;
    }
    server::open_beside(path, ".screens").ok()
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use super::*;

    fn place(name: &str) -> PathBuf {
        std::env::temp_dir()
            .join(format!("veil-screens-{}-{name}", std::process::id()))
            .join("ipc.sock")
    }

    fn leave(path: &Path) {
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn covered_screens_are_neither_read_nor_covered_again() {
        let path = place("covered");
        let covered = Screens::cover(&path).unwrap();
        assert!(Screens::read(&path).is_none());
        assert!(Screens::cover(&path).is_none());
        drop(covered);
        assert!(Screens::read(&path).is_some());
        assert!(Screens::cover(&path).is_some());
        leave(&path);
    }

    #[test]
    fn whoever_covers_them_waits_for_those_who_read() {
        let path = place("read");
        let readers = [Screens::read(&path).unwrap(), Screens::read(&path).unwrap()];
        let reading = Duration::from_millis(80);
        let began = Instant::now();
        let last = thread::spawn(move || {
            thread::sleep(reading);
            drop(readers);
        });
        let covered = Screens::cover(&path).unwrap();
        assert!(began.elapsed() >= reading);
        assert!(covered.0.is_some() && Screens::read(&path).is_none());
        last.join().unwrap();
        drop(covered);
        leave(&path);
    }

    #[test]
    fn nobody_who_is_stuck_reading_keeps_them() {
        let path = place("stuck");
        let stuck = Screens::read(&path).unwrap();
        let covered = Screens::cover(&path).unwrap();
        assert!(covered.0.is_none());
        drop(stuck);
        leave(&path);
    }

    #[test]
    fn whoever_leaves_them_is_given_a_moment() {
        let path = place("leaving");
        let covered = Screens::cover(&path).unwrap();
        let leaving = thread::spawn(move || {
            thread::sleep(Duration::from_millis(60));
            drop(covered);
        });
        assert!(Screens::read(&path).is_some());
        leaving.join().unwrap();
        leave(&path);
    }

    #[test]
    fn everybody_goes_on_where_nothing_can_be_locked() {
        let folder = place("no-folder").parent().unwrap().to_path_buf();
        fs::write(&folder, b"a file").unwrap();
        let path = folder.join("ipc.sock");
        assert!(Screens::cover(&path).is_some() && Screens::read(&path).is_some());
        fs::remove_file(&folder).unwrap();
    }
}
