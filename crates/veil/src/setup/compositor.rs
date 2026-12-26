//! The compositors that can be given Veil's shortcuts: where their configuration is, and how a
//! shortcut is written in it.

use std::env;
use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use veil_core::config::user_home_dir;
use veil_core::{HotkeyAction, Modifiers, Shortcut};
use veil_platform::programs::{Run, RunError};
use veil_platform::{PlatformError, hyprland, kde, niri, sway};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compositor {
    Hyprland,
    Sway,
    Niri,
    Kde,
    /// One whose configuration Veil knows nothing about.
    Other,
}

impl Compositor {
    /// The ones whose configuration is a file.
    pub const WITH_FILES: [Self; 3] = [Self::Hyprland, Self::Sway, Self::Niri];

    /// The one in charge of this session.
    pub fn detect() -> Self {
        let is_set = |name| env::var_os(name).is_some_and(|value| !value.is_empty());
        if is_set("HYPRLAND_INSTANCE_SIGNATURE") {
            Self::Hyprland
        } else if is_set("SWAYSOCK") {
            Self::Sway
        } else if is_set("NIRI_SOCKET") {
            Self::Niri
        } else if kde::is_kde_session() {
            Self::Kde
        } else {
            Self::Other
        }
    }

    /// The one called `name`, or the one in charge when that is `auto`.
    pub fn named(name: &str) -> Result<Self, String> {
        match name.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(Self::detect()),
            "hyprland" => Ok(Self::Hyprland),
            "sway" => Ok(Self::Sway),
            "niri" => Ok(Self::Niri),
            "kde" => Ok(Self::Kde),
            _ => Err(format!(
                "Veil knows no compositor called {name}. It is one of auto, hyprland, sway, niri and kde"
            )),
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Hyprland => "Hyprland",
            Self::Sway => "Sway",
            Self::Niri => "Niri",
            Self::Kde => "KDE Plasma",
            Self::Other => "this desktop",
        }
    }

    /// What can be put on keys in it. The others do not say where the window in use is.
    pub fn actions(self) -> Vec<HotkeyAction> {
        let has_window = matches!(self, Self::Hyprland | Self::Sway | Self::Kde);
        let mut actions = HotkeyAction::ALL.to_vec();
        actions.retain(|action| has_window || *action != HotkeyAction::Window);
        actions
    }

    /// What tells people where the error in its configuration is.
    pub const fn checker(self) -> &'static str {
        match self {
            Self::Hyprland => "hyprctl configerrors",
            Self::Niri => "niri validate",
            Self::Sway | Self::Kde | Self::Other => "sway -C",
        }
    }

    /// Have it read its configuration again, of which `config` includes `file`. When that has to be
    /// read by a script, `module` is what the script calls it. `Ok(false)` when it is not running,
    /// and an error when it does not accept what it reads, or does not answer.
    pub fn reload(
        self,
        config: &Path,
        file: Language,
        module: Option<&str>,
    ) -> Result<bool, PlatformError> {
        match self {
            Self::Hyprland => hyprland::reload(file.file_name(), module),
            Self::Sway => sway::reload(),
            // It watches its files, and goes on as it was when there is an error in them.
            Self::Niri => {
                let check = Run::new("niri").args(["validate", "--config"]).arg(config);
                match check.output() {
                    Ok(_) | Err(RunError::Missing(_)) => Ok(Self::detect() == self),
                    Err(_) => Err(PlatformError::ConfigRefused(
                        "it reads other files since version 25.11, and may be older".into(),
                    )),
                }
            }
            Self::Kde | Self::Other => Ok(false),
        }
    }
}

/// Where configurations are looked for.
#[derive(Clone, Debug)]
pub struct Places {
    pub home: PathBuf,
    /// `$XDG_CONFIG_HOME`.
    pub config: PathBuf,
    /// `/etc`.
    pub system: PathBuf,
    /// `/nix/store`, where nothing can be changed.
    pub store: PathBuf,
    /// The configuration that the compositor was told to read, or that it says it has read.
    pub named: Option<PathBuf>,
}

