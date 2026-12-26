//! Minimal, human-readable TOML configuration (`~/.config/veil/config.toml`).

use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::command_line::CommandLine;
use crate::document::CleanFrameStyle;
use crate::filename::render_template;
use crate::folders::Folders;
use crate::pixel::Rgba8;
use crate::shortcut::Shortcut;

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
    /// The format a file of that name is expected to be in, when its extension says so.
    pub fn from_path(path: &Path) -> Option<Self> {
        let extension = path.extension()?.to_str()?.to_ascii_lowercase();
        match extension.as_str() {
            "png" => Some(Self::Png),
            "webp" => Some(Self::Webp),
            "jpg" | "jpeg" => Some(Self::Jpeg),
            _ => None,
        }
    }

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
    /// Whether it asks for dark colours. `None` to go with the system.
    pub const fn dark(self) -> Option<bool> {
        match self {
            Self::System => None,
            Self::Dark => Some(true),
            Self::Light => Some(false),
        }
    }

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

/// What turns the picture of a recording into video.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RecordEncoder {
    /// The graphics card where it can, which takes far less, and the processor otherwise.
    #[default]
    Auto,
    Software,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralConfig {
    /// Empty for `Screenshots` in the pictures folder of the system.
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

impl GeneralConfig {
    pub const JPEG_QUALITY: RangeInclusive<u8> = 1..=100;
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            save_dir: String::new(),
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

/// What happens once a region is chosen in the overlay.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnRelease {
    /// Stay open to annotate it.
    #[default]
    Edit,
    Copy,
    /// Save it in the save folder, and copy it too when `copy_after_save` is on.
    Save,
}

impl OnRelease {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Edit => "Annotate",
            Self::Copy => "Copy",
            Self::Save => "Save",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CaptureConfig {
    pub include_cursor: bool,
    pub window_snap: bool,
    pub on_release: OnRelease,
    /// Start each capture with the colour and sizes used in the last one.
    pub remember_tools: bool,
    pub loupe_enabled: bool,
    /// How many times as large as it is the loupe shows a pixel.
    pub magnifier_zoom: u32,
}

impl CaptureConfig {
    pub const MAGNIFIER_ZOOM: RangeInclusive<u32> = 4..=24;
}

impl Default for CaptureConfig {
    fn default() -> Self {
        Self {
            include_cursor: false,
            window_snap: true,
            on_release: OnRelease::Edit,
            remember_tools: true,
            loupe_enabled: true,
            magnifier_zoom: 12,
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
    /// The colour it runs into. Empty for one that is a little darker.
    pub clean_frame_custom_color_to: String,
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
            clean_frame_custom_color_to: String::new(),
        }
    }
}

impl AppearanceConfig {
    pub const CLEAN_FRAME_PADDING: RangeInclusive<u32> = 8..=128;
    pub const CLEAN_FRAME_RADIUS: RangeInclusive<u32> = 0..=32;

    /// The look of the frame put around a capture.
    pub fn clean_frame_style(&self) -> CleanFrameStyle {
        let usual = CleanFrameStyle::default();
        CleanFrameStyle {
            preset: self.clean_frame_preset,
            custom_color: Rgba8::from_hex(&self.clean_frame_custom_color)
                .unwrap_or(usual.custom_color),
            custom_color_to: Rgba8::from_hex(&self.clean_frame_custom_color_to),
            padding: self.clean_frame_padding,
            corner_radius: self.clean_frame_radius,
            shadow: self.clean_frame_shadow,
        }
    }
}

/// What can have a program run after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CaptureEvent {
    /// An image was copied and not saved.
    Copy,
    Save,
    /// A recording was saved.
    Record,
}

impl CaptureEvent {
    pub const ALL: [Self; 3] = [Self::Copy, Self::Save, Self::Record];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Copy => "Copy",
            Self::Save => "Save",
            Self::Record => "Record",
        }
    }
}

/// A program to be run with every capture.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AfterCaptureConfig {
    /// `{file}` stands for the path of the capture, which goes last when that is not in it. What
    /// was only copied is in a file for as long as the program runs.
    pub command: CommandLine,
    pub on: Vec<CaptureEvent>,
    /// How long it may take. With 0 it is not waited for, as a program with a window has to be.
    pub timeout_secs: u64,
    /// Copy the first link it writes out.
    pub copy_link: bool,
}

