//! Veil as a service of the user's systemd, which starts it with the session.

use std::collections::HashMap;
use std::env;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use veil_ipc::Request;
use veil_platform::programs::{Run, RunError};

use super::compositor::{Compositor, Places};
use super::files::{self, Edit};
use crate::startup;

const NAME: &str = "veil.service";
/// The one that packages bring, where Veil is in `/usr/bin`.
const PACKAGED: &str = include_str!("../../../../packaging/linux/veil.service");
/// What tells the one written here from one that somebody else has written.
const MARK: &str = "# Written by `veil setup`, and taken away by `veil setup --uninstall`.\n";
/// What the first version of Veil wrote before and after the path of the program, without a mark.
const UNMARKED: [&[u8]; 2] = [
    b"[Unit]\nDescription=Veil resident screenshot and annotation daemon\n\
      PartOf=graphical-session.target\nAfter=graphical-session.target\n\n\
      [Service]\nType=simple\nExecStart=",
    b" daemon\nRestart=on-failure\nRestartSec=2\n\n[Install]\nWantedBy=graphical-session.target\n",
];

pub struct Systemd {
    /// Its `systemctl`.
    program: PathBuf,
    places: Places,
    /// `$PATH`.
    path: OsString,
    /// Whether there is a Veil that answers.
    answers: fn() -> bool,
    /// How long one that was just started may take to do so.
    patience: Duration,
}

/// What systemd knows about something it takes care of.
#[derive(Debug, Default)]
struct Unit {
    file: Option<PathBuf>,
    is_active: bool,
}

impl Systemd {
    pub fn of_the_user() -> Result<Self, String> {
        Ok(Self {
            program: "systemctl".into(),
            places: Places::of(Compositor::Other)?,
            path: env::var_os("PATH").unwrap_or_default(),
            answers,
            patience: Duration::from_secs(10),
        })
    }

    fn ask(&self, args: &[&str]) -> Result<String, RunError> {
        Run::new(&self.program)
            .arg("--user")
            .args(args)
            .limit(Duration::from_secs(60))
            .text()
    }

    /// Veil's service, and the session it would start with.
    fn units(&self) -> Result<[Unit; 2], RunError> {
        let told = self.ask(&[
            "show",
            NAME,
            "graphical-session.target",
            "--property=FragmentPath,ActiveState",
        ])?;
        let mut units = told.split("\n\n").map(|unit| {
            let told: HashMap<_, _> = unit
                .lines()
                .filter_map(|line| line.split_once('='))
                .collect();
            let file = told.get("FragmentPath").filter(|path| !path.is_empty());
            Unit {
                file: file.map(PathBuf::from),
                is_active: told.get("ActiveState") == Some(&"active"),
            }
        });
        Ok([
            units.next().unwrap_or_default(),
            units.next().unwrap_or_default(),
        ])
    }

    /// Where the service is written.
    fn own_file(&self) -> PathBuf {
        self.places.config.join("systemd/user").join(NAME)
    }

    fn is_own(&self, file: &Path) -> Result<bool, String> {
        let text = files::read(file)?.unwrap_or_default();
        let [before, after] = UNMARKED;
        let rest = text.strip_prefix(before);
        let is_unmarked = rest
            .and_then(|rest| rest.strip_suffix(after))
            .is_some_and(|program| !program.contains(&b'\n'));
        Ok(file == self.own_file() && (text.starts_with(MARK.as_bytes()) || is_unmarked))
    }

    /// Have Veil start with the session, and now.
    pub fn add(&self, dry_run: bool) -> Result<String, String> {
        let [veil, session] = match self.units() {
            Err(RunError::Missing(_)) => return Ok(by_hand("there is no systemd here")),
            units => units.map_err(not_done)?,
        };
        if !session.is_active {
            return Ok(by_hand("systemd was not told that it began"));
        }
        let mut edits = Vec::new();
        let file = self.own_file();
        if veil
            .file
            .as_deref()
            .map_or(Ok(true), |file| self.is_own(file))?
        {
            let text = unit(&self.lasting_program()?)?;
            if files::read(&file)?.as_deref() != Some(text.as_bytes()) {
                edits.push(Edit::write(&file, text.into_bytes())?);
            }
        }
        if dry_run {
            let changes: String = edits.iter().map(Edit::told).collect();
            return Ok(format!("{changes}systemctl --user enable --now {NAME}"));
        }
        files::make(&edits)?;
        let enabled = self
            .ask(&["daemon-reload"])
            .and_then(|_| self.ask(&["enable", "--now", NAME]));
        if let Err(err) = enabled {
            if !edits.is_empty() {
                let _ = self.ask(&["disable", NAME]);
                files::undo(&edits);
                let _ = self.ask(&["daemon-reload"]);
            }
            return Err(not_done(err));
        }
        self.wait_for_veil()
    }

