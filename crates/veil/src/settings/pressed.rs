//! A shortcut taken as it is pressed, for whoever does not know what its keys are called.

use rune::{KeyEvent, PhysicalKeyCode, Tx};
use veil_core::shortcut::{Key, Modifiers, Shortcut};

use super::SettingsState;
use super::controls::sentence;
use super::fields::Field;
use crate::overlay::us_character;

/// Something waits for keys to be pressed.
pub struct Waiting {
    /// What they are for.
    pub field: Field,
    /// Why those that were pressed last were not taken.
    pub refused: Option<String>,
}

impl SettingsState {
    /// Have `field` take what is pressed next, or no longer when it was waiting already. In the
    /// meantime neither the desktop nor Veil does with it what it usually does.
    pub fn wait_for_keys(&mut self, field: Field, tx: &mut Tx) {
        if self.stop_waiting(tx) == Some(field) {
            return;
        }
        self.waiting = Some(Waiting {
            field,
            refused: None,
        });
        self.typing = None;
        tx.set_inhibit_shortcuts(true);
        (self.outside.rest_shortcuts)(true);
    }

    /// What was waiting, if anything.
    pub fn stop_waiting(&mut self, tx: &mut Tx) -> Option<Field> {
        let field = self.waiting.take()?.field;
        tx.set_inhibit_shortcuts(false);
        (self.outside.rest_shortcuts)(false);
        Some(field)
    }

    /// Whether `event` was for `field`. While it waits, all of them are.
    pub fn take_keys(&mut self, field: Field, event: &KeyEvent, tx: &mut Tx) -> bool {
        let waiting = self
            .waiting
            .as_mut()
            .filter(|waiting| waiting.field == field);
        let Some(waiting) = waiting else {
            // Those that were taken are still held down.
            return tx.key_repeat();
        };
        if tx.key_repeat() {
            return true;
        }
        match pressed(event, tx.key_base(), tx.physical_key()) {
            None => waiting.refused = Some("Veil has no name for that key".into()),
            Some((modifiers, Key::Escape)) if modifiers == Modifiers::default() => {
                self.stop_waiting(tx);
            }
            Some((modifiers, key)) => match Shortcut::new(modifiers, key) {
                Err(problem) => waiting.refused = Some(sentence(&problem.to_string())),
                Ok(shortcut) => {
                    self.stop_waiting(tx);
                    self.write(field, &shortcut.to_string());
                }
            },
        }
        true
    }
}

/// The keys of `event`, one of which types `base` when it is pressed by itself, and is `code` on
/// the keyboard.
fn pressed(
    event: &KeyEvent,
    base: Option<char>,
    code: Option<PhysicalKeyCode>,
) -> Option<(Modifiers, Key)> {
    use rune::Key as Pressed;

    let modifiers = Modifiers {
        ctrl: event.mods.ctrl || event.mods.cmd,
        alt: event.mods.alt,
        shift: event.mods.shift,
        logo: event.mods.logo,
    };
    let key = match &event.key {
        _ if code.is_some_and(is_of_the_keypad) => Key::Numpad(digit(code?)?),
        Pressed::Function(number) if (1..=24).contains(number) => Key::Function(*number),
        Pressed::PrintScreen => Key::Print,
        Pressed::Pause => Key::Pause,
        Pressed::ScrollLock => Key::ScrollLock,
        Pressed::Insert => Key::Insert,
        Pressed::Delete => Key::Delete,
        Pressed::Home => Key::Home,
        Pressed::End => Key::End,
        Pressed::PageUp => Key::PageUp,
        Pressed::PageDown => Key::PageDown,
        Pressed::Left => Key::Left,
        Pressed::Right => Key::Right,
        Pressed::Up => Key::Up,
        Pressed::Down => Key::Down,
        Pressed::Enter => Key::Enter,
        Pressed::Tab => Key::Tab,
        Pressed::Backspace => Key::Backspace,
        Pressed::Escape => Key::Escape,
        Pressed::ContextMenu => Key::Menu,
        Pressed::Command(typed) => called(base.unwrap_or(*typed), code)?,
        Pressed::Text(typed) => called(base.or_else(|| typed.parse().ok())?, code)?,
        _ => return None,
    };
    Some((modifiers, key))
}

/// The key that types `c` and is `code` on the keyboard. One with a letter of another alphabet goes
/// by what a US keyboard has there: so do the shortcuts of every program, and the compositors when
/// people change between two alphabets.
fn called(c: char, code: Option<PhysicalKeyCode>) -> Option<Key> {
    let is_latin = c < '\u{250}' || ('\u{1e00}'..'\u{1f00}').contains(&c);
    let there = || code.and_then(us_character);
    Key::typing(if is_latin { c } else { there().unwrap_or(c) })
}

