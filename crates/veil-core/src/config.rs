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

    pub const fn label(self) -> &'static str {
        match self {
            Self::Png => "PNG",
            Self::Webp => "WebP",
            Self::Jpeg => "JPEG",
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

impl ThemeMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Dark => "Dark",
            Self::Light => "Light",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RedactMode {
    #[default]
    Pixelate,
    Blur,
    Solid,
}

impl RedactMode {
    pub const fn toggled(self) -> Self {
        match self {
            Self::Pixelate => Self::Blur,
            Self::Blur => Self::Solid,
            Self::Solid => Self::Pixelate,
        }
    }

    pub const fn next(self) -> Self {
        self.toggled()
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Pixelate => "Pixelate",
            Self::Blur => "Blur",
            Self::Solid => "Black",
        }
    }
}

/// Curated Clean Frame presentation backdrop presets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FramePreset {
    #[default]
    Carbon,
    Stormlight,
    Verdigris,
    AmberDusk,
    Midnight,
    Rose,
    Paper,
    Ocean,
    Forest,
    None,
    Custom,
}

impl FramePreset {
    pub const ALL_BUILTINS: [FramePreset; 10] = [
        FramePreset::Carbon,
        FramePreset::Stormlight,
        FramePreset::Verdigris,
        FramePreset::AmberDusk,
        FramePreset::Midnight,
        FramePreset::Rose,
        FramePreset::Paper,
        FramePreset::Ocean,
        FramePreset::Forest,
        FramePreset::None,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Carbon => "Carbon",
            Self::Stormlight => "Storm",
            Self::Verdigris => "Mint",
            Self::AmberDusk => "Amber",
            Self::Midnight => "Night",
            Self::Rose => "Rose",
            Self::Paper => "Paper",
            Self::Ocean => "Ocean",
            Self::Forest => "Forest",
            Self::None => "Clear",
            Self::Custom => "Custom",
        }
    }

    /// Top-left and bottom-right gradient swatch RGB stops for UI previews & export.
    pub const fn swatch_rgb(self) -> ([u8; 3], [u8; 3]) {
        match self {
            Self::Carbon => ([24, 27, 34], [14, 16, 21]),
            Self::Stormlight => ([36, 56, 94], [17, 26, 46]),
            Self::Verdigris => ([22, 62, 50], [12, 31, 26]),
            Self::AmberDusk => ([74, 48, 22], [32, 20, 12]),
            Self::Midnight => ([28, 24, 52], [11, 11, 22]),
            Self::Rose => ([72, 30, 44], [30, 14, 22]),
            Self::Paper => ([244, 244, 246], [222, 225, 232]),
            Self::Ocean => ([20, 56, 74], [10, 26, 38]),
            Self::Forest => ([22, 46, 30], [11, 22, 16]),
            Self::None => ([34, 36, 42], [22, 24, 28]),
            Self::Custom => ([24, 27, 34], [24, 27, 34]),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExportScale {
    /// Export at native physical resolution (1:1 pixels).
    #[default]
    Native,
    /// Downscale HiDPI captures (`scale > 1.0`) to 1x logical dimensions.
    Logical1x,
    /// Export at 50% width/height.
    Half,
}

impl ExportScale {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Native => "Native",
            Self::Logical1x => "@1x",
            Self::Half => "50%",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Native => Self::Logical1x,
            Self::Logical1x => Self::Half,
            Self::Half => Self::Native,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AudioMode {
    None,
    #[default]
    System,
    Mic,
    Both,
}

impl AudioMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "Mute",
            Self::System => "System",
            Self::Mic => "Mic",
            Self::Both => "Sys+Mic",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::None => Self::System,
            Self::System => Self::Mic,
            Self::Mic => Self::Both,
            Self::Both => Self::None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralConfig {
    pub save_dir: String,
    pub filename_template: String,
    pub format: ImageFormat,
    pub jpeg_quality: u8,
    pub export_scale: ExportScale,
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
            export_scale: ExportScale::Native,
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
    pub blur_radius: u32,
    pub clean_frame: bool,
    pub clean_frame_padding: u32,
    pub clean_frame_preset: FramePreset,
    pub clean_frame_radius: u32,
    pub clean_frame_shadow: bool,
    pub clean_frame_custom_color: String,
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            theme: ThemeMode::System,
            veil_opacity: 0.48,
            default_color: "#e5484d".into(),
            default_stroke_width: 3.5,
            redact_mode: RedactMode::Pixelate,
            pixelate_block_px: 12,
            blur_radius: 10,
            clean_frame: false,
            clean_frame_padding: 32,
            clean_frame_preset: FramePreset::Carbon,
            clean_frame_radius: 8,
            clean_frame_shadow: true,
            clean_frame_custom_color: "#181b22".into(),
        }
    }
}

/// OCR engine selection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OcrEngine {
    #[default]
    Auto,
    System,
    Command,
}

