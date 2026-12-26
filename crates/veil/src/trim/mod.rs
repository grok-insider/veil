//! The trimmer (`veil trim`): a window with a clip in it, to cut off its ends or pieces of its
//! middle and make a video or a GIF of the rest, or to put that in the place of the clip.

mod clip;
mod export;
#[cfg(test)]
mod tests;
mod timeline;
mod view;

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Instant;

use rune::{App, AppSpec, CloseResponse, Cursor, FileDialogOptions, Key, KeyEvent, Tx, Waker};
use veil_core::CaptureFrame;
use veil_core::trim::TrimSession;
use veil_platform::trim::Playing;

use self::clip::{Clip, News, Opening};
use self::export::{Ended, Export};
use crate::daemon::name_of;
use crate::overlay::us_character;
use crate::theme;

pub const TRIM_SIZE: (f32, f32) = (880.0, 580.0);

#[derive(Default)]
pub struct TrimState {
    pub dark: Option<bool>,
    waker: Option<Waker>,
    /// What to open once there is a window.
    waiting: Option<PathBuf>,
    /// It takes the place of the clip once it is known to be one.
    opening: Option<Opening>,
    clip: Option<Clip>,
    export: Option<Export>,
    /// There until something else is done.
    note: Option<Note>,
    /// How big the place for the picture is, in pixels of the screen. 0 before it is there.
    room: (u32, u32),
    /// What the pointer looks like over the timeline.
    cursor: Cursor,
}

struct Note {
    text: String,
    about: About,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum About {
    News,
    Problem,
    /// Asks whether to, and doing it again is the answer.
    Replacing,
    Leaving,
}

/// Tells the window something from another thread.
struct Tell<T> {
    news: Sender<T>,
    wake: Waker,
}

fn channel<T>(wake: &Waker) -> (Tell<T>, Receiver<T>) {
    let (news, heard) = mpsc::channel();
    let wake = Waker::clone(wake);
    (Tell { news, wake }, heard)
}

impl<T> Tell<T> {
    fn tell(&self, news: T) {
        // Nobody hears it when the window has moved on to something else.
        if self.news.send(news).is_ok() {
            (self.wake)();
        }
    }
}

impl<T> Clone for Tell<T> {
    fn clone(&self) -> Self {
        Self {
            news: self.news.clone(),
            wake: Waker::clone(&self.wake),
        }
    }
}

pub fn spec() -> AppSpec<TrimState> {
    AppSpec {
        fonts: theme::FONTS,
        families: theme::FAMILIES,
        on_key: Some(on_key),
        poll: Some(poll),
        setup: Some(setup),
        ..AppSpec::new("Veil Trimmer", TRIM_SIZE, TrimState::default, view::view)
    }
}

/// The window with the clip at `path` in it, or with nothing until one is dropped on it.
pub fn app(path: Option<PathBuf>, dark: Option<bool>) -> App<TrimState> {
    App::new(spec())
        .init(move || TrimState {
            dark,
            waiting: path,
            ..TrimState::default()
        })
        .on_close_request(on_close_request)
        .on_close(on_close)
}

fn setup(state: &mut TrimState, waker: Waker) {
    state.waker = Some(waker);
    if let Some(path) = state.waiting.take() {
        state.open_file(path);
    }
}

fn poll(state: &mut TrimState, _t: f64, tx: &mut Tx) -> bool {
    let opened = state.hear_opening(tx);
    let heard = state.hear_clip();
    let played = state.play_on(tx);
    let exported = state.hear_export();
    opened || heard || played || exported
}

impl TrimState {
    /// How it is in the middle of something, for a picture of it. Nothing is read or written.
    pub fn staged(
        session: TrimSession,
        stage: &CaptureFrame,
        strip: impl IntoIterator<Item = CaptureFrame>,
    ) -> Self {
        Self {
            clip: Some(Clip::staged(session, stage, strip)),
            ..Self::default()
        }
    }

    /// The same with an export this far, from 0 to 1.
    pub fn exporting(mut self, part: f32) -> Self {
        self.export = Some(Export::staged(part));
        self
    }

    /// The same once something has gone wrong.
    pub fn failed(mut self, reason: &str) -> Self {
        self.complain(reason.into());
        self
    }

    fn open_file(&mut self, path: PathBuf) {
        self.note = None;
        self.open(path);
    }

    /// Ask for a clip with the dialog of the desktop.
    fn choose_file(&mut self, tx: &mut Tx) {
        let options = FileDialogOptions {
            title: "Open a clip".into(),
            ..FileDialogOptions::default()
        };
        let clips = ["mp4", "m4v", "mov", "mkv", "webm", "avi", "ts", "gif"];
        let options = options.filter("Videos and GIFs", &clips);
        tx.open_file(options, |state: &mut Self, chosen, _| match chosen {
            Ok(Some(path)) => state.open_file(path),
            Ok(None) => {}
            Err(err) => state.complain(format!("The desktop has no dialog: {err}")),
        });
    }

