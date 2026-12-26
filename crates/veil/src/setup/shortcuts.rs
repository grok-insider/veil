//! The shortcuts in the configuration of the compositor: in a file of Veil's own, and with one line
//! added to the configuration for that file to be read.

use std::fs;
use std::path::{Path, PathBuf};

use veil_core::{HotkeyAction, HotkeysConfig, Shortcut};
use veil_platform::PlatformError;

use super::compositor::{Compositor, Language, MARK, Main, OLD_ADVICE, Places, mod_is_super};
use super::files::{self, Edit};

/// Give `compositor` the shortcuts, and say how that went.
pub fn give(
    compositor: Compositor,
    hotkeys: &HotkeysConfig,
    dry_run: bool,
) -> Result<String, String> {
    if !Compositor::WITH_FILES.contains(&compositor) {
        return Ok(by_hand(compositor));
    }
    let places = Places::of(compositor)?;
    let plan = Plan::to_give(compositor, &places, hotkeys)?;
    if dry_run {
        return Ok(told(&plan.edits));
    }
    plan.give(compositor, &places, hotkeys, |module| {
        plan.reload(compositor, module)
    })
}

/// Take the shortcuts of `compositor` back, and say how that went.
pub fn take(compositor: Compositor, dry_run: bool) -> Result<String, String> {
    let label = compositor.label();
    let none = Ok(format!("{label} has no shortcuts of Veil."));
    if !Compositor::WITH_FILES.contains(&compositor) {
        return none;
    }
    let places = Places::of(compositor)?;
    let Some(plan) = Plan::to_take(compositor, &places)?.filter(|plan| !plan.edits.is_empty())
    else {
        return none;
    };
    if dry_run {
        return Ok(told(&plan.edits));
    }
    files::make(&plan.edits)?;
    if let Some(folder) = plan.main.path.parent() {
        // Only an empty one goes.
        let _ = fs::remove_dir(folder);
    }
    let answer = compositor.reload(&plan.main.path, plan.file, None);
    let is_right = answer.is_ok();
    let begins = match answer {
        Ok(_) => format!("{label} has no shortcuts of Veil any more"),
        Err(PlatformError::NoAnswer(_)) => format!(
            "the shortcuts are out of the configuration, but {label} does not answer, and may still \
             have them"
        ),
        Err(_) => format!(
            "the shortcuts are out of the configuration, but {label} finds an error in what is left. \
             `{}` says where it is",
            compositor.checker()
        ),
    };
    let text = [vec![begins], plan.notes].concat().join(".\n");
    if is_right { Ok(text + ".") } else { Err(text) }
}

/// Write the shortcuts again wherever `veil setup` has written them before. The answer is what is
/// to be told although that went well. `is_choice` when somebody has just chosen them, and wants to
/// know if that leads to nothing.
pub fn sync(hotkeys: &HotkeysConfig, is_choice: bool) -> Result<Option<String>, String> {
    let in_charge = Compositor::detect();
    let mut notes = Vec::new();
    let mut problem = None;
    for compositor in Compositor::WITH_FILES {
        let places = Places::of(compositor)?;
        let synced = match Plan::to_sync(compositor, &places, hotkeys, is_choice) {
            Ok(Some(plan)) if plan.edits.is_empty() => Ok(plan.notes),
            Ok(Some(plan)) => plan
                .carry_out_with(compositor, |module| plan.reload(compositor, module))
                .map(|_| plan.notes),
            Ok(None) if is_choice => why_not_given(compositor, &places).map(|()| Vec::new()),
            Ok(None) => Ok(Vec::new()),
            Err(reason) => Err(reason),
        };
        match synced {
            Ok(told) => notes.extend(told),
            Err(reason) if compositor == in_charge => problem = Some(reason),
            // Veil tells the same when it begins there, if it still matters.
            Err(_) => {}
        }
    }
    if let Some(reason) = problem {
        notes.insert(0, format!("the shortcuts did not change: {reason}"));
        return Err(notes.join(". "));
    }
    Ok((!notes.is_empty()).then(|| notes.join(". ")))
}

/// Why shortcuts that were chosen lead to nothing in `compositor`, which has no file of Veil's that
/// they could be written in.
fn why_not_given(compositor: Compositor, places: &Places) -> Result<(), String> {
    let main = Main::of(compositor, places)?;
    let files = languages_beside(main.language).iter();
    let files = files.map(|file| main.veils(*file));
    for path in files.chain([main.path.clone()]) {
        changeable(&path, places)?;
    }
    let label = compositor.label();
    Err(format!(
        "{label} does not get them from Veil yet. Press `Set up in {label}` in the settings, or run \
         `veil setup`"
    ))
}

/// Changes to the configuration of a compositor.
#[derive(Debug)]
struct Plan {
    edits: Vec<Edit>,
    main: Main,
    /// What Veil's own file, the one that the configuration reads, is written in.
    file: Language,
    /// What the configuration calls that file, when it is a script that was given it.
    module: Option<&'static str>,
    /// Where to find what is only in a copy now.
    notes: Vec<String>,
}

impl Plan {
    fn of(main: Main) -> Self {
        Self {
            edits: Vec::new(),
            file: main.language,
            main,
            module: None,
            notes: Vec::new(),
        }
    }

    /// To have `compositor` know the shortcuts.
    fn to_give(
        compositor: Compositor,
        places: &Places,
        hotkeys: &HotkeysConfig,
    ) -> Result<Self, String> {
        let binds = binds(compositor, hotkeys)?;
        let main = Main::of(compositor, places)?;
        let mut plan = Self::of(main);
        let Main { path, language } = plan.main.clone();
        let present = files::read(&path)?;
        let mut text = present.clone().map_or_else(
            || plan.main.beginning(places),
            |text| mended(text, &plan.main, places),
        );
        let reads = languages_beside(language)
            .iter()
            .find(|file| language.reads(&text, **file));
        if let Some(file) = reads {
            plan.file = *file;
        }
        for file in languages_beside(language) {
            if *file == plan.file || plan.main.veils(*file).exists() {
                plan.rewrite(*file, &binds, places)?;
            }
        }
        if reads.is_none() {
            changeable(&path, places)?;
            let copy = copy_of(&path);
            if present.is_some() && !copy.exists() {
                plan.edits.push(Edit::copy(&path, &copy)?);
            }
            let line = language.include(&plan.main.veils(language), places);
            text = with_line(&text, &language.heading(), &line);
            plan.edits.push(Edit::write(&path, text.clone())?);
        } else if present.is_some_and(|present| present != text) {
            changeable(&path, places)?;
            plan.edits.push(Edit::write(&path, text.clone())?);
        }
        if plan.file == language {
            plan.module = language.module_in(&text);
        }
        Ok(plan)
    }