impl Places {
    pub fn of(compositor: Compositor) -> Result<Self, String> {
        let set = |name| {
            let value = env::var_os(name).filter(|value| !value.is_empty());
            value.map(PathBuf::from)
        };
        let home =
            user_home_dir().ok_or("Veil does not know your home folder: $HOME is not set")?;
        Ok(Self {
            config: set("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config")),
            home,
            system: "/etc".into(),
            store: "/nix/store".into(),
            named: match compositor {
                Compositor::Hyprland => hyprland::named_config().or_else(|| set("HYPRLAND_CONFIG")),
                Compositor::Sway => sway::loaded_config(),
                Compositor::Niri => niri::named_config().or_else(|| set("NIRI_CONFIG")),
                Compositor::Kde | Compositor::Other => None,
            },
        })
    }

    /// `path` the way people write it.
    pub fn short(&self, path: &Path) -> String {
        String::from_utf8_lossy(&self.with_tilde(path)).into_owned()
    }

    fn with_tilde(&self, path: &Path) -> Vec<u8> {
        path.strip_prefix(&self.home).map_or_else(
            |_| path.as_os_str().as_bytes().to_vec(),
            |rest| [b"~/", rest.as_os_str().as_bytes()].concat(),
        )
    }

    /// Whether `path` is, or would be, in the Nix store.
    pub fn in_store(&self, path: &Path) -> bool {
        let real = path
            .ancestors()
            .find_map(|path| fs::canonicalize(path).ok());
        real.is_some_and(|real| real.starts_with(&self.store))
    }

    fn is_systems(&self, path: &Path) -> bool {
        path.starts_with(&self.system) || path.starts_with(&self.store)
    }

    fn sway_of_the_system(&self) -> PathBuf {
        self.system.join("sway/config")
    }
}

/// The configuration a compositor begins with.
#[derive(Clone, Debug)]
pub struct Main {
    pub path: PathBuf,
    pub language: Language,
}

impl Main {
    /// The one that `compositor` reads. Only Sway is given one when it has none of its owner's.
    pub fn of(compositor: Compositor, places: &Places) -> Result<Self, String> {
        let label = compositor.label();
        // The system has its own in the folder `systems`, under the same name.
        let first = |usual: &[PathBuf], systems: &Path| {
            let named = places.named.as_slice();
            let looked_for = if named.is_empty() { usual } else { named };
            let found = looked_for.iter().find(|path| path.exists()).cloned();
            found.ok_or_else(|| {
                let mut read = usual.iter().filter_map(|own| {
                    let systems = systems.join(own.file_name()?);
                    systems.exists().then_some((own, systems))
                });
                // It writes none while there is that one for it to read.
                match read.next().filter(|_| named.is_empty()) {
                    Some((own, systems)) => format!(
                        "{label} reads the configuration of the system, {}. Copy it to {} and run \
                         `veil setup` again",
                        places.short(&systems),
                        places.short(own)
                    ),
                    None => format!(
                        "{label} has no configuration yet ({}). Start {label} once, for it to \
                         write one, and run `veil setup` again",
                        places.short(&looked_for[0])
                    ),
                }
            })
        };
        match compositor {
            Compositor::Hyprland => {
                let folder = places.config.join("hypr");
                let path = first(
                    &["hyprland.lua", "hyprland.conf"].map(|name| folder.join(name)),
                    &places.system.join("xdg/hypr"),
                )?;
                let is_lua = path.extension() == Some(OsStr::new("lua"));
                let language = if is_lua {
                    Language::Lua
                } else {
                    Language::Hyprland
                };
                Ok(Self { path, language })
            }
            Compositor::Niri => Ok(Self {
                path: first(
                    &[places.config.join("niri/config.kdl")],
                    &places.system.join("niri"),
                )?,
                language: Language::Niri,
            }),
            Compositor::Sway => {
                let own = places.config.join("sway/config");
                let usual = [
                    places.home.join(".sway/config"),
                    own.clone(),
                    places.home.join(".i3/config"),
                    places.config.join("i3/config"),
                ];
                let named = places.named.clone().filter(|path| !places.is_systems(path));
                let found = named.or_else(|| usual.into_iter().find(|path| path.exists()));
                if found.is_none() && !places.sway_of_the_system().exists() {
                    return Err(format!(
                        "Sway has no configuration yet. Write one to {} and run `veil setup` again",
                        places.short(&own)
                    ));
                }
                Ok(Self {
                    path: found.unwrap_or(own),
                    language: Language::Sway,
                })
            }
            Compositor::Kde | Compositor::Other => {
                Err(format!("Veil cannot set the shortcuts of {label}"))
            }
        }
    }

