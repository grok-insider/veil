//! Offline OCR adapter (`Ctrl+Shift+C` / `Ctrl+O` / Ditox sibling text).
//!
//! Engines:
//! - Windows: native WinRT `Windows.Media.Ocr` (offline OS OCR).
//! - Linux / fallback: `tesseract` CLI via temporary PNG + language config, or
//!   arbitrary user-configured `OcrEngine::Command` piping PNG bytes on stdin.

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use veil_core::{OcrConfig, OcrEngine};

use crate::PlatformError;

static TMP_OCR_SEQ: AtomicU64 = AtomicU64::new(0);

pub trait OcrPort: Send + Sync {
    fn extract_text(&self, png_bytes: &[u8]) -> Result<String, PlatformError>;
}

pub struct CommandOcr {
    command: String,
}

impl CommandOcr {
    pub fn from_config(cfg: &OcrConfig) -> Self {
        Self {
            command: cfg.command.clone(),
        }
    }
}

impl OcrPort for CommandOcr {
    fn extract_text(&self, png_bytes: &[u8]) -> Result<String, PlatformError> {
        let parts: Vec<&str> = self.command.split_whitespace().collect();
        let Some((bin, args)) = parts.split_first() else {
            return Err(PlatformError::Ocr("empty OCR command in config".into()));
        };
        let mut cmd = Command::new(bin);
        crate::hide_console(&mut cmd);
        let mut child = cmd
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| {
                PlatformError::Ocr(format!("failed to launch `{bin}` (is tesseract installed?): {e}"))
            })?;

        if let Some(mut stdin) = child.stdin.take()
            && let Err(e) = stdin.write_all(png_bytes)
            && e.kind() != std::io::ErrorKind::BrokenPipe
        {
            return Err(PlatformError::Ocr(format!(
                "failed writing PNG to `{bin}`: {e}"
            )));
        }
        let output = child
            .wait_with_output()
            .map_err(|e| PlatformError::Ocr(format!("waiting for `{bin}` failed: {e}")))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(PlatformError::Ocr(format!(
                "`{bin}` failed ({}): {}",
                output.status,
                stderr.trim()
            )));
        }
        let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if text.is_empty() {
            return Err(PlatformError::Ocr("no text recognized".into()));
        }
        Ok(text)
    }
}

pub struct TesseractOcr {
    language: String,
}

impl TesseractOcr {
    pub fn new(language: impl Into<String>) -> Self {
        Self {
            language: language.into().trim().to_string(),
        }
    }

    pub fn is_available() -> bool {
        find_in_path("tesseract")
    }

    fn run_tesseract(
        img_path: &PathBuf,
        lang: Option<&str>,
    ) -> Result<std::process::Output, PlatformError> {
        let mut cmd = Command::new("tesseract");
        crate::hide_console(&mut cmd);
        cmd.arg(img_path).arg("stdout");
        if let Some(l) = lang.filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("auto")) {
            cmd.arg("-l").arg(l);
        }
        cmd.arg("--psm").arg("3");
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| {
                PlatformError::Ocr(format!("failed to launch `tesseract`: {e}"))
            })
    }
}

struct TempFileGuard(PathBuf);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

impl OcrPort for TesseractOcr {
    fn extract_text(&self, png_bytes: &[u8]) -> Result<String, PlatformError> {
        let seq = TMP_OCR_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = std::env::temp_dir().join(format!("veil-ocr-{}-{seq}.png", std::process::id()));
        fs::write(&tmp, png_bytes)
            .map_err(|e| PlatformError::Ocr(format!("failed writing temp OCR PNG: {e}")))?;
        let _guard = TempFileGuard(tmp.clone());

        let lang_opt = (!self.language.is_empty() && !self.language.eq_ignore_ascii_case("auto"))
            .then_some(self.language.as_str());
        let mut output = Self::run_tesseract(&tmp, lang_opt)?;
        if !output.status.success() && lang_opt.is_some() {
            let stderr = String::from_utf8_lossy(&output.stderr).to_lowercase();
            if stderr.contains("traineddata")
                || stderr.contains("failed loading language")
                || stderr.contains("error opening data file")
            {
                output = Self::run_tesseract(&tmp, None)?;
            }
        }
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(PlatformError::Ocr(format!(
                "tesseract failed ({}): {}",
                output.status,
                stderr.trim()
            )));
        }
        let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if text.is_empty() {
            return Err(PlatformError::Ocr("no text recognized".into()));
        }
        Ok(text)
    }
}

#[cfg(target_os = "windows")]
pub struct WindowsMediaOcr {
    language: String,
}

