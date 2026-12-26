//! The window of the settings. It writes what was changed in it to `config.toml`, and nothing
//! else.
//!
//! What is chosen goes at once to a copy of the configuration. What is typed stays the way it is
//! typed, and is read whenever it is shown or saved. With a mistake in it nothing is saved.

mod controls;
mod fields;
mod pages;
mod pressed;

use std::path::Path;
use std::sync::Arc;
use std::thread;

use rune::{AppHandle, CloseResponse, FileDialogOptions, Icon, Key, KeyEvent, TextEdit, Tx};
use veil_core::config_file::with_changes;
use veil_core::{Config, Folders, HotkeyAction, HotkeysConfig};
use veil_platform::ocr::{self, Language};

use crate::autostart::Switch;
use crate::clipboard::Clipboard;
use crate::setup::{self, Shortcuts};
use crate::theme;

use self::pressed::Waiting;

pub use self::fields::Field;
pub use self::pages::view;

pub const SETTINGS_SIZE: (f32, f32) = (780.0, 620.0);
pub const SETTINGS_LEAST_SIZE: (f32, f32) = (480.0, 360.0);

/// Writes what is different from the first configuration to the second. Answers with what is to
/// be told although that went well.
pub type Save = Arc<dyn Fn(&Config, &Config) -> Result<Option<Told>, String> + Send + Sync>;

/// Reads the configuration again if it has changed since. The answer comes with the reason why
/// nothing can be written there, if there is one.
pub type Look = Arc<dyn Fn() -> (Config, Option<String>) + Send + Sync>;

/// Puts words in the clipboard that stay there once the window is closed.
type CopyText = Arc<dyn Fn(&str) -> Result<(), String> + Send + Sync>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Section {
    #[default]
    General,
    Capture,
    Editor,
    Recording,
    Text,
    Sharing,
    Shortcuts,
}

impl Section {
    const ALL: [Self; 7] = [
        Self::General,
        Self::Capture,
        Self::Editor,
        Self::Recording,
        Self::Text,
        Self::Sharing,
        Self::Shortcuts,
    ];

    const fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Capture => "Capture",
            Self::Editor => "Editor",
            Self::Recording => "Recording",
            Self::Text => "Text",
            Self::Sharing => "Sharing",
            Self::Shortcuts => "Shortcuts",
        }
    }

    const fn icon(self) -> &'static Icon {
        match self {
            Self::General => &theme::ICON_SLIDERS,
            Self::Capture => &theme::ICON_CAPTURE,
            Self::Editor => &theme::ICON_PEN,
            Self::Recording => &theme::ICON_VIDEO,
            Self::Text => &theme::ICON_OCR,
            Self::Sharing => &theme::ICON_UPLOAD,
            Self::Shortcuts => &theme::ICON_KEYBOARD,
        }
    }
}

/// The languages that text can be read in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Languages {
    #[default]
    Unasked,
    Asked,
    /// Those that were chosen first, as it was when they were found, so that none moves from under
    /// the pointer.
    Found {
        /// What was chosen and is not there.
        missing: Vec<Language>,
        installed: Vec<Language>,
    },
    /// Why there are none to choose from.
    Unknown(String),
}

impl Languages {
    pub fn found(installed: Vec<Language>, written: &str) -> Self {
        let is_chosen = |language: &&Language| ocr::is_written(language, written, &installed);
        let (chosen, others): (Vec<_>, Vec<_>) = installed.iter().partition(is_chosen);
        Self::Found {
            missing: ocr::missing(written, &installed),
            installed: [chosen, others].concat().into_iter().cloned().collect(),
        }
    }

    /// Whether both have the same ones, in whatever order.
    fn has_the_same_as(&self, other: &Self) -> bool {
        let same = |some: &[Language], others: &[Language]| {
            some.len() == others.len() && some.iter().all(|one| others.contains(one))
        };
        match (self, other) {
            (
                Self::Found { missing, installed },
                Self::Found {
                    missing: their_missing,
                    installed: their_installed,
                },
            ) => same(missing, their_missing) && same(installed, their_installed),
            _ => self == other,
        }
    }
}

