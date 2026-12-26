//! `config.toml` as it is right now: read again whenever it changes, and written without losing
//! what its owner put in it.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use veil_core::config_file::write_changes;
use veil_core::{Config, ConfigFile};
use veil_export::{claim_name, save_atomic};

use super::in_short;

pub struct ConfigStore {
    path: PathBuf,
    read: Mutex<Read>,
}

struct Read {
    stamp: Option<Stamp>,
    config: Arc<Config>,
    /// Why nobody can tell what the file says, if so.
    unknown: Option<String>,
    problems: Vec<String>,
    /// Why Veil does not write to the file, if so.
    locked: Option<String>,
}

/// What tells one version of the file from the next. In the Nix store all of them have the same
/// time, but each has a path of its own.
type Stamp = (PathBuf, Option<SystemTime>, u64);

fn stamp(path: &Path) -> Option<Stamp> {
    let file = fs::metadata(path).ok()?;
    let real = fs::canonicalize(path).ok()?;
    Some((real, file.modified().ok(), file.len()))
}

impl ConfigStore {
    pub fn open(path: PathBuf) -> Self {
        let read = Mutex::new(Read::now(&path, None));
        Self { path, read }
    }

    pub fn get(&self) -> Arc<Config> {
        Arc::clone(&self.lock().config)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// What is wrong with the file, one line each.
    pub fn problems(&self) -> Vec<String> {
        self.lock().problems.clone()
    }

    /// Why nobody can tell what the file says, if so. The configuration is another one then.
    #[cfg_attr(
        all(windows, not(test)),
        expect(dead_code, reason = "no compositor gets the shortcuts there")
    )]
    pub fn unknown(&self) -> Option<String> {
        self.lock().unknown.clone()
    }

    /// Why nothing can be saved, when that is known before trying.
    pub fn locked(&self) -> Option<String> {
        self.lock().locked.clone()
    }

    /// Read the file again if it changed since last time, and say whether it had.
    pub fn refresh(&self) -> bool {
        let now = stamp(&self.path);
        let mut read = self.lock();
        if read.stamp == now {
            return false;
        }
        *read = Read::now(&self.path, Some(Arc::clone(&read.config)));
        true
    }

    /// Write what differs between `from` and `to`, leaving the rest of the file as it is. The
    /// answer is what is to be told although that went well, such as a mistake that somebody made in
    /// the file since it was read.
    pub fn save(&self, from: &Config, to: &Config) -> Result<Option<String>, String> {
        let text = match fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(err) if err.kind() == ErrorKind::NotFound => String::new(),
            Err(err) => return Err(format!("could not read {}: {err}", self.path.display())),
        };
        if let Some(reason) = lock_on(&self.path, &ConfigFile::read(&text)) {
            return Err(reason);
        }
        let written = write_changes(&text, from, to).map_err(|err| err.to_string())?;
        let mut notes = Vec::new();
        if written.is_anew {
            let copy = self.keep_a_copy()?;
            notes.push(format!(
                "config.toml had to be written anew. The way it was, with its comments, it is in {}",
                veil_platform::folders().short(&copy)
            ));
        }
        if written.text != text {
            save_atomic(&self.path, written.text.as_bytes()).map_err(|err| err.to_string())?;
        }
        let known = self.problems();
        self.refresh();
        let mut new = self.problems();
        new.retain(|problem| !known.contains(problem));
        notes.extend(in_short(&new).map(|new| format!("Check config.toml: {new}")));
        Ok((!notes.is_empty()).then(|| notes.join(". ")))
    }

    /// Copy the file to one beside it, for the same people to read.
    fn keep_a_copy(&self) -> Result<PathBuf, String> {
        let copy = claim_name(&self.path.with_extension("toml.veil-backup"));
        let copy = copy.map_err(|err| err.to_string())?;
        match fs::copy(&self.path, &copy) {
            Ok(_) => Ok(copy),
            Err(err) => {
                let _ = fs::remove_file(&copy);
                Err(format!("could not copy {}: {err}", self.path.display()))
            }
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Read> {
        self.read.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Why `file`, read from `path`, is not Veil's to write.
fn lock_on(path: &Path, file: &ConfigFile) -> Option<String> {
    let real = fs::canonicalize(path);
    if real.is_ok_and(|real| real.starts_with("/nix/store")) {
        return Some("config.toml is managed by Nix: change it there".into());
    }
    let broken = "config.toml is not valid TOML, so it is left alone: fix or delete it first";
    file.unreadable.then(|| broken.into())
}

impl Read {
    /// `before` is what the file said last. Veil goes on with that for as long as there is a mistake
    /// in the file that keeps it from being read, as it is likely being edited.
    fn now(path: &Path, before: Option<Arc<Config>>) -> Self {
        // Stamped first: a change while reading is then seen as a newer version.
        let stamp = stamp(path);
        let (unknown, locked) = match fs::read_to_string(path) {
            Err(err) if err.kind() != ErrorKind::NotFound => {
                let reason = format!("could not be read: {err}");
                (reason.clone(), Some(format!("config.toml {reason}")))
            }
            text => {
                let file = ConfigFile::read(&text.unwrap_or_default());
                let locked = lock_on(path, &file);
                let mut problems = file.problems.iter().map(ToString::to_string);
                if !file.unreadable {
                    return Self {
                        stamp,
                        unknown: None,
                        problems: problems.collect(),
                        locked,
                        config: Arc::new(file.config),
                    };
                }
                (problems.next().unwrap_or_default(), locked)
            }
        };
        let meanwhile = if before.is_some() {
            "going on with what it said before"
        } else {
            "using the defaults"
        };
        Self {
            stamp,
            config: before.unwrap_or_default(),
            problems: vec![format!("{unknown}; {meanwhile}")],
            unknown: Some(unknown),
            locked,
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use veil_core::AudioMode;

    use super::*;

    /// A configuration file of the test's own, removed with its folder at the end.
    struct Written(PathBuf);

    impl Written {
        fn new(name: &str, text: &str) -> Self {
            let folder =
                std::env::temp_dir().join(format!("veil-config-{}-{name}", std::process::id()));
            fs::create_dir(&folder).unwrap();
            let file = Self(folder.join("config.toml"));
            fs::write(&file.0, text).unwrap();
            file
        }
    }

    impl Drop for Written {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
            let _ = fs::remove_dir(self.0.parent().unwrap());
        }
    }

    #[test]
    fn an_edited_file_is_read_again() {
        let file = Written::new("edited", "[general]\nshow_toast = false\n");
        let store = ConfigStore::open(file.0.clone());
        assert!(!store.get().general.show_toast);
        assert!(!store.refresh());
        fs::write(
            &file.0,
            "[general]\nshow_toast = true\njpeg_quality = \"best\"\n",
        )
        .unwrap();
        assert!(store.refresh());
        assert!(store.get().general.show_toast);
        assert_eq!(store.problems().len(), 1);
        fs::remove_file(&file.0).unwrap();
        assert!(store.refresh());
        assert!(store.problems().is_empty());
    }

    #[test]
    fn saving_is_seen_at_once_and_keeps_comments() {
        let file = Written::new("saved", "# mine\n[general]\nshow_toast = true\n");
        let store = ConfigStore::open(file.0.clone());
        let from = store.get();
        let mut to = Config::clone(&from);
        to.general.show_toast = false;
        assert_eq!(store.save(&from, &to), Ok(None));
        assert!(!store.get().general.show_toast);
        assert_eq!(
            fs::read_to_string(&file.0).unwrap(),
            "# mine\n[general]\nshow_toast = false\n"
        );
    }

    #[test]
    fn a_mistake_made_meanwhile_is_told_once() {
        let file = Written::new("meanwhile", "[record]\nfps = \"many\"\n");
        let store = ConfigStore::open(file.0.clone());
        let from = store.get();
        let mut to = Config::clone(&from);
        to.general.show_toast = false;
        assert_eq!(store.save(&from, &to), Ok(None), "it was told already");

        let since = "[record]\nfps = \"many\"\n[general]\njpeg_quality = \"best\"\n";
        fs::write(&file.0, since).unwrap();
        let told = store.save(&from, &to).unwrap().expect("nobody is told");
        let mistake = "Check config.toml: general.jpeg_quality: ";
        assert!(told.starts_with(mistake) && !told.contains("fps"), "{told}");
        assert_eq!(store.save(&to, &from), Ok(None));
    }

    #[test]
    fn a_file_that_has_to_be_written_anew_is_kept_as_it_was() {
        let text = "# mine\ngeneral.show_toast = true\n";
        let file = Written::new("anew", text);
        let store = ConfigStore::open(file.0.clone());
        let from = store.get();
        let mut to = Config::clone(&from);
        to.general.show_toast = false;
        let copies = ["config.toml.veil-backup", "config.toml (2).veil-backup"];
        for name in copies {
            fs::write(&file.0, text).unwrap();
            store.refresh();
            let note = store.save(&from, &to).unwrap().expect("nobody is told");
            assert!(note.ends_with(name), "{note}");
            assert!(!store.get().general.show_toast);
            let copy = file.0.with_file_name(name);
            assert_eq!(fs::read_to_string(&copy).unwrap(), text);
        }
        for name in copies {
            fs::remove_file(file.0.with_file_name(name)).unwrap();
        }
    }

    #[test]
    fn a_mistake_while_editing_changes_nothing() {
        let file = Written::new("mistake", "[hotkeys]\ncapture = \"Super+S\"\n");
        let store = ConfigStore::open(file.0.clone());
        fs::write(&file.0, "[hotkeys]\ncapture = \"Super+S\n").unwrap();
        assert!(store.refresh());
        assert_eq!(store.get().hotkeys.capture, "Super+S");
        assert!(store.unknown().is_some() && store.locked().is_some());
        let told = store.problems();
        assert_eq!(told.len(), 1);
        assert!(told[0].starts_with("this is not valid TOML: "), "{told:?}");
        assert!(told[0].ends_with("; going on with what it said before"));
        fs::write(&file.0, "[hotkeys]\ncapture = \"Super+F1\"\n").unwrap();
        assert!(store.refresh());
        assert_eq!(store.get().hotkeys.capture, "Super+F1");
        assert_eq!((store.unknown(), store.locked()), (None, None));
    }

    /// As in the Nix store, where every file has the same time.
    #[cfg(unix)]
    #[test]
    fn a_link_to_another_version_is_seen() {
        let file = Written::new("linked", "");
        fs::remove_file(&file.0).unwrap();
        let versions = ["both", "none"].map(|audio| {
            let version = file.0.with_file_name(audio);
            fs::write(&version, format!("[record]\naudio = \"{audio}\"\n")).unwrap();
            let version_file = fs::File::options().write(true).open(&version).unwrap();
            version_file.set_modified(SystemTime::UNIX_EPOCH).unwrap();
            version
        });
        std::os::unix::fs::symlink(&versions[0], &file.0).unwrap();
        let store = ConfigStore::open(file.0.clone());
        assert_eq!(store.get().record.audio, AudioMode::Both);
        fs::remove_file(&file.0).unwrap();
        std::os::unix::fs::symlink(&versions[1], &file.0).unwrap();
        assert!(store.refresh());
        assert_eq!(store.get().record.audio, AudioMode::None);
        for version in versions {
            fs::remove_file(version).unwrap();
        }
    }

    #[test]
    fn a_file_that_is_not_toml_is_never_written_over() {
        let text = "[general\nshow_toast = false\n";
        let file = Written::new("broken", text);
        let store = ConfigStore::open(file.0.clone());
        let mut to = Config::default();
        to.general.show_toast = false;
        let refusal = store.save(&Config::default(), &to).unwrap_err();
        assert_eq!(store.locked(), Some(refusal));
        assert_eq!(fs::read_to_string(&file.0).unwrap(), text);
        // Once it is mended there is nothing against it.
        fs::write(&file.0, "[general]\nshow_toast = true\n").unwrap();
        store.refresh();
        assert_eq!(store.locked(), None);
        assert_eq!(store.save(&Config::default(), &to), Ok(None));
        assert!(!store.get().general.show_toast);
    }
}