#[cfg(target_os = "windows")]
impl WindowsMediaOcr {
    pub fn new(language: impl Into<String>) -> Self {
        Self {
            language: language.into().trim().to_string(),
        }
    }

    pub fn is_available() -> bool {
        use windows::Media::Ocr::OcrEngine as WinOcrEngine;
        WinOcrEngine::TryCreateFromUserProfileLanguages().is_ok()
    }
}

#[cfg(target_os = "windows")]
impl OcrPort for WindowsMediaOcr {
    fn extract_text(&self, png_bytes: &[u8]) -> Result<String, PlatformError> {
        use windows::Globalization::Language;
        use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
        use windows::Media::Ocr::OcrEngine as WinOcrEngine;
        use windows::Storage::Streams::DataWriter;
        use windows::core::HSTRING;

        let rgba_img = image::load_from_memory(png_bytes)
            .map_err(|e| PlatformError::Ocr(format!("OCR PNG decode failed: {e}")))?
            .to_rgba8();
        let w = rgba_img.width() as i32;
        let h = rgba_img.height() as i32;
        if w <= 0 || h <= 0 {
            return Err(PlatformError::Ocr("empty image for OCR".into()));
        }

        let writer = DataWriter::new()
            .map_err(|e| PlatformError::Ocr(format!("DataWriter init failed: {e}")))?;
        writer
            .WriteBytes(rgba_img.as_raw())
            .map_err(|e| PlatformError::Ocr(format!("DataWriter write failed: {e}")))?;
        let ibuf = writer
            .DetachBuffer()
            .map_err(|e| PlatformError::Ocr(format!("DataWriter buffer failed: {e}")))?;

        let raw_bmp = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(
            &ibuf,
            BitmapPixelFormat::Rgba8,
            w,
            h,
            BitmapAlphaMode::Straight,
        )
        .map_err(|e| PlatformError::Ocr(format!("SoftwareBitmap failed: {e}")))?;

        let engine = if !self.language.is_empty() && !self.language.eq_ignore_ascii_case("auto") {
            let tag = normalize_winrt_lang_tag(&self.language);
            Language::CreateLanguage(&HSTRING::from(tag))
                .ok()
                .and_then(|lang| WinOcrEngine::TryCreateFromLanguage(&lang).ok())
                .or_else(|| WinOcrEngine::TryCreateFromUserProfileLanguages().ok())
        } else {
            WinOcrEngine::TryCreateFromUserProfileLanguages().ok()
        }
        .ok_or_else(|| {
            PlatformError::Ocr("Windows Media OCR has no installed language pack".into())
        })?;

        let result = engine
            .RecognizeAsync(&raw_bmp)
            .map_err(|e| PlatformError::Ocr(format!("RecognizeAsync failed: {e}")))?
            .join()
            .map_err(|e| PlatformError::Ocr(format!("OCR recognition failed: {e}")))?;
        let lines = result
            .Lines()
            .map_err(|e| PlatformError::Ocr(format!("OCR lines read failed: {e}")))?;
        let mut out = Vec::new();
        for line in lines {
            if let Ok(txt) = line.Text() {
                let s = txt.to_string_lossy();
                let t = s.trim();
                if !t.is_empty() {
                    out.push(t.to_string());
                }
            }
        }
        let joined = out.join("\n").trim().to_string();
        if joined.is_empty() {
            return Err(PlatformError::Ocr("no text recognized".into()));
        }
        Ok(joined)
    }
}

