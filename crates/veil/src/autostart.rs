//! Starting the daemon when the person signs in to Windows. On Linux that is up to systemd.

/// The switch for it in the settings.
pub struct Switch {
    pub on: bool,
    was: bool,
    turn: fn(bool) -> Result<(), String>,
}

impl Switch {
    #[cfg(any(target_os = "windows", test))]
    pub fn new(on: bool, turn: fn(bool) -> Result<(), String>) -> Self {
        Self { on, was: on, turn }
    }

    /// The switch as it is now. `None` where Veil has no say in it.
    pub fn now() -> Option<Self> {
        #[cfg(target_os = "windows")]
        return windows::switch();
        #[cfg(not(target_os = "windows"))]
        None
    }

    pub const fn is_changed(&self) -> bool {
        self.on != self.was
    }

    /// Make it so, unless it is already.
    pub fn apply(&mut self) -> Result<(), String> {
        if self.is_changed() {
            (self.turn)(self.on)?;
            self.was = self.on;
        }
        Ok(())
    }
}

#[cfg(target_os = "windows")]
pub use windows::{set_up, stay_found};

#[cfg(target_os = "windows")]
mod windows {
    use std::process::Command;

    use rune::login_item::{self, LoginItemOptions, LoginItemStatus};
    use veil_platform::windows::{is_packaged, open_startup_settings};

    use super::Switch;
    use crate::{APP_ID, startup};

    fn entry(name: &str) -> LoginItemOptions {
        LoginItemOptions::new().app_id(name).arg("daemon")
    }

    fn is_on() -> bool {
        login_item::status_with(&entry(APP_ID)).is_enabled()
    }

    fn turn(on: bool) -> Result<(), String> {
        match login_item::set_enabled_with(on, &entry(APP_ID)) {
            Ok(LoginItemStatus::RequiresApproval) => {
                let _ = open_startup_settings();
                Err("Veil is turned off in Settings > Apps > Startup: turn it on there".into())
            }
            Ok(_) => Ok(()),
            Err(err) => Err(err.to_string()),
        }
    }

    pub fn switch() -> Option<Switch> {
        // Nobody else sees what a program in a package writes in the registry.
        (!is_packaged()).then(|| Switch::new(is_on(), turn))
    }

    /// Have Windows start this very program, wherever the one it started until now was.
    pub fn stay_found() {
        if !is_packaged() && is_on() {
            let _ = turn(true);
        }
    }

    /// `veil setup`. The daemon takes the shortcuts itself, and only has to be running.
    pub fn set_up(dry_run: bool, uninstall: bool) -> Result<(), String> {
        let program = startup::own_program();
        let command = format!("\"{}\" daemon", program.display());
        if is_packaged() {
            veil_platform::say!("Turn Veil on or off in Settings > Apps > Startup.");
            if !dry_run {
                open_startup_settings().map_err(|err| err.to_string())?;
            }
        } else if dry_run {
            let what = if uninstall {
                "no longer start"
            } else {
                "start"
            };
            veil_platform::say!("Windows would {what} this when you sign in: {command}");
        } else if uninstall {
            turn(false)?;
            let _ = crate::stop();
            veil_platform::say!("Veil does not start with Windows any more.");
        } else {
            turn(true)?;
            if veil_ipc::is_held(&veil_ipc::socket_path()) {
                veil_platform::say!("Veil starts with Windows from now on. It is running already.");
                return Ok(());
            }
            veil_platform::start_detached(Command::new(program).arg("daemon"))
                .map_err(|err| format!("Veil could not be started: {err}"))?;
            veil_platform::say!("Veil starts with Windows from now on, and is starting now.");
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        const NAME: &str = "dev.fabrials.veil.test";

        /// The line Windows would run, if there is one.
        fn written() -> Option<String> {
            let query = Command::new("reg")
                .args([
                    "query",
                    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
                ])
                .args(["/v", NAME])
                .output()
                .unwrap();
            let answer = String::from_utf8_lossy(&query.stdout).into_owned();
            let (_, line) = answer.split_once("REG_SZ")?;
            Some(line.trim().to_owned())
        }

        #[test]
        fn windows_is_told_what_to_start_and_forgets_it() {
            let program = std::env::current_exe().unwrap();
            let expected = format!("\"{}\" daemon", program.display());
            for _ in 0..2 {
                let status = login_item::enable_with(&entry(NAME)).unwrap();
                assert_eq!(status, LoginItemStatus::Enabled);
                assert_eq!(written().as_deref(), Some(expected.as_str()));
            }
            for _ in 0..2 {
                login_item::disable_with(&entry(NAME)).unwrap();
                assert_eq!(written(), None);
            }
        }
    }
}