    /// What a new one has to begin with. Sway reads either its owner's or the system's, and without
    /// the latter there would not even be a shortcut to leave.
    pub fn beginning(&self, places: &Places) -> Vec<u8> {
        let systems = places.sway_of_the_system();
        if self.language == Language::Sway && systems.exists() {
            [&Language::Sway.include(&systems, places)[..], b"\n"].concat()
        } else {
            Vec::new()
        }
    }

    /// Veil's own file for it in `language`.
    pub fn veils(&self, language: Language) -> PathBuf {
        self.path.with_file_name(language.file_name())
    }
}

/// What a configuration is written in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    Hyprland,
    /// What Hyprland reads since 0.55.
    Lua,
    Sway,
    Niri,
}

/// What Veil's own files begin with.
pub const MARK: &str = "Managed by Veil";
const ADVICE: &str = "Veil writes it anew from its settings. Lines of your own go in the \
                      configuration that reads it.";
/// What earlier versions said there.
pub const OLD_ADVICE: &str =
    "Edit shortcuts inside `veil settings` -> Shortcuts, or customize freely.";

const HYPRLAND_RULE: &str =
    "layerrule = no_anim on, match:namespace ^veil-(overlay|pin|toast|hud|frame)$\n";
const LUA_RULE: &str = r#"hl.layer_rule({
    name = "veil",
    match = { namespace = "^veil-(overlay|pin|toast|hud|frame)$" },
    no_anim = true,
})
"#;