    /// The Veil that will still be there tomorrow: the one that a terminal finds, or else this one.
    fn lasting_program(&self) -> Result<PathBuf, String> {
        let mut on_path = env::split_paths(&self.path)
            .map(|folder| folder.join("veil"))
            .filter(|program| program.is_absolute() && program.is_file());
        let program = on_path.next().unwrap_or_else(startup::own_program);
        if program.starts_with(&self.places.store) {
            return Err(
                "this Veil runs from the Nix store, where the next clean-up removes it. Install it, \
                 or set `programs.veil.enable = true;` in Home Manager"
                    .into(),
            );
        }
        Ok(program)
    }

    /// Whether the Veil that was just started is there.
    fn wait_for_veil(&self) -> Result<String, String> {
        let until = Instant::now() + self.patience;
        while !(self.answers)() {
            if Instant::now() > until {
                return Err(format!(
                    "{NAME} was started, but does not answer. `journalctl --user -u {NAME}` says why"
                ));
            }
            thread::sleep(Duration::from_millis(100));
        }
        let [veil, _] = self.units().map_err(|err| err.to_string())?;
        Ok(if veil.is_active {
            format!("Veil is running, and starts with the session ({NAME}).")
        } else {
            format!(
                "Veil starts with the session from the next one on ({NAME}). The one running now was \
                 started in another way."
            )
        })
    }

    /// Have Veil no longer start with the session.
    pub fn remove(&self, dry_run: bool) -> Result<String, String> {
        let none = Ok("Veil does not start with the session.".into());
        let [veil, _] = match self.units() {
            Err(RunError::Missing(_)) => return none,
            units => units.map_err(|err| err.to_string())?,
        };
        let Some(file) = veil.file else {
            return none;
        };
        if self.places.in_store(&file) {
            return Err(format!(
                "{NAME} is managed by Nix, so it was left alone. Take it out there"
            ));
        }
        let mut edits = Vec::new();
        if self.is_own(&file)? {
            edits.push(Edit::remove(&file)?);
        }
        if dry_run {
            let changes: String = edits.iter().map(Edit::told).collect();
            return Ok(format!("systemctl --user disable --now {NAME}\n{changes}"));
        }
        self.ask(&["disable", "--now", NAME])
            .map_err(|err| err.to_string())?;
        files::make(&edits)?;
        self.ask(&["daemon-reload"])
            .map_err(|err| err.to_string())?;
        Ok("Veil does not start with the session any more.".into())
    }
}

fn answers() -> bool {
    veil_ipc::send(
        &veil_ipc::socket_path(),
        &Request::Status,
        Duration::from_millis(500),
    )
    .is_ok()
}

fn not_done(err: RunError) -> String {
    format!("Veil could not be made to start with the session: {err}")
}

fn by_hand(why: &str) -> String {
    format!(
        "Veil does not start with the session: {why}. Have your compositor run `veil daemon` when it \
         starts, for captures to begin at once."
    )
}

/// The service that runs `program`.
fn unit(program: &Path) -> Result<String, String> {
    // Systemd refuses these in the path of a program, however they are written.
    let is_refused = |c: char| c.is_control() || "\"'\\".contains(c);
    let path = program.to_str().filter(|path| !path.contains(is_refused));
    let path = path.ok_or_else(|| {
        format!(
            "systemd starts nothing from {}, which has quotes, a backslash or other odd letters in \
             its name. Move Veil to another folder",
            program.parent().unwrap_or(program).display()
        )
    })?;
    let is_plain = |c: char| c.is_alphanumeric() || "/._-+@:=,~".contains(c);
    let word = if path.chars().all(is_plain) {
        path.into()
    } else {
        format!("\"{}\"", path.replace('%', "%%"))
    };
    Ok(format!(
        "{MARK}{}",
        PACKAGED.replace("/usr/bin/veil", &word)
    ))
}

