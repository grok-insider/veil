//! The window with someone at it.

use std::collections::BTreeSet;
use std::sync::Mutex;

use rune::{ElementInfo, Env, Mods, PhysicalKeyCode as Code, Runtime, Shell};
use veil_core::config_file::write_changes;
use veil_core::{
    CaptureEvent, CommandLine, FramePreset, HotkeyAction, ImageFormat, OcrEngine, UploadProvider,
};

use super::*;

type Window = Runtime<SettingsState>;

/// High enough for any section to be seen without scrolling.
const WHOLE: (f32, f32) = (SETTINGS_SIZE.0, 1600.0);

fn window(state: SettingsState, size: (f32, f32)) -> Window {
    let env = Env {
        system_dark: true,
        scale: 1.0,
    };
    let mut window = theme::runtime(state, view, size, env);
    window.on_key = Some(on_key);
    window.frame(0.0);
    window
}

/// Have the window be as if it had opened with `state`, at a fraction of the cost.
fn open(window: &mut Window, state: SettingsState) {
    window.update(|old, _| *old = state);
    settle(window);
}

/// Draw what changed, and wait until nothing moves any more.
fn settle(window: &mut Window) {
    window.frame(0.0);
    window.settle_all();
    window.frame(0.0);
}

fn press(window: &mut Window, key: Key) {
    window.key(KeyEvent::from(key));
    window.frame(0.0);
}

/// Write `text` in `field` in the place of what it has.
fn write(window: &mut Window, field: Field, text: &str) {
    window.click(&field.key());
    press(window, Key::Command('a'));
    press(window, Key::Backspace);
    press(window, Key::Text(text.into()));
    assert_eq!(window.state.edit(field).text, text);
}

fn told(window: &Window) -> &str {
    match &window.state.told {
        Some(Told::Good(words) | Told::Bad(words)) => words,
        None => "",
    }
}

fn element(window: &Window, key: &str) -> Option<ElementInfo> {
    let mut elements = window.elements().into_iter();
    elements.find(|element| element.key.as_deref() == Some(key))
}

/// What is under a field.
fn words_of(window: &Window, field: Field) -> Option<String> {
    let element = element(window, &format!("{}-words", field.key()))?;
    element.text
}

/// The settings that are not the same, as they are written.
fn changes(from: &Config, to: &Config) -> Vec<String> {
    let text = write_changes("", from, to).unwrap().text;
    let mut section = "";
    let mut changes = Vec::new();
    for line in text.lines().filter(|line| !line.is_empty()) {
        match line.strip_prefix('[') {
            Some(name) => section = name.trim_end_matches(']'),
            None => changes.push(format!("{section}.{line}")),
        }
    }
    changes
}

/// With everything turned on that has more to set, and in every way it can be.
fn everything() -> [Config; 2] {
    let mut generic = Config::default();
    generic.general.format = ImageFormat::Jpeg;
    generic.upload.enabled = true;
    let mut cloud = generic.clone();
    cloud.upload.provider = UploadProvider::FabrialsCloud;
    cloud.ocr.engine = OcrEngine::Command;
    cloud.appearance.clean_frame_preset = FramePreset::Custom;
    [generic, cloud]
}

fn at(section: Section, config: &Config) -> SettingsState {
    let mut state = SettingsState::new(Start {
        config: config.clone(),
        shortcuts: Shortcuts::Written("Sway"),
        ..Start::default()
    });
    state.section = section;
    let installed = ["eng", "spa"].map(Language::of).into();
    state.languages = Languages::found(installed, &config.ocr.language);
    state
}

/// Every section with everything in it.
fn everywhere() -> impl Iterator<Item = SettingsState> {
    let states = |config: Config| Section::ALL.map(|section| at(section, &config));
    everything().into_iter().flat_map(states)
}

type Saved = Arc<Mutex<Vec<Vec<String>>>>;

/// Something to save to that tells what was saved. It fails while `problem` says so.
fn outside(problem: Option<&'static str>) -> (Outside, Saved) {
    let saved = Saved::default();
    let log = Arc::clone(&saved);
    let outside = Outside {
        save: Arc::new(move |from, to| {
            if let Some(problem) = problem {
                return Err(problem.into());
            }
            log.lock().unwrap().push(changes(from, to));
            Ok(None)
        }),
        ..Outside::default()
    };
    (outside, saved)
}