impl Language {
    /// The name of Veil's own file in it, which is beside the configuration that reads it.
    pub const fn file_name(self) -> &'static str {
        match self {
            Self::Hyprland | Self::Sway => "veil.conf",
            Self::Lua => "veil.lua",
            Self::Niri => "veil.kdl",
        }
    }

    const fn comment(self) -> &'static str {
        match self {
            Self::Hyprland | Self::Sway => "#",
            Self::Lua => "--",
            Self::Niri => "//",
        }
    }

    /// The text of Veil's own file, with a line for each of `binds` that runs its command. When
    /// `mod_is_super`, which only Niri can say, those with that key get another one with `Mod`.
    pub fn render(self, binds: &[(Shortcut, &str)], mod_is_super: bool) -> String {
        let comment = self.comment();
        let mut text = String::new();
        let rule = match self {
            Self::Hyprland => HYPRLAND_RULE,
            Self::Lua => LUA_RULE,
            Self::Sway | Self::Niri => "",
        };
        let mut lines = String::new();
        for (shortcut, command) in binds {
            let (before, after) = self.around(command);
            let keys = self.combination(*shortcut);
            lines.push_str(&format!("{before}{keys}{after}\n"));
            // To Niri these are two keys, and the first one that fits what is pressed counts. Its
            // owner's come before Veil's, which only take the place of those with the same name.
            if mod_is_super && shortcut.modifiers.logo {
                let keys = keys.replacen("Super", "Mod", 1);
                lines.push_str(&format!("{before}{keys}{after}\n"));
            }
        }
        if self == Self::Niri && !lines.is_empty() {
            lines = format!("binds {{\n{lines}}}\n");
        }
        for part in [rule, &lines] {
            if !part.is_empty() {
                text.push('\n');
                text.push_str(part);
            }
        }
        let stamp = Self::checksum(&text);
        format!(
            "{comment} {MARK} (`veil setup` / `veil settings`).\n{comment} {ADVICE}\n{comment} Veil checksum: {stamp:016x}\n{text}"
        )
    }

    fn checksum(body: &str) -> u64 {
        body.bytes().fold(0xcbf2_9ce4_8422_2325, |value, byte| {
            (value ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3)
        })
    }

    /// What is before and after the keys in the line that has them run `command`.
    fn around(self, command: &str) -> (&'static str, String) {
        match self {
            Self::Hyprland => ("bind = ", format!(", exec, {command}")),
            Self::Lua => ("hl.bind(\"", format!("\", hl.dsp.exec_cmd(\"{command}\"))")),
            // Sway and Niri run it again and again while the keys are held, unless told not to.
            // Sway shows a warning at every start when they were taken, as Print is by default, and
            // goes by what they type in the alphabet that is in use, unless told to find them first.
            Self::Sway => (
                "bindsym --to-code --no-repeat --no-warn ",
                format!(" exec {command}"),
            ),
            Self::Niri => {
                let words = command.replace(' ', "\" \"");
                ("    ", format!(" repeat=false {{ spawn \"{words}\"; }}"))
            }
        }
    }

    fn combination(self, shortcut: Shortcut) -> String {
        let [logo, ctrl, alt, shift] = match self {
            Self::Hyprland | Self::Lua => ["SUPER", "CTRL", "ALT", "SHIFT"],
            Self::Sway => ["Mod4", "Control", "Mod1", "Shift"],
            Self::Niri => ["Super", "Ctrl", "Alt", "Shift"],
        };
        let Modifiers {
            ctrl: with_ctrl,
            alt: with_alt,
            shift: with_shift,
            logo: with_logo,
        } = shortcut.modifiers;
        let mut keys: Vec<&str> = [
            (with_logo, logo),
            (with_ctrl, ctrl),
            (with_alt, alt),
            (with_shift, shift),
        ]
        .into_iter()
        .filter_map(|(pressed, name)| pressed.then_some(name))
        .collect();
        let mut key = shortcut.key.xkb_name();
        // Sway goes by what the key types, and the others by what is printed on it.
        if self != Self::Sway && key.len() == 1 {
            key.make_ascii_uppercase();
        }
        if self == Self::Hyprland {
            return format!("{}, {key}", keys.join(" "));
        }
        keys.push(&key);
        keys.join(if self == Self::Lua { " + " } else { "+" })
    }

    /// Whether every line of `text` is one that Veil writes in its own file.
    pub fn is_all_veils(self, text: &[u8]) -> bool {
        let Ok(text) = std::str::from_utf8(text) else {
            return false;
        };
        let text = text.replace("\r\n", "\n");
        let comment = self.comment();
        if text.contains("Veil checksum:") || text.contains(ADVICE) {
            let heading = format!(
                "{comment} {MARK} (`veil setup` / `veil settings`).\n{comment} {ADVICE}\n{comment} Veil checksum: "
            );
            let Some((stamp, body)) = text
                .strip_prefix(&heading)
                .and_then(|rest| rest.split_once('\n'))
            else {
                return false;
            };
            return stamp == format!("{:016x}", Self::checksum(body));
        }
        let fixed = self.render(&[], false);
        let old_advice = format!("{} {OLD_ADVICE}", self.comment());
        // Earlier versions let them repeat, and did not tell Sway how to go about them.
        let plain = |text: &str| {
            text.replace("--to-code ", "")
                .replace("--no-repeat ", "")
                .replace("--no-warn ", "")
                .replace(" repeat=false", "")
        };
        let mut binds: Vec<(HotkeyAction, String)> = Vec::new();
        let is_veils = |line: &str| {
            let line = plain(line);
            let bind = HotkeyAction::ALL.into_iter().find_map(|action| {
                let (before, after) = self.around(action.command());
                let keys = line.strip_prefix(&plain(before))?;
                let keys = keys.strip_suffix(&plain(&after))?;
                Some((action, keys.replace("Mod+", "Super+")))
            });
            let Some(bind) = bind else {
                let mut fixed = fixed.lines().chain([&*old_advice, "", "binds {", "}"]);
                return fixed.any(|own| own == line);
            };
            // Veil has one shortcut for each command.
            let is_veils = binds.iter().all(|has| has.0 != bind.0 || *has == bind);
            binds.push(bind);
            is_veils
        };
        text.lines().map(str::trim_end).all(is_veils)
    }

    /// The line with which a configuration in this language reads `file`, which is beside it.
    pub fn include(self, file: &Path, places: &Places) -> Vec<u8> {
        let path = places.with_tilde(file);
        match self {
            Self::Hyprland => [b"source = ", &path[..]].concat(),
            Self::Lua => b"require(\"veil\")".to_vec(),
            Self::Sway => [b"include ", &for_shell(&path)[..]].concat(),
            Self::Niri => format!("include \"{}\"", self.file_name()).into_bytes(),
        }
    }

    /// Whether `text`, in this language, has Veil's `file` read in a line of any kind.
    pub fn reads(self, text: &[u8], file: Self) -> bool {
        let text = String::from_utf8_lossy(text);
        let mut lines = text.lines().map(str::trim_start);
        lines.any(|line| match self {
            Self::Hyprland => line.starts_with("source") && line.contains(file.file_name()),
            Self::Sway | Self::Niri => {
                line.starts_with("include") && line.contains(file.file_name())
            }
            // A script can read it in many ways.
            Self::Lua => {
                let is_required = file == Self::Lua && requires_veil(line);
                !line.starts_with(self.comment())
                    && (is_required || line.contains(file.file_name()))
            }
        })
    }

    /// What `text`, when it is a script, calls Veil's own one that it reads. Hyprland only knows
    /// whether it has come to that line when it is a `require`.
    pub fn module_in(self, text: &[u8]) -> Option<&'static str> {
        let text = String::from_utf8_lossy(text);
        let mut lines = text.lines().map(str::trim_start);
        let is_required =
            lines.any(|line| !line.starts_with(self.comment()) && requires_veil(line));
        (self == Self::Lua && is_required).then_some("veil")
    }

    /// The comment over the line that Veil adds to a configuration.
    pub fn heading(self) -> Vec<u8> {
        format!("{} Veil screenshot tool", self.comment()).into_bytes()
    }
}