/// What there is to say about what was done last.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Told {
    Good(String),
    Bad(String),
}

impl Told {
    /// Once everything is saved, `note` about that and what came of having the `shortcuts` be the
    /// new ones.
    pub fn once_saved(
        note: Option<String>,
        shortcuts: Result<Option<String>, String>,
    ) -> Option<Self> {
        let told = |begins: &str, notes: [Option<String>; 2]| {
            let notes = notes.into_iter().flatten().collect::<Vec<_>>();
            (!notes.is_empty()).then(|| format!("{begins}{}", notes.join(". ")))
        };
        match shortcuts {
            Ok(other) => told("Saved. ", [note, other]).map(Self::Good),
            Err(problem) => told("Saved, but ", [Some(problem), note]).map(Self::Bad),
        }
    }
}

/// What is done for the window away from it, since it takes a while.
#[derive(Clone)]
pub struct Outside {
    /// Where to answer. Without it everything is done on the spot.
    window: Option<AppHandle<SettingsState>>,
    save: Save,
    look: Option<Look>,
    /// Whether Veil does without the shortcuts it took itself, so that they can be pressed here.
    pub rest_shortcuts: Arc<dyn Fn(bool) + Send + Sync>,
    copy: CopyText,
    give_shortcuts: fn(&HotkeysConfig) -> Result<String, String>,
    languages: fn() -> Result<Vec<Language>, String>,
}

impl Outside {
    pub fn new(
        window: AppHandle<SettingsState>,
        save: Save,
        look: Look,
        clipboard: Clipboard,
    ) -> Self {
        Self {
            window: Some(window),
            save,
            look: Some(look),
            rest_shortcuts: Arc::new(|_| {}),
            copy: Arc::new(move |words| clipboard.copy_text(words)),
            give_shortcuts: setup::give_here,
            languages: || ocr::installed_languages().map_err(|err| err.to_string()),
        }
    }
}

/// Nothing outside, for pictures of the window and for tests.
impl Default for Outside {
    fn default() -> Self {
        Self {
            window: None,
            save: Arc::new(|_, _| Ok(None)),
            look: None,
            rest_shortcuts: Arc::new(|_| {}),
            copy: Arc::new(|_| Ok(())),
            give_shortcuts: |_| Ok(String::new()),
            languages: || Ok(Vec::new()),
        }
    }
}

/// What the window opens with.
pub struct Start {
    pub config: Config,
    /// Where that is written, the way people write it.
    pub file: String,
    /// Why nothing can be written there, if so.
    pub locked: Option<String>,
    pub folders: Folders,
    pub shortcuts: Shortcuts,
    /// What can be put on keys here.
    pub actions: Vec<HotkeyAction>,
    /// Whether Veil starts with Windows, where this window can change it.
    pub autostart: Option<Switch>,
    pub outside: Outside,
}

impl Default for Start {
    fn default() -> Self {
        Self {
            config: Config::default(),
            file: "~/.config/veil/config.toml".into(),
            locked: None,
            folders: Folders::of("~".into()),
            shortcuts: Shortcuts::Taken,
            actions: HotkeyAction::ALL.to_vec(),
            autostart: None,
            outside: Outside::default(),
        }
    }
}

pub struct SettingsState {
    pub section: Section,
    /// With everything that was chosen since it was opened, but for what was typed.
    pub config: Config,
    /// As it is in the file.
    saved: Config,
    /// One for each of [`Field::ALL`].
    texts: Vec<TextEdit>,
    /// What is still being typed. It is too soon to say what is wrong with it.
    typing: Option<Field>,
    waiting: Option<Waiting>,
    pub languages: Languages,
    /// Until it is known which languages there are by now.
    is_asking: bool,
    /// Until the dialog for a folder is closed.
    is_choosing: bool,
    pub told: Option<Told>,
    /// Something is being done outside, and has to end before the window goes.
    is_busy: bool,
    /// How often something was saved.
    saves: u32,
    /// Asked once to go with something unsaved.
    is_warned: bool,
    file: String,
    locked: Option<String>,
    folders: Folders,
    shortcuts: Shortcuts,
    actions: Vec<HotkeyAction>,
    autostart: Option<Switch>,
    outside: Outside,
}

