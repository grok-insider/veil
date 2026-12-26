use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use rune::{ElementInfo, Env, Mods, PhysicalInput, PhysicalKeyCode, Runtime};
use veil_core::RecordKind;
use veil_core::trim::{Handle, TrimQualityMode, TrimSession};
use veil_platform::ocr::find_in_path;
use veil_platform::programs::Stop;
use veil_platform::trim::{picture_at, probe};

use super::timeline::handle_at;
use super::*;
use crate::fixture::TRIM_SCENES;

/// The window, and a clock for it.
struct Window {
    rt: Runtime<TrimState>,
    frames: u32,
}

impl Window {
    fn with(path: Option<PathBuf>) -> Self {
        let env = Env {
            system_dark: true,
            scale: 1.0,
        };
        let rt = app(path, None).headless_runtime(TRIM_SIZE, env);
        let mut window = Self { rt, frames: 0 };
        window.frame();
        window
    }

    fn scene(name: &str) -> Self {
        let mut window = Self::with(None);
        let scene = TRIM_SCENES.iter().find(|scene| scene.0 == name).unwrap();
        window.rt.update(|state, _| scene.1(state));
        window.frame();
        window
    }

    fn frame(&mut self) {
        self.frames += 1;
        self.rt.frame(f64::from(self.frames) / 60.0);
    }

    /// Let it go on until `is_so`.
    fn until(&mut self, what: &str, is_so: impl Fn(&TrimState) -> bool) {
        const LIMIT: Duration = Duration::from_secs(30);
        let start = Instant::now();
        while !is_so(&self.rt.state) {
            assert!(start.elapsed() < LIMIT, "not {what}: {:?}", self.note());
            thread::sleep(Duration::from_millis(5));
            self.frame();
        }
    }

    /// Open the clip that is waited for, and see its first picture.
    fn opened(path: &Path) -> Self {
        let mut window = Self::with(Some(path.into()));
        window.until("opened", |state| {
            state.clip.as_ref().is_some_and(Clip::is_complete)
        });
        window
    }

    fn key(&mut self, key: Key) {
        self.key_with(key, Mods::default());
    }

    fn key_with(&mut self, key: Key, mods: Mods) {
        self.rt.key(KeyEvent { key, mods });
        self.frame();
    }

    /// Hold the key at this place of the keyboard until it has come this many times.
    fn hold(&mut self, at: PhysicalKeyCode, key: Key, times: u32) {
        let mods = Mods::default();
        for time in 0..times {
            let input = PhysicalInput::Key {
                key: at,
                mods,
                pressed: true,
                repeat: time > 0,
                text: None,
                consumed_mods: Mods::default(),
            };
            let key = key.clone();
            self.rt
                .physical_key_input(input, KeyEvent { key, mods }, None);
            self.frame();
        }
    }

    fn typed(&mut self, typed: &str) {
        self.key(Key::Text(typed.into()));
    }

    fn press(&mut self, key: &str) {
        let (x, y) = self.rt.find(key).unwrap_or_else(|| panic!("no {key}"));
        self.rt.pointer_down(x, y);
        self.rt.pointer_up(x, y);
        self.frame();
    }

    /// Drag what is on the timeline at one moment to another.
    fn drag(&mut self, from: u64, to: u64) {
        let [left, top, width, height] = self.rect("trim-timeline");
        let duration = self.session().media.duration_ms;
        let x = |ms| left + TrimSession::ms_to_frac(ms, duration) * width;
        let y = top + height / 2.0;
        self.rt.pointer_down(x(from), y);
        self.rt.pointer_move(x(to), y);
        self.rt.pointer_up(x(to), y);
        self.frame();
    }

    fn rect(&self, key: &str) -> [f32; 4] {
        let elements = self.rt.elements();
        let element = elements.iter().find(|e| e.key.as_deref() == Some(key));
        element.unwrap_or_else(|| panic!("no {key}")).rect
    }

    fn is_off(&self, key: &str) -> bool {
        let elements = self.rt.elements();
        let element = elements.iter().find(|e| e.key.as_deref() == Some(key));
        element.unwrap_or_else(|| panic!("no {key}")).disabled
    }

    fn session(&self) -> &TrimSession {
        &self.rt.state.clip.as_ref().unwrap().session
    }

