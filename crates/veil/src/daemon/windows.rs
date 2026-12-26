//! The two ordinary windows: the settings and the trimmer.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use veil_core::{Config, HotkeysConfig};
use veil_platform::start_detached;

use super::config::ConfigStore;
use super::{Daemon, settings_app};
use crate::autostart::Switch;
use crate::clipboard::Clipboard;
use crate::settings::{Outside, SettingsState, Start, Told};
use crate::{setup, startup, trim};

impl Daemon {
    pub fn show_settings(self: &Arc<Self>) {
        if self.app.is_visible() {
            self.app.update(SettingsState::look_again);
        } else {
            let (daemon, stay) = (Arc::clone(self), self.stay());
            let save = Arc::new(move |from: &Config, to: &Config| {
                // Stays until the window is closed.
                let _ = &stay;
                let sync = |_: &_, is_choice| daemon.sync_shortcuts(is_choice);
                save(&daemon.config, from, to, sync)
            });
            let daemon = Arc::clone(self);
            let look = move || {
                daemon.refresh_config();
                now(&daemon.config)
            };
            let daemon = Arc::downgrade(self);
            let rest_shortcuts = move |is_resting| {
                if let Some(daemon) = daemon.upgrade() {
                    daemon.rest_shortcuts(is_resting);
                }
            };
            let clipboard = self.clipboard.clone();
            let mut outside = Outside::new(self.app.clone(), save, Arc::new(look), clipboard);
            outside.rest_shortcuts = Arc::new(rest_shortcuts);
            let start = start(&self.config, outside);
            self.app
                .update(move |state, _| *state = SettingsState::new(start));
        }
        self.app.open();
    }
}

/// Run the settings window by itself, with no daemon to ask for it.
pub fn open_settings() -> Result<(), String> {
    let store = Arc::new(ConfigStore::open(veil_core::config::config_path()));
    let app = settings_app();
    let [saves, looks] = [Arc::clone(&store), Arc::clone(&store)];
    let save = move |from: &Config, to: &Config| save(&saves, from, to, setup::sync);
    let look = move || {
        looks.refresh();
        now(&looks)
    };
    let clipboard = Clipboard::new(false);
    let outside = Outside::new(app.handle(), Arc::new(save), Arc::new(look), clipboard);
    let start = start(&store, outside);
    app.init(move || SettingsState::new(start)).try_run()
}

/// Write what was changed in the settings, and have `sync` pass the shortcuts on. The answer is what
/// that did not lead to.
fn save(
    store: &ConfigStore,
    from: &Config,
    to: &Config,
    sync: impl FnOnce(&HotkeysConfig, bool) -> Result<Option<String>, String>,
) -> Result<Option<Told>, String> {
    let before = store.get();
    let note = store.save(from, to)?;
    let hotkeys = &store.get().hotkeys;
    Ok(Told::once_saved(
        note,
        sync(hotkeys, *hotkeys != before.hotkeys),
    ))
}

/// What the file says, and why it is not to be written to, if so.
fn now(store: &ConfigStore) -> (Config, Option<String>) {
    (Config::clone(&store.get()), store.locked())
}

/// What the settings show when they open.
fn start(store: &ConfigStore, outside: Outside) -> Start {
    let folders = veil_platform::folders();
    let (config, locked) = now(store);
    Start {
        config,
        file: folders.short(store.path()),
        locked,
        folders,
        shortcuts: setup::shortcuts_here(),
        actions: setup::actions_here(),
        autostart: Switch::now(),
        outside,
    }
}

/// Run the trimmer on `path`, or on whatever is dropped on it.
pub fn open_trimmer(path: Option<PathBuf>) -> Result<(), String> {
    let config = ConfigStore::open(veil_core::config::config_path()).get();
    let app = trim::app(path, config.appearance.theme.dark()).float_on_open();
    let window = app.handle();
    // There is nobody to ask whether an export may be cancelled.
    startup::when_told_to_stop(move || window.update(|_, tx| tx.close_window()));
    app.try_run()
}

/// Open the trimmer in a process of its own, which gives everything back when it is closed and
/// cannot take a recording or a pin with it if a file proves too much for it.
pub fn start_trimmer(path: Option<&Path>) -> Result<(), String> {
    let mut trimmer = Command::new(startup::own_program());
    trimmer.arg("trim").args(path);
    start_detached(&mut trimmer).map_err(|err| err.to_string())
}

pub fn can_be_trimmed(path: &Path) -> bool {
    let extension = path.extension().unwrap_or_default().to_string_lossy();
    ["mp4", "gif", "mov", "webm", "mkv"].contains(&extension.to_ascii_lowercase().as_str())
}
