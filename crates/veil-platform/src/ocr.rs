//! Reading the text in a picture, which never leaves this computer.
//!
//! On Windows the engine of the system does it, and tesseract anywhere else, unless the
//! configuration names another program for it.

use std::ffi::OsStr;
use std::time::Duration;

use veil_core::config::user_home_dir;
use veil_core::{OcrConfig, OcrEngine};

pub use crate::languages::{Language, by_default, codes, is_written, missing, with_or_without};

use crate::PlatformError;
use crate::languages::find;
use crate::programs::{Run, RunError, Stop};

#[derive(Debug)]
pub struct Reading {
    pub text: String,
    /// What was not done as the configuration has it, for whoever gets the text.
    pub warning: Option<String>,
}

const TESSERACT: &str = "tesseract";

/// What does the reading.
enum Reader {
    #[cfg(target_os = "windows")]
    Windows,
    Tesseract,
    Command,
}

/// Read the text in `png`, unless `stop` calls it off. Not for the UI thread.
pub fn read_text(config: &OcrConfig, png: &[u8], stop: &Stop) -> Result<Reading, PlatformError> {
    let reading = match reader(config).ok_or_else(turned_off)? {
        #[cfg(target_os = "windows")]
        Reader::Windows => windows_engine::read(&config.language, png),
        Reader::Tesseract => read_with_tesseract(TESSERACT, &config.language, png, stop),
        Reader::Command => read_with_command(config, png, stop),
    }?;
    let text = reading.text.trim();
    if text.is_empty() {
        let mut nothing = String::from("there is no text in it that can be read");
        if let Some(warning) = reading.warning {
            nothing = format!("{nothing}, {warning}");
        }
        return Err(PlatformError::Ocr(nothing));
    }
    Ok(Reading {
        text: text.into(),
        ..reading
    })
}

/// Whether there is something to read text with. Quick to tell.
pub fn is_available(config: &OcrConfig) -> bool {
    match reader(config) {
        None => false,
        Some(Reader::Tesseract) => find_in_path(TESSERACT),
        Some(_) => true,
    }
}

/// How many times as large a picture of that many `pixels` is best read, when things in it are
/// `scale` times as large as on a plain screen.
pub fn enlargement(config: &OcrConfig, scale: f32, pixels: u64) -> u16 {
    /// A larger one takes a quarter of a minute as it is, and almost twice that when enlarged.
    const MOST_PIXELS: u64 = 2_500_000;
    match reader(config) {
        // It gets one in thirty letters of a plain screen wrong, and half as many or fewer when
        // they are this large. From one and a half on there is nothing to be gained.
        Some(Reader::Tesseract) if scale < 1.5 && pixels <= MOST_PIXELS => 2,
        _ => 1,
    }
}

/// The languages the engine of this system can read. Not for the UI thread.
pub fn installed_languages() -> Result<Vec<Language>, PlatformError> {
    #[cfg(target_os = "windows")]
    if windows_engine::is_available() {
        return windows_engine::languages();
    }
    languages_of(TESSERACT, &Stop::default())
}

/// `None` when reading is turned off.
fn reader(config: &OcrConfig) -> Option<Reader> {
    if !config.enabled {
        return None;
    }
    #[cfg(target_os = "windows")]
    if config.engine == OcrEngine::System
        || (config.engine == OcrEngine::Auto && windows_engine::is_available())
    {
        return Some(Reader::Windows);
    }
    let has_command = || {
        let words = config.command.words().unwrap_or_default();
        words.first().is_some_and(|program| find_in_path(program))
    };
    Some(match config.engine {
        OcrEngine::Command => Reader::Command,
        OcrEngine::Auto if !find_in_path(TESSERACT) && has_command() => Reader::Command,
        OcrEngine::Auto | OcrEngine::System => Reader::Tesseract,
    })
}

fn languages_of(tesseract: impl AsRef<OsStr>, stop: &Stop) -> Result<Vec<Language>, PlatformError> {
    let list = reading_with(tesseract)
        .arg("--list-langs")
        .limit(Duration::from_secs(10))
        .unless(stop)
        .text()
        .map_err(explain)?;
    // The first line says which folder they are in. `osd` finds out which way up a page is, and
    // `equ` where there are formulas.
    let codes = list.lines().skip(1).map(str::trim);
    let mut languages: Vec<_> = codes
        .filter(|code| !matches!(*code, "" | "osd" | "equ"))
        .map(Language::of)
        .collect();
    if languages.is_empty() {
        let message =
            "tesseract has no data for any language: install some, such as that for English";
        return Err(PlatformError::Ocr(message.into()));
    }
    languages.sort_by(|one, other| one.name.cmp(&other.name));
    Ok(languages)
}