    fn open(&mut self, path: PathBuf) {
        match &self.waker {
            Some(waker) => self.opening = Some(Opening::start(path, waker)),
            None => self.waiting = Some(path),
        }
    }

    /// What is on its way to being opened.
    fn being_opened(&self) -> Option<&Path> {
        let opening = self.opening.as_ref().map(|opening| &opening.path);
        opening.or(self.waiting.as_ref()).map(PathBuf::as_path)
    }

    fn say(&mut self, text: String) {
        self.note = Some(Note {
            text,
            about: About::News,
        });
    }

    fn complain(&mut self, text: String) {
        self.note = Some(Note {
            text,
            about: About::Problem,
        });
    }

    /// Whether to do what `about` tells. The first time it is asked, with `question`.
    fn is_sure(&mut self, about: About, question: String) -> bool {
        if self.note.as_ref().is_some_and(|note| note.about == about) {
            self.note = None;
            return true;
        }
        self.note = Some(Note {
            text: question,
            about,
        });
        false
    }

    /// Do something with the clip.
    fn act(&mut self, act: impl FnOnce(&mut Clip)) {
        if let Some(clip) = &mut self.clip {
            self.note = None;
            act(clip);
        }
    }

    /// Go somewhere else in the clip, which stops playing.
    fn go(&mut self, go: impl FnOnce(&mut TrimSession)) {
        self.act(|clip| clip.go(go));
    }

    /// Change what is kept of the clip. Playing goes on with it.
    fn edit(&mut self, edit: impl FnOnce(&mut TrimSession)) {
        self.act(|clip| clip.edit(edit));
    }

    /// Change what is made of what is kept.
    fn choose(&mut self, choose: impl FnOnce(&mut TrimSession)) {
        self.act(|clip| choose(&mut clip.session));
    }

    /// Cut out something around the playhead.
    fn cut(&mut self) {
        let mut is_cut = true;
        self.edit(|session| is_cut = session.add_cut_at_playhead().is_some());
        if !is_cut {
            self.complain("There would be nothing left".into());
        }
    }

    fn remove_selected_cut(&mut self) -> bool {
        let clip = self.clip.as_ref();
        let Some(id) = clip.and_then(|clip| clip.session.selected_cut) else {
            return false;
        };
        self.edit(|session| session.remove_cut(id));
        true
    }

    /// Give the picture this much room.
    fn make_room(&mut self, room: (u32, u32)) {
        self.room = room;
        if let Some(clip) = &mut self.clip {
            clip.make_room(room);
        }
    }

    /// Make a file of what is kept, in the place of the clip or beside it.
    fn start_export(&mut self, replace: bool) {
        // The clip that is here is about to go, and with it what was cut.
        if self.export.is_some() || self.opening.is_some() {
            return;
        }
        let (Some(clip), Some(waker)) = (&self.clip, self.waker.clone()) else {
            return;
        };
        let session = clip.session.clone();
        let plan = match session.plan(replace) {
            Ok(plan) => plan,
            Err(reason) => return self.complain(reason.into()),
        };
        if replace {
            let name = name_of(&session.media.path);
            let mut question = format!("Press Replace again to write over {name}");
            if let Some(sooner) = sooner(&session, plan.starts_ms) {
                question += &format!(". It will begin {sooner} sooner");
            }
            if !self.is_sure(About::Replacing, question) {
                return;
            }
        }
        self.act(Clip::pause);
        self.export = Some(Export::start(session, plan, &waker));
    }

    fn cancel_export(&mut self) {
        if let Some(export) = &self.export {
            export.cancel();
        }
    }

    fn hear_opening(&mut self, tx: &mut Tx) -> bool {
        let mut opened = None;
        let opening = self.opening.take_if(|opening| {
            opened = opening.opened();
            opened.is_some()
        });
        let (Some(opening), Some(opened)) = (opening, opened) else {
            return false;
        };
        let name = name_of(&opening.path);
        match opened {
            Ok(media) => {
                tx.set_title(name);
                self.clip = Some(opening.clip(media, self.room));
            }
            Err(reason) => {
                // Whatever was there before can be gone on with, unless it is that very file.
                self.clip
                    .take_if(|clip| clip.session.media.path == opening.path);
                self.complain(format!("{name} could not be opened: {reason}"));
            }
        }
        true
    }

    fn hear_clip(&mut self) -> bool {
        let Some(clip) = &mut self.clip else {
            return false;
        };
        let mut problem = None;
        let mut heard = false;
        while let Some(news) = clip.news() {
            heard = true;
            match news {
                News::Learned(Ok(pictures)) => clip.learn(pictures),
                News::Learned(Err(reason)) => {
                    problem = Some(format!("Not all of it can be read: {reason}"));
                }
                News::Slot(slot, picture) => clip.fill(slot, &picture),
                News::Picture(found) => {
                    if let Err(reason) = clip.found(found) {
                        problem = Some(format!("The picture cannot be shown: {reason}"));
                    }
                }
            }
        }
        if let Some(problem) = problem {
            self.complain(problem);
        }
        heard
    }