#[test]
fn every_control_changes_a_setting_of_its_own_and_no_other() {
    let mut all = BTreeSet::new();
    let mut window = window(SettingsState::default(), WHOLE);
    for config in everything() {
        for section in Section::ALL {
            open(&mut window, at(section, &config));
            let controls: Vec<ElementInfo> = window
                .elements()
                .into_iter()
                .filter(|element| ["checkbox", "radio", "option"].contains(&element.role))
                .collect();
            let mut alone = BTreeSet::new();
            for control in controls {
                let key = control.key.unwrap();
                open(&mut window, at(section, &config));
                window.click(&key);
                let changed = changes(&config, &window.state.config);
                if control.role != "radio" {
                    window.click(&key);
                    assert_eq!(window.state.config, config, "{key} does not go back");
                    assert_eq!(changed.len(), 1, "{key}: {changed:?}");
                } else {
                    // The one that is chosen stays so.
                    assert!(changed.len() < 2, "{key}: {changed:?}");
                }
                for change in changed {
                    assert!(
                        alone.insert(change.clone()),
                        "{key} is not the only one: {change}"
                    );
                }
            }
            all.extend(alone);
        }
    }
    let reached: BTreeSet<&str> = all.iter().filter_map(|c| c.split(" = ").next()).collect();
    let fields: BTreeSet<String> = Field::ALL.into_iter().map(Field::key).collect();
    let every = settings();
    let left: Vec<&String> = every
        .iter()
        .filter(|setting| !reached.contains(setting.as_str()) && !fields.contains(*setting))
        .collect();
    // These have their place in the overlay, or matter to very few.
    assert_eq!(
        left,
        [
            "appearance.blur_radius",
            "appearance.clean_frame_custom_color",
            "appearance.clean_frame_custom_color_to",
            "appearance.default_color",
            "appearance.default_stroke_width",
            "appearance.pixelate_block_px",
            "appearance.veil_opacity",
        ]
    );
}

/// The name of every setting there is.
fn settings() -> BTreeSet<String> {
    let mut section = String::new();
    let mut settings = BTreeSet::new();
    for line in Config::default().render().unwrap().lines() {
        if let Some((key, _)) = line.split_once(" = ") {
            settings.insert(format!("{section}.{key}"));
        } else if line.starts_with('[') {
            section = line.trim_matches(['[', ']']).to_owned();
        }
    }
    settings
}

#[test]
fn a_background_of_ones_own_can_be_chosen_again() {
    let usual = window(at(Section::Editor, &Config::default()), WHOLE);
    assert!(element(&usual, "preset-Carbon").is_some());
    assert!(element(&usual, "preset-Custom").is_none());

    let mut own = Config::default();
    own.appearance.clean_frame_preset = FramePreset::Custom;
    let mut window = window(at(Section::Editor, &own), WHOLE);
    window.click("preset-Ocean");
    assert_eq!(
        window.state.config.appearance.clean_frame_preset,
        FramePreset::Ocean
    );
    window.click("preset-Custom");
    assert_eq!(window.state.config, own);

    own.appearance.clean_frame_preset = FramePreset::Carbon;
    own.appearance.clean_frame_custom_color = "#402020".into();
    open(&mut window, at(Section::Editor, &own));
    assert!(element(&window, "preset-Custom").is_some());
}

#[test]
fn a_field_takes_the_keyboard_wherever_it_is_pressed() {
    let mut window = window(SettingsState::default(), WHOLE);
    for state in everywhere() {
        open(&mut window, state);
        for field in Field::ALL {
            let key = field.key();
            let Some(field) = element(&window, &key) else {
                continue;
            };
            let [x, y, width, height] = field.rect;
            assert!(height >= controls::HEIGHT, "{key} is {height} high");
            for (x, y) in [
                (x + 2.0, y + 2.0),
                (x + width / 2.0, y + height / 2.0),
                (x + width - 2.0, y + height - 2.0),
            ] {
                window.click("told");
                assert_ne!(window.presented_focus_key(), Some(key.as_str()));
                window.pointer_down(x, y);
                window.pointer_up(x, y);
                window.frame(0.0);
                assert_eq!(window.presented_focus_key(), Some(key.as_str()));
            }
        }
    }
}

#[test]
fn the_keyboard_reaches_everything_and_sees_where_it_is() {
    for size in [SETTINGS_SIZE, SETTINGS_LEAST_SIZE] {
        let mut window = window(SettingsState::default(), size);
        for state in everywhere() {
            open(&mut window, state);
            let is_control = |element: &ElementInfo| element.focusable && element.key.is_some();
            let controls: Vec<_> = window.elements().into_iter().filter(is_control).collect();
            let mut stops = Vec::new();
            loop {
                press(&mut window, Key::Tab);
                settle(&mut window);
                let stop = window.presented_focus_key().unwrap().to_owned();
                if stops.contains(&stop) {
                    break;
                }
                let element = element(&window, &stop).unwrap();
                assert_eq!(element.visible, element.rect, "{stop} is out of sight");
                stops.push(stop);
            }
            for control in controls {
                let key = control.key.unwrap();
                let is_one_of_several = ["radio", "tab", "option"].contains(&control.role);
                assert!(
                    is_one_of_several || stops.contains(&key),
                    "{key} is not among {stops:?}"
                );
            }
            // Of those that go together one is a stop, and the arrows lead to the others.
            let groups = ["radiogroup", "tablist", "listbox"];
            let elements = window.elements();
            for (place, group) in elements.iter().enumerate() {
                if !groups.contains(&group.role) {
                    continue;
                }
                let items: Vec<&String> = elements
                    .iter()
                    .filter(|element| element.parent == Some(place))
                    .filter_map(|element| element.key.as_ref())
                    .collect();
                let stop = stops.iter().filter(|stop| items.contains(stop));
                assert_eq!(stop.count(), 1, "{items:?} among {stops:?}");
            }
        }
    }
}

