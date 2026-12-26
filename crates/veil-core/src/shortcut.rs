//! A combination of keys the way people write it: `Ctrl+Shift+S`, `Print Screen`, `Super+F12`.

use std::fmt;

use thiserror::Error;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Shortcut {
    pub modifiers: Modifiers,
    pub key: Key,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Modifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// The Windows key.
    pub logo: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    /// The key that types this. A letter is a capital.
    Char(char),
    /// From 1 to 24.
    Function(u8),
    /// A digit of the numeric keypad.
    Numpad(u8),
    Print,
    Pause,
    ScrollLock,
    Insert,
    Delete,
    Home,
    End,
    PageUp,
    PageDown,
    Left,
    Right,
    Up,
    Down,
    Enter,
    Tab,
    Space,
    Backspace,
    Escape,
    Menu,
}

/// Every key with a name of its own, by the names it goes by. The first is the one Veil writes.
const NAMED: [(Key, &[&str]); 31] = [
    (
        Key::Print,
        &["Print", "PrintScreen", "PrtSc", "PrtScr", "PrtScn"],
    ),
    (Key::Pause, &["Pause", "Break"]),
    (Key::ScrollLock, &["ScrollLock"]),
    (Key::Insert, &["Insert", "Ins"]),
    (Key::Delete, &["Delete", "Del"]),
    (Key::Home, &["Home"]),
    (Key::End, &["End"]),
    (Key::PageUp, &["PageUp", "PgUp"]),
    (Key::PageDown, &["PageDown", "PgDn", "PgDown"]),
    (Key::Left, &["Left"]),
    (Key::Right, &["Right"]),
    (Key::Up, &["Up"]),
    (Key::Down, &["Down"]),
    (Key::Enter, &["Enter", "Return"]),
    (Key::Tab, &["Tab"]),
    (Key::Space, &["Space"]),
    (Key::Backspace, &["Backspace"]),
    (Key::Escape, &["Escape", "Esc"]),
    (Key::Menu, &["Menu"]),
    (Key::Char('+'), &["Plus"]),
    (Key::Char('-'), &["Minus"]),
    (Key::Char('='), &["Equal"]),
    (Key::Char(','), &["Comma"]),
    (Key::Char('.'), &["Period"]),
    (Key::Char('/'), &["Slash"]),
    (Key::Char('\\'), &["Backslash"]),
    (Key::Char(';'), &["Semicolon"]),
    (Key::Char('\''), &["Apostrophe"]),
    (Key::Char('`'), &["Grave"]),
    (Key::Char('['), &["BracketLeft"]),
    (Key::Char(']'), &["BracketRight"]),
];

/// The letters that xkb knew before it went by Unicode, each row with the number of its first one.
/// A blank is something else. A keyboard gives these numbers, and `U011B` means another key.
const OLDER: [(u32, &str); 11] = [
    (
        0x1b1,
        "ą ł ľś  šşťź žż                                ŕ  ă ĺć č ę ě  ďđńň  ő  řů ű  ţ",
    ),
    (
        0x2b1,
        "ħ    ĥ  ı ğĵ                                        ċĉ              ġ  ĝ    ŭŝ",
    ),
    (
        0x3a2,
        "ĸ                ŗ ĩļ   ēģŧ  ŋ                                ā      į    ė  ī ņōķ     ų   ũū",
    ),
    (0x13bd, "œ"),
    (0x6a1, "ђѓёєѕіїјљњћќґўџ"),
    (0x6c0, "юабцдефгхийклмнопярстужвьызшэщчъ"),
    (0x7b1, "άέήίϊΐόύϋΰώ"),
    (0x7e1, "αβγδεζηθικλμνξοπρσςτυφχψω"),
    (0xce0, "אבגדהוזחטיךכלםמןנסעףפץצקרשת"),
    (0x5c1, "ءآأؤإئابةتثجحخدذرزسشصضطظعغ     ـفقكلمنهوىي"),
    (
        0xda1,
        "กขฃคฅฆงจฉชซฌญฎฏฐฑฒณดตถทธนบปผฝพฟภมยรฤลฦวศษสหฬอฮฯะ าำ            เแโใไๅๆ",
    ),
];

/// The digits of the numeric keypad without Num Lock, which compositors take no notice of.
const KEYPAD: [&str; 10] = [
    "KP_Insert",
    "KP_End",
    "KP_Down",
    "KP_Next",
    "KP_Left",
    "KP_Begin",
    "KP_Right",
    "KP_Home",
    "KP_Up",
    "KP_Prior",
];

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum ShortcutError {
    #[error("there is no key called “{0}”")]
    Unknown(String),
    #[error("“{0}” has no key besides the modifiers")]
    NoKey(String),
    #[error("{0} and {1} are two keys, and only one can go with the modifiers")]
    TwoKeys(Key, Key),
    #[error("add Ctrl, Alt or {LOGO}: nobody could type with {0} any more")]
    Needed(Key),
}