/// The digit of a key of the numeric keypad, which has it with and without Num Lock.
fn digit(code: PhysicalKeyCode) -> Option<u8> {
    use PhysicalKeyCode::{
        Numpad0, Numpad1, Numpad2, Numpad3, Numpad4, Numpad5, Numpad6, Numpad7, Numpad8, Numpad9,
    };
    let digits = [
        Numpad0, Numpad1, Numpad2, Numpad3, Numpad4, Numpad5, Numpad6, Numpad7, Numpad8, Numpad9,
    ];
    (0..)
        .zip(digits)
        .find(|(_, key)| *key == code)
        .map(|(digit, _)| digit)
}

/// The desktop has names of their own for these keys.
fn is_of_the_keypad(code: PhysicalKeyCode) -> bool {
    use PhysicalKeyCode::{
        NumpadAdd, NumpadComma, NumpadDecimal, NumpadDivide, NumpadEnter, NumpadEqual,
        NumpadMultiply, NumpadSubtract,
    };
    let others = [
        NumpadAdd,
        NumpadComma,
        NumpadDecimal,
        NumpadDivide,
        NumpadEnter,
        NumpadEqual,
        NumpadMultiply,
        NumpadSubtract,
    ];
    digit(code).is_some() || others.contains(&code)
}

#[cfg(test)]
mod tests {
    use rune::Key as Pressed;
    use rune::{Mods, PhysicalKeyCode as Code};

    use super::*;

    const CTRL: Mods = Mods {
        shift: false,
        cmd: true,
        alt: false,
        ctrl: true,
        logo: false,
    };
    const SHIFT: Mods = Mods {
        shift: true,
        ..PLAIN
    };
    const PLAIN: Mods = Mods {
        shift: false,
        cmd: false,
        alt: false,
        ctrl: false,
        logo: false,
    };

    #[test]
    fn keys_are_named_by_what_they_are_and_not_by_what_they_type() {
        let logo_alt = Mods {
            alt: true,
            logo: true,
            ..PLAIN
        };
        let text = |typed: &str| Pressed::Text(typed.into());
        let ctrl_shift = Mods {
            shift: true,
            ..CTRL
        };
        for (key, mods, base, code, expected) in [
            (Pressed::Command('s'), CTRL, Some('s'), Code::KeyS, "Ctrl+S"),
            // On this keyboard the key left of Enter types it.
            (
                Pressed::Command('\''),
                CTRL,
                Some('ñ'),
                Code::Semicolon,
                "Ctrl+Ñ",
            ),
            (
                Pressed::Command('%'),
                ctrl_shift,
                Some('5'),
                Code::Digit5,
                "Ctrl+Shift+5",
            ),
            // A Czech one types letters where others have digits.
            (
                Pressed::Command('ě'),
                CTRL,
                Some('ě'),
                Code::Digit2,
                "Ctrl+Ě",
            ),
            // One can also type two alphabets.
            (Pressed::Command('s'), CTRL, Some('ы'), Code::KeyS, "Ctrl+S"),
            (text("ы"), logo_alt, Some('ы'), Code::KeyS, "Alt+Super+S"),
            (
                text("ж"),
                logo_alt,
                Some('ж'),
                Code::Semicolon,
                "Alt+Super+;",
            ),
            (text("s"), logo_alt, Some('s'), Code::KeyS, "Alt+Super+S"),
            (text(" "), CTRL, Some(' '), Code::Space, "Ctrl+Space"),
            (
                Pressed::PrintScreen,
                PLAIN,
                None,
                Code::PrintScreen,
                "Print",
            ),
            (
                Pressed::PrintScreen,
                SHIFT,
                None,
                Code::PrintScreen,
                "Shift+Print",
            ),
            (Pressed::Function(9), PLAIN, None, Code::F9, "F9"),
            (Pressed::End, CTRL, None, Code::Numpad1, "Ctrl+Numpad1"),
            (
                Pressed::Command('1'),
                CTRL,
                Some('1'),
                Code::Numpad1,
                "Ctrl+Numpad1",
            ),
            (Pressed::End, CTRL, None, Code::End, "Ctrl+End"),
            (
                Pressed::ContextMenu,
                CTRL,
                None,
                Code::ContextMenu,
                "Ctrl+Menu",
            ),
        ] {
            let event = KeyEvent { key, mods };
            let (modifiers, key) = pressed(&event, base, Some(code)).expect(expected);
            let shortcut = Shortcut::new(modifiers, key).unwrap();
            let written = shortcut.to_string().replace("Win+", "Super+");
            assert_eq!(written, expected);
            assert_eq!(Shortcut::parse(&written), Ok(Some(shortcut)));
        }
    }

    #[test]
    fn keys_without_a_name_are_not_taken_for_others() {
        for (key, base, code) in [
            (Pressed::CapsLock, None, Code::CapsLock),
            (Pressed::Command('+'), Some('+'), Code::NumpadAdd),
            (Pressed::Enter, None, Code::NumpadEnter),
            (Pressed::Function(25), None, Code::F25),
            (Pressed::Text("ff".into()), None, Code::KeyF),
        ] {
            let event = KeyEvent { key, mods: CTRL };
            assert_eq!(pressed(&event, base, Some(code)), None, "{code:?}");
        }
    }
}