#[test]
fn arrows_go_through_what_goes_together() {
    let of = |section| window(at(section, &Config::default()), SETTINGS_SIZE);
    let focus = |window: &mut Window, key: &str| {
        let key = key.to_owned();
        window.update(move |_, tx| tx.focus(key, true));
        window.frame(0.0);
    };

    let mut general = of(Section::General);
    focus(&mut general, "format-PNG");
    press(&mut general, Key::Right);
    assert_eq!(general.state.config.general.format, ImageFormat::Webp);
    press(&mut general, Key::Left);
    assert_eq!(general.state.config.general.format, ImageFormat::Png);

    let mut tabs = of(Section::General);
    focus(&mut tabs, "tab-General");
    press(&mut tabs, Key::Down);
    assert_eq!(tabs.state.section, Section::Capture);
    press(&mut tabs, Key::Up);
    press(&mut tabs, Key::Up);
    assert_eq!(tabs.state.section, Section::Shortcuts);

    // A language is looked for with the arrows and chosen with the space bar.
    let mut text = of(Section::Text);
    focus(&mut text, "language-eng");
    press(&mut text, Key::Down);
    assert_eq!(text.presented_focus_key(), Some("language-spa"));
    assert_eq!(text.state.config.ocr.language, "");
    press(&mut text, Key::Text(" ".into()));
    assert_eq!(text.state.config.ocr.language, "spa");
}

#[test]
fn the_keys_that_press_do_so_and_no_more_than_once() {
    let mut window = window(at(Section::Capture, &Config::default()), SETTINGS_SIZE);
    window.update(|_, tx| tx.focus("window-snap", true));
    window.frame(0.0);
    for (key, is_on) in [(Key::Text(" ".into()), false), (Key::Enter, true)] {
        press(&mut window, key);
        assert_eq!(window.state.config.capture.window_snap, is_on);
    }
}

#[test]
fn nothing_goes_beyond_the_window_at_any_size() {
    for size in [
        SETTINGS_LEAST_SIZE,
        (620.0, 480.0),
        SETTINGS_SIZE,
        (1800.0, 1000.0),
    ] {
        let mut window = window(SettingsState::default(), size);
        for state in everywhere() {
            open(&mut window, state);
            for element in window.elements() {
                let [x, _, width, _] = element.rect;
                let is_inside = x >= 0.0 && x + width <= size.0 + 0.5;
                let name = element.key.or(element.text).unwrap_or(element.path);
                assert!(is_inside, "{name} ends at {} of {}", x + width, size.0);
                assert!(!element.text_cut, "{name} is cut off at {}", size.0);
            }
        }
    }
}

#[test]
fn the_buttons_stay_where_they_are_whatever_is_told() {
    for size in [SETTINGS_SIZE, SETTINGS_LEAST_SIZE] {
        let mut window = window(SettingsState::default(), size);
        let places = |window: &Window| {
            let place = |key| element(window, key).unwrap().visible;
            ["cancel", "save"].map(place)
        };
        let before = places(&window);
        let [_, [x, y, width, height]] = before;
        assert!(x + width <= size.0 && y + height <= size.1);
        for words in ["Saved".to_owned(), "a reason ".repeat(30), "/x".repeat(100)] {
            window.update(move |state, _| state.told = Some(Told::Bad(words)));
            settle(&mut window);
            assert_eq!(places(&window), before);
            let words = element(&window, "told").unwrap();
            assert_eq!(words.visible, words.rect);
            assert!(!words.text_cut);
        }
    }
}

#[test]
fn a_mistake_is_explained_once_it_is_made_and_never_saved() {
    let (outside, saved) = outside(None);
    let state = SettingsState::new(Start {
        outside,
        ..Start::default()
    });
    let mut window = window(state, SETTINGS_SIZE);
    window.click("tab-Recording");
    write(&mut window, Field::Fps, "500");
    assert_eq!(
        words_of(&window, Field::Fps),
        None,
        "it is still being typed"
    );
    press(&mut window, Key::Tab);
    let reason = "Write a number from 10 to 120";
    assert_eq!(words_of(&window, Field::Fps).as_deref(), Some(reason));

    window.click("tab-General");
    window.click("save");
    window.frame(0.0);
    assert!(saved.lock().unwrap().is_empty());
    assert_eq!(window.state.section, Section::Recording);
    assert_eq!(window.presented_focus_key(), Some("record.fps"));
    assert_eq!(told(&window), "Not saved: this has to be right first");

    write(&mut window, Field::Fps, "30");
    assert_eq!(told(&window), "");
    press(&mut window, Key::Command('s'));
    assert_eq!(*saved.lock().unwrap(), [["record.fps = 30"]]);
    assert_eq!(window.take_shell_request(), Some(Shell::Close));
}

