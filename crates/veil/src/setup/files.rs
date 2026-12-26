//! Changes to files that belong together: either all of them are made or none.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use veil_export::save_atomic;

/// A file and what becomes of it.
#[derive(Debug)]
pub struct Edit {
    pub path: PathBuf,
    before: Option<Vec<u8>>,
    change: Change,
}

#[derive(Debug)]
enum Change {
    Write(Vec<u8>),
    /// It becomes a copy of this one, which nobody can read who could not read the other.
    Copy(PathBuf),
    Remove,
}

impl Edit {
    pub fn write(path: &Path, text: Vec<u8>) -> Result<Self, String> {
        Self::of(path, Change::Write(text))
    }

    pub fn copy(from: &Path, to: &Path) -> Result<Self, String> {
        Self::of(to, Change::Copy(from.into()))
    }

    pub fn remove(path: &Path) -> Result<Self, String> {
        Self::of(path, Change::Remove)
    }

    fn of(path: &Path, change: Change) -> Result<Self, String> {
        let before = read(path)?;
        let path = path.into();
        Ok(Self {
            path,
            before,
            change,
        })
    }

    fn make(&self) -> Result<(), String> {
        match &self.change {
            Change::Write(text) => write(&self.path, text),
            Change::Copy(from) => fs::copy(from, &self.path).map(drop).map_err(|err| {
                format!(
                    "could not copy {} to {}: {err}",
                    from.display(),
                    self.path.display()
                )
            }),
            Change::Remove => remove(&self.path),
        }
    }

    /// What it does to the file, line by line, the way `diff` tells it.
    pub fn told(&self) -> String {
        let before = String::from_utf8_lossy(self.before.as_deref().unwrap_or_default());
        let after = match &self.change {
            Change::Write(text) => String::from_utf8_lossy(text),
            Change::Copy(from) => {
                return format!("{}, a copy of {}\n", self.path.display(), from.display());
            }
            Change::Remove => "".into(),
        };
        let (before, after): (Vec<&str>, Vec<&str>) =
            (before.lines().collect(), after.lines().collect());
        let most = before.len().min(after.len());
        let same_start = (0..most).take_while(|&i| before[i] == after[i]).count();
        let ends = before.iter().rev().zip(after.iter().rev());
        let same_end = ends
            .take(most - same_start)
            .take_while(|(one, other)| one == other)
            .count();
        let changed = |sign: char, lines: &[&str]| -> String {
            let changed = &lines[same_start..lines.len() - same_end];
            changed
                .iter()
                .map(|line| format!("{sign} {line}\n"))
                .collect()
        };
        format!(
            "{}\n{}{}",
            self.path.display(),
            changed('-', &before),
            changed('+', &after)
        )
    }
}

/// What is in the file at `path`, or `None` when there is no such file.
pub fn read(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        // A link to something that is not there right now is still somebody's.
        Err(err) if err.kind() == ErrorKind::NotFound && fs::symlink_metadata(path).is_err() => {
            Ok(None)
        }
        Err(err) => Err(format!("could not read {}: {err}", path.display())),
    }
}

/// Make all of `edits`, or none of them when one cannot be made.
pub fn make(edits: &[Edit]) -> Result<(), String> {
    for (made, edit) in edits.iter().enumerate() {
        edit.make().inspect_err(|_| undo(&edits[..made]))?;
    }
    Ok(())
}

/// Put everything back to what it was before `edits`.
pub fn undo(edits: &[Edit]) {
    for edit in edits.iter().rev() {
        let undone = match &edit.before {
            Some(text) => write(&edit.path, text),
            None => remove(&edit.path),
        };
        if let Err(err) = undone {
            veil_platform::complain!("{err}");
        }
    }
}

fn write(path: &Path, text: &[u8]) -> Result<(), String> {
    save_atomic(path, text).map_err(|err| err.to_string())
}

fn remove(path: &Path) -> Result<(), String> {
    match fs::remove_file(path) {
        Err(err) if err.kind() != ErrorKind::NotFound => {
            Err(format!("could not remove {}: {err}", path.display()))
        }
        _ => Ok(()),
    }
}
