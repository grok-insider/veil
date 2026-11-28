//! Wayland clipboard writer with persistent ownership in `--oneshot` mode.
//!
//! Respects `VEIL_CLIPBOARD_MOCK=<file>` so tests never touch the user's real
//! Wayland clipboard.

use std::fs;
use std::io::Write;
use std::process::{Command, Stdio};

use crate::PlatformError;

/// Write arbitrary bytes with `mime` (e.g. `image/png` or `text/plain;charset=utf-8`)
/// to the Wayland clipboard.
///
/// Uses `wl-copy --type <mime>` with closed stdout/stderr so `wl-copy` forks
/// cleanly into a background offer server and keeps the data alive even if
/// `veil` exits immediately in `--oneshot` mode.
pub fn copy_bytes(mime: &str, bytes: &[u8]) -> Result<(), PlatformError> {
    if let Some(mock_path) = std::env::var_os("VEIL_CLIPBOARD_MOCK").filter(|s| !s.is_empty()) {
        fs::write(&mock_path, bytes)
            .map_err(|e| PlatformError::Clipboard(format!("mock write failed: {e}")))?;
        return Ok(());
    }

    let mut child = Command::new("wl-copy")
        .arg("--type")
        .arg(mime)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| PlatformError::Clipboard(format!("failed to spawn wl-copy: {e}")))?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(bytes)
            .map_err(|e| PlatformError::Clipboard(format!("failed writing to wl-copy: {e}")))?;
    }

    let status = child
        .wait()
        .map_err(|e| PlatformError::Clipboard(format!("wl-copy wait failed: {e}")))?;
    if !status.success() {
        return Err(PlatformError::Clipboard(format!(
            "wl-copy exited with status {status}"
        )));
    }
    Ok(())
}

pub fn copy_text(text: &str) -> Result<(), PlatformError> {
    copy_bytes("text/plain;charset=utf-8", text.as_bytes())
}

/// Read PNG image bytes from the Wayland clipboard (`wl-paste --type image/png`).
/// Respects `VEIL_CLIPBOARD_MOCK=<file>` for deterministic tests.
pub fn read_png() -> Result<Vec<u8>, PlatformError> {
    if let Some(mock_path) = std::env::var_os("VEIL_CLIPBOARD_MOCK").filter(|s| !s.is_empty()) {
        return fs::read(&mock_path)
            .map_err(|e| PlatformError::Clipboard(format!("mock read failed: {e}")));
    }
    let output = Command::new("wl-paste")
        .arg("--no-newline")
        .arg("--type")
        .arg("image/png")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| PlatformError::Clipboard(format!("failed to spawn wl-paste: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(PlatformError::Clipboard(format!(
            "clipboard has no PNG image ({})",
            stderr.trim()
        )));
    }
    if output.stdout.is_empty() {
        return Err(PlatformError::Clipboard("clipboard PNG is empty".into()));
    }
    Ok(output.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(unsafe_code)]
    fn mock_clipboard_writes_exact_bytes() {
        let tmp = std::env::temp_dir().join(format!("veil-clip-mock-{}", std::process::id()));
        let _ = fs::remove_file(&tmp);
        // SAFETY: isolated single-thread test env check.
        unsafe { std::env::set_var("VEIL_CLIPBOARD_MOCK", &tmp) };
        copy_text("#9CC4FF").unwrap();
        let got = fs::read_to_string(&tmp).unwrap();
        assert_eq!(got, "#9CC4FF");
        let _ = fs::remove_file(&tmp);
        unsafe { std::env::remove_var("VEIL_CLIPBOARD_MOCK") };
    }
}