#[test]
fn only_what_can_be_seen_is_in_the_way() {
    let (outside, saved) = outside(None);
    let state = SettingsState::new(Start {
        outside,
        ..Start::default()
    });
    let mut window = window(state, WHOLE);
    window.click("tab-Sharing");
    window.click("upload");
    write(&mut window, Field::Endpoint, "share.example.com");
    window.click("save");
    assert!(saved.lock().unwrap().is_empty());
    // Without uploads the address of the server is not even shown.
    window.click("upload");
    window.click("tab-General");
    window.click("notices");
    window.click("save");
    assert_eq!(*saved.lock().unwrap(), [["general.show_toast = false"]]);
}

#[test]
fn a_shortcut_is_explained_where_it_is_typed() {
    let mut window = window(at(Section::Shortcuts, &Config::default()), WHOLE);
    let pin = Field::Shortcut(HotkeyAction::Pin);
    let usual = Some("Pin what is in the clipboard");
    assert_eq!(words_of(&window, pin).as_deref(), usual);
    let of_region = Config::default().hotkeys.capture;
    for (text, reason) in [
        ("Hyper+P", "There is no key called “Hyper”"),
        (&of_region, "Region has it already"),
    ] {
        write(&mut window, pin, text);
        press(&mut window, Key::Tab);
        assert_eq!(words_of(&window, pin).as_deref(), Some(reason));
    }
    write(&mut window, pin, "");
    press(&mut window, Key::Tab);
    assert_eq!(words_of(&window, pin).as_deref(), usual);
}

/// Press `key`, which is `code` on the keyboard and types `base` by itself, with `mods` held.
fn hold(window: &mut Window, mods: Mods, key: Key, code: Code, base: Option<char>) {
    window.key_with(KeyEvent { key, mods }, code, base);
    window.frame(0.0);
}

/// A window at the shortcuts, and when Veil did without its own.
fn at_the_shortcuts() -> (Window, Arc<Mutex<Vec<bool>>>) {
    let rests = Arc::<Mutex<Vec<bool>>>::default();
    let log = Arc::clone(&rests);
    let mut state = at(Section::Shortcuts, &Config::default());
    state.outside.rest_shortcuts = Arc::new(move |rests| log.lock().unwrap().push(rests));
    (window(state, WHOLE), rests)
}

#[test]
fn a_shortcut_is_taken_as_it_is_pressed() {
    let plain = Mods::default();
    let ctrl = Mods {
        cmd: true,
        ctrl: true,
        ..plain
    };
    let pin = Field::Shortcut(HotkeyAction::Pin);
    let (mut window, rests) = at_the_shortcuts();
    let before = window.state.edit(pin).text.clone();
    let words = |window: &Window| words_of(window, pin);

    window.click("press-hotkeys.pin");
    settle(&mut window);
    assert!(window.inhibits_shortcuts(), "the desktop keeps them");
    assert_eq!(
        words(&window).as_deref(),
        Some("Escape leaves it the way it is")
    );
    // Whoever writes cannot do without these.
    for (key, code, base) in [
        (Key::Text("s".into()), Code::KeyS, Some('s')),
        (Key::Tab, Code::Tab, None),
        (Key::Enter, Code::Enter, None),
    ] {
        hold(&mut window, plain, key, code, base);
        let told = words(&window).unwrap();
        assert!(told.starts_with("Add Ctrl, Alt or "), "{told}");
        assert_eq!(window.state.edit(pin).text, before);
    }
    // It is the one that saves, but not here.
    hold(&mut window, ctrl, Key::Command('s'), Code::KeyS, Some('s'));
    assert_eq!(window.state.edit(pin).text, "Ctrl+S");
    assert_eq!(told(&window), "");
    assert!(!window.inhibits_shortcuts());
    assert_eq!(*rests.lock().unwrap(), [true, false]);
    // Nor while it is still held down.
    window.repeat_key(KeyEvent::from(Key::Command('s')));
    window.frame(0.0);
    assert_eq!(told(&window), "");
    assert_eq!(window.take_shell_request(), None);

    // What is held down in the box beside it goes on.
    window.click("hotkeys.pin");
    press(&mut window, Key::End);
    for _ in 0..3 {
        window.repeat_key(KeyEvent::from(Key::Backspace));
        window.frame(0.0);
    }
    assert_eq!(window.state.edit(pin).text, "Ctr");
    write(&mut window, pin, "Ctrl+S");
    press(&mut window, Key::Tab);

    // With the keyboard alone, and thought better of.
    press(&mut window, Key::Enter);
    hold(&mut window, plain, Key::Escape, Code::Escape, None);
    assert_eq!(window.state.edit(pin).text, "Ctrl+S");
    assert_eq!(*rests.lock().unwrap(), [true, false, true, false]);
    assert_eq!(window.take_shell_request(), None, "the window went as well");
    press(&mut window, Key::Command('s'));
    assert_eq!(window.state.saved.hotkeys.pin, "Ctrl+S");
}