impl OcrEngine {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::System => "System",
            Self::Command => "Command",
        }
    }
}

/// Offline OCR (`Ctrl+Shift+C` / `Ctrl+O`), enabled by default using system OCR on Windows
/// (`Windows.Media.Ocr`) or `tesseract` / custom command on Linux.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OcrConfig {
    pub enabled: bool,
    pub engine: OcrEngine,
    /// Optional language code override (e.g. `"eng+spa"` for Tesseract; empty = system default).
    pub language: String,
    /// Shell-free binary + args accepting PNG on stdin and writing UTF-8 text to stdout.
    pub command: String,
}

impl Default for OcrConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            engine: OcrEngine::Auto,
            language: String::new(),
            command: "tesseract stdin stdout --psm 6".into(),
        }
    }
}

/// Upload backend provider.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UploadProvider {
    /// Generic `curl` PUT/POST upload (default, backwards-compatible).
    #[default]
    Generic,
    /// Fabrials Cloud Share (`POST /v1/shares` on `ditox-sync` / Veil Cloud Share).
    FabrialsCloud,
}

impl UploadProvider {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Generic => "generic",
            Self::FabrialsCloud => "fabrials_cloud",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Generic => "Generic HTTP",
            Self::FabrialsCloud => "Fabrials Cloud",
        }
    }
}

/// Visibility & encryption mode for Veil Cloud Share uploads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ShareMode {
    /// Client-side XChaCha20-Poly1305 encryption; random 256-bit key stays in `#<base64url-key>` fragment.
    #[default]
    E2ee,
    /// Plaintext upload suitable for OpenGraph embeds and direct browser previews.
    Public,
}

impl ShareMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::E2ee => "e2ee",
            Self::Public => "public",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::E2ee => "E2EE",
            Self::Public => "Public",
        }
    }
}

/// Expiration policy for Veil Cloud Share links.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ShareExpiry {
    #[serde(rename = "24h")]
    Hours24,
    #[default]
    #[serde(rename = "7d")]
    Days7,
    #[serde(rename = "30d")]
    Days30,
    #[serde(rename = "burn_after_read")]
    BurnAfterRead,
}

impl ShareExpiry {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Hours24 => "24h",
            Self::Days7 => "7d",
            Self::Days30 => "30d",
            Self::BurnAfterRead => "burn_after_read",
        }
    }

    pub const fn ttl_secs(self) -> Option<u64> {
        match self {
            Self::Hours24 => Some(24 * 60 * 60),
            Self::Days7 => Some(7 * 24 * 60 * 60),
            Self::Days30 => Some(30 * 24 * 60 * 60),
            Self::BurnAfterRead => None,
        }
    }

    pub const fn is_burn_after_read(self) -> bool {
        matches!(self, Self::BurnAfterRead)
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Hours24 => "24 hours",
            Self::Days7 => "7 days",
            Self::Days30 => "30 days",
            Self::BurnAfterRead => "Burn after read",
        }
    }
}