#[cfg(target_os = "windows")]
fn normalize_winrt_lang_tag(lang: &str) -> &str {
    match lang.to_ascii_lowercase().as_str() {
        "eng" | "en" => "en-US",
        "spa" | "es" => "es-ES",
        "fra" | "fr" => "fr-FR",
        "deu" | "de" => "de-DE",
        "ita" | "it" => "it-IT",
        "por" | "pt" => "pt-BR",
        "jpn" | "ja" => "ja-JP",
        "kor" | "ko" => "ko-KR",
        "chi_sim" | "zh" | "zh-cn" => "zh-Hans-CN",
        _ => lang,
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
    false
}

fn find_command_binary_in_path(command: &str) -> bool {
    let Some(bin) = command.split_whitespace().next() else {
        return false;
    };
    find_in_path(bin)
}

/// Construct an active [`OcrPort`] matching `cfg` if enabled and resolvable.
pub fn ocr_from_config(cfg: &OcrConfig) -> Option<Box<dyn OcrPort>> {
    if !cfg.enabled {
        return None;
    }
    match cfg.engine {
        OcrEngine::Command => Some(Box::new(CommandOcr::from_config(cfg))),
        OcrEngine::System => {
            #[cfg(target_os = "windows")]
            {
                Some(Box::new(WindowsMediaOcr::new(&cfg.language)))
            }
            #[cfg(not(target_os = "windows"))]
            {
                TesseractOcr::is_available()
                    .then(|| Box::new(TesseractOcr::new(&cfg.language)) as Box<dyn OcrPort>)
            }
        }
        OcrEngine::Auto => {
            #[cfg(target_os = "windows")]
            {
                if WindowsMediaOcr::is_available() {
                    return Some(Box::new(WindowsMediaOcr::new(&cfg.language)));
                }
            }
            if TesseractOcr::is_available() {
                return Some(Box::new(TesseractOcr::new(&cfg.language)));
            }
            if find_command_binary_in_path(&cfg.command) {
                return Some(Box::new(CommandOcr::from_config(cfg)));
            }
            None
        }
    }
}

/// Returns `true` when automatic background OCR (e.g. Ditox sibling indexing) can run cleanly.
pub fn is_ocr_available(cfg: &OcrConfig) -> bool {
    if !cfg.enabled {
        return false;
    }
    match cfg.engine {
        OcrEngine::Command => find_command_binary_in_path(&cfg.command),
        OcrEngine::System => {
            #[cfg(target_os = "windows")]
            {
                WindowsMediaOcr::is_available()
            }
            #[cfg(not(target_os = "windows"))]
            {
                TesseractOcr::is_available()
            }
        }
        OcrEngine::Auto => ocr_from_config(cfg).is_some(),
    }
}

pub fn ocr_unavailable_hint(cfg: &OcrConfig) -> String {
    if !cfg.enabled {
        return "OCR is disabled in Settings → OCR.".into();
    }
    #[cfg(target_os = "windows")]
    {
        "No OCR engine found. Enable a Windows OCR language pack or install Tesseract.".into()
    }
    #[cfg(not(target_os = "windows"))]
    {
        "No OCR engine found. Install `tesseract` or configure an OCR command in Settings.".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_ocr_reads_stdout_cleanly() {
        #[cfg(windows)]
        let cmd = "findstr ^";
        #[cfg(not(windows))]
        let cmd = "cat";
        let ocr = CommandOcr {
            command: cmd.into(),
        };
        let text = ocr.extract_text(b"  hello veil  \n").unwrap();
        assert_eq!(text, "hello veil");
    }

    #[test]
    fn ocr_config_routing_and_hints_behave_deterministically() {
        let mut cfg = OcrConfig {
            enabled: false,
            engine: OcrEngine::Auto,
            language: "eng".into(),
            command: "tesseract stdin stdout --psm 6".into(),
        };
        assert!(ocr_from_config(&cfg).is_none());
        assert!(!is_ocr_available(&cfg));
        assert!(ocr_unavailable_hint(&cfg).contains("disabled"));

        cfg.enabled = true;
        cfg.engine = OcrEngine::Command;
        #[cfg(not(windows))]
        {
            cfg.command = "veil-nonexistent-ocr-bin-xyz".into();
            assert!(!is_ocr_available(&cfg));
            assert!(ocr_from_config(&cfg).is_some());
        }
    }

    #[test]
    fn tesseract_ocr_recognizes_synthetic_png_if_installed() {
        if !TesseractOcr::is_available() {
            return;
        }
        // Render crisp axis-aligned sans-serif 5x7 glyphs for "FILE" (no diagonals/serifs).
        const FONT: [[u8; 7]; 4] = [
            [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000], // F
            [0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100], // I
            [0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111], // L
            [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111], // E
        ];
        let scale = 6u32;
        let w = 320u32;
        let h = 100u32;
        let mut img = image::RgbaImage::from_pixel(w, h, image::Rgba([255, 255, 255, 255]));
        for (gi, rows) in FONT.iter().enumerate() {
            let ox = 48 + (gi as u32) * 44;
            let oy = 28u32;
            for (row, &bits) in rows.iter().enumerate() {
                for col in 0..5u32 {
                    if (bits >> (4 - col)) & 1 == 1 {
                        for dy in 0..scale {
                            for dx in 0..scale {
                                img.put_pixel(
                                    ox + col * scale + dx,
                                    oy + (row as u32) * scale + dy,
                                    image::Rgba([10, 10, 10, 255]),
                                );
                            }
                        }
                    }
                }
            }
        }
        let mut png = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let ocr = TesseractOcr::new("eng");
        let text = ocr.extract_text(&png).unwrap();
        assert!(
            text.to_ascii_uppercase().contains("FILE"),
            "unexpected OCR text: {text:?}"
        );
    }
}
