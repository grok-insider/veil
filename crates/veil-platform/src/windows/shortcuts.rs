//! Shortcuts that work in every program, which Windows hands out one program at a time.

use std::io;
use std::ptr::null_mut;
use std::sync::mpsc;
use std::thread::{self, JoinHandle};

use thiserror::Error;
use veil_core::shortcut::{Key, Modifiers, Shortcut};
use windows_sys::Win32::Foundation::ERROR_HOTKEY_ALREADY_REGISTERED;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse as keys;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, WM_HOTKEY, WM_QUIT,
};

/// Why a shortcut does not work.
#[derive(Debug, Error)]
pub enum Refused {
    #[error("another program has it")]
    Taken,
    #[error(
        "another program has it, most likely the Snipping Tool: see Accessibility, Keyboard in the settings of Windows"
    )]
    TakenByWindows,
    #[error("this keyboard has no key for “{0}”")]
    NoSuchKey(char),
    #[error(transparent)]
    Other(#[from] io::Error),
}

/// Shortcuts taken for this program, and the thread that waits for them. They are free for others
/// once this is dropped.
pub struct GlobalShortcuts {
    thread: u32,
    waiting: Option<JoinHandle<()>>,
}

impl GlobalShortcuts {
    /// Take each of `wanted`, and call `pressed` with its place among them whenever somebody
    /// presses it. What came of each is told in the same order.
    pub fn take(
        wanted: Vec<Shortcut>,
        pressed: impl Fn(usize) + Send + 'static,
    ) -> io::Result<(Self, Vec<Result<(), Refused>>)> {
        let (tell, told) = mpsc::channel();
        // Windows tells the thread that took them.
        let waiting = thread::Builder::new().spawn(move || {
            let mut message = MSG::default();
            // SAFETY: the message is there to be filled in. The first call gives the thread a queue
            // before anybody can post to it.
            unsafe {
                PeekMessageW(&mut message, null_mut(), 0, 0, PM_NOREMOVE);
                let taken: Vec<_> = (0..)
                    .zip(wanted)
                    .map(|(id, wanted)| take(id, wanted))
                    .collect();
                if tell.send((GetCurrentThreadId(), taken)).is_err() {
                    return;
                }
                while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
                    if message.message == WM_HOTKEY {
                        pressed(message.wParam);
                    }
                }
            }
            // They go with the thread.
        })?;
        let (thread, taken) = told.recv().map_err(io::Error::other)?;
        let taken_ones = Self {
            thread,
            waiting: Some(waiting),
        };
        Ok((taken_ones, taken))
    }
}

impl Drop for GlobalShortcuts {
    fn drop(&mut self) {
        // SAFETY: a thread that is gone gets nothing.
        unsafe { PostThreadMessageW(self.thread, WM_QUIT, 0, 0) };
        if let Some(waiting) = self.waiting.take() {
            let _ = waiting.join();
        }
    }
}

fn take(id: i32, wanted: Shortcut) -> Result<(), Refused> {
    let Shortcut { modifiers, key } = wanted;
    let (key_code, needed) = match key.typed() {
        Some(typed) if !typed.is_ascii_digit() => typing(typed)?,
        _ => (code_of(key), 0),
    };
    let Modifiers {
        ctrl,
        alt,
        shift,
        logo,
    } = modifiers;
    let pressed = [
        (ctrl, keys::MOD_CONTROL),
        (alt, keys::MOD_ALT),
        (shift, keys::MOD_SHIFT),
        (logo, keys::MOD_WIN),
    ];
    let pressed = pressed.into_iter().filter(|(pressed, _)| *pressed);
    let modifiers = pressed.fold(needed | keys::MOD_NOREPEAT, |all, (_, one)| all | one);
    // SAFETY: a null window stands for this thread.
    if unsafe { keys::RegisterHotKey(null_mut(), id, modifiers, key_code.into()) } != 0 {
        return Ok(());
    }
    let err = io::Error::last_os_error();
    Err(match err.raw_os_error() {
        Some(code) if code as u32 != ERROR_HOTKEY_ALREADY_REGISTERED => Refused::Other(err),
        _ if key == Key::Print => Refused::TakenByWindows,
        _ => Refused::Taken,
    })
}

/// The key that types `c` on the keyboard in use, and what has to be held for it.
fn typing(c: char) -> Result<(u16, u32), Refused> {
    let found = looked_up(c);
    // Turkish ones have an `i` beside the letter that has its code, and those of other alphabets
    // have no Latin letters.
    if c.is_ascii_alphabetic() && !matches!(found, Ok((_, 0))) {
        return Ok((code_of(Key::Char(c.to_ascii_uppercase())), 0));
    }
    found
}