/// Optional HTTP/S3 or Fabrials Cloud Share upload (`Ctrl+U`), disabled by default.
/// Credentials are read from `auth_header_env` at runtime, never stored in config.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UploadConfig {
    pub enabled: bool,
    /// Upload backend (`"generic"` for curl PUT/POST or `"fabrials_cloud"` for `POST /v1/shares`).
    pub provider: UploadProvider,
    /// Target URL (PUT with `{filename}` template, POST endpoint, or Fabrials Cloud base URL).
    pub endpoint: String,
    /// `"PUT"` or `"POST"` (used by `Generic` provider).
    pub method: String,
    /// Name of an environment variable holding the `Authorization` header value or Bearer token.
    pub auth_header_env: String,
    /// Base URL prefixed to the uploaded filename/share id when the endpoint returns no JSON URL.
    pub public_base_url: String,
    /// JSON field name to extract a URL from response body (e.g. `"url"`).
    pub response_url_field: String,
    /// Fabrials Cloud Share mode (`"e2ee"` or `"public"`).
    pub share_mode: ShareMode,
    /// Fabrials Cloud Share link expiry (`"24h"`, `"7d"`, `"30d"`, or `"burn_after_read"`).
    pub share_expiry: ShareExpiry,
}

impl Default for UploadConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            provider: UploadProvider::Generic,
            endpoint: String::new(),
            method: "PUT".into(),
            auth_header_env: "VEIL_UPLOAD_AUTH".into(),
            public_base_url: String::new(),
            response_url_field: "url".into(),
            share_mode: ShareMode::E2ee,
            share_expiry: ShareExpiry::Days7,
        }
    }
}

/// Optional integration with Ditox clipboard manager (`ditoxd` JSON-RPC socket).
/// When `ditoxd` is running, Veil pushes searchable OCR text and/or decoded QR payloads
/// as text siblings alongside copied screenshots without overwriting the clipboard.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DitoxConfig {
    /// Enable automatic sibling ingestion into a running `ditoxd` daemon (silent no-op if not running).
    pub enabled: bool,
    /// Automatically scan copied screenshots for QR codes and push decoded payloads to Ditox.
    pub ingest_qr_sibling: bool,
    /// Automatically run configured OCR command (when `[ocr] enabled = true`) and push extracted text to Ditox.
    pub ingest_ocr_sibling: bool,
}

impl Default for DitoxConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            ingest_qr_sibling: true,
            ingest_ocr_sibling: true,
        }
    }
}

/// Video & GIF screen recording configuration (`wf-recorder` + `ffmpeg`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecordConfig {
    pub save_dir: String,
    pub fps: u32,
    pub gif_fps: u32,
    pub audio: AudioMode,
    pub open_trim_after_record: bool,
}

impl Default for RecordConfig {
    fn default() -> Self {
        Self {
            save_dir: "~/Videos/Recordings".into(),
            fps: 60,
            gif_fps: 15,
            audio: AudioMode::System,
            open_trim_after_record: false,
        }
    }
}

/// Optional quick integration with Syl (`syl ask` / `syl toggle-overlay`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SylConfig {
    pub enabled: bool,
    pub prompt: String,
}

impl Default for SylConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            prompt: "Analyze this screenshot concisely:".into(),
        }
    }
}

/// Global desktop hotkeys (`RegisterHotKey` on Windows, compositor drop-in config via
/// `veil setup` / `veil settings` on Hyprland, Sway, and Niri).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HotkeysConfig {
    pub enabled: bool,
    /// Interactive region capture overlay.
    pub capture: String,
    /// Instant focused-monitor screenshot to clipboard.
    pub screen: String,
    /// Instant active window screenshot to clipboard.
    pub window: String,
    /// Pin current clipboard image as a floating pin.
    pub pin: String,
    /// Restore click-through (ghost) pins.
    pub restore_pins: String,
}