impl Default for SettingsState {
    fn default() -> Self {
        Self::new(Start::default())
    }
}

impl SettingsState {
    pub fn new(start: Start) -> Self {
        let texts = Field::ALL.map(|field| TextEdit::new(field.text(&start.config)));
        Self {
            section: Section::default(),
            saved: start.config.clone(),
            config: start.config,
            texts: texts.into(),
            typing: None,
            waiting: None,
            languages: Languages::default(),
            is_asking: false,
            is_choosing: false,
            told: start.locked.clone().map(Told::Bad),
            is_busy: false,
            saves: 0,
            is_warned: false,
            file: start.file,
            locked: start.locked,
            folders: start.folders,
            shortcuts: start.shortcuts,
            actions: start.actions,
            autostart: start.autostart,
            outside: start.outside,
        }
    }

    fn edit(&self, field: Field) -> &TextEdit {
        &self.texts[place(field)]
    }

    fn edit_mut(&mut self, field: Field) -> &mut TextEdit {
        &mut self.texts[place(field)]
    }

    fn write(&mut self, field: Field, text: &str) {
        self.edit_mut(field).replace_text(text);
        self.touched();
    }

    fn typed(&mut self, field: Field) {
        self.typing = Some(field);
        self.touched();
    }

    fn leave(&mut self, field: Field) {
        if self.typing == Some(field) {
            self.typing = None;
        }
    }

    fn change(&mut self, change: impl FnOnce(&mut Config)) {
        change(&mut self.config);
        self.touched();
    }

    /// What was told about the last thing done does not go with this one.
    fn touched(&mut self) {
        self.is_warned = false;
        self.told = self.locked.clone().map(Told::Bad);
    }

    /// Whether the window has `field` for people to see, with the rest as it is.
    fn is_shown(&self, field: Field) -> bool {
        let is_field =
            !matches!(field, Field::Shortcut(_)) || !matches!(self.shortcuts, Shortcuts::ByHand(_));
        is_field && field.is_used(&self.config)
    }

    /// The configuration with all that was typed, and what is wrong with that. What cannot be seen
    /// is no reason to complain, and what nobody has touched stays the way it was written.
    fn read(&self) -> (Config, Vec<(Field, String)>) {
        let mut config = self.config.clone();
        let mut problems = Vec::new();
        for field in Field::ALL
            .into_iter()
            .filter(|field| self.is_written(*field))
        {
            if let Err(problem) = field.put(&self.edit(field).text, &mut config) {
                problems.push((field, problem));
            }
        }
        for (action, found) in config.hotkeys.read() {
            let field = Field::Shortcut(action);
            if let Err(problem) = found
                && problems.iter().all(|(other, _)| *other != field)
            {
                problems.push((field, problem));
            }
        }
        problems.retain(|(field, _)| self.is_shown(*field));
        (config, problems)
    }

    /// Whether somebody has written something else in `field`.
    fn is_written(&self, field: Field) -> bool {
        self.edit(field).text != field.text(&self.saved)
    }

    fn has_changes(&self) -> bool {
        let (config, problems) = self.read();
        config != self.saved
            || problems.iter().any(|(field, _)| self.is_written(*field))
            || self.autostart.as_ref().is_some_and(Switch::is_changed)
    }

    fn can_save(&self) -> bool {
        self.locked.is_none() && !self.is_busy
    }

    pub fn go_to(&mut self, section: Section, tx: &mut Tx) {
        self.stop_waiting(tx);
        self.section = section;
        self.ask_for_languages(tx);
    }

    /// Find out which languages there are by now, if they are to be seen. Until then those that were
    /// there stay.
    fn ask_for_languages(&mut self, tx: &mut Tx) {
        if self.section != Section::Text || self.is_asking {
            return;
        }
        self.is_asking = true;
        if self.languages == Languages::Unasked {
            self.languages = Languages::Asked;
        }
        self.apart(
            tx,
            |outside| (outside.languages)(),
            |state, found, _| {
                state.is_asking = false;
                let found = match found {
                    Ok(installed) => Languages::found(installed, &state.config.ocr.language),
                    Err(reason) => Languages::Unknown(reason),
                };
                if !found.has_the_same_as(&state.languages) {
                    state.languages = found;
                }
            },
        );
    }