impl AfterCaptureConfig {
    pub const TIMEOUT_SECS: RangeInclusive<u64> = 0..=600;
}

impl Default for AfterCaptureConfig {
    fn default() -> Self {
        Self {
            command: CommandLine::default(),
            on: vec![CaptureEvent::Save],
            timeout_secs: 30,
            copy_link: true,
        }
    }
}

/// What reads text in a picture. Nothing of it leaves the computer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OcrEngine {
    /// What there is: the engine of the system, or else the command.
    #[default]
    Auto,
    /// The one Windows has, and tesseract elsewhere.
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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OcrConfig {
    pub enabled: bool,
    pub engine: OcrEngine,
    /// Codes such as `eng+spa`. Empty for the usual one of the engine.
    pub language: String,
    /// It gets a PNG to read, and writes the text out.
    pub command: CommandLine,
}

impl Default for OcrConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            engine: OcrEngine::Auto,
            language: String::new(),
            command: CommandLine::Line("tesseract stdin stdout --psm 6".into()),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UploadProvider {
    /// Any server that takes an image over HTTP.
    #[default]
    Generic,
    FabrialsCloud,
}

impl UploadProvider {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Generic => "Any server",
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

    pub const fn label(self) -> &'static str {
        match self {
            Self::Hours24 => "24 hours",
            Self::Days7 => "7 days",
            Self::Days30 => "30 days",
            Self::BurnAfterRead => "Burn after read",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum UploadMethod {
    /// Put the image at the address itself.
    #[default]
    #[serde(alias = "put")]
    Put,
    /// Give it to a service that answers where it is.
    #[serde(alias = "post")]
    Post,
}

impl UploadMethod {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Put => "PUT",
            Self::Post => "POST",
        }
    }
}

/// Uploading a capture and copying its link, which nothing does until it is set up. What is secret
/// is read from the environment and never written here.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UploadConfig {
    pub enabled: bool,
    pub provider: UploadProvider,
    /// Where to upload to, with `{filename}` where the name of the image goes. For Fabrials Cloud,
    /// the address of the service.
    pub endpoint: String,
    pub method: UploadMethod,
    /// The field of a form to send the image in, which is always a POST. Empty to send nothing but
    /// the image.
    pub form_field: String,
    /// More headers, such as `X-Api-Key: $SHARE_KEY`, with `$NAME` from the environment.
    pub headers: Vec<String>,
    /// The environment variable with what goes in the `Authorization` header, when it needs one.
    pub auth_header_env: String,
    /// What goes before the name of the image to make its link, when the answer has none.
    pub public_base_url: String,
    /// Where the link is in an answer in JSON, such as `url` or `files.0.url`.
    pub response_url_field: String,
    /// Whether Fabrials Cloud can see what it stores.
    pub share_mode: ShareMode,
    /// How long Fabrials Cloud keeps it.
    pub share_expiry: ShareExpiry,
}

impl Default for UploadConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            provider: UploadProvider::Generic,
            endpoint: String::new(),
            method: UploadMethod::Put,
            form_field: String::new(),
            headers: Vec::new(),
            auth_header_env: String::new(),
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

/// Recording the screen, as a video or as a GIF.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecordConfig {
    /// Empty for `Recordings` in the videos folder of the system.
    pub save_dir: String,
    pub fps: u32,
    pub gif_fps: u32,
    pub audio: AudioMode,
    pub encoder: RecordEncoder,
    /// Seconds counted down on screen before a recording begins. None at 0.
    pub countdown_secs: u32,
    pub open_trim_after_record: bool,
}

impl RecordConfig {
    pub const FPS: RangeInclusive<u32> = 10..=120;
    pub const GIF_FPS: RangeInclusive<u32> = 5..=30;
    pub const COUNTDOWN_SECS: RangeInclusive<u32> = 0..=60;
}

impl Default for RecordConfig {
    fn default() -> Self {
        Self {
            save_dir: String::new(),
            fps: 60,
            gif_fps: 15,
            audio: AudioMode::System,
            encoder: RecordEncoder::Auto,
            countdown_secs: 0,
            open_trim_after_record: false,
        }
    }
}