fn read_with_tesseract(
    tesseract: impl AsRef<OsStr>,
    written: &str,
    png: &[u8],
    stop: &Stop,
) -> Result<Reading, PlatformError> {
    let installed = languages_of(&tesseract, stop)?;
    let (mut there, mut missing) = (Vec::new(), Vec::new());
    for code in codes(written) {
        match find(code, &installed) {
            Some(language) => there.push(language),
            None => missing.push(code),
        }
    }
    if there.is_empty() {
        there.extend(by_default(&installed));
    }
    let there: Vec<_> = there
        .iter()
        .map(|language| language.code.as_str())
        .collect();
    let run = reading_with(&tesseract)
        .args(["stdin", "stdout", "--psm", "3", "-l", &there.join("+")])
        .input(png)
        .unless(stop);
    Ok(Reading {
        text: run.text().map_err(explain)?,
        warning: (!missing.is_empty()).then(|| {
            let missing = missing.join(", ");
            format!("read without {missing}: tesseract has no data for it")
        }),
    })
}

fn read_with_command(
    config: &OcrConfig,
    png: &[u8],
    stop: &Stop,
) -> Result<Reading, PlatformError> {
    let words = config
        .command
        .in_home(user_home_dir().as_deref())
        .map_err(|err| PlatformError::Ocr(format!("the command to read text with: {err}")))?;
    let (program, args) = words.split_first().ok_or_else(|| {
        let message = "there is no command to read text with: write one in the settings";
        PlatformError::Ocr(message.into())
    })?;
    let run = reading_with(program).args(args).input(png).unless(stop);
    Ok(Reading {
        text: run.text().map_err(explain)?,
        warning: None,
    })
}

/// A program that reads text, kept to one processor: with several, tesseract spends ten times as
/// much of them to end hardly any sooner.
fn reading_with(program: impl AsRef<OsStr>) -> Run<'static> {
    /// A large screen full of small letters takes more than a minute of an idle processor.
    const LIMIT: Duration = Duration::from_secs(180);
    const MOST_TEXT: usize = 1 << 20;
    Run::new(program)
        .env("OMP_THREAD_LIMIT", "1")
        .limit(LIMIT)
        .at_most(MOST_TEXT)
}

fn turned_off() -> PlatformError {
    PlatformError::Ocr("reading text is turned off in the settings".into())
}

/// With what to do about it, when that is known.
fn explain(err: RunError) -> PlatformError {
    PlatformError::Ocr(match err {
        RunError::Missing(program) => format!(
            "{program} is not installed: install it, or choose another program in the settings"
        ),
        err => err.to_string(),
    })
}

#[cfg(target_os = "windows")]
mod windows_engine {
    use windows::Globalization::Language as WindowsLanguage;
    use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
    use windows::Media::Ocr::OcrEngine;
    use windows::Storage::Streams::DataWriter;
    use windows::core::HSTRING;

    use super::{Language, PlatformError, Reading, codes, find};

    pub fn is_available() -> bool {
        OcrEngine::TryCreateFromUserProfileLanguages().is_ok()
    }

    pub fn languages() -> Result<Vec<Language>, PlatformError> {
        let known = OcrEngine::AvailableRecognizerLanguages().map_err(failed)?;
        let codes = known
            .into_iter()
            .filter_map(|language| language.LanguageTag().ok());
        Ok(codes
            .map(|code| Language::of(code.to_string_lossy()))
            .collect())
    }

