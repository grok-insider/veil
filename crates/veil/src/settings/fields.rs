//! What is typed in the settings: where it goes in the configuration, and what is wrong with it.

use std::fmt::Display;
use std::ops::RangeInclusive;
use std::str::FromStr;

use veil_core::config::{
    AfterCaptureConfig, AppearanceConfig, CaptureConfig, GeneralConfig, RecordConfig,
};
use veil_core::config_file::problem_with;
use veil_core::{CommandLine, Config, HotkeyAction, ImageFormat, OcrEngine, UploadProvider};

use super::Section;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    SaveDir,
    FileName,
    Quality,
    Zoom,
    Margin,
    Corners,
    RecordDir,
    Fps,
    GifFps,
    Countdown,
    OcrCommand,
    Endpoint,
    FormName,
    Headers,
    Token,
    LinkBase,
    LinkPath,
    Command,
    TimeLimit,
    Shortcut(HotkeyAction),
}

impl Field {
    pub const ALL: [Self; 24] = [
        Self::SaveDir,
        Self::FileName,
        Self::Quality,
        Self::Zoom,
        Self::Margin,
        Self::Corners,
        Self::RecordDir,
        Self::Fps,
        Self::GifFps,
        Self::Countdown,
        Self::OcrCommand,
        Self::Endpoint,
        Self::FormName,
        Self::Headers,
        Self::Token,
        Self::LinkBase,
        Self::LinkPath,
        Self::Command,
        Self::TimeLimit,
        Self::Shortcut(HotkeyAction::Region),
        Self::Shortcut(HotkeyAction::Screen),
        Self::Shortcut(HotkeyAction::Window),
        Self::Shortcut(HotkeyAction::Pin),
        Self::Shortcut(HotkeyAction::RestorePins),
    ];

    /// Its section and key in config.toml.
    const fn setting(self) -> (&'static str, &'static str) {
        match self {
            Self::SaveDir => ("general", "save_dir"),
            Self::FileName => ("general", "filename_template"),
            Self::Quality => ("general", "jpeg_quality"),
            Self::Zoom => ("capture", "magnifier_zoom"),
            Self::Margin => ("appearance", "clean_frame_padding"),
            Self::Corners => ("appearance", "clean_frame_radius"),
            Self::RecordDir => ("record", "save_dir"),
            Self::Fps => ("record", "fps"),
            Self::GifFps => ("record", "gif_fps"),
            Self::Countdown => ("record", "countdown_secs"),
            Self::OcrCommand => ("ocr", "command"),
            Self::Endpoint => ("upload", "endpoint"),
            Self::FormName => ("upload", "form_field"),
            Self::Headers => ("upload", "headers"),
            Self::Token => ("upload", "auth_header_env"),
            Self::LinkBase => ("upload", "public_base_url"),
            Self::LinkPath => ("upload", "response_url_field"),
            Self::Command => ("after_capture", "command"),
            Self::TimeLimit => ("after_capture", "timeout_secs"),
            Self::Shortcut(HotkeyAction::Region) => ("hotkeys", "capture"),
            Self::Shortcut(HotkeyAction::Screen) => ("hotkeys", "screen"),
            Self::Shortcut(HotkeyAction::Window) => ("hotkeys", "window"),
            Self::Shortcut(HotkeyAction::Pin) => ("hotkeys", "pin"),
            Self::Shortcut(HotkeyAction::RestorePins) => ("hotkeys", "restore_pins"),
        }
    }

    /// What the field on screen is called.
    pub fn key(self) -> String {
        let (section, key) = self.setting();
        format!("{section}.{key}")
    }

    pub const fn section(self) -> Section {
        match self {
            Self::SaveDir | Self::FileName | Self::Quality => Section::General,
            Self::Zoom => Section::Capture,
            Self::Margin | Self::Corners => Section::Editor,
            Self::RecordDir | Self::Fps | Self::GifFps | Self::Countdown => Section::Recording,
            Self::OcrCommand => Section::Text,
            Self::Endpoint
            | Self::FormName
            | Self::Headers
            | Self::Token
            | Self::LinkBase
            | Self::LinkPath
            | Self::Command
            | Self::TimeLimit => Section::Sharing,
            Self::Shortcut(_) => Section::Shortcuts,
        }
    }