fn looked_up(c: char) -> Result<(u16, u32), Refused> {
    let mut units = [0; 2];
    let [unit] = c.encode_utf16(&mut units) else {
        return Err(Refused::NoSuchKey(c));
    };
    // SAFETY: takes any character. Both halves are all ones when no key types it.
    let found = unsafe { keys::VkKeyScanW(*unit) };
    let [key, held] = found.to_le_bytes();
    if found == -1 {
        return Err(Refused::NoSuchKey(c));
    }
    let held = [keys::MOD_SHIFT, keys::MOD_CONTROL, keys::MOD_ALT]
        .into_iter()
        .enumerate()
        .filter(|(bit, _)| held >> bit & 1 == 1)
        .fold(0, |all, (_, one)| all | one);
    Ok((key.into(), held))
}

fn code_of(key: Key) -> u16 {
    match key {
        // Letters and digits stand for themselves.
        Key::Char(c) => c as u16,
        Key::Function(number) => keys::VK_F1 + u16::from(number) - 1,
        Key::Numpad(digit) => keys::VK_NUMPAD0 + u16::from(digit),
        Key::Print => keys::VK_SNAPSHOT,
        Key::Pause => keys::VK_PAUSE,
        Key::ScrollLock => keys::VK_SCROLL,
        Key::Insert => keys::VK_INSERT,
        Key::Delete => keys::VK_DELETE,
        Key::Home => keys::VK_HOME,
        Key::End => keys::VK_END,
        Key::PageUp => keys::VK_PRIOR,
        Key::PageDown => keys::VK_NEXT,
        Key::Left => keys::VK_LEFT,
        Key::Right => keys::VK_RIGHT,
        Key::Up => keys::VK_UP,
        Key::Down => keys::VK_DOWN,
        Key::Enter => keys::VK_RETURN,
        Key::Tab => keys::VK_TAB,
        Key::Space => keys::VK_SPACE,
        Key::Backspace => keys::VK_BACK,
        Key::Escape => keys::VK_ESCAPE,
        Key::Menu => keys::VK_APPS,
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn shortcuts(texts: &[&str]) -> Vec<Shortcut> {
        let read = |text: &&str| Shortcut::parse(text).unwrap().unwrap();
        texts.iter().map(read).collect()
    }

    #[test]
    fn what_came_of_each_shortcut_is_told() {
        let (first, taken) = GlobalShortcuts::take(shortcuts(&["Ctrl+Alt+F9"]), |_| {}).unwrap();
        assert!(taken[0].is_ok());

        let wanted = shortcuts(&["Ctrl+Alt+F9", "Ctrl+Alt+Shift+F9"]);
        let (second, taken) = GlobalShortcuts::take(wanted.clone(), |_| {}).unwrap();
        assert!(
            matches!(taken[..], [Err(Refused::Taken), Ok(())]),
            "{taken:?}"
        );

        // They can be had again once the ones who had them are gone.
        drop((first, second));
        let (_, taken) = GlobalShortcuts::take(wanted, |_| {}).unwrap();
        assert!(taken.iter().all(Result::is_ok), "{taken:?}");
    }

    #[test]
    fn a_press_tells_which_one_it_was() {
        let (tell, told) = mpsc::channel();
        let wanted = shortcuts(&["Ctrl+Alt+Shift+F7", "Ctrl+Alt+Shift+F8"]);
        let (taken, _) = GlobalShortcuts::take(wanted, move |which| {
            let _ = tell.send(which);
        })
        .unwrap();
        // SAFETY: the thread waits for messages, and this is what Windows would send it.
        unsafe { PostThreadMessageW(taken.thread, WM_HOTKEY, 1, 0) };
        assert_eq!(told.recv_timeout(Duration::from_secs(5)), Ok(1));
    }

    #[test]
    fn every_key_has_a_code() {
        assert_eq!(code_of(Key::Char('S')), 0x53);
        assert_eq!(code_of(Key::Char('7')), 0x37);
        assert_eq!(code_of(Key::Function(1)), 0x70);
        assert_eq!(code_of(Key::Function(24)), 0x87);
        assert_eq!(code_of(Key::Numpad(9)), 0x69);
        assert_eq!(code_of(Key::Print), 0x2C);
        assert_eq!(typing(',').unwrap(), (keys::VK_OEM_COMMA, 0));
        assert_eq!(typing('s').unwrap(), (0x53, 0));
        assert!(typing('😀').is_err());
        assert!(typing('語').is_err());
    }
}