/// What people call the Windows key.
const LOGO: &str = if cfg!(windows) { "Win" } else { "Super" };

impl Shortcut {
    /// `key` together with `modifiers`, unless nobody could type with it any more.
    pub fn new(modifiers: Modifiers, key: Key) -> Result<Self, ShortcutError> {
        let Modifiers {
            ctrl, alt, logo, ..
        } = modifiers;
        if ctrl || alt || logo || key.is_spare() {
            Ok(Self { modifiers, key })
        } else {
            Err(ShortcutError::Needed(key))
        }
    }

    /// Read a combination. `None` when there is nothing in it, which stands for no shortcut.
    pub fn parse(text: &str) -> Result<Option<Self>, ShortcutError> {
        let text = text.trim();
        if text.is_empty() {
            return Ok(None);
        }
        // A plus sign after the last separator is the key.
        let (rest, plus) = match text.strip_suffix('+') {
            Some(rest) if rest.is_empty() || rest.trim_end().ends_with('+') => {
                (rest.trim_end().trim_end_matches('+'), Some("+"))
            }
            _ => (text, None),
        };
        let parts = rest.split('+').filter(|_| !rest.is_empty()).chain(plus);

        let mut modifiers = Modifiers::default();
        let mut key = None;
        for part in parts.map(str::trim) {
            if part.is_empty() {
                return Err(ShortcutError::NoKey(text.into()));
            }
            if modifiers.add(part) {
                continue;
            }
            let found = Key::named(part).ok_or_else(|| ShortcutError::Unknown(part.into()))?;
            if let Some(first) = key.replace(found) {
                return Err(ShortcutError::TwoKeys(first, found));
            }
        }
        let key = key.ok_or_else(|| ShortcutError::NoKey(text.into()))?;
        Self::new(modifiers, key).map(Some)
    }
}

impl Modifiers {
    /// Add the one called `name`. `false` when there is none.
    fn add(&mut self, name: &str) -> bool {
        let pressed = match simplified(name).as_str() {
            "ctrl" | "control" => &mut self.ctrl,
            "alt" | "mod1" => &mut self.alt,
            "shift" => &mut self.shift,
            "super" | "win" | "windows" | "meta" | "mod4" => &mut self.logo,
            _ => return false,
        };
        *pressed = true;
        true
    }
}

impl Key {
    /// The one that types `c` when nothing else is pressed.
    pub fn typing(c: char) -> Option<Self> {
        if c == ' ' {
            return Some(Self::Space);
        }
        if c.is_control() || c.is_whitespace() {
            return None;
        }
        // A Turkish keyboard has a key for `ı` and one for `i`, and the first has the same capital
        // as the second one of every other keyboard.
        let capital = only(c.to_uppercase())
            .filter(|capital| capital.to_lowercase().eq(c.to_lowercase()))
            .unwrap_or(c);
        Some(Self::Char(capital))
    }

    /// The character it types when nothing else is pressed, for one that is called by it.
    pub fn typed(self) -> Option<char> {
        let Self::Char(c) = self else {
            return None;
        };
        c.to_lowercase().next()
    }

    fn named(name: &str) -> Option<Self> {
        if let Some(typed) = only(name.chars()) {
            return Self::typing(typed);
        }
        let name = simplified(name);
        let is = |known: &&str| known.eq_ignore_ascii_case(&name);
        if let Some((key, _)) = NAMED.iter().find(|(_, names)| names.iter().any(is)) {
            return Some(*key);
        }
        let number = |prefix| name.strip_prefix(prefix)?.parse::<u8>().ok();
        let function = number("f").filter(|n| (1..=24).contains(n));
        let numpad = || number("numpad").or(number("kp")).filter(|n| *n <= 9);
        function
            .map(Self::Function)
            .or_else(|| numpad().map(Self::Numpad))
    }

    /// Whether people can do without it in every other program.
    fn is_spare(self) -> bool {
        matches!(
            self,
            Self::Function(_) | Self::Print | Self::Pause | Self::ScrollLock
        )
    }