#[test]
fn nothing_waits_for_keys_that_go_elsewhere() {
    let (region, pin) = (HotkeyAction::Region, HotkeyAction::Pin);
    let (mut window, rests) = at_the_shortcuts();
    let waiting = |window: &Window| window.state.waiting.as_ref().map(|waiting| waiting.field);
    let ends: [fn(&mut Window); 5] = [
        |window| window.click("press-hotkeys.capture"),
        |window| window.click("hotkeys.screen"),
        |window| window.click("tab-General"),
        |window| window.window_focus(false),
        |window| window.update(on_close),
    ];
    for end in ends {
        window.window_focus(true);
        window.click("tab-Shortcuts");
        settle(&mut window);
        window.click("press-hotkeys.capture");
        settle(&mut window);
        assert_eq!(waiting(&window), Some(Field::Shortcut(region)));
        end(&mut window);
        settle(&mut window);
        assert_eq!(waiting(&window), None);
        assert!(!window.inhibits_shortcuts());
        let mut rests = rests.lock().unwrap();
        assert_eq!(rests.split_off(0), [true, false]);
    }

    // The next one waits in the place of the one before.
    let (mut window, rests) = at_the_shortcuts();
    for action in [region, pin] {
        window.click(&format!("press-{}", Field::Shortcut(action).key()));
        settle(&mut window);
        assert_eq!(waiting(&window), Some(Field::Shortcut(action)));
        assert!(window.inhibits_shortcuts());
    }
    assert_eq!(*rests.lock().unwrap(), [true, false, true]);
}

#[test]
fn what_cannot_be_done_here_is_not_offered() {
    let at_shortcuts = |shortcuts| {
        let mut actions = HotkeyAction::ALL.to_vec();
        actions.retain(|action| *action != HotkeyAction::Window);
        let mut state = SettingsState::new(Start {
            shortcuts,
            actions,
            ..Start::default()
        });
        state.section = Section::Shortcuts;
        window(state, WHOLE)
    };
    let written = at_shortcuts(Shortcuts::Written("Niri"));
    let words = |action| words_of(&written, Field::Shortcut(action)).unwrap();
    assert!(words(HotkeyAction::Window).starts_with("Not here"));
    assert_eq!(words(HotkeyAction::Screen), "Copy the whole screen");

    let by_hand = at_shortcuts(Shortcuts::ByHand("Have it run these commands".into()));
    assert_eq!(texts(&by_hand, "veil capture --screen"), 1);
    assert_eq!(texts(&by_hand, "veil capture --window"), 0);
}

#[test]
fn a_command_to_be_added_by_hand_can_be_copied() {
    let copied = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&copied);
    let copy = move |words: &str| {
        if words.ends_with("--restore") {
            return Err("the clipboard does not answer".into());
        }
        log.lock().unwrap().push(words.to_owned());
        Ok(())
    };
    let mut state = SettingsState::new(Start {
        shortcuts: Shortcuts::ByHand("Have it run these commands".into()),
        outside: Outside {
            copy: Arc::new(copy),
            ..Outside::default()
        },
        ..Start::default()
    });
    state.section = Section::Shortcuts;
    let mut window = window(state, WHOLE);
    window.click("copy-Screen");
    assert_eq!(told(&window), "Copied veil capture --screen");
    window.click("copy-Restore pins");
    assert_eq!(told(&window), "The clipboard does not answer");
    assert_eq!(*copied.lock().unwrap(), ["veil capture --screen"]);
    assert_eq!(window.take_shell_request(), None);
}

#[test]
fn changes_are_thrown_away_only_when_asked_twice() {
    let mut window = window(at(Section::Capture, &Config::default()), SETTINGS_SIZE);
    let ask = |window: &mut Window| {
        let mut answer = CloseResponse::Close;
        window.update(|state, tx| answer = on_close_request(state, tx));
        window.frame(0.0);
        answer
    };
    assert_eq!(ask(&mut window), CloseResponse::Close);

    window.click("loupe");
    assert_eq!(ask(&mut window), CloseResponse::Defer);
    assert!(told(&window).starts_with("Your changes are not saved"));
    // Going on with it is as good as an answer.
    window.click("cursor");
    assert_eq!(told(&window), "");
    assert_eq!(ask(&mut window), CloseResponse::Defer);
    assert_eq!(ask(&mut window), CloseResponse::Close);

    window.click("loupe");
    window.click("cursor");
    assert_eq!(ask(&mut window), CloseResponse::Close);

    window.click("loupe");
    press(&mut window, Key::Escape);
    assert_eq!(window.take_shell_request(), None);
    press(&mut window, Key::Escape);
    assert_eq!(window.take_shell_request(), Some(Shell::Close));
}