/// Whether `Mod` is the logo key in the configuration of Niri in `path`, as it is unless somebody
/// has another one there or in the files that it includes, down to `depth` of them.
pub fn mod_is_super(path: &Path, home: &Path, depth: u8) -> bool {
    let text = fs::read(path).unwrap_or_default();
    let text = String::from_utf8_lossy(&text);
    let mut lines = text.lines().map(str::trim_start);
    lines.all(|line| {
        let Some((before, rest)) = line.split_once('"').filter(|_| !line.starts_with("//")) else {
            return true;
        };
        let value = rest.split('"').next().unwrap_or_default();
        if before.trim_end().ends_with("mod-key") {
            return ["super", "win"].contains(&&*value.to_ascii_lowercase());
        }
        if depth == 0 || !before.starts_with("include") {
            return true;
        }
        let in_home = value.strip_prefix("~/").map(|rest| home.join(rest));
        let included = in_home.unwrap_or_else(|| path.with_file_name(value));
        mod_is_super(&included, home, depth - 1)
    })
}

fn requires_veil(line: &str) -> bool {
    let names = ["\"veil\"", "'veil'"];
    line.contains("require") && names.iter().any(|name| line.contains(name))
}

/// `path` with everything marked that a shell would take for something else.
fn for_shell(path: &[u8]) -> Vec<u8> {
    let mut marked = Vec::new();
    for &byte in path {
        let is_plain =
            byte.is_ascii_alphanumeric() || !byte.is_ascii() || b"/~._-+@%:,=".contains(&byte);
        if !is_plain {
            marked.push(b'\\');
        }
        marked.push(byte);
    }
    marked
}

#[cfg(test)]
pub(super) mod tests {
    use std::collections::BTreeMap;
    use std::ops::Deref;
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    /// A home, an `/etc` and a Nix store that a test has for itself, and that go with it.
    pub struct Home {
        folder: PathBuf,
        places: Places,
    }

    impl Home {
        pub fn new() -> Self {
            static MADE: AtomicU32 = AtomicU32::new(0);
            let number = MADE.fetch_add(1, Ordering::Relaxed);
            let name = format!("veil-setup-{}-{number}", std::process::id());
            let folder = fs::canonicalize(env::temp_dir()).unwrap().join(name);
            for part in ["home/.config", "etc", "store"] {
                fs::create_dir_all(folder.join(part)).unwrap();
            }
            let places = Places {
                home: folder.join("home"),
                config: folder.join("home/.config"),
                system: folder.join("etc"),
                store: folder.join("store"),
                named: None,
            };
            Self { folder, places }
        }

        pub fn join(&self, path: &str) -> PathBuf {
            self.folder.join(path)
        }

        pub fn write(&self, path: &str, text: impl AsRef<[u8]>) -> PathBuf {
            let path = self.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
            path
        }

        /// A program that does what `script` says.
        pub fn program(&self, path: &str, script: &str) -> PathBuf {
            let path = self.join(path);
            // Not written from here: a program cannot be started while someone has it open to write,
            // as the children that other tests start at that moment would.
            Run::new("sh")
                .args(["-c", "cat > \"$0\" && chmod 700 \"$0\""])
                .arg(&path)
                .input(format!("#!/bin/sh\n{script}\n").into_bytes())
                .output()
                .unwrap();
            path
        }

        pub fn read(&self, path: &str) -> String {
            let text = fs::read(self.join(path)).unwrap_or_else(|err| panic!("{path}: {err}"));
            String::from_utf8_lossy(&text).into_owned()
        }