    /// To have the shortcuts right where they were given before. `None` when they never were, or
    /// when somebody else sees to them. `is_choice` as for [`sync`].
    fn to_sync(
        compositor: Compositor,
        places: &Places,
        hotkeys: &HotkeysConfig,
        is_choice: bool,
    ) -> Result<Option<Self>, String> {
        let Ok(main) = Main::of(compositor, places) else {
            return Ok(None);
        };
        let mut plan = Self::of(main);
        let mut there = Vec::new();
        for file in languages_beside(plan.main.language) {
            let path = plan.main.veils(*file);
            let Some(text) = files::read(&path)? else {
                continue;
            };
            let is_free_to_change = is_choice || !is_for_others_to_change(&text);
            if is_free_to_change && !places.in_store(&path) {
                there.push(file);
            }
        }
        if there.is_empty() {
            return Ok(None);
        }
        let binds = binds(compositor, hotkeys)?;
        for file in there {
            plan.file = *file;
            plan.rewrite(*file, &binds, places)?;
        }
        Ok(Some(plan))
    }

    /// To leave everything as it was before Veil. `None` when there is no configuration.
    fn to_take(compositor: Compositor, places: &Places) -> Result<Option<Self>, String> {
        let Ok(main) = Main::of(compositor, places) else {
            return Ok(None);
        };
        let mut plan = Self::of(main);
        let mut configurations = vec![plan.main.clone()];
        if plan.main.language == Language::Lua {
            // What Hyprland read before it had a script.
            let path = plan.main.path.with_file_name("hyprland.conf");
            configurations.push(Main {
                path,
                language: Language::Hyprland,
            });
        }
        let mut still_read = Vec::new();
        for main in configurations {
            let Some(text) = files::read(&main.path)? else {
                continue;
            };
            let text = mended(text, &main, places);
            let line = main.language.include(&main.veils(main.language), places);
            let without = without_line(&text, &main.language.heading(), &line);
            let left = without.as_ref().unwrap_or(&text);
            let files = languages_beside(main.language).iter();
            still_read.extend(files.filter(|file| main.language.reads(left, **file)));
            if let Some(without) = without {
                changeable(&main.path, places)?;
                plan.restore(&main, without, places)?;
            }
        }
        // Only now, since Niri accepts no configuration that includes a file that is not there.
        for file in languages_beside(plan.main.language) {
            let path = plan.main.veils(*file);
            let Some(text) = files::read(&path)?.filter(|text| is_marked(text)) else {
                continue;
            };
            if still_read.contains(file) {
                plan.rewrite(*file, &[], places)?;
            } else {
                changeable(&path, places)?;
                plan.keep_what_is_not_veils(*file, &text, places)?;
                plan.edits.push(Edit::remove(&path)?);
            }
        }
        Ok(Some(plan))
    }

    /// Have `main` be `without`, which is what is left of it without Veil's line.
    fn restore(&mut self, main: &Main, without: Vec<u8>, places: &Places) -> Result<(), String> {
        let copy = copy_of(&main.path);
        let first = files::read(&copy)?;
        // The last line may have had no end.
        let is_first = |first: &[u8]| {
            without
                .strip_prefix(first)
                .is_some_and(|rest| rest.trim_ascii().is_empty())
        };
        if let Some(first) = first.as_ref().filter(|first| is_first(first)) {
            self.edits.push(Edit::write(&main.path, first.clone())?);
            self.edits.push(Edit::remove(&copy)?);
        } else if first.is_none() && without == main.beginning(places) {
            self.edits.push(Edit::remove(&main.path)?);
        } else {
            self.edits.push(Edit::write(&main.path, without)?);
            let note = |_| {
                let copy = places.short(&copy);
                format!("Its configuration from before Veil is in {copy}")
            };
            self.notes.extend(first.map(note));
        }
        Ok(())
    }

    /// Write Veil's own file in `language` again, and keep what somebody else has put in it.
    fn rewrite(
        &mut self,
        language: Language,
        binds: &[(Shortcut, &str)],
        places: &Places,
    ) -> Result<(), String> {
        let path = self.main.veils(language);
        // As deep as Niri itself follows them.
        const INCLUDES: u8 = 10;
        let mod_is_super =
            language == Language::Niri && mod_is_super(&self.main.path, &places.home, INCLUDES);
        let text = language.render(binds, mod_is_super).into_bytes();
        let before = files::read(&path)?.unwrap_or_default();
        if before == text {
            return Ok(());
        }
        changeable(&path, places)?;
        if !before.is_empty() && !is_marked(&before) {
            return Err(format!(
                "{} is not Veil's, so it was left alone. Move it away and run `veil setup` again",
                places.short(&path)
            ));
        }
        self.keep_what_is_not_veils(language, &before, places)?;
        self.edits.push(Edit::write(&path, text)?);
        Ok(())
    }

