//! The program that is run with every capture, as `[after_capture]` says.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use chrono::Local;
use veil_core::config::user_home_dir;
use veil_core::{AfterCaptureConfig, CaptureEvent, Config, ImageFormat};
use veil_platform::private_file::PrivateFile;
use veil_platform::programs::{Run, RunError, Stop};
use veil_platform::start_detached_then;
use veil_platform::upload::first_link;

use super::actions::{Done, name_of};
use super::{Daemon, Notice};
use crate::clipboard::{Clipboard, Watch};

const FAILED: &str = "The command after a capture failed";

/// What a program gets to work with.
pub enum Captured {
    File(PathBuf),
    /// Never saved. It is in a file for as long as the program runs.
    Image(Arc<Vec<u8>>),
}

impl Done {
    /// What to run the program with, when there is something for it.
    pub fn captured(&self) -> Option<(CaptureEvent, Captured)> {
        match (&self.saved, &self.copied) {
            (Some(path), _) => Some((CaptureEvent::Save, Captured::File(path.clone()))),
            (None, Some(png)) => Some((CaptureEvent::Copy, Captured::Image(Arc::clone(png)))),
            (None, None) => None,
        }
    }
}

/// A program ready to be run.
struct Ready {
    program: OsString,
    args: Vec<OsString>,
    event: CaptureEvent,
    /// Has to be there until it ends.
    lent: Option<PrivateFile>,
}

impl Daemon {
    /// Run the program that wants to know about it, if any does.
    pub fn after_capture(
        self: &Arc<Self>,
        config: &Arc<Config>,
        event: CaptureEvent,
        captured: Captured,
        since: Option<Watch>,
        is_own: bool,
    ) {
        if !wants(&config.after_capture, event) {
            return;
        }
        let config = Arc::clone(config);
        self.work_on(move |daemon| {
            let (clipboard, last_call) = (&daemon.clipboard, &daemon.last_call);
            let notice = match run(&config, event, captured, clipboard, last_call, since) {
                Ok(Found::Nothing) => return,
                Ok(Found::Copied(link)) => Notice::new("Link copied", link),
                Ok(Found::NotCopied(link)) => Notice::new("Link ready", &link).link(&link),
                Err(reason) => return daemon.warn(is_own, FAILED, &reason),
            };
            daemon.show_notice(notice.own(is_own));
        });
    }
}

/// The same in a process that has nothing else to do and shows nothing.
pub fn run_and_wait(config: &Config, done: &Done, clipboard: &Clipboard) -> Result<(), String> {
    let Some((event, captured)) = done.captured() else {
        return Ok(());
    };
    if !wants(&config.after_capture, event) {
        return Ok(());
    }
    let found = run(
        config,
        event,
        captured,
        clipboard,
        &Stop::default(),
        done.since.clone(),
    )
    .map_err(|reason| format!("{FAILED}: {reason}"))?;
    if let Found::NotCopied(link) = found {
        veil_platform::complain!("the link is not in the clipboard: {link}");
    }
    Ok(())
}

pub(super) fn watches(config: &AfterCaptureConfig) -> bool {
    config.copy_link
        && config.timeout_secs != 0
        && !config.command.is_empty()
        && (config.on.contains(&CaptureEvent::Save) || config.on.contains(&CaptureEvent::Copy))
}

fn wants(config: &AfterCaptureConfig, event: CaptureEvent) -> bool {
    config.on.contains(&event) && !config.command.is_empty()
}

/// The link a program wrote out.
#[derive(Debug, PartialEq, Eq)]
enum Found {
    Nothing,
    Copied(String),
    /// Something else has been copied since, or it could not be.
    NotCopied(String),
}

fn run(
    config: &Config,
    event: CaptureEvent,
    captured: Captured,
    clipboard: &Clipboard,
    last_call: &Stop,
    since: Option<Watch>,
) -> Result<Found, String> {
    let wanted = &config.after_capture;
    let since = (wanted.copy_link && wanted.timeout_secs != 0)
        .then(|| since.unwrap_or_else(|| clipboard.watch(Some(last_call))));
    let ready = Ready::new(config, event, captured)?;
    if wanted.timeout_secs == 0 {
        ready.start()?;
        return Ok(Found::Nothing);
    }
    let link = ready.run(Duration::from_secs(wanted.timeout_secs), last_call)?;
    let (Some(since), Some(link)) = (since, link) else {
        return Ok(Found::Nothing);
    };
    if clipboard.copy_link(&since, &link) {
        return Ok(Found::Copied(link));
    }
    Ok(Found::NotCopied(link))
}

impl Ready {
    fn new(config: &Config, event: CaptureEvent, captured: Captured) -> Result<Self, String> {
        let home = user_home_dir();
        let words = |file: &Path| {
            config
                .after_capture
                .command
                .with_file(file, home.as_deref())
        };
        let (words, lent) = match captured {
            Captured::File(path) => (words(&path)?, None),
            Captured::Image(png) => {
                let folders = veil_platform::folders();
                let named = config.next_save_path(&folders, Local::now(), ImageFormat::Png);
                let file = PrivateFile::new(&name_of(&named), &png)
                    .map_err(|err| format!("could not write the image for it: {err}"))?;
                (words(file.path())?, Some(file))
            }
        };
        let mut words = words.into_iter();
        Ok(Self {
            program: words.next().ok_or("there is no command")?,
            args: words.collect(),
            event,
            lent,
        })
    }