#[cfg(test)]
mod tests {
    use super::super::compositor::tests::Home;
    use super::*;

    const UNIT: &str = "home/.config/systemd/user/veil.service";

    /// A systemd that knows about `units`, notes what it is asked for and does `more`.
    fn systemd(home: &Home, units: [(&str, &str); 2], more: &str) -> Systemd {
        let told = units.map(|(file, state)| format!("FragmentPath={file}\nActiveState={state}\n"));
        home.write("bin/units", told.join("\n"));
        let program = home.program(
            "bin/systemctl",
            &format!(
                "here=$(dirname \"$0\")\necho \"$*\" >> \"$here/asked\"\n\
                 case \"$2\" in show) cat \"$here/units\" ;; esac\n{more}"
            ),
        );
        home.write("usr/bin/veil", "");
        Systemd {
            program,
            places: (**home).clone(),
            path: home.join("usr/bin").into(),
            answers: || true,
            patience: Duration::ZERO,
        }
    }

    const SESSION: (&str, &str) = ("/usr/lib/systemd/user/graphical-session.target", "active");

    /// What it was asked for, but for how things are.
    fn asked(home: &Home) -> Vec<String> {
        let asked = home.read("bin/asked");
        let asked = asked.lines().filter(|line| !line.contains("show"));
        asked
            .map(|line| line.trim_start_matches("--user ").into())
            .collect()
    }

    #[test]
    fn veil_starts_with_the_session_and_stops_doing_so() {
        let home = Home::new();
        let systemd = systemd(&home, [("", "active"), SESSION], "");
        let dry = systemd.add(true).unwrap();
        assert!(
            dry.contains("+ ExecStart=") && dry.contains("enable --now"),
            "{dry}"
        );
        assert!(!home.join(UNIT).exists());

        let told = systemd.add(false).unwrap();
        assert!(
            told.starts_with("Veil is running, and starts with the session"),
            "{told}"
        );
        assert_eq!(asked(&home), ["daemon-reload", "enable --now veil.service"]);
        let program = home.join("usr/bin/veil");
        assert_eq!(
            home.read(UNIT),
            format!(
                "{MARK}{}",
                PACKAGED.replace("/usr/bin/veil", program.to_str().unwrap())
            )
        );

        let file = home.join(UNIT);
        let systemd =
            super::tests::systemd(&home, [(file.to_str().unwrap(), "active"), SESSION], "");
        systemd.add(false).unwrap();
        systemd.remove(false).unwrap();
        assert!(!file.exists());
        let last = asked(&home).split_off(4);
        assert_eq!(last, ["disable --now veil.service", "daemon-reload"]);
    }

    #[test]
    fn a_service_of_somebody_else_is_used_and_not_changed() {
        let home = Home::new();
        let theirs = "[Service]\nEnvironment=A=b\nExecStart=/opt/veil daemon\n";
        let file = home.write(UNIT, theirs);
        let systemd = systemd(&home, [(file.to_str().unwrap(), "active"), SESSION], "");
        systemd.add(false).unwrap();
        systemd.remove(false).unwrap();
        assert_eq!(home.read(UNIT), theirs);
        assert_eq!(
            asked(&home)[1..],
            [
                "enable --now veil.service",
                "disable --now veil.service",
                "daemon-reload"
            ]
        );

        let file = home.write("store/abc/veil.service", theirs);
        let systemd =
            super::tests::systemd(&home, [(file.to_str().unwrap(), "active"), SESSION], "");
        assert!(
            systemd
                .remove(false)
                .unwrap_err()
                .contains("managed by Nix")
        );
    }