#[test]
fn a_mistake_that_was_in_the_file_is_nobodys_change() {
    let mut config = Config::default();
    config.hotkeys.pin = config.hotkeys.capture.clone();
    let mut window = window(at(Section::Shortcuts, &config), WHOLE);
    let pin = Field::Shortcut(HotkeyAction::Pin);
    assert_eq!(
        words_of(&window, pin).as_deref(),
        Some("Region has it already")
    );
    assert!(!window.state.has_changes());
    write(&mut window, Field::Shortcut(HotkeyAction::Region), "Super+");
    assert!(window.state.has_changes());
}

#[test]
fn what_cannot_be_written_is_known_from_the_beginning() {
    let (outside, saved) = outside(None);
    let state = SettingsState::new(Start {
        locked: Some("config.toml is managed by Nix: change it there".into()),
        outside,
        ..Start::default()
    });
    let mut window = window(state, SETTINGS_SIZE);
    assert!(element(&window, "save").unwrap().disabled);
    window.click("notices");
    press(&mut window, Key::Command('s'));
    assert_eq!(
        told(&window),
        "config.toml is managed by Nix: change it there"
    );
    assert!(saved.lock().unwrap().is_empty());
}

#[test]
fn what_goes_wrong_when_saving_is_told_and_nothing_is_lost() {
    let (outside, _) = outside(Some("could not write it: no space left on device"));
    let state = SettingsState::new(Start {
        outside,
        ..Start::default()
    });
    let mut window = window(state, SETTINGS_SIZE);
    window.click("notices");
    window.click("save");
    assert_eq!(told(&window), "Could not write it: no space left on device");
    assert_eq!(window.take_shell_request(), None);
    assert!(window.state.has_changes() && window.state.can_save());
}

#[test]
fn the_compositor_gets_the_shortcuts_that_were_saved() {
    let (outside, saved) = outside(None);
    let state = SettingsState::new(Start {
        shortcuts: Shortcuts::Written("Sway"),
        outside: Outside {
            give_shortcuts: |hotkeys| {
                let list = format!("Sway has them now:\n  {}\n", hotkeys.capture);
                Ok(format!("{list}They are in ~/x, which ~/y reads.\n"))
            },
            ..outside
        },
        ..Start::default()
    });
    let mut window = window(state, SETTINGS_SIZE);
    window.click("tab-Shortcuts");
    let region = Field::Shortcut(HotkeyAction::Region);
    write(&mut window, region, "Hyper+R");
    window.click("give-shortcuts");
    assert!(saved.lock().unwrap().is_empty());
    write(&mut window, region, "Super+R");
    window.click("give-shortcuts");
    assert_eq!(*saved.lock().unwrap(), [["hotkeys.capture = \"Super+R\""]]);
    assert_eq!(
        told(&window),
        "Sway has them now. They are in ~/x, which ~/y reads."
    );
    // There is something to be read, so it stays.
    assert_eq!(window.take_shell_request(), None);
    assert!(!window.state.has_changes());
}

#[test]
fn what_the_shortcuts_took_the_place_of_is_told() {
    const NOTE: &str = "What ~/x had besides Veil's shortcuts is in ~/x.veil-backup";
    type Saved = fn() -> Result<Option<String>, String>;
    type Given = fn(&HotkeysConfig) -> Result<String, String>;
    let at_shortcuts = |saved: Saved, given: Given| {
        let mut state = SettingsState::new(Start {
            shortcuts: Shortcuts::Written("Sway"),
            outside: Outside {
                save: Arc::new(move |_, _| Ok(Told::once_saved(None, saved()))),
                give_shortcuts: given,
                ..Outside::default()
            },
            ..Start::default()
        });
        state.section = Section::Shortcuts;
        window(state, WHOLE)
    };
    let noted = || Ok(Some(NOTE.into()));
    let list = |_: &_| Ok("Sway has them already:\n  Print\nThey are in ~/x.\n".into());

    let mut window = at_shortcuts(noted, list);
    window.click("save");
    assert_eq!(
        window.state.told,
        Some(Told::Good(format!("Saved. {NOTE}")))
    );
    assert_eq!(window.take_shell_request(), None, "it stays to be read");
    window.click("give-shortcuts");
    assert_eq!(
        window.state.told,
        Some(Told::Good(format!(
            "Saved. {NOTE}. Sway has them already. They are in ~/x."
        )))
    );

    let mut window = at_shortcuts(noted, |_| Err("nothing was changed".into()));
    window.click("give-shortcuts");
    assert_eq!(
        window.state.told,
        Some(Told::Bad(format!("Saved. {NOTE}. Nothing was changed")))
    );

    // What kept them from being saved is over once the compositor has them.
    let mut window = at_shortcuts(|| Err("the shortcuts did not change: why".into()), list);
    window.click("save");
    assert_eq!(
        told(&window),
        "Saved, but the shortcuts did not change: why"
    );
    window.click("give-shortcuts");
    assert_eq!(told(&window), "Sway has them already. They are in ~/x.");
}