    /// It reads one language at a time: the first of `written` that there is.
    pub fn read(written: &str, png: &[u8]) -> Result<Reading, PlatformError> {
        let mut warning = None;
        let mut engine = None;
        if codes(written).next().is_some() {
            let installed = languages()?;
            match codes(written).find_map(|code| find(code, &installed)) {
                Some(language) => {
                    let language = WindowsLanguage::CreateLanguage(&HSTRING::from(&language.code));
                    engine = OcrEngine::TryCreateFromLanguage(&language.map_err(failed)?).ok();
                }
                None => {
                    warning = Some(format!(
                        "read without {written}: add it to the languages of Windows"
                    ));
                }
            }
        }
        let engine = match engine {
            Some(engine) => engine,
            None => OcrEngine::TryCreateFromUserProfileLanguages().map_err(|_| {
                let message = "Windows has no language to read text in: add one in its settings";
                PlatformError::Ocr(message.into())
            })?,
        };

        let picture = image::load_from_memory(png)
            .map_err(|err| PlatformError::Ocr(format!("the picture cannot be read: {err}")))?
            .to_rgba8();
        let most = OcrEngine::MaxImageDimension().map_err(failed)?;
        let (width, height) = picture.dimensions();
        if width.max(height) > most {
            return Err(PlatformError::Ocr(format!(
                "Windows reads text in up to {most} × {most} pixels: select a smaller part"
            )));
        }
        let writer = DataWriter::new().map_err(failed)?;
        writer.WriteBytes(picture.as_raw()).map_err(failed)?;
        let bitmap = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(
            &writer.DetachBuffer().map_err(failed)?,
            BitmapPixelFormat::Rgba8,
            width as i32,
            height as i32,
            BitmapAlphaMode::Straight,
        );
        let found = engine
            .RecognizeAsync(&bitmap.map_err(failed)?)
            .and_then(|under_way| under_way.join())
            .and_then(|found| found.Lines())
            .map_err(failed)?;
        let lines = found.into_iter().filter_map(|line| line.Text().ok());
        let lines: Vec<_> = lines.map(|line| line.to_string_lossy()).collect();
        Ok(Reading {
            text: lines.join("\n"),
            warning,
        })
    }

    fn failed(err: windows::core::Error) -> PlatformError {
        PlatformError::Ocr(format!("Windows could not read it: {err}"))
    }
}

/// Scan `PATH` quickly without spawning a child process to check if `bin` is executable.
pub fn find_in_path(bin: &str) -> bool {
    let trimmed = bin.trim();
    if trimmed.is_empty() {
        return false;
    }
    let candidate_path = std::path::Path::new(trimmed);
    if candidate_path.is_absolute() || trimmed.contains(std::path::MAIN_SEPARATOR) {
        return candidate_path.is_file();
    }
    let Some(path_env) = std::env::var_os("PATH") else {
        return false;
    };
    for dir in std::env::split_paths(&path_env) {
        let p = dir.join(trimmed);
        if p.is_file() {
            return true;
        }
        #[cfg(target_os = "windows")]
        {
            let exe = dir.join(format!("{trimmed}.exe"));
            if exe.is_file() {
                return true;
            }
        }
    }
    // It may have been installed after Veil was started.
    #[cfg(target_os = "windows")]
    if crate::windows::path::refresh() {
        return find_in_path(bin);
    }
    false
}

#[cfg(all(test, unix))]
mod tests {
    use std::time::Instant;

    use veil_core::CommandLine;

    use super::*;
    use crate::fake::Fake;

    /// Says how it was called, and that it knows a few languages.
    const TESSERACT_LIKE: &str = r#"
        if [ "$1" = --list-langs ]; then
            printf 'List of available languages in "/x" (5):\neng\nequ\nosd\nspa\nchi_sim\n'
        else
            echo "$* | $OMP_THREAD_LIMIT | $(cat)"
        fi"#;

    fn with_command(command: CommandLine) -> OcrConfig {
        OcrConfig {
            engine: OcrEngine::Command,
            command,
            ..OcrConfig::default()
        }
    }

    fn read(config: &OcrConfig, png: &[u8]) -> Result<Reading, String> {
        read_text(config, png, &Stop::default()).map_err(|err| err.to_string())
    }

    #[test]
    fn languages_are_asked_for_as_tesseract_has_them() {
        let tesseract = Fake::new(TESSERACT_LIKE);
        for (written, asked, warning) in [
            ("", "eng", None),
            ("eng+spa", "eng+spa", None),
            ("eng, es", "eng+spa", None),
            ("zh", "chi_sim", None),
            (
                "fra eng",
                "eng",
                Some("read without fra: tesseract has no data for it"),
            ),
            (
                "xx, fra",
                "eng",
                Some("read without xx, fra: tesseract has no data for it"),
            ),
        ] {
            let read = read_with_tesseract(&tesseract, written, b"PNG", &Stop::default()).unwrap();
            assert_eq!(
                read.text.trim(),
                format!("stdin stdout --psm 3 -l {asked} | 1 | PNG"),
                "{written}"
            );
            assert_eq!(read.warning.as_deref(), warning, "{written}");
        }
        let names: Vec<_> = languages_of(&tesseract, &Stop::default())
            .unwrap()
            .into_iter()
            .map(|language| language.name)
            .collect();
        assert_eq!(names, ["Chinese, simplified", "English", "Spanish"]);
    }