/// The shortcuts of the whole desktop. Veil takes them itself on Windows, and elsewhere writes them
/// to the configuration of the compositor.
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

/// What a shortcut of the whole desktop does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HotkeyAction {
    Region,
    Screen,
    Window,
    Pin,
    RestorePins,
}

impl HotkeyAction {
    pub const ALL: [Self; 5] = [
        Self::Region,
        Self::Screen,
        Self::Window,
        Self::Pin,
        Self::RestorePins,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Region => "Region",
            Self::Screen => "Screen",
            Self::Window => "Window",
            Self::Pin => "Pin",
            Self::RestorePins => "Restore pins",
        }
    }

    /// The command that does the same.
    pub const fn command(self) -> &'static str {
        match self {
            Self::Region => "veil",
            Self::Screen => "veil capture --screen",
            Self::Window => "veil capture --window",
            Self::Pin => "veil pin --clipboard",
            Self::RestorePins => "veil pin --restore",
        }
    }
}

impl HotkeysConfig {
    pub const fn text(&self, action: HotkeyAction) -> &String {
        match action {
            HotkeyAction::Region => &self.capture,
            HotkeyAction::Screen => &self.screen,
            HotkeyAction::Window => &self.window,
            HotkeyAction::Pin => &self.pin,
            HotkeyAction::RestorePins => &self.restore_pins,
        }
    }

    pub const fn text_mut(&mut self, action: HotkeyAction) -> &mut String {
        match action {
            HotkeyAction::Region => &mut self.capture,
            HotkeyAction::Screen => &mut self.screen,
            HotkeyAction::Window => &mut self.window,
            HotkeyAction::Pin => &mut self.pin,
            HotkeyAction::RestorePins => &mut self.restore_pins,
        }
    }