    fn note(&self) -> Option<&str> {
        self.rt.state.note.as_ref().map(|note| note.text.as_str())
    }
}

/// A folder of its own with clips in it, which goes away with it.
struct Folder(PathBuf);

impl Folder {
    /// `None` where there is no ffmpeg, unless `VEIL_REQUIRE_TOOLS` says that there has to be.
    fn for_clips(name: &str) -> Option<Self> {
        let is_here = find_in_path("ffmpeg") && find_in_path("ffprobe");
        let has_to_be = std::env::var_os("VEIL_REQUIRE_TOOLS").is_some();
        assert!(is_here || !has_to_be, "ffmpeg is not installed");
        let name = format!("veil-trimmer-{name}-{}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        is_here.then(|| {
            // Windows gives process numbers again, and what still has a clip open keeps it there.
            let _ = fs::remove_dir_all(&folder);
            fs::create_dir_all(&folder).unwrap();
            Self(folder)
        })
    }

    /// This many seconds of a picture that changes 25 times in each, with sound.
    fn clip(&self, name: &str, seconds: u32) -> PathBuf {
        let path = self.0.join(name);
        let made = Command::new("ffmpeg")
            .args(["-v", "error", "-f", "lavfi", "-i"])
            .arg(format!("testsrc2=s=160x120:r=25:d={seconds}"))
            .args(["-f", "lavfi", "-i"])
            .arg(format!("sine=d={seconds}"))
            .args([
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-pix_fmt",
                "yuv420p",
                "-g",
                "50",
            ])
            .args(["-c:a", "aac"])
            .arg(&path)
            .status()
            .unwrap();
        assert!(made.success());
        path
    }

    fn names(&self) -> Vec<String> {
        let entries = fs::read_dir(&self.0).unwrap();
        let mut names: Vec<_> = entries
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    /// How many programs have something in it as an argument. `None` where that cannot be seen: on
    /// Windows, and in Wine, which would take minutes to read all of the `/proc` around it.
    fn readers(&self) -> Option<usize> {
        if cfg!(windows) {
            return None;
        }
        let folder = self.0.to_str().unwrap();
        let processes = fs::read_dir("/proc").ok()?.flatten();
        let lines = processes.filter_map(|process| fs::read(process.path().join("cmdline")).ok());
        let is_here = |line: &Vec<u8>| String::from_utf8_lossy(line).contains(folder);
        Some(lines.filter(is_here).count())
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn duration(path: &Path) -> u64 {
    probe(path, &Stop::default()).unwrap().duration_ms
}

#[test]
fn everything_can_be_done_with_the_keys_and_the_pointer() {
    let mut window = Window::scene("trim-video");
    window.press("trim-reset");
    assert!(!window.session().has_timeline_edits());

    let go = |window: &mut Window, ms| {
        let session = &mut window.rt.state.clip.as_mut().unwrap().session;
        session.set_playhead(ms);
    };
    go(&mut window, 2_000);
    window.typed("i");
    go(&mut window, 6_000);
    window.typed("o");
    go(&mut window, 4_000);
    window.typed("x");
    let session = window.session();
    assert_eq!((session.in_ms, session.out_ms), (2_000, 6_000));
    assert_eq!(session.cuts.len(), 1);
    let id = session.cuts[0].id;
    assert!(window.rt.find(&format!("trim-cut-chip-{id}")).is_some());

    window.key(Key::Command('z'));
    assert!(window.session().cuts.is_empty());
    window.key(Key::Command('y'));
    assert_eq!(window.session().cuts.len(), 1);
    window.key(Key::Command('z'));
    let shift = Mods {
        shift: true,
        ..Mods::default()
    };
    window.key_with(Key::Command('z'), shift);
    assert_eq!(window.session().cuts.len(), 1);

    let before = window.session().cuts[0];
    window.drag(before.start_ms, before.start_ms - 500);
    let longer = window.session().cuts[0];
    assert!(longer.start_ms.abs_diff(before.start_ms - 500) <= 20);
    assert_eq!(longer.end_ms, before.end_ms);
    window.drag(longer.end_ms, longer.end_ms + 500);
    assert!(window.session().cuts[0].end_ms > longer.end_ms);
    let wide = window.session().cuts[0];
    let middle = wide.start_ms.midpoint(wide.end_ms);
    window.drag(middle, middle + 400);
    let moved = window.session().cuts[0];
    assert!(moved.start_ms > wide.start_ms);
    assert_eq!(moved.duration_ms(), wide.duration_ms());

    // It is still the one that was moved.
    window.key(Key::Delete);
    assert!(window.session().cuts.is_empty());

    window.drag(2_000, 1_000);
    assert!(window.session().in_ms.abs_diff(1_000) <= 20);
    window.drag(3_000, 5_000);
    assert!(window.session().playhead_ms.abs_diff(5_000) <= 20);
    window.key(Key::Home);
    assert_eq!(window.session().playhead_ms, window.session().in_ms);
    window.key(Key::Right);
    assert!(window.session().playhead_ms > window.session().in_ms);

    window.press("trim-mute");
    assert!(window.session().mute_audio);
    window.press("trim-fmt-gif");
    assert_eq!(window.session().output, RecordKind::Gif);
    assert!(window.rt.find("trim-mute").is_none());
    window.press("trim-gif-fps-24");
    window.press("trim-gif-w-480");
    assert_eq!(window.session().gif_fps, Some(24));
    assert_eq!(window.session().gif_max_width, Some(480));
    window.press("trim-gif-w-own");
    assert_eq!(window.session().gif_max_width, None);
    assert!(window.rt.live_only_warnings().is_empty());
}

#[test]
fn a_key_that_is_held_does_not_do_it_again_and_again() {
    let mut window = Window::scene("trim-exporting");
    let is_looping = window.session().looping;
    window.hold(PhysicalKeyCode::KeyL, Key::Text("l".into()), 4);
    assert_ne!(window.session().looping, is_looping);
    // Twice is what cancels it.
    window.hold(PhysicalKeyCode::Escape, Key::Escape, 4);
    assert_eq!(
        window.note(),
        Some("Still exporting. Close again to cancel it")
    );

    let before = window.session().playhead_ms;
    window.hold(PhysicalKeyCode::ArrowRight, Key::Right, 4);
    let moved = (window.session().playhead_ms - before) as f64;
    assert!((moved - 4_000.0 / 60.0).abs() <= 1.0, "{moved}");
}

#[test]
fn letters_of_other_alphabets_are_the_keys_they_are_on() {
    let mut window = Window::scene("trim-copy");
    let before = window.session().in_ms;
    window.key(Key::End);
    for _ in 0..60 {
        window.key(Key::Left);
    }
    let there = window.session().playhead_ms;
    window.hold(PhysicalKeyCode::KeyI, Key::Text("ш".into()), 1);
    assert_eq!(window.session().in_ms, there);
    window.hold(PhysicalKeyCode::KeyZ, Key::Command('я'), 1);
    assert_eq!(window.session().in_ms, before);
}

#[test]
fn a_drag_that_is_escaped_changes_nothing() {
    let mut window = Window::scene("trim-video");
    let before = window.session().cuts[0];
    let [left, top, width, height] = window.rect("trim-timeline");
    let x = |ms| left + TrimSession::ms_to_frac(ms, 12_400) * width;
    let y = top + height / 2.0;
    window.rt.pointer_down(x(before.start_ms), y);
    window.rt.pointer_move(x(2_000), y);
    window.frame();
    assert!(window.session().cuts[0].start_ms < 2_100);
    window.key(Key::Escape);
    window.rt.pointer_up(x(2_000), y);
    window.frame();
    assert_eq!(window.session().cuts[0], before);
    assert_eq!(window.session().playhead_ms, 3_450);
}

#[test]
fn what_is_taken_hold_of() {
    let window = Window::scene("trim-video");
    let mut session = window.session().clone();
    let id = session.cuts[0].id;
    let width = 1_240.0;
    let at = |session: &TrimSession, ms: f32| handle_at(session, ms / 10.0, width);
    assert_eq!(at(&session, 1_600.0), Handle::In);
    assert_eq!(at(&session, 1_520.0), Handle::In);
    assert_eq!(at(&session, 10_480.0), Handle::Out);
    assert_eq!(at(&session, 4_800.0), Handle::CutStart(id));
    assert_eq!(at(&session, 6_240.0), Handle::CutEnd(id));
    let held_at = 700;
    assert_eq!(at(&session, 5_500.0), Handle::Cut { id, held_at });
    assert_eq!(at(&session, 3_000.0), Handle::Playhead);
    assert_eq!(at(&session, 12_000.0), Handle::Playhead);

    // However little is kept, both of its ends can be pulled away from the other.
    session.reset();
    session.set_in(5_000);
    session.set_out(5_100);
    assert_eq!(at(&session, 4_990.0), Handle::In);
    assert_eq!(at(&session, 5_110.0), Handle::Out);
}

#[test]
fn nothing_pushes_the_buttons_out_of_the_window() {
    for scene in TRIM_SCENES.iter().filter(|scene| scene.0 != "trim-empty") {
        for width in [TRIM_SIZE.0, 620.0, 1_600.0] {
            let mut window = Window::scene(scene.0);
            window.rt.set_viewport((width, TRIM_SIZE.1), 1.0);
            window.frame();
            let last = window.rt.state.export.is_some();
            let last = if last { "trim-cancel" } else { "trim-export" };
            for key in [last, "trim-replace", "trim-reset", "trim-loop", "thumb-11"] {
                let [left, top, wide, high] = window.rect(key);
                let is_inside = left >= 0.0 && left + wide <= width && top + high <= TRIM_SIZE.1;
                assert!(is_inside, "{}: {key} at {left},{top} in {width}", scene.0);
            }
            let end = |key| window.rect(key)[0] + window.rect(key)[2];
            assert!(end("thumb-11") <= end("trim-timeline") + 0.5);
        }
    }
}

#[test]
fn the_keyboard_reaches_every_button() {
    let is_button = |element: &ElementInfo| element.role == "button" && !element.disabled;
    for scene in TRIM_SCENES {
        let mut window = Window::scene(scene.0);
        let buttons = window.rt.elements().into_iter().filter(is_button);
        let buttons: BTreeSet<_> = buttons.map(|button| button.key.unwrap()).collect();
        let mut reached = BTreeSet::new();
        for _ in &buttons {
            window.key(Key::Tab);
            reached.extend(window.rt.presented_focus_key().map(str::to_owned));
        }
        assert_eq!(reached, buttons, "{}", scene.0);
    }

    let mut window = Window::scene("trim-video");
    window.press("trim-fmt-gif");
    // Space goes on playing after a click.
    assert_eq!(window.rt.presented_focus_key(), None);
    while window.rt.presented_focus_key() != Some("trim-gif-w-480") {
        window.key(Key::Tab);
    }
    window.key(Key::Enter);
    assert_eq!(window.session().gif_max_width, Some(480));
    assert!(window.rt.state.export.is_none());
}

#[test]
fn a_choice_that_cannot_be_made_is_off() {
    // It has a cut in the middle.
    let window = Window::scene("trim-video");
    assert!(window.is_off("trim-qual-copy"));
    assert!(!window.is_off("trim-qual-acc"));
    assert!(!window.is_off("trim-replace"));
    let mut window = Window::scene("trim-copy");
    assert!(!window.is_off("trim-qual-copy"));
    window.press("trim-qual-acc");
    assert_eq!(window.session().quality, Some(TrimQualityMode::Accurate));
    window.press("trim-reset");
    assert!(window.is_off("trim-replace"));
    let window = Window::scene("trim-exporting");
    assert!(window.is_off("trim-replace"));
}

#[test]
fn only_the_last_place_counts_while_scrubbing() {
    let Some(folder) = Folder::for_clips("scrub") else {
        return;
    };
    let clip = folder.clip("clip.mp4", 12);
    let mut window = Window::opened(&clip);
    let mut most = folder.readers();
    for n in 0..45 {
        window.key(Key::Right);
        if n % 9 == 0 {
            window.drag(1_000 * n / 4, 11_000 - 1_000 * n / 5);
        }
        most = most.max(folder.readers());
        thread::sleep(Duration::from_millis(20));
        most = most.max(folder.readers());
    }
    assert!(
        most.is_none_or(|most| most == 1),
        "{most:?} read it at once"
    );
    window.until("at rest", |state| {
        state.clip.as_ref().is_some_and(Clip::is_complete)
    });
    let session = window.session();
    let room = window.rt.state.room;
    let last = picture_at(session, session.playhead_ms, room, &Stop::default()).unwrap();
    let stage = &window.rt.state.clip.as_ref().unwrap().stage;
    assert_eq!(stage.size(), (last.width, last.height));
    let is_same = stage.with_rgba(|_, _, shown| shown == &last.rgba[..]);
    assert_eq!(is_same, Some(true));
}

#[test]
fn playing_goes_on_with_what_is_kept() {
    let Some(folder) = Folder::for_clips("play") else {
        return;
    };
    let mut window = Window::opened(&folder.clip("clip.mp4", 6));
    window.typed(" ");
    window.until("playing", |state| {
        state.clip.as_ref().unwrap().session.playhead_ms > 200
    });
    // It begins again where it is, or where something is left.
    window
        .rt
        .update(|state, _| state.edit(|session| session.set_in(4_000)));
    window.until("further on", |state| {
        state.clip.as_ref().unwrap().session.playhead_ms > 4_200
    });
    assert!(window.rt.state.clip.as_ref().unwrap().is_playing());
    window.typed(" ");
    assert!(!window.rt.state.clip.as_ref().unwrap().is_playing());
    window.typed("l");
    window.key(Key::End);
    window.key(Key::Left);
    window.key_with(
        Key::Left,
        Mods {
            shift: true,
            ..Mods::default()
        },
    );
    window.press("trim-play");
    window.until("over", |state| !state.clip.as_ref().unwrap().is_playing());
    assert_eq!(window.session().playhead_ms, 5_960);
    // From there it can only begin again.
    window.press("trim-play");
    assert_eq!(window.session().playhead_ms, 4_000);
}

#[test]
fn replacing_asks_first_and_starts_over() {
    let Some(folder) = Folder::for_clips("replace") else {
        return;
    };
    let clip = folder.clip("clip.mp4", 6);
    let mut window = Window::opened(&clip);
    assert!(window.is_off("trim-replace"));
    window
        .rt
        .update(|state, _| state.edit(|session| session.set_in(4_000)));
    window.frame();
    let is_done = |state: &TrimState| state.export.is_none() && state.opening.is_none();
    window.press("trim-replace");
    assert!(is_done(&window.rt.state));
    assert_eq!(
        window.note(),
        Some("Press Replace again to write over clip.mp4")
    );
    // Something else was done in the meantime, so it asks again.
    window.key(Key::Right);
    window.press("trim-replace");
    assert!(is_done(&window.rt.state));
    window.press("trim-replace");
    window.until("replaced", is_done);
    assert_eq!(window.note(), Some("Replaced clip.mp4"));
    assert_eq!(folder.names(), ["clip.mp4"]);
    let left = duration(&clip);
    assert!((1_990..2_050).contains(&left), "{left} ms");
    assert_eq!(window.session().media.duration_ms, left);
    assert!(!window.session().has_timeline_edits());
    // What was cut is gone, and there is nothing to be cut again.
    for _ in 0..2 {
        window.rt.update(|state, _| state.start_export(true));
        window.until("over", is_done);
    }
    assert_eq!(duration(&clip), left);
}

#[test]
fn a_clip_is_let_go_of_before_it_is_replaced() {
    let Some(folder) = Folder::for_clips("let-go") else {
        return;
    };
    let clip = folder.clip("clip.mp4", 6);
    let mut window = Window::opened(&clip);
    let is_playing = |window: &Window| window.rt.state.clip.as_ref().unwrap().is_playing();
    window.typed(" ");
    for (part, goes_on) in [(0.9, true), (1.0, false)] {
        let mut export = Export::staged(part);
        export.replaced = Some(clip.clone());
        window.rt.state.export = Some(export);
        window.frame();
        assert_eq!(is_playing(&window), goes_on, "at {part}");
    }
}

#[test]
fn an_export_goes_on_without_its_clip() {
    let Some(folder) = Folder::for_clips("export") else {
        return;
    };
    let clip = folder.clip("clip.mp4", 6);
    let other = folder.clip("other.mp4", 2);
    let mut window = Window::opened(&clip);
    window
        .rt
        .update(|state, _| state.edit(|session| session.set_out(3_000)));
    window.key(Key::Enter);
    assert!(window.rt.state.export.is_some());
    // One is enough.
    window.key(Key::Enter);
    window.rt.update(|state, _| state.open_file(other.clone()));
    window.until("the other", |state| {
        state.clip.as_ref().unwrap().session.media.path == other
    });
    window.until("exported", |state| state.export.is_none());
    assert_eq!(window.note(), Some("Saved clip-trimmed.mp4"));
    assert_eq!(
        folder.names(),
        ["clip-trimmed.mp4", "clip.mp4", "other.mp4"]
    );
    let made = duration(&folder.0.join("clip-trimmed.mp4"));
    assert!((2_990..3_050).contains(&made), "{made} ms");
    assert!(duration(&clip) >= 6_000);
}

#[test]
fn what_is_no_clip_leaves_the_one_that_is_there() {
    let Some(folder) = Folder::for_clips("no-clip") else {
        return;
    };
    let words = folder.0.join("words.mp4");
    fs::write(&words, "not a clip").unwrap();
    let mut window = Window::with(Some(words.clone()));
    window.until("told", |state| state.note.is_some());
    assert!(
        window
            .note()
            .unwrap()
            .starts_with("words.mp4 could not be opened: ")
    );
    assert!(window.rt.find("trim-empty").is_some());

    let clip = folder.clip("clip.mp4", 2);
    window.rt.update(|state, _| state.open_file(clip.clone()));
    window.until("opened", |state| state.clip.is_some());
    assert_eq!(window.note(), None);
    window
        .rt
        .update(|state, _| state.edit(|session| session.set_in(500)));
    window.rt.update(|state, _| state.open_file(words.clone()));
    window.until("told", |state| state.note.is_some());
    assert_eq!(window.session().media.path, clip);
    assert_eq!(window.session().in_ms, 500);
}

#[test]
fn a_clip_can_be_chosen_with_the_dialog_of_the_desktop() {
    let mut window = Window::with(None);
    window.press("trim-open");
    let (_, options) = window.rt.file_dialog().expect("no dialog");
    assert_eq!(options.title, "Open a clip");
    window.rt.resolve_file_dialog(None).unwrap();
    window.frame();
    assert_eq!(window.rt.state.being_opened(), None);

    window.key(Key::Command('o'));
    let none = PathBuf::from("/nowhere/clip.mp4");
    window.rt.resolve_file_dialog(Some(none)).unwrap();
    window.until("told", |state| state.note.is_some());
    let note = window.note().unwrap();
    assert!(note.starts_with("clip.mp4 could not be opened: "), "{note}");
}

#[test]
fn closing_leaves_nothing_behind() {
    let Some(folder) = Folder::for_clips("close") else {
        return;
    };
    let clip = folder.clip("clip.mp4", 30);
    let mut window = Window::opened(&clip);
    window.typed(" ");
    window.until("playing", |state| {
        state.clip.as_ref().unwrap().session.playhead_ms > 100
    });
    assert_ne!(folder.readers(), Some(0));
    window.typed(" ");
    // Encoding this much takes a while.
    window.rt.update(|state, _| {
        state.choose(|session| session.quality = Some(TrimQualityMode::Accurate));
    });
    window.key(Key::Enter);
    window.until("under way", |_| folder.names().len() > 2);
    assert_eq!(window.rt.request_close(), CloseResponse::Defer);
    assert_eq!(
        window.note(),
        Some("Still exporting. Close again to cancel it")
    );
    window.typed(" ");
    assert_eq!(window.rt.request_close(), CloseResponse::Defer);
    assert_eq!(window.rt.request_close(), CloseResponse::Close);
    assert_eq!(folder.names(), ["clip.mp4"]);
    let gone = Instant::now() + Duration::from_secs(2);
    while folder.readers() > Some(0) {
        assert!(Instant::now() < gone, "something still reads it");
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn an_export_can_be_called_off() {
    let Some(folder) = Folder::for_clips("cancel") else {
        return;
    };
    let mut window = Window::opened(&folder.clip("clip.mp4", 30));
    window.rt.update(|state, _| {
        state.choose(|session| session.quality = Some(TrimQualityMode::Accurate));
    });
    window.press("trim-export");
    window.until("under way", |state| {
        state
            .export
            .as_ref()
            .is_some_and(|export| export.part > 0.0)
    });
    window.press("trim-cancel");
    window.until("called off", |state| state.export.is_none());
    assert_eq!(window.note(), Some("Cancelled. Nothing has changed"));
    assert_eq!(folder.names(), ["clip.mp4"]);
}
