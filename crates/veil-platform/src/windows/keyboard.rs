//! Handing the keyboard on. A program may take it only while it is the one that was last typed into
//! or clicked on, or when that one lets it. And when a window that had it goes, Windows gives it to
//! the next one from the front, which is a pinned picture before it is the program somebody was
//! typing into.

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, GetForegroundWindow, SetForegroundWindow,
};

use super::open_windows::{is_shown, process_of, window_in_use};

/// Let the program `process` have its window in front and take the keyboard.
pub(crate) fn hand_on_to(process: u32) {
    // SAFETY: it takes a number, and does nothing while Veil may not have the keyboard itself.
    unsafe { AllowSetForegroundWindow(process) };
}

/// The window that had the keyboard before Veil or the tray took it.
#[derive(Debug)]
pub struct KeyboardOwner(isize);

impl KeyboardOwner {
    pub fn now() -> Self {
        Self(window_in_use().map_or(0, |window| window as isize))
    }

    /// Let it have the keyboard again, unless another program has that by now. Windows allows this
    /// only as long as the window of Veil that has the keyboard is still there.
    pub fn give_it_back(&self) {
        let window = self.0 as HWND;
        // SAFETY: they take any handle, also one of a window that is gone.
        unsafe {
            let typed_into = GetForegroundWindow();
            let is_veil = typed_into.is_null() || process_of(typed_into) == GetCurrentProcessId();
            if is_veil && is_shown(window) {
                SetForegroundWindow(window);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::env;
    use std::mem::zeroed;
    use std::process::{Child, Command, Stdio};
    use std::ptr::{null, null_mut};
    use std::thread;
    use std::time::{Duration, Instant};

    use veil_core::PhysicalRect;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
        RegisterClassW, WINDOW_EX_STYLE, WINDOW_STYLE, WNDCLASSW, WS_EX_TOOLWINDOW,
        WS_OVERLAPPEDWINDOW, WS_POPUP, WS_VISIBLE,
    };
    use windows_sys::core::w;

    use super::*;
    use crate::windows::open_windows::active_window_physical;

    /// A window that has the keyboard, and goes at the end of the test.
    struct Window(HWND);

    impl Window {
        fn open() -> Self {
            Self::with(0, WS_OVERLAPPEDWINDOW | WS_VISIBLE)
        }

        fn with(kind: WINDOW_EX_STYLE, style: WINDOW_STYLE) -> Self {
            // SAFETY: the class is one that Windows brings along. Nothing else is passed.
            let window = unsafe {
                CreateWindowExW(
                    kind,
                    w!("STATIC"),
                    w!("Veil's test"),
                    style,
                    0,
                    0,
                    300,
                    200,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    null(),
                )
            };
            assert!(!window.is_null());
            // SAFETY: it was made just now.
            unsafe { SetForegroundWindow(window) };
            // SAFETY: no arguments.
            assert_eq!(unsafe { GetForegroundWindow() }, window);
            Self(window)
        }
    }

    impl Drop for Window {
        fn drop(&mut self) {
            // SAFETY: it was made by this thread. Once it is gone, nothing happens.
            unsafe { DestroyWindow(self.0) };
        }
    }

    /// Has this test program be one with a window: of what kind, how far from the left side of the
    /// screen, and of which class.
    const WINDOW: &str = "VEIL_TEST_WINDOW";

    /// Another program, whose window is in front when it is started.
    struct Program(Child);

    impl Program {
        fn with_a_window(kind: WINDOW_EX_STYLE, left: i32, class: &str) -> Self {
            let itself = "windows::keyboard::tests::a_program_with_a_window";
            let child = Command::new(env::current_exe().unwrap())
                .args(["--ignored", "--exact", itself])
                .env(WINDOW, format!("{kind} {left} {class}"))
                .stdout(Stdio::null())
                .spawn()
                .unwrap();
            let program = Self(child);
            let began = Instant::now();
            // SAFETY: no arguments.
            while process_of(unsafe { GetForegroundWindow() }) != program.0.id() {
                assert!(began.elapsed() < Duration::from_secs(20), "no window came");
                thread::sleep(Duration::from_millis(20));
            }
            program
        }
    }

    impl Drop for Program {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    #[ignore = "takes the keyboard for a moment"]
    fn the_keyboard_goes_back_to_who_had_it() {
        let typed_into = Window::open();
        let owner = KeyboardOwner::now();
        let pinned = Window::open();
        let frozen = Window::open();

        owner.give_it_back();
        drop(frozen);
        assert_eq!(KeyboardOwner::now().0, typed_into.0 as isize);

        // Nobody can type into a window that is gone.
        drop(typed_into);
        let frozen = Window::open();
        owner.give_it_back();
        assert_eq!(KeyboardOwner::now().0, frozen.0 as isize);
        drop(pinned);
    }

    #[test]
    #[ignore = "takes the keyboard for a moment"]
    fn nobody_types_into_what_is_behind_the_menu_of_the_tray() {
        let behind = Window::with(0, WS_POPUP);
        assert_ne!(KeyboardOwner::now().0, behind.0 as isize);
    }

    #[test]
    #[ignore = "a part of the next one"]
    fn a_program_with_a_window() {
        let Ok(window) = env::var(WINDOW) else {
            return;
        };
        let [kind, left, class] = window.split(' ').collect::<Vec<_>>()[..] else {
            panic!("{window}");
        };
        let class: Vec<u16> = class.encode_utf16().chain([0]).collect();
        // SAFETY: the name ends with a zero and outlives the window, whose procedure is the one of
        // Windows. A message is only read once there is one.
        unsafe {
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(DefWindowProcW),
                lpszClassName: class.as_ptr(),
                ..zeroed()
            });
            let window = CreateWindowExW(
                kind.parse().unwrap(),
                class.as_ptr(),
                null(),
                WS_POPUP | WS_VISIBLE,
                left.parse().unwrap(),
                30,
                400,
                250,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            );
            SetForegroundWindow(window);
            let mut message = zeroed();
            while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
                DispatchMessageW(&message);
            }
        }
    }

    #[test]
    #[ignore = "takes the keyboard for a moment"]
    fn a_picture_of_the_window_in_use_is_not_of_a_pin_nor_of_the_desktop() {
        let in_use = || active_window_physical().map(|(_, area)| area);
        let program = Program::with_a_window(0, 40, "SomeProgram");
        let its_area = Some(PhysicalRect::new(40, 30, 400, 250));
        assert_eq!(in_use(), its_area);
        let pin = Window::with(WS_EX_TOOLWINDOW, WS_POPUP | WS_VISIBLE);
        assert_eq!(in_use(), its_area);
        drop(pin);
        let pin_of_another_veil = Program::with_a_window(WS_EX_TOOLWINDOW, 90, "Pin");
        assert_eq!(in_use(), its_area);
        drop(pin_of_another_veil);
        // It is in front once the menu of the tray was open.
        let menus_owner = Window::with(0, WS_POPUP);
        assert_eq!(in_use(), its_area);
        drop(menus_owner);

        // Those of the settings are windows like any other.
        let settings = Window::with(0, WS_POPUP | WS_VISIBLE);
        let their_area = Some(PhysicalRect::new(0, 0, 300, 200));
        assert_eq!(in_use(), their_area);
        let menus_owner = Window::with(0, WS_POPUP);
        assert_eq!(in_use(), their_area);
        drop((menus_owner, settings, program));

        let _desktop = Program::with_a_window(0, 40, "WorkerW");
        assert_eq!(in_use(), None);
    }
}