    /// What happened, for a program that is run after several things.
    fn event(&self) -> String {
        self.event.label().to_ascii_lowercase()
    }

    /// Run it to its end. Returns the first link in what it writes out.
    fn run(self, limit: Duration, stop: &Stop) -> Result<Option<String>, String> {
        let mut link = None;
        Run::new(&self.program)
            .args(&self.args)
            .env("VEIL_EVENT", self.event())
            .limit(limit)
            .unless(stop)
            .each_line(|line| {
                if link.is_none() {
                    link = first_link(line).map(str::to_string);
                }
            })
            .output()
            .map_err(|err| match err {
                RunError::Missing(program) => format!("{program} was not found"),
                RunError::TooSlow { .. } => {
                    format!("{err}. If it opens a window, set its time limit to 0")
                }
                err => err.to_string(),
            })?;
        Ok(link)
    }

    /// Start it and let it go its own way.
    fn start(self) -> Result<(), String> {
        let mut command = Command::new(&self.program);
        command.args(&self.args).env("VEIL_EVENT", self.event());
        start_detached_then(&mut command, move || drop(self.lent))
            .map_err(|err| format!("{} could not be started: {err}", self.program.display()))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::fs;
    use std::time::Instant;

    use veil_core::CommandLine;

    use super::*;

    const LONG: Duration = Duration::from_secs(20);

    /// A program that is a line of shell, which gets the capture as `$1`.
    fn ready(script: &str, event: CaptureEvent, captured: Captured) -> Ready {
        let words = ["sh", "-c", script, "sh", "{file}"].map(String::from);
        let mut config = Config::default();
        config.after_capture.command = CommandLine::Words(words.into());
        Ready::new(&config, event, captured).unwrap()
    }

    fn run(
        script: &str,
        event: CaptureEvent,
        captured: Captured,
    ) -> Result<Option<String>, String> {
        ready(script, event, captured).run(LONG, &Stop::default())
    }

    #[test]
    fn it_gets_the_file_and_what_became_of_it() {
        let path = PathBuf::from("/shots/it's \"my\" shot; $(x).png");
        let told = run(
            r#"[ "$1" = "/shots/it's \"my\" shot; \$(x).png" ] && echo "https://a.b/$VEIL_EVENT""#,
            CaptureEvent::Record,
            Captured::File(path),
        );
        assert_eq!(told, Ok(Some("https://a.b/record".into())));
    }

    #[test]
    fn what_was_only_copied_is_in_a_file_while_it_runs() {
        let image = || Captured::Image(Arc::new(b"image".to_vec()));
        let ready = ready(r#"[ "$(cat "$1")" = image ]"#, CaptureEvent::Copy, image());
        let file = PathBuf::from(ready.args.last().unwrap());
        assert_eq!(file.extension().unwrap(), "png");
        assert_eq!(ready.run(LONG, &Stop::default()), Ok(None));
        assert!(!file.exists());
    }

    #[test]
    fn one_that_is_not_waited_for_keeps_its_file_until_it_ends() {
        let folder = std::env::temp_dir().join(format!("veil-after-{}", std::process::id()));
        fs::create_dir(&folder).unwrap();
        let end = folder.join("end");
        let script = format!(
            r#"while ! [ -e '{}' ]; do sleep 0.01; done; [ -s "$1" ] && touch '{}'"#,
            end.display(),
            folder.join("had-it").display()
        );
        let ready = ready(
            &script,
            CaptureEvent::Copy,
            Captured::Image(Arc::new(b"image".to_vec())),
        );
        let file = PathBuf::from(ready.args.last().unwrap());
        ready.start().unwrap();
        assert!(file.exists());
        fs::write(&end, b"").unwrap();
        let began = Instant::now();
        while file.exists() && began.elapsed() < LONG {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!file.exists());
        assert!(folder.join("had-it").exists());
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn what_goes_wrong_is_told() {
        let file = || Captured::File("/shots/a.png".into());
        let fails = run(
            "echo 'no space there' >&2; exit 3",
            CaptureEvent::Save,
            file(),
        );
        assert_eq!(fails, Err("sh: no space there".into()));

        let slow = ready("sleep 20", CaptureEvent::Save, file());
        let slow = slow.run(Duration::from_millis(50), &Stop::default());
        assert_eq!(
            slow.unwrap_err(),
            "sh did not finish in 1 s. If it opens a window, set its time limit to 0"
        );

        let mut config = Config::default();
        config.after_capture.command = CommandLine::Line("veil-no-such-program -x".into());
        let missing = Ready::new(&config, CaptureEvent::Save, file()).unwrap();
        assert_eq!(
            missing.run(LONG, &Stop::default()),
            Err("veil-no-such-program was not found".into())
        );
        config.after_capture.command = CommandLine::Line("say 'hello".into());
        assert!(Ready::new(&config, CaptureEvent::Save, file()).is_err());
    }

    #[test]
    fn it_runs_only_after_what_it_was_asked_for() {
        let mut config = AfterCaptureConfig {
            command: CommandLine::Line("notify".into()),
            ..AfterCaptureConfig::default()
        };
        assert!(wants(&config, CaptureEvent::Save));
        assert!(!wants(&config, CaptureEvent::Copy));
        config.on = vec![CaptureEvent::Copy, CaptureEvent::Record];
        assert!(!wants(&config, CaptureEvent::Save));
        assert!(wants(&config, CaptureEvent::Record));
        config.command = CommandLine::Line("  ".into());
        assert!(!wants(&config, CaptureEvent::Record));
    }
}
