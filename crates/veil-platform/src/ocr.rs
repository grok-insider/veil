//! Opt-in OCR port (`Ctrl+O`).
//! Zero mandatory build dependencies: shells out to a configured local binary
//! (default `tesseract stdin stdout --psm 6`) piping PNG bytes on stdin.

use std::io::Write;
use std::process::{Command, Stdio};

use veil_core::OcrConfig;

use crate::PlatformError;

pub trait OcrPort {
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

        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(png_bytes)
                .map_err(|e| PlatformError::Ocr(format!("failed writing PNG to `{bin}`: {e}")))?;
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
}