        /// Everything there is, by its name, with what is in it or where it points.
        pub fn all(&self) -> BTreeMap<String, Vec<u8>> {
            let mut all = BTreeMap::new();
            let mut folders = vec![self.folder.clone()];
            while let Some(folder) = folders.pop() {
                for entry in fs::read_dir(folder).unwrap() {
                    let entry = entry.unwrap();
                    let path = entry.path();
                    let kind = entry.file_type().unwrap();
                    let inside = if kind.is_symlink() {
                        fs::read_link(&path)
                            .unwrap()
                            .as_os_str()
                            .as_bytes()
                            .to_vec()
                    } else if kind.is_dir() {
                        folders.push(path.clone());
                        Vec::new()
                    } else {
                        fs::read(&path).unwrap()
                    };
                    let name = path.strip_prefix(&self.folder).unwrap();
                    all.insert(name.to_string_lossy().into_owned(), inside);
                }
            }
            all
        }

        pub fn places_mut(&mut self) -> &mut Places {
            &mut self.places
        }
    }

    impl Deref for Home {
        type Target = Places;

        fn deref(&self) -> &Places {
            &self.places
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.folder);
        }
    }

    fn rendered(language: Language) -> String {
        let shortcuts = [
            "Print",
            "Shift+Print",
            "Ctrl+Print",
            "Super+Shift+P",
            "Ctrl+Alt+F5",
        ];
        let binds: Vec<_> = shortcuts
            .iter()
            .zip(HotkeyAction::ALL)
            .map(|(text, action)| (Shortcut::parse(text).unwrap().unwrap(), action.command()))
            .collect();
        language.render(&binds, language == Language::Niri)
    }

    #[test]
    fn the_file_for_hyprland_is_as_scripts_expect_it() {
        assert_eq!(
            rendered(Language::Hyprland),
            "# Managed by Veil (`veil setup` / `veil settings`).\n\
             # Veil writes it anew from its settings. Lines of your own go in the \
             configuration that reads it.\n\
             # Veil checksum: 6d141c79f8193d62\n\
             \n\
             layerrule = no_anim on, match:namespace ^veil-(overlay|pin|toast|hud|frame)$\n\
             \n\
             bind = , Print, exec, veil\n\
             bind = SHIFT, Print, exec, veil capture --screen\n\
             bind = CTRL, Print, exec, veil capture --window\n\
             bind = SUPER SHIFT, P, exec, veil pin --clipboard\n\
             bind = CTRL ALT, F5, exec, veil pin --restore\n"
        );
    }

    #[test]
    fn every_compositor_gets_the_shortcuts_in_its_own_words() {
        let last_lines = |language, count: usize| {
            let text = rendered(language);
            let lines: Vec<&str> = text.lines().collect();
            lines[lines.len() - count..].join("\n")
        };
        assert_eq!(
            last_lines(Language::Lua, 11),
            r#"hl.layer_rule({
    name = "veil",
    match = { namespace = "^veil-(overlay|pin|toast|hud|frame)$" },
    no_anim = true,
})