    /// Its name in xkb, which Hyprland, Sway and niri go by.
    pub fn xkb_name(self) -> String {
        if let Some(typed) = self.typed() {
            let named = NAMED.iter().find(|(key, _)| *key == self);
            return match (named, older_number(typed)) {
                _ if typed.is_ascii_alphanumeric() => typed.into(),
                (Some((_, names)), _) => names[0].to_ascii_lowercase(),
                (None, Some(number)) => format!("{number:#x}"),
                (None, None) => format!("U{:04X}", u32::from(typed)),
            };
        }
        let name = match self {
            Self::Function(number) => return format!("F{number}"),
            Self::Numpad(digit) => KEYPAD[usize::from(digit % 10)],
            Self::ScrollLock => "Scroll_Lock",
            Self::PageUp => "Page_Up",
            Self::PageDown => "Page_Down",
            Self::Enter => "Return",
            Self::Space => "space",
            Self::Backspace => "BackSpace",
            other => return other.to_string(),
        };
        name.into()
    }
}

/// The number of `letter` in xkb, if it had one before there was Unicode.
fn older_number(letter: char) -> Option<u32> {
    OLDER
        .iter()
        .find_map(|(first, letters)| {
            let mut numbered = (*first..).zip(letters.chars());
            numbered.find(|(_, other)| *other == letter)
        })
        .map(|(number, _)| number)
}

/// The one character that there is in `chars`.
fn only(mut chars: impl Iterator<Item = char>) -> Option<char> {
    let first = chars.next()?;
    chars.next().is_none().then_some(first)
}

/// `name` in small letters and without what tells `Print Screen` from `print_screen`.
fn simplified(name: &str) -> String {
    name.chars()
        .filter(|c| !matches!(c, ' ' | '_' | '-'))
        .collect::<String>()
        .to_lowercase()
}