    #[test]
    fn without_english_it_reads_in_what_there_is() {
        let with = |codes: &str| {
            Fake::new(&format!(
                r#"[ "$1" = --list-langs ] && {{ printf 'List of them:\n{codes}'; exit; }}; echo "$*""#
            ))
        };
        let read = |tesseract: &Fake, written| {
            read_with_tesseract(tesseract, written, b"PNG", &Stop::default())
                .map(|read| read.text.trim().to_string())
                .map_err(|err| err.to_string())
        };
        let two = with(r"spa\nosd\nafr\n");
        assert_eq!(read(&two, "").unwrap(), "stdin stdout --psm 3 -l afr+spa");
        assert_eq!(read(&two, "es").unwrap(), "stdin stdout --psm 3 -l spa");
        for none in ["", r"osd\n"] {
            assert_eq!(
                read(&with(none), "").unwrap_err(),
                "tesseract has no data for any language: install some, such as that for English"
            );
        }
    }

    /// The stand-in takes whatever it is told.
    #[test]
    fn tesseract_itself_reads_a_picture() {
        if !crate::test_tools::has(&["tesseract"]) {
            return;
        }
        let config = OcrConfig {
            engine: OcrEngine::System,
            language: "en".into(),
            ..OcrConfig::default()
        };
        let read = read(&config, include_bytes!("../testdata/words.png")).unwrap();
        assert_eq!(
            (read.text.as_str(), read.warning),
            ("Veil reads this", None)
        );
    }

    #[test]
    fn any_command_can_read_the_text() {
        let program = Fake::new(r#"printf '\n %s' "$1/$2/$OMP_THREAD_LIMIT "; cat"#);
        let line = format!("{} 'two words' x", program.path().display());
        let much = "x".repeat(300_000);
        let text = read(&with_command(CommandLine::Line(line)), much.as_bytes()).unwrap();
        assert_eq!(text.text, format!("two words/x/1 {much}"));
    }

    #[test]
    fn what_goes_wrong_is_explained() {
        let line = |line: &str| with_command(CommandLine::Line(line.into()));
        for (config, reason) in [
            (
                line("veil-no-such-reader -x"),
                "veil-no-such-reader is not installed: install it, or choose another program in \
                 the settings",
            ),
            (
                line("  "),
                "there is no command to read text with: write one in the settings",
            ),
            (
                line("cat 'x"),
                "the command to read text with: there is a ' without its pair",
            ),
            (line("echo"), "there is no text in it that can be read"),
            (line("sh -c 'echo bad >&2; exit 1'"), "sh: bad"),
            (
                OcrConfig {
                    enabled: false,
                    ..line("echo hello")
                },
                "reading text is turned off in the settings",
            ),
        ] {
            assert_eq!(read(&config, b"PNG").unwrap_err(), reason);
        }
    }

    #[test]
    fn reading_can_be_called_off() {
        let stop = Stop::default();
        let caller = stop.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(40));
            caller.call_off();
        });
        let started = Instant::now();
        let config = with_command(CommandLine::Line("sleep 60".into()));
        assert!(read_text(&config, b"PNG", &stop).is_err());
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn it_is_available_only_when_there_is_something_to_read_with() {
        let mut config = with_command(CommandLine::Line("cat".into()));
        assert!(is_available(&config));
        config.enabled = false;
        assert!(!is_available(&config));
        config.enabled = true;
        config.engine = OcrEngine::System;
        assert_eq!(is_available(&config), find_in_path("tesseract"));
        // It is no use to have only the command that needs what is missing.
        config.engine = OcrEngine::Auto;
        config.command = OcrConfig::default().command;
        assert_eq!(is_available(&config), find_in_path("tesseract"));
        config.command = CommandLine::Line("cat".into());
        assert!(is_available(&config));
    }
}