impl Default for HotkeysConfig {
    fn default() -> Self {
        #[cfg(target_os = "windows")]
        {
            Self {
                enabled: true,
                capture: "Alt+Shift+S".into(),
                screen: "Alt+Shift+F".into(),
                window: "Alt+Shift+W".into(),
                pin: "Alt+Shift+P".into(),
                restore_pins: "Alt+Shift+G".into(),
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            Self {
                enabled: true,
                capture: "Print".into(),
                screen: "Shift+Print".into(),
                window: "Ctrl+Print".into(),
                pin: "Super+Shift+P".into(),
                restore_pins: "Super+Shift+G".into(),
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub general: GeneralConfig,
    pub capture: CaptureConfig,
    pub appearance: AppearanceConfig,
    pub record: RecordConfig,
    pub hotkeys: HotkeysConfig,
    pub syl: SylConfig,
    pub ditox: DitoxConfig,
    pub ocr: OcrConfig,
    pub upload: UploadConfig,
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

    pub fn clamp(&mut self) {
        self.general.jpeg_quality = self.general.jpeg_quality.clamp(1, 100);
        self.capture.magnifier_zoom = self.capture.magnifier_zoom.clamp(4, 24);
        self.appearance.veil_opacity = self.appearance.veil_opacity.clamp(0.0, 0.92);
        self.appearance.default_stroke_width = self.appearance.default_stroke_width.clamp(1.0, 24.0);
        self.appearance.pixelate_block_px = self.appearance.pixelate_block_px.clamp(4, 64);
        self.appearance.blur_radius = self.appearance.blur_radius.clamp(2, 48);
        self.appearance.clean_frame_padding = self.appearance.clean_frame_padding.clamp(8, 128);
        self.appearance.clean_frame_radius = self.appearance.clean_frame_radius.clamp(0, 32);
        self.record.fps = self.record.fps.clamp(10, 120);
        self.record.gif_fps = self.record.gif_fps.clamp(5, 30);
    }

    /// Resolve the default output path for a screenshot saved at `now`.
    pub fn next_save_path(&self, home: Option<&Path>, now: DateTime<Local>) -> PathBuf {
        let dir = expand_tilde(&self.general.save_dir, home);
        let stem = now.format(&self.general.filename_template).to_string();
        let ext = self.general.format.extension();
        dir.join(format!("{stem}.{ext}"))
    }

    /// Resolve the default output path for a video/GIF recording saved at `now`.
    pub fn next_record_path(&self, home: Option<&Path>, now: DateTime<Local>, ext: &str) -> PathBuf {
        let dir = expand_tilde(&self.record.save_dir, home);
        let stem = now.format(&self.general.filename_template).to_string();
        dir.join(format!("{stem}.{ext}"))
    }
}

/// Cross-platform user home directory (`$HOME` on Unix, `%USERPROFILE%` on Windows).
pub fn user_home_dir() -> Option<PathBuf> {
    if let Some(home) = std::env::var_os("HOME").filter(|s| !s.is_empty()) {
        return Some(PathBuf::from(home));
    }
    if let Some(profile) = std::env::var_os("USERPROFILE").filter(|s| !s.is_empty()) {
        return Some(PathBuf::from(profile));
    }
    let drive = std::env::var_os("HOMEDRIVE").filter(|s| !s.is_empty())?;
    let path = std::env::var_os("HOMEPATH").filter(|s| !s.is_empty())?;
    let mut combined = drive;
    combined.push(path);
    Some(PathBuf::from(combined))
}

/// Expand leading `~`, `~/`, or `~\` using `home`.
pub fn expand_tilde(path: &str, home: Option<&Path>) -> PathBuf {
    if let Some(home) = home {
        if path == "~" {
            return home.to_path_buf();
        }
        if let Some(rest) = path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\")) {
            return home.join(rest);
        }
    }
    PathBuf::from(path)
}

/// Standard config file path respecting `VEIL_CONFIG`, `%APPDATA%` on Windows,
/// and `XDG_CONFIG_HOME` on Unix.
pub fn config_path() -> PathBuf {
    if let Some(override_path) = std::env::var_os("VEIL_CONFIG").filter(|s| !s.is_empty()) {
        return PathBuf::from(override_path);
    }
    #[cfg(target_os = "windows")]
    if let Some(appdata) = std::env::var_os("APPDATA").filter(|s| !s.is_empty()) {
        return PathBuf::from(appdata).join("veil").join("config.toml");
    }
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|s| !s.is_empty()) {
        return PathBuf::from(xdg).join("veil").join("config.toml");
    }
    let home = user_home_dir().unwrap_or_else(|| PathBuf::from("."));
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
        assert!(cfg.ocr.enabled);
        assert_eq!(cfg.ocr.engine, OcrEngine::Auto);
        assert!(!cfg.upload.enabled);
        assert_eq!(cfg.appearance.veil_opacity, 0.48);
        assert_eq!(cfg.appearance.clean_frame_preset, FramePreset::Carbon);
        assert_eq!(cfg.appearance.clean_frame_radius, 8);
        assert!(cfg.appearance.clean_frame_shadow);
        assert!(!cfg.record.open_trim_after_record);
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

    #[test]
    fn legacy_upload_config_parses_with_safe_defaults() {
        let legacy_toml = r#"
[upload]
enabled = true
endpoint = "https://uploads.example.com/{filename}"
method = "PUT"
auth_header_env = "MY_TOKEN"
public_base_url = "https://cdn.example.com"
response_url_field = "url"
"#;
        let cfg = Config::parse(legacy_toml).unwrap();
        assert!(cfg.upload.enabled);
        assert_eq!(cfg.upload.provider, UploadProvider::Generic);
        assert_eq!(cfg.upload.share_mode, ShareMode::E2ee);
        assert_eq!(cfg.upload.share_expiry, ShareExpiry::Days7);
        assert!(cfg.ditox.enabled);
        assert!(cfg.ditox.ingest_qr_sibling);
        assert!(cfg.ditox.ingest_ocr_sibling);
    }

    #[test]
    fn fabrials_cloud_upload_and_ditox_config_roundtrip() {
        let input = r#"
[ditox]
enabled = true
ingest_qr_sibling = true
ingest_ocr_sibling = false

[upload]
enabled = true
provider = "fabrials_cloud"
endpoint = "https://share.fabrials.com"
auth_header_env = "FABRIALS_TOKEN"
share_mode = "public"
share_expiry = "burn_after_read"
"#;
        let cfg = Config::parse(input).unwrap();
        assert_eq!(cfg.upload.provider, UploadProvider::FabrialsCloud);
        assert_eq!(cfg.upload.share_mode, ShareMode::Public);
        assert_eq!(cfg.upload.share_expiry, ShareExpiry::BurnAfterRead);
        assert!(cfg.upload.share_expiry.is_burn_after_read());
        assert_eq!(cfg.upload.share_expiry.ttl_secs(), None);
        assert!(!cfg.ditox.ingest_ocr_sibling);

        let rendered = cfg.render().unwrap();
        let reparsed = Config::parse(&rendered).unwrap();
        assert_eq!(reparsed, cfg);

        for (raw, expected) in [
            ("24h", ShareExpiry::Hours24),
            ("7d", ShareExpiry::Days7),
            ("30d", ShareExpiry::Days30),
            ("burn_after_read", ShareExpiry::BurnAfterRead),
        ] {
            let parsed = Config::parse(&format!("[upload]\nshare_expiry = \"{raw}\"\n")).unwrap();
            assert_eq!(parsed.upload.share_expiry, expected);
            assert_eq!(expected.as_str(), raw);
        }
    }
}
