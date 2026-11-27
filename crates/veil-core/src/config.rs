//! Minimal, human-readable TOML configuration (`~/.config/veil/config.toml`).

use std::path::{Path, PathBuf};

use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("failed to parse config TOML: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("failed to render config TOML: {0}")]
    Render(#[from] toml::ser::Error),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ImageFormat {
    #[default]
    Png,
    Webp,
    Jpeg,
}

impl ImageFormat {
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Webp => "webp",
            Self::Jpeg => "jpg",
        }
    }

    pub const fn mime(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Webp => "image/webp",
            Self::Jpeg => "image/jpeg",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    System,
    Dark,
    Light,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RedactMode {
    #[default]
    Pixelate,
    Blur,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralConfig {
    pub save_dir: String,
    pub filename_template: String,
    pub format: ImageFormat,
    pub jpeg_quality: u8,
    pub copy_after_save: bool,
    pub show_toast: bool,
    /// `false` (default): 1st Esc clears active tool/selection, 2nd Esc closes.
    /// `true`: Esc always closes immediately.
    pub escape_always_cancels: bool,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            save_dir: "~/Pictures/Screenshots".into(),
            filename_template: "%Y-%m-%d_%H-%M-%S".into(),
            format: ImageFormat::Png,
            jpeg_quality: 92,
            copy_after_save: true,
            show_toast: true,
            escape_always_cancels: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CaptureConfig {
    pub include_cursor: bool,
    pub window_snap: bool,
    pub loupe_enabled: bool,
    pub magnifier_zoom: u32,
}

impl Default for CaptureConfig {
    fn default() -> Self {
        Self {
            include_cursor: false,
            window_snap: true,
            loupe_enabled: true,
            magnifier_zoom: 10,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceConfig {
    pub theme: ThemeMode,
    pub veil_opacity: f32,
    pub default_color: String,
    pub default_stroke_width: f32,
    pub redact_mode: RedactMode,
    pub pixelate_block_px: u32,
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            theme: ThemeMode::System,
            veil_opacity: 0.48,
            default_color: "#e5484d".into(),
            default_stroke_width: 3.0,
            redact_mode: RedactMode::Pixelate,
            pixelate_block_px: 12,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub general: GeneralConfig,
    pub capture: CaptureConfig,
    pub appearance: AppearanceConfig,
}

impl Config {
    pub fn parse(input: &str) -> Result<Self, ConfigError> {
        let mut cfg: Config = toml::from_str(input)?;
        cfg.clamp();
        Ok(cfg)
    }

    pub fn render(&self) -> Result<String, ConfigError> {
        Ok(toml::to_string_pretty(self)?)
    }

    fn clamp(&mut self) {
        self.general.jpeg_quality = self.general.jpeg_quality.clamp(1, 100);
        self.capture.magnifier_zoom = self.capture.magnifier_zoom.clamp(4, 24);
        self.appearance.veil_opacity = self.appearance.veil_opacity.clamp(0.0, 0.92);
        self.appearance.default_stroke_width = self.appearance.default_stroke_width.clamp(1.0, 32.0);
        self.appearance.pixelate_block_px = self.appearance.pixelate_block_px.clamp(4, 64);
    }

    /// Resolve the default output path for a screenshot saved at `now`.
    pub fn next_save_path(&self, home: Option<&Path>, now: DateTime<Local>) -> PathBuf {
        let dir = expand_tilde(&self.general.save_dir, home);
        let stem = now.format(&self.general.filename_template).to_string();
        let ext = self.general.format.extension();
        dir.join(format!("{stem}.{ext}"))
    }
}

/// Expand leading `~` or `~/` using `home`.
pub fn expand_tilde(path: &str, home: Option<&Path>) -> PathBuf {
    if let Some(home) = home {
        if path == "~" {
            return home.to_path_buf();
        }
        if let Some(rest) = path.strip_prefix("~/") {
            return home.join(rest);
        }
    }
    PathBuf::from(path)
}

/// Standard config file path respecting `VEIL_CONFIG` and `XDG_CONFIG_HOME`.
pub fn config_path() -> PathBuf {
    if let Some(override_path) = std::env::var_os("VEIL_CONFIG").filter(|s| !s.is_empty()) {
        return PathBuf::from(override_path);
    }
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|s| !s.is_empty()) {
        return PathBuf::from(xdg).join("veil").join("config.toml");
    }
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    home.join(".config").join("veil").join("config.toml")
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn default_config_roundtrips_cleanly() {
        let cfg = Config::default();
        assert!(!cfg.general.escape_always_cancels);
        assert_eq!(cfg.appearance.veil_opacity, 0.48);
        let rendered = cfg.render().unwrap();
        let parsed = Config::parse(&rendered).unwrap();
        assert_eq!(parsed, cfg);
    }

    #[test]
    fn tilde_and_filename_template_expand() {
        let cfg = Config::default();
        let now = Local.with_ymd_and_hms(2026, 11, 27, 16, 45, 9).unwrap();
        let path = cfg.next_save_path(Some(Path::new("/home/friend")), now);
        assert_eq!(
            path,
            PathBuf::from("/home/friend/Pictures/Screenshots/2026-11-27_16-45-09.png")
        );
    }
}