    /// Take notice of what was done elsewhere while the window was not in use.
    pub fn look_again(&mut self, tx: &mut Tx) {
        self.ask_for_languages(tx);
        let Some(look) = self.outside.look.clone() else {
            return;
        };
        let saves = self.saves;
        self.apart(
            tx,
            move |_| (saves, look()),
            |state, (saves, (config, locked)), _| {
                // What was read before the last time it was saved is old.
                if saves == state.saves {
                    state.renew(config, locked);
                }
            },
        );
    }

    /// Show what the file says by `now`, but for what was changed here.
    fn renew(&mut self, now: Config, locked: Option<String>) {
        if self.locked != locked {
            self.locked = locked;
            self.told = self.locked.clone().map(Told::Bad);
        }
        if now == self.saved {
            return;
        }
        let Ok(config) = with_changes(&now, &self.saved, &self.config) else {
            return;
        };
        for field in Field::ALL {
            let theirs = field.text(&now);
            if !self.is_written(field) && self.edit(field).text != theirs {
                self.edit_mut(field).replace_text(theirs);
            }
        }
        self.config = config;
        self.saved = now;
    }

    /// What is to be saved. With something wrong in it, go there instead.
    fn ready(&mut self, tx: &mut Tx) -> Option<Config> {
        if !self.can_save() {
            return None;
        }
        self.typing = None;
        self.is_warned = false;
        let (config, problems) = self.read();
        if let Some((field, _)) = problems.first() {
            self.go_to(field.section(), tx);
            tx.focus_when_shown(field.key(), true);
            self.told = Some(Told::Bad("Not saved: this has to be right first".into()));
            return None;
        }
        if let Some(Err(err)) = self.autostart.as_mut().map(Switch::apply) {
            self.told = Some(Told::Bad(err));
            return None;
        }
        self.is_busy = true;
        self.told = Some(Told::Good("Saving…".into()));
        Some(config)
    }

    /// Save, and close the window when there is nothing to be told.
    fn save(&mut self, tx: &mut Tx) {
        let Some(config) = self.ready(tx) else {
            return;
        };
        let before = self.saved.clone();
        self.apart(
            tx,
            move |outside| {
                let told = (outside.save)(&before, &config)?;
                Ok((config, told))
            },
            Self::done,
        );
    }

    /// Save, and give the compositor the shortcuts.
    fn give_shortcuts(&mut self, tx: &mut Tx) {
        let Some(config) = self.ready(tx) else {
            return;
        };
        let before = self.saved.clone();
        self.apart(
            tx,
            move |outside| {
                let saved = (outside.save)(&before, &config)?;
                let given = (outside.give_shortcuts)(&config.hotkeys);
                // Why saving did not change them is of no interest any more.
                let with_note = |words| match &saved {
                    Some(Told::Good(note)) => format!("{note}. {words}"),
                    _ => words,
                };
                let told = match given {
                    Ok(text) => Told::Good(with_note(without_list(&text))),
                    Err(problem) => Told::Bad(with_note(controls::sentence(&problem))),
                };
                Ok((config, Some(told)))
            },
            Self::done,
        );
    }

    fn done(&mut self, saved: Result<(Config, Option<Told>), String>, tx: &mut Tx) {
        self.is_busy = false;
        let (config, told) = match saved {
            Ok(saved) => saved,
            Err(reason) => {
                self.told = Some(Told::Bad(controls::sentence(&reason)));
                return;
            }
        };
        // Something may have been changed since that was sent.
        (self.config, _) = self.read();
        self.saved = config;
        self.saves += 1;
        let meanwhile = || Told::Good("Saved, but for what you have changed since".into());
        self.told = told.or_else(|| self.has_changes().then(meanwhile));
        if self.told.is_none() {
            tx.close_window();
        }
    }