#[test]
fn the_file_and_the_shortcuts_are_told_of_together() {
    let [file, reason] = ["the old one is in ~/x", "nothing was changed"].map(String::from);
    let told = |shortcuts| Told::once_saved(Some(file.clone()), shortcuts);
    let good = |words: &str| Some(Told::Good(words.into()));
    assert_eq!(Told::once_saved(None, Ok(None)), None);
    assert_eq!(told(Ok(None)), good("Saved. the old one is in ~/x"));
    assert_eq!(
        told(Err(reason)),
        Some(Told::Bad(
            "Saved, but nothing was changed. the old one is in ~/x".into()
        ))
    );
}

/// What the file says, as it is changed by somebody else, and what keeps it from being written.
type Elsewhere = Arc<Mutex<(Config, Option<String>)>>;

fn with_file_of_others(config: Config, locked: Option<&str>) -> (Window, Elsewhere) {
    let file = Elsewhere::new(Mutex::new((config.clone(), locked.map(Into::into))));
    let read = Arc::clone(&file);
    let state = SettingsState::new(Start {
        config,
        locked: locked.map(Into::into),
        outside: Outside {
            look: Some(Arc::new(move || read.lock().unwrap().clone())),
            ..Outside::default()
        },
        ..Start::default()
    });
    (window(state, WHOLE), file)
}

fn come_back(window: &mut Window) {
    window.window_focus(false);
    window.frame(0.0);
    window.window_focus(true);
    window.frame(0.0);
}

#[test]
fn what_is_mended_in_the_file_can_be_saved_again() {
    const BROKEN: &str = "config.toml is not valid TOML, so it is left alone";
    let (mut window, file) = with_file_of_others(Config::default(), Some(BROKEN));
    window.click("notices");
    assert!(!window.state.can_save());
    file.lock().unwrap().1 = None;
    come_back(&mut window);
    assert!(window.state.can_save());
    assert_eq!(told(&window), "");
    assert!(window.state.has_changes(), "what was chosen stays");
    file.lock().unwrap().1 = Some(BROKEN.into());
    come_back(&mut window);
    assert_eq!(told(&window), BROKEN);
}

#[test]
fn what_others_change_in_the_file_is_seen_and_not_undone() {
    let (mut window, file) = with_file_of_others(Config::default(), None);
    window.click("notices");
    write(&mut window, Field::FileName, "mine");
    {
        let (config, _) = &mut *file.lock().unwrap();
        config.general.format = ImageFormat::Webp;
        config.general.save_dir = "~/theirs".into();
        config.general.filename_template = "theirs".into();
    }
    come_back(&mut window);
    let theirs = file.lock().unwrap().0.clone();
    assert_eq!(window.state.edit(Field::SaveDir).text, "~/theirs");
    let (config, _) = window.state.read();
    assert_eq!(
        changes(&theirs, &config),
        [
            "general.filename_template = \"mine\"",
            "general.show_toast = false",
        ]
    );
    window.click("notices");
    write(&mut window, Field::FileName, "theirs");
    assert!(!window.state.has_changes());
}

#[test]
fn whoever_was_typing_goes_on_after_a_change_elsewhere() {
    let (mut window, file) = with_file_of_others(Config::default(), None);
    let was = window.state.edit(Field::FileName).text.clone();
    window.click(&Field::FileName.key());
    press(&mut window, Key::Home);
    file.lock().unwrap().0.general.save_dir = "~/theirs".into();
    come_back(&mut window);
    press(&mut window, Key::Text("a".into()));
    assert_eq!(window.state.edit(Field::FileName).text, format!("a{was}"));

    press(&mut window, Key::Backspace);
    file.lock().unwrap().0.general.filename_template = "theirs".into();
    come_back(&mut window);
    press(&mut window, Key::Text("-mine".into()));
    assert_eq!(window.state.edit(Field::FileName).text, "theirs-mine");
}

#[test]
fn what_is_changed_while_saving_is_kept() {
    let mut window = window(at(Section::General, &Config::default()), WHOLE);
    window.click("notices");
    let sent = window.state.ready(&mut Tx::default()).unwrap();
    window.update(|state, _| state.touched());
    window.click("escape");
    write(&mut window, Field::FileName, "%Y");
    window.update(move |state, tx| state.done(Ok((sent, None)), tx));
    window.frame(0.0);
    assert_eq!(told(&window), "Saved, but for what you have changed since");
    assert_eq!(window.take_shell_request(), None);
    let (config, _) = window.state.read();
    assert_eq!(changes(&window.state.saved, &config).len(), 2);
    // With nothing new it is over.
    window.update(move |state, tx| state.done(Ok((config, None)), tx));
    window.frame(0.0);
    assert_eq!(window.take_shell_request(), Some(Shell::Close));
}