    /// Keep a copy of Veil's own file in `language`, which has `text` in it, when somebody else has
    /// put something there. Never over another copy.
    fn keep_what_is_not_veils(
        &mut self,
        language: Language,
        text: &[u8],
        places: &Places,
    ) -> Result<(), String> {
        if !is_for_others_to_change(text) && language.is_all_veils(text) {
            return Ok(());
        }
        let path = self.main.veils(language);
        let mut copy = copy_of(&path);
        let mut count = 1;
        while files::read(&copy)?.is_some_and(|kept| kept != text) {
            count += 1;
            let mut name = copy_of(&path).into_os_string();
            name.push(format!("-{count}"));
            copy = name.into();
        }
        if !copy.exists() {
            self.edits.push(Edit::copy(&path, &copy)?);
        }
        let [path, copy] = [path, copy].map(|path| places.short(&path));
        self.notes.push(format!(
            "What {path} had besides Veil's shortcuts is in {copy}"
        ));
        Ok(())
    }

    fn reload(&self, compositor: Compositor, module: Option<&str>) -> Result<bool, PlatformError> {
        compositor.reload(&self.main.path, self.file, module)
    }

    /// Carry it out, and say what `compositor` has then.
    fn give(
        &self,
        compositor: Compositor,
        places: &Places,
        hotkeys: &HotkeysConfig,
        reload: impl Fn(Option<&str>) -> Result<bool, PlatformError>,
    ) -> Result<String, String> {
        // With nothing to change, it may still not have read what is there.
        let is_running = self.carry_out_with(compositor, reload)?;
        let when = match (is_running, self.edits.is_empty()) {
            (false, _) => "when it starts",
            (true, false) => "now",
            (true, true) => "already",
        };
        let label = compositor.label();
        let file = places.short(&self.main.veils(self.file));
        let main = places.short(&self.main.path);
        let list = listed(compositor, hotkeys);
        let mut text = if list.is_empty() {
            format!("{label} has no shortcuts of Veil, as there are none in the settings.\n")
        } else {
            format!(
                "{label} has the shortcuts of Veil {when}:\n{list}They are in {file}, which {main} \
                 reads.\n"
            )
        };
        if !list.is_empty() && !compositor.actions().contains(&HotkeyAction::Window) {
            text.push_str(&format!(
                "{label} does not say where its windows are, so there is no shortcut for the one in \
                 use.\n"
            ));
        }
        text.extend(self.notes.iter().map(|note| format!("{note}.\n")));
        Ok(text)
    }

    /// Make the changes and have `compositor` read them, or change nothing when it does not accept
    /// them. `Ok(false)` when it is not running.
    fn carry_out_with(
        &self,
        compositor: Compositor,
        reload: impl Fn(Option<&str>) -> Result<bool, PlatformError>,
    ) -> Result<bool, String> {
        files::make(&self.edits)?;
        reload(self.module).map_err(|refusal| {
            files::undo(&self.edits);
            let label = compositor.label();
            // What it says of the configuration as it was tells whose mistake it is.
            match reload(None) {
                Ok(_) => format!("{label} did not take the shortcuts, so nothing was changed: {refusal}"),
                Err(PlatformError::NoAnswer(_)) => {
                    format!("{label} does not answer, so nothing was changed")
                }
                Err(_) => format!(
                    "{label} finds an error in its configuration, so nothing was changed. `{}` says \
                     where it is",
                    compositor.checker()
                ),
            }
        })
    }
}

/// What Veil's own file can be written in for a configuration in `language` to read it.
const fn languages_beside(language: Language) -> &'static [Language] {
    match language {
        Language::Hyprland => &[Language::Hyprland],
        // Some scripts read the shortcuts out of the older one by themselves.
        Language::Lua => &[Language::Hyprland, Language::Lua],
        Language::Sway => &[Language::Sway],
        Language::Niri => &[Language::Niri],
    }
}

/// The shortcuts `compositor` gets, with the command each one runs, or what is wrong with them.
fn binds(
    compositor: Compositor,
    hotkeys: &HotkeysConfig,
) -> Result<Vec<(Shortcut, &'static str)>, String> {
    let actions = compositor.actions();
    let mut binds = Vec::new();
    let mut problems = Vec::new();
    for (action, found) in hotkeys.read() {
        match found {
            Ok(Some(shortcut)) if actions.contains(&action) => {
                binds.push((shortcut, action.command()));
            }
            Ok(_) => {}
            Err(problem) => {
                problems.push(format!(
                    "{}, {}: {problem}",
                    action.label(),
                    hotkeys.text(action)
                ));
            }
        }
    }
    if !hotkeys.enabled {
        return Ok(Vec::new());
    }
    if problems.is_empty() {
        Ok(binds)
    } else {
        Err(format!("a shortcut is not right. {}", problems.join(". ")))
    }
}

fn changeable(path: &Path, places: &Places) -> Result<(), String> {
    if places.in_store(path) {
        return Err(format!(
            "{} is managed by Nix, so it was left alone. In Home Manager `programs.veil.enable` gives \
             them, and `programs.veil.keybindings` says which",
            places.short(path)
        ));
    }
    Ok(())
}

fn is_marked(text: &[u8]) -> bool {
    has(text, MARK)
}

/// Whether `text` is of a version of Veil that told people to change it as they like.
fn is_for_others_to_change(text: &[u8]) -> bool {
    has(text, OLD_ADVICE)
}

fn has(text: &[u8], words: &str) -> bool {
    text.windows(words.len())
        .any(|part| part == words.as_bytes())
}

/// Where the first version of `path` is kept.
fn copy_of(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".veil-backup");
    path.with_file_name(name)
}

/// `text` with `line` under `heading` at its end. It keeps the kind of line ends it has.
fn with_line(text: &[u8], heading: &[u8], line: &[u8]) -> Vec<u8> {
    let has_returns = text.windows(2).any(|pair| pair == b"\r\n");
    let end: &[u8] = if has_returns { b"\r\n" } else { b"\n" };
    let mut text = text.to_vec();
    if !text.is_empty() && !text.ends_with(b"\n") {
        text.extend_from_slice(end);
    }
    for line in [b"", heading, line] {
        text.extend_from_slice(line);
        text.extend_from_slice(end);
    }
    text
}