impl fmt::Display for Shortcut {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Modifiers {
            ctrl,
            alt,
            shift,
            logo,
        } = self.modifiers;
        for (pressed, name) in [(ctrl, "Ctrl"), (alt, "Alt"), (shift, "Shift"), (logo, LOGO)] {
            if pressed {
                write!(f, "{name}+")?;
            }
        }
        self.key.fmt(f)
    }
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Char(c) => write!(f, "{c}"),
            Self::Function(number) => write!(f, "F{number}"),
            Self::Numpad(digit) => write!(f, "Numpad{digit}"),
            key => {
                let known = NAMED.iter().find(|(known, _)| known == key);
                f.write_str(known.map_or("", |(_, names)| names[0]))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> String {
        match Shortcut::parse(text) {
            Ok(Some(shortcut)) => shortcut.to_string().replace("Win+", "Super+"),
            Ok(None) => "nothing".into(),
            Err(err) => err.to_string().replace("Win:", "Super:"),
        }
    }

    #[test]
    fn combinations_are_read_the_way_people_write_them() {
        for (text, expected) in [
            ("Alt+Shift+S", "Alt+Shift+S"),
            ("shift + alt + s", "Alt+Shift+S"),
            ("PrintScreen", "Print"),
            ("Print Screen", "Print"),
            ("Shift+prt_scr", "Shift+Print"),
            ("Win+Shift+PgDn", "Shift+Super+PageDown"),
            ("mod4+Return", "Super+Enter"),
            ("Control+Alt+F12", "Ctrl+Alt+F12"),
            ("F24", "F24"),
            ("Pause", "Pause"),
            ("Scroll Lock", "ScrollLock"),
            ("Ctrl+Backspace", "Ctrl+Backspace"),
            ("Ctrl+Esc", "Ctrl+Escape"),
            ("Ctrl+Left", "Ctrl+Left"),
            ("Ctrl+Numpad1", "Ctrl+Numpad1"),
            ("Ctrl+KP_1", "Ctrl+Numpad1"),
            ("Ctrl+,", "Ctrl+,"),
            ("Super+comma", "Super+,"),
            ("Ctrl+-", "Ctrl+-"),
            ("Ctrl++", "Ctrl++"),
            ("Ctrl + +", "Ctrl++"),
            ("Ctrl+Plus", "Ctrl++"),
            ("Alt+`", "Alt+`"),
            ("Ctrl+ñ", "Ctrl+Ñ"),
            ("Ctrl+ě", "Ctrl+Ě"),
            ("Ctrl+ß", "Ctrl+ß"),
            ("Ctrl+i", "Ctrl+I"),
            ("Ctrl+ı", "Ctrl+ı"),
            ("Ctrl+ς", "Ctrl+ς"),
            ("  ", "nothing"),
        ] {
            assert_eq!(read(text), expected, "{text:?}");
        }
    }

    #[test]
    fn what_is_wrong_is_told() {
        for (text, expected) in [
            ("Ctrl+Alt", "“Ctrl+Alt” has no key besides the modifiers"),
            ("Super+", "“Super+” has no key besides the modifiers"),
            ("Ctrl++S", "“Ctrl++S” has no key besides the modifiers"),
            ("hello world", "there is no key called “hello world”"),
            ("Super-Shift-P", "there is no key called “Super-Shift-P”"),
            ("Hyper+P", "there is no key called “Hyper”"),
            ("Ctrl+Imprimir", "there is no key called “Imprimir”"),
            ("F25", "there is no key called “F25”"),
            ("F0", "there is no key called “F0”"),
            ("Ctrl+Numpad10", "there is no key called “Numpad10”"),
            (
                "Ctrl+A+B",
                "A and B are two keys, and only one can go with the modifiers",
            ),
            (
                "S",
                "add Ctrl, Alt or Super: nobody could type with S any more",
            ),
            (
                "Shift+5",
                "add Ctrl, Alt or Super: nobody could type with 5 any more",
            ),
            (
                "+",
                "add Ctrl, Alt or Super: nobody could type with + any more",
            ),
            (
                "Shift+Delete",
                "add Ctrl, Alt or Super: nobody could type with Delete any more",
            ),
        ] {
            assert_eq!(read(text), expected, "{text:?}");
        }
    }

    #[test]
    fn every_key_reads_back_from_what_veil_writes() {
        let numbered = (1..=24).map(Key::Function).chain((0..=9).map(Key::Numpad));
        let written = NAMED.iter().map(|(key, _)| *key).chain(numbered);
        let typed = "A7ÑĚßIıİΣς".chars().map(Key::Char);
        for key in written.chain(typed) {
            let modifiers = Modifiers {
                ctrl: true,
                ..Modifiers::default()
            };
            let shortcut = Shortcut { modifiers, key };
            assert_eq!(Shortcut::parse(&shortcut.to_string()), Ok(Some(shortcut)));
        }
    }

    /// Home Manager writes the shortcuts without running Veil, and has the names itself.
    #[test]
    fn home_manager_knows_the_same_keys() {
        let module = include_str!("../../../packaging/nix/home-manager.nix");
        let expect = |name: &str, meant: &str| {
            let line = format!("\"{name}\" = \"{meant}\";");
            assert!(module.contains(&line), "{line}");
        };
        for (key, names) in NAMED {
            for name in names {
                expect(&simplified(name), &key.xkb_name());
            }
            match key {
                Key::Char('\\') => expect(r"\\", "backslash"),
                // It is what is between the others.
                Key::Char('+') => {}
                Key::Char(typed) => expect(&typed.to_string(), &key.xkb_name()),
                _ => {}
            }
        }
        let keypad = format!("\"{}\"", KEYPAD.join("\" \""));
        let words: Vec<&str> = module.split_whitespace().collect();
        assert!(words.join(" ").contains(&keypad), "{keypad}");
    }

    #[test]
    fn keys_have_the_names_that_xkb_gives_them() {
        for (text, expected) in [
            ("Ctrl+P", "p"),
            ("Ctrl+7", "7"),
            ("Ctrl+ñ", "U00F1"),
            ("Ctrl+&", "U0026"),
            ("Print", "Print"),
            ("Ctrl+PageUp", "Page_Up"),
            ("Ctrl+Enter", "Return"),
            ("Ctrl+Space", "space"),
            ("Ctrl+Esc", "Escape"),
            ("Ctrl+Numpad3", "KP_Next"),
            ("Ctrl+[", "bracketleft"),
            ("Ctrl+'", "apostrophe"),
            ("F5", "F5"),
        ] {
            let key = Shortcut::parse(text).unwrap().unwrap().key;
            assert_eq!(key.xkb_name(), expected, "{text:?}");
        }
    }

    /// The numbers are what the keyboards of xkeyboard-config give for them.
    #[test]
    fn letters_that_xkb_knew_first_go_by_their_older_numbers() {
        for (letter, expected) in [
            ('ě', "0x1ec"),
            ('Š', "0x1b9"),
            ('ţ', "0x1fe"),
            ('ğ', "0x2bb"),
            ('ı', "0x2b9"),
            ('i', "i"),
            ('İ', "i"),
            ('ŝ', "0x2fe"),
            ('ū', "0x3fe"),
            ('œ', "0x13bd"),
            ('џ', "0x6af"),
            ('ы', "0x6d9"),
            ('ъ', "0x6df"),
            ('ώ', "0x7bb"),
            ('ω', "0x7f9"),
            ('ς', "0x7f3"),
            ('ת', "0xcfa"),
            ('ي', "0x5ea"),
            ('ๆ', "0xde6"),
            // Romanian has these since there is Unicode.
            ('ș', "U0219"),
            ('ß', "U00DF"),
        ] {
            assert_eq!(
                Key::typing(letter).unwrap().xkb_name(),
                expected,
                "{letter}"
            );
        }
    }
}