#[test]
fn a_folder_is_taken_for_what_it_is() {
    let mut window = window(at(Section::General, &Config::default()), WHOLE);
    let mut take = |folder: &'static str| {
        window.update(|state, _| state.take_folder(Field::SaveDir, Path::new(folder)));
        window.frame(0.0);
        (
            window.state.edit(Field::SaveDir).text.clone(),
            told(&window).to_owned(),
            window.state.read().1,
        )
    };
    assert_eq!(
        take("/mnt/A$AP"),
        ("/mnt/A${}AP".into(), String::new(), vec![])
    );
    let (text, told, _) = take("/mnt/ends in a space ");
    assert_eq!(text, "/mnt/A${}AP");
    assert!(told.starts_with("Veil cannot write down"), "{told}");
}

#[test]
fn only_one_dialog_is_asked_for() {
    let mut window = window(at(Section::General, &Config::default()), WHOLE);
    for picked in [None, Some("/mnt/shots")] {
        window.click("choose-captures");
        assert!(window.file_dialog().is_some());
        window.click("choose-captures");
        window.frame(0.0);
        assert_eq!(told(&window), "");
        window.resolve_file_dialog(picked.map(Into::into)).unwrap();
        window.frame(0.0);
        assert!(window.file_dialog().is_none());
        let text = &window.state.edit(Field::SaveDir).text;
        assert_eq!(text, picked.unwrap_or_default());
    }
}

#[test]
fn languages_are_asked_for_when_they_are_wanted() {
    let state = |languages| {
        let mut config = Config::default();
        config.ocr.language = "fra+spa".into();
        SettingsState::new(Start {
            config,
            outside: Outside {
                languages,
                ..Outside::default()
            },
            ..Start::default()
        })
    };
    let there = || Ok(["eng", "jpn", "spa"].map(Language::of).into());
    let mut text = window(state(there), WHOLE);
    assert_eq!(text.state.languages, Languages::Unasked);
    text.click("tab-Text");
    let rows = |window: &Window| -> Vec<String> {
        let rows = window.elements().into_iter();
        let rows = rows.filter(|element| element.role == "option");
        rows.filter_map(|row| row.key).collect()
    };
    // What was chosen comes first, and most of all what is not there.
    let languages = ["fra", "spa", "eng", "jpn"].map(|code| format!("language-{code}"));
    assert_eq!(rows(&text), languages);
    assert_eq!(texts(&text, "not installed"), 1);
    text.click("language-eng");
    // Windows reads one at a time.
    let chosen: &[&str] = if cfg!(target_os = "windows") {
        &["eng"]
    } else {
        &["fra", "spa", "eng"]
    };
    assert_eq!(text.state.config.ocr.language, chosen.join("+"));
    for code in chosen {
        text.click(&format!("language-{code}"));
    }
    assert_eq!(text.state.config.ocr.language, "");
    assert_eq!(
        rows(&text),
        languages,
        "nothing moves from under the pointer"
    );

    let none = || Err("tesseract is not installed: install it".into());
    let mut text = window(state(none), WHOLE);
    text.click("tab-Text");
    assert_eq!(texts(&text, "Tesseract is not installed: install it"), 1);
    assert_eq!(text.state.config.ocr.language, "fra+spa");
    // By now somebody has done so.
    text.update(move |state, _| state.outside.languages = there);
    text.click("tab-General");
    text.click("tab-Text");
    assert_eq!(rows(&text), languages);
}

/// How many times the window says `words`.
fn texts(window: &Window, words: &str) -> usize {
    let elements = window.elements().into_iter();
    elements
        .filter(|element| element.text.as_deref() == Some(words))
        .count()
}

#[test]
fn what_nobody_touched_stays_the_way_it_was_written() {
    let mut config = Config::default();
    config.after_capture.command = CommandLine::Words(vec!["share it".into(), "{file}".into()]);
    config.general.save_dir = " ~/shots ".into();
    let mut window = window(at(Section::Sharing, &config), WHOLE);
    assert!(!window.state.has_changes());
    window.click("after-Copy");
    let (read, problems) = window.state.read();
    assert_eq!(problems, []);
    assert_eq!(read.after_capture.command, config.after_capture.command);
    assert_eq!(
        read.after_capture.on,
        [CaptureEvent::Copy, CaptureEvent::Save]
    );
    assert_eq!(read.general.save_dir, config.general.save_dir);
}

#[test]
fn starting_with_windows_is_turned_on_when_it_is_saved() {
    static ASKED: Mutex<Vec<bool>> = Mutex::new(Vec::new());
    let turn = |on: bool| {
        ASKED.lock().unwrap().push(on);
        if on {
            Ok(())
        } else {
            Err("not now".to_string())
        }
    };
    let state = SettingsState::new(Start {
        autostart: Some(Switch::new(false, turn)),
        ..Start::default()
    });
    let mut window = window(state, WHOLE);
    window.click("autostart");
    assert!(ASKED.lock().unwrap().is_empty());
    window.click("save");
    assert_eq!(window.take_shell_request(), Some(Shell::Close));
    window.click("save");
    assert_eq!(*ASKED.lock().unwrap(), [true]);

    window.click("autostart");
    window.click("save");
    assert_eq!(told(&window), "not now");
    window.click("save");
    assert_eq!(*ASKED.lock().unwrap(), [true, false, false]);
}