    /// The shortcut of every action, `None` for one that has none, or what is wrong with it.
    pub fn read(&self) -> Vec<(HotkeyAction, Result<Option<Shortcut>, String>)> {
        let mut read: Vec<(HotkeyAction, Result<Option<Shortcut>, String>)> = Vec::new();
        for action in HotkeyAction::ALL {
            let mut found = Shortcut::parse(self.text(action)).map_err(|err| err.to_string());
            let same = |(_, other): &&(_, _)| matches!(found, Ok(Some(_))) && *other == found;
            if let Some((other, _)) = read.iter().find(same) {
                found = Err(format!("{} has it already", other.label()));
            }
            read.push((action, found));
        }
        read
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub general: GeneralConfig,
    pub capture: CaptureConfig,
    pub after_capture: AfterCaptureConfig,
    pub appearance: AppearanceConfig,
    pub record: RecordConfig,
    pub hotkeys: HotkeysConfig,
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

    /// Bring every number into the range the rest of the program can work with.
    pub fn clamp(&mut self) {
        // `clamp` lets NaN through.
        let defaults = AppearanceConfig::default();
        if !self.appearance.veil_opacity.is_finite() {
            self.appearance.veil_opacity = defaults.veil_opacity;
        }
        if !self.appearance.default_stroke_width.is_finite() {
            self.appearance.default_stroke_width = defaults.default_stroke_width;
        }
        keep_within(&mut self.general.jpeg_quality, GeneralConfig::JPEG_QUALITY);
        keep_within(
            &mut self.after_capture.timeout_secs,
            AfterCaptureConfig::TIMEOUT_SECS,
        );
        keep_within(
            &mut self.capture.magnifier_zoom,
            CaptureConfig::MAGNIFIER_ZOOM,
        );
        self.appearance.veil_opacity = self.appearance.veil_opacity.clamp(0.0, 0.92);
        self.appearance.default_stroke_width =
            self.appearance.default_stroke_width.clamp(1.0, 24.0);
        self.appearance.pixelate_block_px = self.appearance.pixelate_block_px.clamp(4, 64);
        self.appearance.blur_radius = self.appearance.blur_radius.clamp(2, 48);
        keep_within(
            &mut self.appearance.clean_frame_padding,
            AppearanceConfig::CLEAN_FRAME_PADDING,
        );
        keep_within(
            &mut self.appearance.clean_frame_radius,
            AppearanceConfig::CLEAN_FRAME_RADIUS,
        );
        keep_within(&mut self.record.fps, RecordConfig::FPS);
        keep_within(&mut self.record.gif_fps, RecordConfig::GIF_FPS);
        keep_within(
            &mut self.record.countdown_secs,
            RecordConfig::COUNTDOWN_SECS,
        );
    }

    /// Where a capture made at `now` goes.
    pub fn next_save_path(
        &self,
        folders: &Folders,
        now: DateTime<Local>,
        format: ImageFormat,
    ) -> PathBuf {
        let name = render_template(&self.general.filename_template, now);
        let folder = folders.for_captures(&self.general.save_dir);
        with_extension(folder.join(name), format.extension())
    }

    /// Where a recording that begins at `now` goes.
    pub fn next_record_path(&self, folders: &Folders, now: DateTime<Local>, ext: &str) -> PathBuf {
        let name = render_template(&self.general.filename_template, now);
        let folder = folders.for_recordings(&self.record.save_dir);
        with_extension(folder.join(name), ext)
    }
}

fn keep_within<T: Copy + Ord>(value: &mut T, range: RangeInclusive<T>) {
    *value = (*value).clamp(*range.start(), *range.end());
}

/// Append `ext` to a name that may itself contain dots.
fn with_extension(path: PathBuf, ext: &str) -> PathBuf {
    let mut name = path.into_os_string();
    name.push(".");
    name.push(ext);
    PathBuf::from(name)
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
    fn a_shortcut_that_is_none_or_is_taken_says_so() {
        let read = |hotkeys: &HotkeysConfig| -> Vec<String> {
            let told = |found| match found {
                Ok(None) => "none".into(),
                Ok(Some(shortcut)) => Shortcut::to_string(&shortcut),
                Err(problem) => problem,
            };
            hotkeys
                .read()
                .into_iter()
                .map(|(_, found)| told(found))
                .collect()
        };
        let hotkeys = HotkeysConfig {
            capture: "Ctrl+Shift+F9".into(),
            screen: "shift + ctrl + f9".into(),
            window: String::new(),
            pin: "Ctrl+Alt+Hyper".into(),
            restore_pins: String::new(),
            ..HotkeysConfig::default()
        };
        assert_eq!(
            read(&hotkeys),
            [
                "Ctrl+Shift+F9",
                "Region has it already",
                "none",
                "there is no key called “Hyper”",
                "none",
            ]
        );
        let own = HotkeysConfig::default();
        assert!(
            own.read()
                .iter()
                .all(|(_, found)| matches!(found, Ok(Some(_))))
        );
    }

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
    fn how_to_record_is_read_and_kept_within_reason() {
        let read = |text: &str| Config::parse(&format!("[record]\n{text}")).unwrap().record;
        assert_eq!(read(""), RecordConfig::default());
        assert_eq!(
            read("encoder = \"software\"").encoder,
            RecordEncoder::Software
        );
        assert_eq!(read("countdown_secs = 3").countdown_secs, 3);
        assert_eq!(read("countdown_secs = 5000").countdown_secs, 60);
    }

    #[test]
    fn captures_and_recordings_go_to_their_folders() {
        let mut config = Config::default();
        config.general.save_dir = "~/shots".into();
        let folders = Folders::of("/home/friend".into());
        let now = Local.with_ymd_and_hms(2026, 11, 27, 16, 45, 9).unwrap();
        assert_eq!(
            config.next_save_path(&folders, now, ImageFormat::Jpeg),
            Path::new("/home/friend/shots/2026-11-27_16-45-09.jpg")
        );
        assert_eq!(
            config.next_record_path(&folders, now, "mp4"),
            Path::new("/home/friend/Videos/Recordings/2026-11-27_16-45-09.mp4")
        );
    }

    #[test]
    fn a_command_is_a_line_or_a_list() {
        let command = |written: &str| {
            let text = format!("[after_capture]\ncommand = {written}\non = [\"copy\", \"record\"]");
            let config = Config::parse(&text).unwrap();
            assert_eq!(Config::parse(&config.render().unwrap()).unwrap(), config);
            config.after_capture
        };
        let line = command("\"share '{file}'\"");
        assert_eq!(line.on, [CaptureEvent::Copy, CaptureEvent::Record]);
        assert_eq!(line.command, CommandLine::Line("share '{file}'".into()));
        assert_eq!(
            command("[\"share\", \"{file}\"]").command.words(),
            line.command.words()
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