/// `text` without what [`with_line`] adds, or `None` when it does not have it.
fn without_line(text: &[u8], heading: &[u8], line: &[u8]) -> Option<Vec<u8>> {
    let mut lines: Vec<&[u8]> = text.split_inclusive(|byte| *byte == b'\n').collect();
    let at = lines.iter().position(|there| there.trim_ascii() == line)?;
    let is =
        |at: Option<usize>, wanted: &[u8]| at.is_some_and(|at| lines[at].trim_ascii() == wanted);
    let from = match at {
        _ if !is(at.checked_sub(1), heading) => at,
        _ if is(at.checked_sub(2), b"") => at - 2,
        _ => at - 1,
    };
    lines.drain(from..=at);
    Some(lines.concat())
}

/// `text`, which is in `main`, with what the first version of Veil did wrong in it put right.
fn mended(mut text: Vec<u8>, main: &Main, places: &Places) -> Vec<u8> {
    let language = main.language;
    if language == Language::Niri {
        // Its heading is no comment there, so that Niri refuses the whole configuration.
        let lines = text.split_inclusive(|byte| *byte == b'\n');
        let before: usize = lines
            .take_while(|line| line.trim_ascii_end() != b"# Veil screenshot tool")
            .map(<[u8]>::len)
            .sum();
        if before < text.len() {
            text.splice(before..=before, *b"//");
        }
    }
    // With Veil's line alone and no copy of anything before it, this only hides what the system has.
    let line = language.include(&main.veils(language), places);
    let without = without_line(&text, &language.heading(), &line);
    if without.is_some_and(|left| left.is_empty()) && !copy_of(&main.path).exists() {
        text.splice(..0, main.beginning(places));
    }
    text
}

/// The shortcuts `compositor` gets, one to a line, the way they were written.
fn listed(compositor: Compositor, hotkeys: &HotkeysConfig) -> String {
    let actions = compositor.actions();
    let read = hotkeys.read().into_iter().filter(|_| hotkeys.enabled);
    read.filter(|(action, found)| matches!(found, Ok(Some(_))) && actions.contains(action))
        .map(|(action, _)| format!("  {:<16} {}\n", hotkeys.text(action).trim(), action.label()))
        .collect()
}

/// What to do where the shortcuts are not in a file, before a list of the commands.
pub fn advice(compositor: Compositor) -> String {
    let place = match compositor {
        Compositor::Kde => "Add these commands in System Settings, under Keyboard and Shortcuts",
        _ => "Have it run these commands",
    };
    let label = compositor.label();
    format!("Veil cannot set the shortcuts of {label}. {place}")
}

fn by_hand(compositor: Compositor) -> String {
    let commands: String = compositor
        .actions()
        .iter()
        .map(|action| format!("  {:<24} {}\n", action.command(), action.label()))
        .collect();
    format!("{}:\n{commands}", advice(compositor))
}