    /// Do `work` away from the UI thread, and give `then` what came of it.
    fn apart<T: Send + 'static>(
        &mut self,
        tx: &mut Tx,
        work: impl FnOnce(&Outside) -> T + Send + 'static,
        then: fn(&mut Self, T, &mut Tx),
    ) {
        let outside = self.outside.clone();
        let Some(window) = outside.window.clone() else {
            let done = work(&outside);
            return then(self, done, tx);
        };
        let started = thread::Builder::new().spawn(move || {
            let done = work(&outside);
            window.update(move |state, tx| then(state, done, tx));
        });
        if let Err(err) = started {
            (self.is_busy, self.is_asking) = (false, false);
            self.told = Some(Told::Bad(format!("Veil could not start a thread: {err}")));
        }
    }

    /// Whether the window may go. With something in it that is not saved, only the second time.
    fn may_close(&mut self) -> bool {
        if self.is_busy {
            return false;
        }
        if self.is_warned || !self.has_changes() {
            return true;
        }
        self.is_warned = true;
        let warning = "Your changes are not saved. Close again to throw them away";
        self.told = Some(Told::Bad(warning.into()));
        false
    }

    fn choose_folder(&mut self, field: Field, now: &Path, tx: &mut Tx) {
        if self.is_choosing {
            return;
        }
        self.is_choosing = true;
        let options = FileDialogOptions {
            title: "Choose a folder".into(),
            directory: Some(now.to_path_buf()),
            ..FileDialogOptions::default()
        };
        tx.open_folder(options, move |state: &mut Self, chosen, _| {
            state.is_choosing = false;
            match chosen {
                Ok(Some(folder)) => state.take_folder(field, &folder),
                Ok(None) => {}
                Err(err) => {
                    let problem = format!("The desktop has no dialog: {err}");
                    state.told = Some(Told::Bad(problem));
                }
            }
        });
    }

    fn take_folder(&mut self, field: Field, folder: &Path) {
        if let Some(text) = self.folders.written(folder) {
            self.write(field, &text);
        } else {
            let problem = "Veil cannot write down what that folder is called: choose another one";
            self.told = Some(Told::Bad(problem.into()));
        }
    }

    fn copy(&mut self, words: &'static str, tx: &mut Tx) {
        self.apart(
            tx,
            move |outside| (outside.copy)(words).map(|()| words),
            |state, copied, _| {
                state.told = Some(match copied {
                    Ok(words) => Told::Good(format!("Copied {words}")),
                    Err(reason) => Told::Bad(controls::sentence(&reason)),
                });
            },
        );
    }

    fn choose_language(&mut self, language: &Language) {
        let Languages::Found { installed, .. } = &self.languages else {
            return;
        };
        let written = &self.config.ocr.language;
        let chosen = ocr::with_or_without(written, language, installed);
        self.change(|config| config.ocr.language = chosen);
    }
}

fn place(field: Field) -> usize {
    let place = Field::ALL.iter().position(|other| *other == field);
    place.expect("every field is in the list of all of them")
}

/// What `veil setup` says without the shortcuts, which are in the window already.
fn without_list(text: &str) -> String {
    let lines = text.lines().filter(|line| !line.starts_with(' '));
    lines.collect::<Vec<_>>().join(" ").replacen(':', ".", 1)
}

pub fn on_key(state: &mut SettingsState, event: &KeyEvent, tx: &mut Tx) -> bool {
    match event.key {
        Key::Escape => {
            if state.may_close() {
                tx.close_window();
            }
        }
        Key::Command('s') if !tx.key_repeat() => state.save(tx),
        _ => return false,
    }
    true
}

pub fn on_close_request(state: &mut SettingsState, _: &mut Tx) -> CloseResponse {
    if state.may_close() {
        CloseResponse::Close
    } else {
        CloseResponse::Defer
    }
}

/// Nothing that the window was given is of use any more.
pub fn on_close(state: &mut SettingsState, tx: &mut Tx) {
    state.stop_waiting(tx);
    *state = SettingsState::default();
}

#[cfg(test)]
mod tests;