    /// Whether it has a use with everything else as it is in `config`. Otherwise it is not shown.
    pub fn is_used(self, config: &Config) -> bool {
        let upload = &config.upload;
        match self {
            Self::Quality => config.general.format == ImageFormat::Jpeg,
            Self::Zoom => config.capture.loupe_enabled,
            Self::OcrCommand => config.ocr.enabled && config.ocr.engine == OcrEngine::Command,
            Self::Endpoint | Self::Token => upload.enabled,
            Self::FormName | Self::Headers | Self::LinkBase | Self::LinkPath => {
                upload.enabled && upload.provider == UploadProvider::Generic
            }
            Self::Shortcut(_) => config.hotkeys.enabled,
            _ => true,
        }
    }

    /// The text for what `config` has.
    pub fn text(self, config: &Config) -> String {
        let text = match self {
            Self::SaveDir => &config.general.save_dir,
            Self::FileName => &config.general.filename_template,
            Self::Quality => return config.general.jpeg_quality.to_string(),
            Self::Zoom => return config.capture.magnifier_zoom.to_string(),
            Self::Margin => return config.appearance.clean_frame_padding.to_string(),
            Self::Corners => return config.appearance.clean_frame_radius.to_string(),
            Self::RecordDir => &config.record.save_dir,
            Self::Fps => return config.record.fps.to_string(),
            Self::GifFps => return config.record.gif_fps.to_string(),
            Self::Countdown => return config.record.countdown_secs.to_string(),
            Self::OcrCommand => return config.ocr.command.as_line().into_owned(),
            Self::Endpoint => &config.upload.endpoint,
            Self::FormName => &config.upload.form_field,
            Self::Headers => return config.upload.headers.join("\n"),
            Self::Token => &config.upload.auth_header_env,
            Self::LinkBase => &config.upload.public_base_url,
            Self::LinkPath => &config.upload.response_url_field,
            Self::Command => return config.after_capture.command.as_line().into_owned(),
            Self::TimeLimit => return config.after_capture.timeout_secs.to_string(),
            Self::Shortcut(action) => config.hotkeys.text(action),
        };
        text.clone()
    }

    /// Put what `text` says in `config`, or say what is wrong with it.
    pub fn put(self, text: &str, config: &mut Config) -> Result<(), String> {
        let text = text.trim();
        let (section, key) = self.setting();
        let right = || match problem_with(section, key, text) {
            None => Ok(text.to_owned()),
            Some(problem) => Err(problem),
        };
        match self {
            Self::SaveDir => config.general.save_dir = right()?,
            Self::FileName => config.general.filename_template = right()?,
            Self::Quality => {
                config.general.jpeg_quality = number(text, GeneralConfig::JPEG_QUALITY)?;
            }
            Self::Zoom => {
                config.capture.magnifier_zoom = number(text, CaptureConfig::MAGNIFIER_ZOOM)?;
            }
            Self::Margin => {
                config.appearance.clean_frame_padding =
                    number(text, AppearanceConfig::CLEAN_FRAME_PADDING)?;
            }
            Self::Corners => {
                config.appearance.clean_frame_radius =
                    number(text, AppearanceConfig::CLEAN_FRAME_RADIUS)?;
            }
            Self::RecordDir => config.record.save_dir = right()?,
            Self::Fps => config.record.fps = number(text, RecordConfig::FPS)?,
            Self::GifFps => config.record.gif_fps = number(text, RecordConfig::GIF_FPS)?,
            Self::Countdown => {
                config.record.countdown_secs = number(text, RecordConfig::COUNTDOWN_SECS)?;
            }
            Self::OcrCommand => config.ocr.command = CommandLine::Line(right()?),
            Self::Endpoint => config.upload.endpoint = right()?,
            Self::FormName => config.upload.form_field = right()?,
            Self::Headers => {
                let lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
                let headers: Vec<String> = lines.map(Into::into).collect();
                if let Some(problem) = problem_with(section, key, headers.clone()) {
                    return Err(problem);
                }
                config.upload.headers = headers;
            }
            Self::Token => config.upload.auth_header_env = right()?,
            Self::LinkBase => config.upload.public_base_url = right()?,
            Self::LinkPath => config.upload.response_url_field = right()?,
            Self::Command => config.after_capture.command = CommandLine::Line(right()?),
            Self::TimeLimit => {
                config.after_capture.timeout_secs = number(text, AfterCaptureConfig::TIMEOUT_SECS)?;
            }
            Self::Shortcut(action) => *config.hotkeys.text_mut(action) = right()?,
        }
        Ok(())
    }
}