fn told(edits: &[Edit]) -> String {
    if edits.is_empty() {
        return "There is nothing to change.".into();
    }
    edits.iter().map(Edit::told).collect()
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};

    use super::super::compositor::tests::Home;
    use super::*;

    const WITH_FILES: [(Compositor, &str); 4] = [
        (Compositor::Hyprland, "home/.config/hypr/hyprland.conf"),
        (Compositor::Hyprland, "home/.config/hypr/hyprland.lua"),
        (Compositor::Sway, "home/.config/sway/config"),
        (Compositor::Niri, "home/.config/niri/config.kdl"),
    ];

    /// Give `compositor` the shortcuts, with nobody there to read them.
    fn give(compositor: Compositor, home: &Home, hotkeys: &HotkeysConfig) -> Result<Plan, String> {
        let plan = Plan::to_give(compositor, home, hotkeys)?;
        plan.carry_out_with(compositor, |_| Ok(false))?;
        Ok(plan)
    }

    fn take(compositor: Compositor, home: &Home) -> Plan {
        let plan = Plan::to_take(compositor, home).unwrap().unwrap();
        files::make(&plan.edits).unwrap();
        plan
    }

    fn own() -> HotkeysConfig {
        HotkeysConfig::default()
    }

    fn complains<T>(why: &str) -> Result<T, PlatformError> {
        Err(PlatformError::ConfigRefused(why.into()))
    }

    #[test]
    fn a_configuration_keeps_every_byte_and_gets_them_back() {
        // An accent in an old encoding, line ends of Windows, and a last line without one.
        let texts: [&[u8]; 4] = [
            b"# ma\xf1ana \xe9\nset $x 1\n",
            b"# one\r\n# two\r\n",
            b"# no end",
            b"",
        ];
        for (compositor, main) in WITH_FILES {
            for text in texts {
                let home = Home::new();
                home.write(main, text);
                let before = home.all();

                let plan = give(compositor, &home, &own()).unwrap();
                let given = fs::read(home.join(main)).unwrap();
                assert!(given.starts_with(text), "{main}");
                let line = plan
                    .main
                    .language
                    .include(&plan.main.veils(plan.file), &home);
                let count = given
                    .split(|byte| *byte == b'\n')
                    .filter(|l| l.trim_ascii() == line)
                    .count();
                assert_eq!(count, 1, "{main}");
                if text.ends_with(b"\r\n") {
                    let returns = given.iter().filter(|byte| **byte == b'\r').count();
                    assert_eq!(returns, given.iter().filter(|byte| **byte == b'\n').count());
                }
                assert_eq!(
                    home.read(&format!("{main}.veil-backup")).len(),
                    String::from_utf8_lossy(text).len()
                );

                assert!(
                    Plan::to_give(compositor, &home, &own())
                        .unwrap()
                        .edits
                        .is_empty()
                );
                take(compositor, &home);
                assert_eq!(home.all(), before, "{main}");
            }
        }
    }

    #[test]
    fn what_changes_since_stays_when_the_shortcuts_are_taken_back() {
        for (compositor, main) in WITH_FILES {
            let home = Home::new();
            home.write(main, "one\n");
            give(compositor, &home, &own()).unwrap();
            let with_more = home.read(main).replace("one\n", "one\ntwo\n") + "three\n";
            home.write(main, with_more);
            let plan = take(compositor, &home);
            assert_eq!(home.read(main), "one\ntwo\nthree\n", "{main}");
            let first = format!("{main}.veil-backup");
            assert_eq!(home.read(&first), "one\n", "the first version stays");
            let first = home.short(&home.join(&first));
            assert_eq!(
                plan.notes,
                [format!("Its configuration from before Veil is in {first}")]
            );
        }
    }

    #[test]
    fn a_link_stays_one_and_only_its_owner_reads_what_only_they_could() {
        let home = Home::new();
        let real = home.write("home/dotfiles/sway", "# mine\n");
        fs::set_permissions(&real, fs::Permissions::from_mode(0o600)).unwrap();
        let link = home.join("home/.config/sway/config");
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        symlink(&real, &link).unwrap();
        give(Compositor::Sway, &home, &own()).unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert!(
            home.read("home/dotfiles/sway")
                .contains("include ~/.config/sway/veil.conf")
        );
        for path in [real, home.join("home/.config/sway/config.veil-backup")] {
            let mode = fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "{}", path.display());
        }
    }

    #[test]
    fn a_configuration_that_cannot_be_read_is_left_alone() {
        for (compositor, main) in WITH_FILES {
            let home = Home::new();
            let path = home.write(main, "secret\n");
            fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
            let is_root = fs::read(&path).is_ok();
            let result = give(compositor, &home, &own());
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
            if !is_root {
                assert!(result.unwrap_err().contains("Permission denied"));
                assert_eq!(home.read(main), "secret\n");
                assert!(!home.all().keys().any(|name| name.contains("veil")));
            }
        }
        // A link to a disk that is not there now is not a configuration that is missing.
        let home = Home::new();
        home.write("etc/sway/config", "# the system's\n");
        fs::create_dir_all(home.join("home/.config/sway")).unwrap();
        symlink("/nowhere/sway", home.join("home/.config/sway/config")).unwrap();
        let before = home.all();
        assert!(
            give(Compositor::Sway, &home, &own())
                .unwrap_err()
                .contains("could not read")
        );
        assert_eq!(home.all(), before);
    }

    #[test]
    fn sway_goes_on_with_what_the_system_has() {
        let home = Home::new();
        let nothing = Plan::to_give(Compositor::Sway, &home, &own()).unwrap_err();
        assert!(
            nothing.contains("no configuration yet. Write one to ~/.config/sway/config"),
            "{nothing}"
        );

        home.write("etc/sway/config", "# the system's\n");
        let before = home.all();
        give(Compositor::Sway, &home, &own()).unwrap();
        let systems = home.join("etc/sway/config");
        assert_eq!(
            home.read("home/.config/sway/config"),
            format!(
                "include {}\n\n# Veil screenshot tool\ninclude ~/.config/sway/veil.conf\n",
                systems.display()
            )
        );
        take(Compositor::Sway, &home);
        fs::remove_dir(home.join("home/.config/sway")).expect("it is empty");
        assert_eq!(home.all(), before);

        // The one it was started with counts, wherever that is, but for the system's.
        let mut home = Home::new();
        home.write("home/.i3/config", "# i3\n");
        home.write("home/.config/sway/config", "# sway\n");
        home.places_mut().named = Some(home.write("srv/sway.conf", "# named\n"));
        assert_eq!(
            Main::of(Compositor::Sway, &home).unwrap().path,
            home.join("srv/sway.conf")
        );
        home.places_mut().named = Some(home.write("etc/sway/config", ""));
        let own = home.join("home/.config/sway/config");
        assert_eq!(Main::of(Compositor::Sway, &home).unwrap().path, own);
        fs::remove_file(own).unwrap();
        assert_eq!(
            Main::of(Compositor::Sway, &home).unwrap().path,
            home.join("home/.i3/config")
        );
    }

    #[test]
    fn hyprland_and_niri_write_their_first_configuration_themselves() {
        for compositor in [Compositor::Hyprland, Compositor::Niri] {
            let home = Home::new();
            let before = home.all();
            let problem = give(compositor, &home, &own()).unwrap_err();
            assert!(
                problem.contains("Start ") && problem.contains("for it to write one"),
                "{problem}"
            );
            assert_eq!(home.all(), before);
            assert!(Plan::to_take(compositor, &home).unwrap().is_none());
        }

        // They write none where there is one of the system.
        for (compositor, systems, own_one) in [
            (
                Compositor::Hyprland,
                "etc/xdg/hypr/hyprland.lua",
                "hypr/hyprland.lua",
            ),
            (
                Compositor::Hyprland,
                "etc/xdg/hypr/hyprland.conf",
                "hypr/hyprland.conf",
            ),
            (Compositor::Niri, "etc/niri/config.kdl", "niri/config.kdl"),
        ] {
            let home = Home::new();
            let systems = home.write(systems, "one\n");
            let before = home.all();
            let problem = give(compositor, &home, &own()).unwrap_err();
            let expected = format!(
                "{} reads the configuration of the system, {}. Copy it to ~/.config/{own_one} and \
                 run `veil setup` again",
                compositor.label(),
                systems.display()
            );
            assert_eq!(problem, expected);
            assert_eq!(home.all(), before);
        }
    }

    #[test]
    fn a_script_for_hyprland_gets_a_script() {
        let home = Home::new();
        home.write(
            "home/.config/hypr/hyprland.lua",
            "-- reads veil.conf no more\n",
        );
        give(Compositor::Hyprland, &home, &own()).unwrap();
        assert_eq!(
            home.read("home/.config/hypr/hyprland.lua"),
            "-- reads veil.conf no more\n\n-- Veil screenshot tool\nrequire(\"veil\")\n"
        );
        assert!(
            home.read("home/.config/hypr/veil.lua")
                .contains("hl.bind(\"SUPER + SHIFT + P\"")
        );
        let names: Vec<String> = home.all().into_keys().collect();
        assert!(
            !names.iter().any(|name| name.ends_with(".conf")),
            "nothing reads those: {names:?}"
        );
    }

    #[test]
    fn a_configuration_that_reads_veils_file_by_itself_is_left_as_it_is() {
        let by_itself = [
            (
                Compositor::Hyprland,
                "hypr/hyprland.lua",
                "local file = io.open(home .. \"/.config/hypr/veil.conf\")\n",
                "hypr/veil.conf",
            ),
            (
                Compositor::Hyprland,
                "hypr/hyprland.lua",
                "  require('veil')\n",
                "hypr/veil.lua",
            ),
            (
                Compositor::Hyprland,
                "hypr/hyprland.conf",
                "source=./veil.conf\n",
                "hypr/veil.conf",
            ),
            (
                Compositor::Sway,
                "sway/config",
                "include $dir/veil.conf\n",
                "sway/veil.conf",
            ),
            (
                Compositor::Niri,
                "niri/config.kdl",
                "include  \"./veil.kdl\"\n",
                "niri/veil.kdl",
            ),
        ];
        for (compositor, main, text, file) in by_itself {
            let home = Home::new();
            home.write(&format!("home/.config/{main}"), text);
            give(compositor, &home, &own()).unwrap();
            let there: Vec<_> = home
                .all()
                .into_keys()
                .filter(|name| name.contains("veil"))
                .collect();
            assert_eq!(there, [format!("home/.config/{file}")], "{main}");
            assert_eq!(home.read(&format!("home/.config/{main}")), text);

            // The line is not Veil's to take, and what it reads has to stay there.
            take(compositor, &home);
            assert_eq!(home.read(&format!("home/.config/{main}")), text);
            let left = home.read(&format!("home/.config/{file}"));
            assert!(left.contains(MARK) && !left.contains("Print"), "{left}");
        }
    }

    #[test]
    fn a_shortcut_that_is_not_right_changes_nothing() {
        for wrong in [
            "Super+",
            "Cmd+P",
            "Super-Shift-P",
            "hello world",
            "Super+S; exec evil",
            "A",
        ] {
            for (compositor, main) in WITH_FILES {
                let home = Home::new();
                home.write(main, "one\n");
                let before = home.all();
                let hotkeys = HotkeysConfig {
                    pin: wrong.into(),
                    ..own()
                };
                let problem = give(compositor, &home, &hotkeys).unwrap_err();
                assert!(
                    problem.starts_with(&format!("a shortcut is not right. Pin, {wrong}: ")),
                    "{problem}"
                );
                assert_eq!(home.all(), before);
            }
        }
        let home = Home::new();
        home.write("home/.config/sway/config", "");
        let hotkeys = HotkeysConfig {
            capture: "Print Screen".into(),
            pin: String::new(),
            ..own()
        };
        give(Compositor::Sway, &home, &hotkeys).unwrap();
        let text = home.read("home/.config/sway/veil.conf");
        assert!(
            text.contains("bindsym --to-code --no-repeat --no-warn Print exec veil\n")
                && !text.contains("--clipboard")
        );
    }

    #[test]
    fn what_nix_manages_is_left_to_it() {
        for (compositor, main) in WITH_FILES {
            let home = Home::new();
            let real = home.write("store/abc-config", "# from Nix\n");
            let link = home.join(main);
            fs::create_dir_all(link.parent().unwrap()).unwrap();
            symlink(real, link).unwrap();
            let before = home.all();
            let problem = give(compositor, &home, &own()).unwrap_err();
            assert!(
                problem.contains("managed by Nix") && problem.contains("programs.veil"),
                "{problem}"
            );
            assert_eq!(home.all(), before);
        }
    }

    #[test]
    fn what_a_compositor_does_not_accept_is_put_back() {
        for (compositor, main) in WITH_FILES {
            let home = Home::new();
            home.write(main, "one\n");
            let before = home.all();
            let plan = Plan::to_give(compositor, &home, &own()).unwrap();
            let seen = std::cell::RefCell::new(Vec::new());
            // Without Veil's line, no script can be asked whether it came to it.
            let module = plan.module;
            assert_eq!(module.is_some(), main.ends_with(".lua"));
            let refused = plan.carry_out_with(compositor, |asked| {
                let is_as_before = home.all() == before;
                assert_eq!(asked, module.filter(|_| !is_as_before));
                seen.borrow_mut().push(is_as_before);
                if is_as_before {
                    Ok(true)
                } else {
                    complains("too old")
                }
            });
            let problem = refused.unwrap_err();
            assert!(
                problem.ends_with("so nothing was changed: too old"),
                "{problem}"
            );
            assert_eq!(
                seen.into_inner(),
                [false, true],
                "and it is told to read the old one again"
            );
            assert_eq!(home.all(), before);
            let its_own = plan.carry_out_with(compositor, |_| complains("no"));
            let its_own = its_own.unwrap_err();
            assert!(
                its_own.contains("finds an error in its configuration"),
                "{its_own}"
            );
            assert_eq!(home.all(), before);
            let label = compositor.label();
            let silent = plan.carry_out_with(compositor, |_| Err(PlatformError::NoAnswer(label)));
            assert_eq!(
                silent.unwrap_err(),
                format!("{label} does not answer, so nothing was changed")
            );
            assert_eq!(home.all(), before);
        }
    }

    #[test]
    fn what_was_there_already_only_works_once_the_compositor_has_read_it() {
        for (compositor, main) in WITH_FILES {
            let home = Home::new();
            home.write(main, "one\n");
            let give = |reload: &dyn Fn(Option<&str>) -> Result<bool, PlatformError>| {
                let plan = Plan::to_give(compositor, &home, &own()).unwrap();
                plan.give(compositor, &home, &own(), reload)
            };
            for (is_running, when) in [(true, "now"), (true, "already"), (false, "when it starts")]
            {
                let told = give(&|_| Ok(is_running)).unwrap();
                let begins = format!("{} has the shortcuts of Veil {when}:\n", compositor.label());
                assert!(told.starts_with(&begins), "{told}");
            }
            let is_first = std::cell::Cell::new(true);
            let refused = give(&|_| match is_first.replace(false) {
                true => complains("it does not come to them"),
                false => Ok(true),
            });
            let problem = refused.unwrap_err();
            assert!(
                problem.ends_with("so nothing was changed: it does not come to them"),
                "{problem}"
            );
        }
    }

    #[test]
    fn a_change_that_cannot_be_made_whole_is_not_made() {
        let home = Home::new();
        home.write("home/.config/sway/config", "one\n");
        let before = home.all();
        let plan = Plan::to_give(Compositor::Sway, &home, &own()).unwrap();
        // By the time the configuration itself is written, there is a folder in its place.
        fs::remove_file(home.join("home/.config/sway/config")).unwrap();
        fs::create_dir(home.join("home/.config/sway/config")).unwrap();
        assert!(
            plan.carry_out_with(Compositor::Sway, |_| panic!("there is nothing to read"))
                .is_err()
        );
        fs::remove_dir(home.join("home/.config/sway/config")).unwrap();
        home.write("home/.config/sway/config", "one\n");
        assert_eq!(home.all(), before);
    }

    #[test]
    fn changing_just_a_key_or_flag_is_backed_up_before_sync_or_removal() {
        for (old, new) in [("Print", "F9"), ("--no-repeat ", "")] {
            let home = Home::new();
            home.write("home/.config/sway/config", "one\n");
            give(Compositor::Sway, &home, &own()).unwrap();
            let file = "home/.config/sway/veil.conf";
            let generated = home.read(file);
            let changed = generated.replacen(old, new, 1);
            assert_ne!(changed, generated);
            home.write(file, &changed);
            if new.is_empty() {
                take(Compositor::Sway, &home);
            } else {
                let plan = Plan::to_sync(Compositor::Sway, &home, &own(), false)
                    .unwrap()
                    .unwrap();
                plan.carry_out_with(Compositor::Sway, |_| Ok(true)).unwrap();
                assert_eq!(home.read(file), generated);
            }
            assert_eq!(home.read(&format!("{file}.veil-backup")), changed);
        }
    }

    #[test]
    fn what_somebody_put_in_veils_file_is_kept_beside_it() {
        let home = Home::new();
        home.write("home/.config/sway/config", "one\n");
        give(Compositor::Sway, &home, &own()).unwrap();
        let file = "home/.config/sway/veil.conf";
        let hotkeys = HotkeysConfig {
            pin: "Super+F1".into(),
            ..own()
        };
        let sync = |hotkeys: &HotkeysConfig| {
            let plan = Plan::to_sync(Compositor::Sway, &home, hotkeys, true);
            let plan = plan.unwrap().unwrap();
            plan.carry_out_with(Compositor::Sway, |_| Ok(true)).unwrap();
            plan
        };
        let note = |copy: &str| {
            format!(
                "What ~/.config/sway/veil.conf had besides Veil's shortcuts is in \
                 ~/.config/sway/{copy}"
            )
        };

        let first = home.read(file) + "bindsym Mod4+o exec veil capture --ocr\n";
        home.write(file, &first);
        let plan = sync(&hotkeys);
        assert!(home.read(file).contains("Mod4+F1"));
        assert_eq!(home.read(&format!("{file}.veil-backup")), first);
        assert_eq!(plan.notes, [note("veil.conf.veil-backup")]);

        // Another line goes in another copy, whoever writes the file.
        let second = home.read(file) + "bindsym Mod4+i exec grim\n";
        home.write(file, &second);
        let plan = give(Compositor::Sway, &home, &own()).unwrap();
        assert_eq!(home.read(&format!("{file}.veil-backup")), first);
        assert_eq!(home.read(&format!("{file}.veil-backup-2")), second);
        assert_eq!(plan.notes, [note("veil.conf.veil-backup-2")]);

        // What is kept already needs no other copy, and is told all the same.
        home.write(file, &first);
        let plan = take(Compositor::Sway, &home);
        assert_eq!(plan.notes, [note("veil.conf.veil-backup")]);
        assert!(!home.join(file).exists());
        assert_eq!(home.read(&format!("{file}.veil-backup")), first);
        assert_eq!(home.read(&format!("{file}.veil-backup-2")), second);
        assert!(!home.join(&format!("{file}.veil-backup-3")).exists());

        home.write(file, "# all mine\n");
        let before = home.all();
        let problem = give(Compositor::Sway, &home, &hotkeys).unwrap_err();
        assert!(
            problem.contains("~/.config/sway/veil.conf is not Veil's"),
            "{problem}"
        );
        assert_eq!(home.all(), before);
    }

    #[test]
    fn a_new_shortcut_reaches_only_what_was_set_up() {
        for (compositor, main) in WITH_FILES {
            let home = Home::new();
            home.write(main, "one\n");
            let hotkeys = HotkeysConfig {
                pin: "Super+F1".into(),
                ..own()
            };
            let to_sync =
                |hotkeys: &HotkeysConfig| Plan::to_sync(compositor, &home, hotkeys, false).unwrap();
            assert!(to_sync(&hotkeys).is_none());
            // Whoever has chosen them is told why nothing happens.
            let reason = why_not_given(compositor, &home).unwrap_err();
            assert!(reason.contains("Press `Set up in "), "{reason}");

            let file = give(compositor, &home, &own()).unwrap();
            let file = file.main.veils(file.file);
            assert!(to_sync(&own()).unwrap().edits.is_empty());
            let text = home.read(main);
            to_sync(&hotkeys)
                .unwrap()
                .carry_out_with(compositor, |_| Ok(true))
                .unwrap();
            assert!(fs::read_to_string(&file).unwrap().contains("F1"));
            assert_eq!(
                home.read(main),
                text,
                "the configuration itself is not touched"
            );

            let off = HotkeysConfig {
                enabled: false,
                ..own()
            };
            to_sync(&off)
                .unwrap()
                .carry_out_with(compositor, |_| Ok(true))
                .unwrap();
            assert!(!fs::read_to_string(&file).unwrap().contains("exec veil"));
        }
    }

    #[test]
    fn what_others_see_to_is_written_only_for_a_choice() {
        let hotkeys = HotkeysConfig {
            pin: "Super+F1".into(),
            ..own()
        };
        // The first version told people to change it as they like.
        let home = Home::new();
        home.write("home/.config/sway/config", "one\n");
        let file = "home/.config/sway/veil.conf";
        let theirs = format!("# {MARK}.\n# {OLD_ADVICE}\nbindsym Mod4+o exec veil\n");
        home.write(file, &theirs);
        let to_sync =
            |is_choice| Plan::to_sync(Compositor::Sway, &home, &hotkeys, is_choice).unwrap();
        assert!(to_sync(false).is_none());
        assert!(!to_sync(true).unwrap().edits.is_empty());

        // Home Manager has a way of its own to say which they are.
        let home = Home::new();
        home.write("home/.config/niri/config.kdl", "one\n");
        let real = home.write("store/veil.kdl", format!("// {MARK}\n"));
        symlink(real, home.join("home/.config/niri/veil.kdl")).unwrap();
        for is_choice in [false, true] {
            let plan = Plan::to_sync(Compositor::Niri, &home, &hotkeys, is_choice);
            assert!(plan.unwrap().is_none());
        }
        let reason = why_not_given(Compositor::Niri, &home).unwrap_err();
        assert!(
            reason.contains("`programs.veil.keybindings` says which"),
            "{reason}"
        );
    }

    #[test]
    fn what_the_first_version_did_wrong_is_put_right() {
        // The heading it gave Niri is no comment there, and made the configuration an error.
        let home = Home::new();
        let main = "home/.config/niri/config.kdl";
        let with = |heading: &str| {
            format!("one\n\n{heading} Veil screenshot tool\ninclude \"veil.kdl\"\nmore\n")
        };
        home.write(main, with("#"));
        let plan = give(Compositor::Niri, &home, &own()).unwrap();
        assert_eq!(home.read(main), with("//"));
        assert!(plan.notes.is_empty() && !home.join(&format!("{main}.veil-backup")).exists());
        home.write(main, with("#"));
        take(Compositor::Niri, &home);
        assert_eq!(home.read(main), "one\nmore\n");

        // Sway without a configuration got one with nothing else in it, and read the system's no more.
        let home = Home::new();
        let main = "home/.config/sway/config";
        let only_veils = "\n# Veil screenshot tool\ninclude ~/.config/sway/veil.conf\n";
        let systems = home.write("etc/sway/config", "# the system's\n");
        home.write(main, only_veils);
        give(Compositor::Sway, &home, &own()).unwrap();
        assert_eq!(
            home.read(main),
            format!("include {}\n{only_veils}", systems.display())
        );
        home.write(main, only_veils);
        take(Compositor::Sway, &home);
        assert!(!home.join(main).exists());

        // An empty one that somebody wanted is left without it.
        home.write(main, "");
        let before = home.all();
        give(Compositor::Sway, &home, &own()).unwrap();
        assert_eq!(home.read(main), only_veils);
        let again = Plan::to_give(Compositor::Sway, &home, &own()).unwrap();
        assert!(again.edits.is_empty());
        take(Compositor::Sway, &home);
        assert_eq!(home.all(), before);
    }

    #[test]
    fn nothing_is_said_to_work_where_it_cannot() {
        for (compositor, main) in WITH_FILES {
            let home = Home::new();
            home.write(main, "one\n");
            let plan = give(compositor, &home, &own()).unwrap();
            let given = fs::read_to_string(plan.main.veils(plan.file)).unwrap();
            let has_window = compositor != Compositor::Niri;
            assert_eq!(given.contains("--window"), has_window, "{main}");
            assert_eq!(listed(compositor, &own()).contains("Window"), has_window);
        }
        assert!(by_hand(Compositor::Kde).contains("veil capture --window"));
        assert!(!by_hand(Compositor::Other).contains("--window"));
    }

    #[test]
    fn niri_gives_veil_the_logo_key_whatever_its_owner_calls_it() {
        let has_mod = |config: &str, input: &str| {
            let home = Home::new();
            home.write("home/.config/niri/config.kdl", config);
            home.write("home/.config/niri/parts/input.kdl", input);
            give(Compositor::Niri, &home, &own()).unwrap();
            let text = home.read("home/.config/niri/veil.kdl");
            let given = |keys: &str| {
                let line = format!("    {keys} repeat=false {{ spawn \"veil\" \"pin\" ");
                text.contains(&line)
            };
            assert!(given("Super+Shift+P"), "{text}");
            given("Mod+Shift+P")
        };
        // It is in the configuration that Niri writes for everybody.
        assert!(has_mod(
            "binds {\n    Mod+Shift+P { power-off-monitors; }\n}\n",
            ""
        ));
        for same in [
            "input { mod-key \"super\"; }\n",
            "input {\n    // mod-key \"Alt\"\n    mod-key-nested \"Alt\"\n}\n",
            "include \"config.kdl\"\ninclude \"nowhere.kdl\"\n",
        ] {
            assert!(has_mod(same, ""), "{same}");
        }

        let other = "input {\n    mod-key \"Alt\"\n}\n";
        for (config, input) in [
            (other, ""),
            ("include \"parts/input.kdl\"\n", other),
            ("include \"~/.config/niri/parts/input.kdl\"\n", other),
        ] {
            assert!(!has_mod(config, input), "{config}");
        }
    }

    #[test]
    fn a_dry_run_tells_every_line_that_would_change() {
        let home = Home::new();
        home.write("home/.config/niri/config.kdl", "one\n");
        let told = told(
            &Plan::to_give(Compositor::Niri, &home, &own())
                .unwrap()
                .edits,
        );
        let folder = home.join("home/.config/niri").display().to_string();
        assert!(
            told.starts_with(&format!("{folder}/veil.kdl\n+ // Managed by Veil")),
            "{told}"
        );
        let last =
            format!("{folder}/config.kdl\n+ \n+ // Veil screenshot tool\n+ include \"veil.kdl\"\n");
        assert!(told.ends_with(&last), "{told}");
    }
}