    #[test]
    fn the_service_of_the_first_version_is_veils_too() {
        let first = "[Unit]\nDescription=Veil resident screenshot and annotation daemon\n\
                     PartOf=graphical-session.target\nAfter=graphical-session.target\n\n\
                     [Service]\nType=simple\nExecStart=/home/me/my tools/veil daemon\n\
                     Restart=on-failure\nRestartSec=2\n\n\
                     [Install]\nWantedBy=graphical-session.target\n";
        let home = Home::new();
        let file = home.write(UNIT, first);
        let systemd = systemd(&home, [(file.to_str().unwrap(), "active"), SESSION], "");
        systemd.add(false).unwrap();
        let text = home.read(UNIT);
        assert!(
            text.starts_with(MARK) && text.contains("KillMode=process"),
            "{text}"
        );
        home.write(UNIT, first);
        systemd.remove(false).unwrap();
        assert!(!file.exists());

        for (from, to) in [
            ("RestartSec=2\n", "RestartSec=2\nEnvironment=A=b\n"),
            ("Type=simple\n", "Type=simple\nEnvironment=A=b\n"),
            (" daemon\n", " daemon\nExecStartPost=/bin/hello daemon\n"),
        ] {
            let theirs = first.replacen(from, to, 1);
            home.write(UNIT, &theirs);
            systemd.add(false).unwrap();
            systemd.remove(false).unwrap();
            assert_eq!(home.read(UNIT), theirs);
        }
    }

    #[test]
    fn nothing_is_left_of_a_service_that_systemd_refuses() {
        let home = Home::new();
        let refuses =
            "[ \"$2\" = enable ] && { echo 'Unit veil.service is masked.' >&2; exit 1; }; exit 0";
        let systemd = systemd(&home, [("", "inactive"), SESSION], refuses);
        let problem = systemd.add(false).unwrap_err();
        assert!(
            problem.contains("Unit veil.service is masked."),
            "{problem}"
        );
        assert!(!home.join(UNIT).exists());
        assert_eq!(asked(&home)[2..], ["disable veil.service", "daemon-reload"]);
    }

    #[test]
    fn a_veil_that_does_not_come_up_is_not_called_running() {
        let home = Home::new();
        let mut silent = systemd(&home, [("", "activating"), SESSION], "");
        silent.answers = || false;
        let problem = silent.add(false).unwrap_err();
        assert!(
            problem.contains("does not answer. `journalctl"),
            "{problem}"
        );

        let other = systemd(&home, [("", "failed"), SESSION], "");
        let told = other.add(false).unwrap();
        assert!(
            told.contains("The one running now was started in another way"),
            "{told}"
        );
    }

    #[test]
    fn without_a_session_in_systemd_people_are_told_what_to_do() {
        for (program, why) in [("systemctl", "was not told"), ("none", "no systemd here")] {
            let home = Home::new();
            let mut systemd = systemd(&home, [("", "inactive"), ("", "inactive")], "");
            systemd.program = home.join("bin").join(program);
            let told = systemd.add(false).unwrap();
            assert!(
                told.contains(why) && told.contains("run `veil daemon`"),
                "{told}"
            );
            assert!(!home.join(UNIT).exists());
        }
    }

    #[test]
    fn a_program_that_will_not_last_is_not_written_down() {
        let home = Home::new();
        let mut systemd = systemd(&home, [("", "inactive"), SESSION], "");
        home.write("store/abc-veil/bin/veil", "");
        systemd.path = home.join("store/abc-veil/bin").into();
        assert!(
            systemd
                .add(false)
                .unwrap_err()
                .contains("runs from the Nix store")
        );
        assert!(!home.join(UNIT).exists());

        // The link in a profile stays where it is when what it points to changes.
        let profile = home.join("home/.nix-profile/bin");
        std::fs::create_dir_all(&profile).unwrap();
        std::os::unix::fs::symlink(home.join("store/abc-veil/bin/veil"), profile.join("veil"))
            .unwrap();
        systemd.path = profile.clone().into();
        assert_eq!(systemd.lasting_program().unwrap(), profile.join("veil"));
    }

    #[test]
    fn a_path_with_odd_letters_is_one_word_of_the_service() {
        let of = |path: &str| {
            let text = unit(Path::new(path))?;
            let line = text
                .lines()
                .find_map(|line| line.strip_prefix("ExecStart="));
            Ok::<_, String>(line.unwrap().to_string())
        };
        assert_eq!(of("/usr/bin/veil").unwrap(), "/usr/bin/veil daemon");
        assert_eq!(
            of("/home/a b/$x/100%/veil").unwrap(),
            r#""/home/a b/$x/100%%/veil" daemon"#
        );
        for refused in ["it's", "a \"b\"", r"a\b", "a\nb"] {
            let told = of(&format!("/home/{refused}/veil")).unwrap_err();
            assert!(told.starts_with("systemd starts nothing from "), "{told}");
        }
    }
}