fn number<T: Display + FromStr + PartialOrd>(
    text: &str,
    range: RangeInclusive<T>,
) -> Result<T, String> {
    let number = text.parse().ok().filter(|number| range.contains(number));
    number.ok_or_else(|| format!("write a number from {} to {}", range.start(), range.end()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Something else that is right for every field.
    fn other(field: Field) -> &'static str {
        match field {
            Field::SaveDir | Field::RecordDir => "/mnt/shots",
            Field::FileName => "%Y/%m",
            Field::OcrCommand | Field::Command => "read 'my file' {file}",
            Field::Endpoint | Field::LinkBase => "https://share.example.com/",
            Field::FormName => "file",
            Field::Headers => "X-Api-Key: $SHARE_KEY\nX-From: veil",
            Field::Token => "SHARE_TOKEN",
            Field::LinkPath => "files.0.url",
            Field::Shortcut(_) => "Super+F9",
            _ => "20",
        }
    }

    #[test]
    fn what_is_typed_is_read_back_as_it_was() {
        for field in Field::ALL {
            let mut config = Config::default();
            field.put(&field.text(&config), &mut config).unwrap();
            let round_trip = field.text(&config) == field.text(&Config::default());
            assert!(round_trip, "{field:?}");
            field
                .put(&format!("  {} \n", other(field)), &mut config)
                .unwrap();
            assert_eq!(field.text(&config), other(field), "{field:?}");
        }
    }

    #[test]
    fn every_field_changes_its_own_setting_and_no_other() {
        let table = |config: &Config| -> Vec<(String, String)> {
            let mut section = String::new();
            let mut settings = Vec::new();
            for line in config.render().unwrap().lines() {
                if let Some((key, value)) = line.split_once(" = ") {
                    settings.push((format!("{section}.{key}"), value.to_owned()));
                } else if line.starts_with('[') {
                    section = line.trim_matches(['[', ']']).to_owned();
                }
            }
            settings
        };
        // Lines with a list would be more than one.
        let before = table(&Config::default());
        for field in Field::ALL
            .into_iter()
            .filter(|field| *field != Field::Headers)
        {
            let mut config = Config::default();
            field.put(other(field), &mut config).unwrap();
            let after = table(&config);
            assert_eq!(before.len(), after.len(), "{field:?}");
            let changed: Vec<_> = before
                .iter()
                .zip(&after)
                .filter(|(before, after)| before != after)
                .map(|(_, (key, _))| key.clone())
                .collect();
            assert_eq!(changed, [field.key()]);
        }
    }

    #[test]
    fn what_makes_no_sense_is_explained_and_not_taken() {
        for (field, text, reason) in [
            (Field::SaveDir, "~someone/x", "write the whole path"),
            (Field::FileName, "100%", "% code"),
            (Field::FileName, "", "without a name"),
            (Field::Quality, "0", "from 1 to 100"),
            (Field::Quality, "300", "from 1 to 100"),
            (Field::Quality, "high", "from 1 to 100"),
            (Field::Quality, "", "from 1 to 100"),
            (Field::Zoom, "-4", "from 4 to 24"),
            (Field::Fps, "60.5", "from 10 to 120"),
            (Field::TimeLimit, "601", "from 0 to 600"),
            (Field::Command, "open 'it", "without its pair"),
            (Field::Endpoint, "share.example.com", "https://"),
            (Field::Headers, "X-Api-Key: a\nnot one", "looks like"),
            (Field::Token, "sk-12345", "environment variable"),
            (Field::Shortcut(HotkeyAction::Pin), "Ctrl+", "key"),
        ] {
            let mut config = Config::default();
            let problem = field.put(text, &mut config).unwrap_err();
            assert!(problem.contains(reason), "{field:?}: {problem}");
            assert_eq!(config, Config::default(), "{field:?}");
        }
    }
}