hl.bind("Print", hl.dsp.exec_cmd("veil"))
hl.bind("SHIFT + Print", hl.dsp.exec_cmd("veil capture --screen"))
hl.bind("CTRL + Print", hl.dsp.exec_cmd("veil capture --window"))
hl.bind("SUPER + SHIFT + P", hl.dsp.exec_cmd("veil pin --clipboard"))
hl.bind("CTRL + ALT + F5", hl.dsp.exec_cmd("veil pin --restore"))"#
        );
        assert_eq!(
            last_lines(Language::Sway, 6),
            "\nbindsym --to-code --no-repeat --no-warn Print exec veil\n\
             bindsym --to-code --no-repeat --no-warn Shift+Print exec veil capture --screen\n\
             bindsym --to-code --no-repeat --no-warn Control+Print exec veil capture --window\n\
             bindsym --to-code --no-repeat --no-warn Mod4+Shift+p exec veil pin --clipboard\n\
             bindsym --to-code --no-repeat --no-warn Control+Mod1+F5 exec veil pin --restore"
        );
        assert_eq!(
            last_lines(Language::Niri, 8),
            r#"binds {
    Print repeat=false { spawn "veil"; }
    Shift+Print repeat=false { spawn "veil" "capture" "--screen"; }
    Ctrl+Print repeat=false { spawn "veil" "capture" "--window"; }
    Super+Shift+P repeat=false { spawn "veil" "pin" "--clipboard"; }
    Mod+Shift+P repeat=false { spawn "veil" "pin" "--clipboard"; }
    Ctrl+Alt+F5 repeat=false { spawn "veil" "pin" "--restore"; }
}"#
        );
    }

    #[test]
    fn home_manager_and_the_readme_write_the_same() {
        let nix = include_str!("../../../../packaging/nix/home-manager.nix");
        let readme = include_str!("../../../../README.md");
        let (before, _) = Language::Sway.around("veil");
        for text in [nix, readme] {
            assert!(text.contains(before), "{before}");
        }
    }

    #[test]
    fn lines_of_somebody_else_are_told_from_those_of_veil() {
        for language in [
            Language::Hyprland,
            Language::Lua,
            Language::Sway,
            Language::Niri,
        ] {
            let mut text = rendered(language);
            assert!(language.is_all_veils(text.as_bytes()), "{language:?}");
            assert!(language.is_all_veils(text.replace('\n', "\r\n").as_bytes()));
            // Veil has one shortcut for each command, so another one is somebody's.
            let first = text.lines().find(|line| line.contains("Print")).unwrap();
            let changed = text.replacen("Print", "F9", 1);
            assert!(!language.is_all_veils(changed.as_bytes()), "{language:?}");
            let removed = text.replace(first, "");
            assert!(!language.is_all_veils(removed.as_bytes()), "{language:?}");
            let more = format!("{text}{}\n", first.replace("Print", "F9"));
            assert!(!language.is_all_veils(more.as_bytes()), "{more}");
            text.push_str("bind = SUPER, O, exec, veil capture --ocr\n");
            assert!(!language.is_all_veils(text.as_bytes()), "{language:?}");
        }
    }

    #[test]
    fn the_lines_of_earlier_versions_are_veils_too() {
        let heading = "Managed by Veil (`veil setup` / `veil settings`).";
        let advice = "Edit shortcuts inside `veil settings` -> Shortcuts, or customize freely.";
        for (language, comment) in [
            (Language::Hyprland, "#"),
            (Language::Lua, "--"),
            (Language::Sway, "#"),
            (Language::Niri, "//"),
        ] {
            let text = format!("{comment} {heading}\n{comment} {advice}\n");
            assert!(language.is_all_veils(text.as_bytes()), "{language:?}");
        }
        for (language, line) in [
            (
                Language::Sway,
                "bindsym Mod4+Shift+p exec veil pin --clipboard",
            ),
            (Language::Sway, "bindsym --no-repeat Print exec veil"),
            (
                Language::Sway,
                "bindsym --no-repeat --no-warn Shift+Print exec veil capture --screen",
            ),
            (
                Language::Niri,
                r#"    Mod+Shift+P { spawn "veil" "pin" "--clipboard"; }"#,
            ),
            (
                Language::Niri,
                r#"    Ctrl+Print { spawn "veil" "capture" "--window"; }"#,
            ),
        ] {
            assert!(language.is_all_veils(line.as_bytes()), "{line}");
        }
    }

    #[test]
    fn hyprland_can_only_be_asked_about_a_script_that_is_required() {
        for (text, module) in [
            ("one()\nrequire(\"veil\")\n", Some("veil")),
            ("  pcall(require, 'veil')\n", Some("veil")),
            ("-- require(\"veil\")\n", None),
            ("dofile(folder .. \"/veil.lua\")\n", None),
            ("require(\"veils\")\n", None),
        ] {
            assert_eq!(Language::Lua.module_in(text.as_bytes()), module, "{text}");
        }
        assert_eq!(Language::Niri.module_in(b"require \"veil\"\n"), None);
    }

    #[test]
    fn a_folder_with_an_odd_name_is_read_too() {
        let mut home = Home::new();
        let config = home.join("home/My $etup (new)");
        home.places_mut().config = config.clone();
        let file = config.join("sway/veil.conf");
        let line = Language::Sway.include(&file, &home);
        assert_eq!(
            String::from_utf8_lossy(&line),
            r"include ~/My\ \$etup\ \(new\)/sway/veil.conf"
        );
        let elsewhere = Language::Hyprland.include(Path::new("/srv/hypr/veil.conf"), &home);
        assert_eq!(elsewhere, b"source = /srv/hypr/veil.conf");
    }
}