    /// Show what is due of a clip that is being played.
    fn play_on(&mut self, tx: &mut Tx) -> bool {
        let now = Instant::now();
        let Some((is_new, playing)) = self.clip.as_mut().and_then(|clip| clip.play_on(now)) else {
            return false;
        };
        match playing {
            Playing::For(left) => tx.wake_after(left),
            Playing::Waiting => {}
            Playing::Over => return true,
            Playing::Failed(reason) => {
                self.complain(format!("It could not be played on: {reason}"));
                return true;
            }
        }
        is_new
    }

    fn hear_export(&mut self) -> bool {
        let Some(export) = &mut self.export else {
            return false;
        };
        let before = export.part;
        let Some(ended) = export.hear() else {
            if let Some(clip) = &mut self.clip
                && export.is_about_to_replace(&clip.session.media.path)
            {
                // Windows replaces no file while it is being read.
                clip.pause();
            }
            return export.part != before;
        };
        self.export = None;
        match ended {
            Ended::Saved(path) => self.say(format!("Saved {}", name_of(&path))),
            Ended::Replaced(path) => {
                self.say(format!("Replaced {}", name_of(&path)));
                let clip = self.clip.as_ref();
                if clip.is_some_and(|clip| clip.session.media.path == path) {
                    // What was cut is not in the file any more.
                    self.open(path);
                }
            }
            Ended::Cancelled => self.say("Cancelled. Nothing has changed".into()),
            Ended::Failed(reason) => self.complain(format!("Could not export: {reason}")),
        }
        true
    }
}

/// How much before what is kept a copy that begins at `starts_ms` does, when it does.
fn sooner(session: &TrimSession, starts_ms: u64) -> Option<String> {
    let sooner = session.in_ms.checked_sub(starts_ms).filter(|ms| *ms > 0)?;
    Some(format!("{:.2} s", (sooner as f64 / 1000.0).max(0.01)))
}

/// Whether the window can go. While a file is being made that is asked first.
fn on_close_request(state: &mut TrimState, _tx: &mut Tx) -> CloseResponse {
    let question = "Still exporting. Close again to cancel it";
    if state.export.is_none() || state.is_sure(About::Leaving, question.into()) {
        CloseResponse::Close
    } else {
        CloseResponse::Defer
    }
}

fn on_close(state: &mut TrimState, _tx: &mut Tx) {
    state.opening = None;
    state.clip = None;
    if let Some(export) = state.export.take() {
        export.give_up();
    }
}

pub fn on_key(state: &mut TrimState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    tx.instant();
    let key = &in_latin(&ev.key, tx);
    let goes_on = matches!(key, Key::Left | Key::Right | Key::Command('z' | 'y'));
    if tx.key_repeat() && !goes_on {
        // It was done when the key was pressed.
        return true;
    }
    let far = if ev.mods.shift { 10 } else { 1 };
    match key {
        Key::Escape => {
            if on_close_request(state, tx) == CloseResponse::Close {
                tx.close_window();
            }
        }
        Key::Enter => state.start_export(false),
        Key::Command('o') => state.choose_file(tx),
        Key::Command('z') if !ev.mods.shift => state.edit(|session| {
            session.undo();
        }),
        Key::Command('z' | 'y') => state.edit(|session| {
            session.redo();
        }),
        Key::Left => state.go(|session| session.step_frames(-far)),
        Key::Right => state.go(|session| session.step_frames(far)),
        Key::Home => state.go(|session| session.set_playhead(session.in_ms)),
        Key::End => state.go(|session| session.set_playhead(session.out_ms)),
        Key::Delete | Key::Backspace => return state.remove_selected_cut(),
        Key::Text(typed) if !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt => {
            match typed.to_lowercase().as_str() {
                " " => state.act(Clip::play_or_pause),
                "i" => state.edit(set_in),
                "o" => state.edit(set_out),
                "x" => state.cut(),
                "l" => state.edit(loop_or_not),
                "m" => state.choose(mute_or_not),
                _ => return false,
            }
        }
        _ => return false,
    }
    true
}

/// What is on the same key of a US keyboard, for a letter of another alphabet.
fn in_latin(key: &Key, tx: &Tx) -> Key {
    let there = || tx.physical_key().and_then(us_character);
    let other = match key {
        Key::Text(typed) if !typed.is_ascii() => there().map(|letter| Key::Text(letter.into())),
        Key::Command(typed) if !typed.is_ascii() => there().map(Key::Command),
        _ => None,
    };
    other.unwrap_or_else(|| key.clone())
}

// What the buttons and the keys do.

fn set_in(session: &mut TrimSession) {
    session.set_in(session.playhead_ms);
}

fn set_out(session: &mut TrimSession) {
    session.set_out(session.playhead_ms);
}

fn loop_or_not(session: &mut TrimSession) {
    session.looping = !session.looping;
}

fn mute_or_not(session: &mut TrimSession) {
    session.mute_audio = !session.mute_audio && !session.media.audio.is_empty();
}
