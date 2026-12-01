//! Quick integration with Syl (`syl ask` / `syl toggle-overlay`), sending a captured
//! PNG on disk so the user can ask Syl about any screenshot with one shortcut (`Ctrl+I`).

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::PlatformError;

/// Save `png_bytes` to a temporary path, copy the image to clipboard, and invoke `syl`
/// (returning the saved path + optional Syl response snippet).
pub fn send_to_syl(png_bytes: &[u8], prompt: &str) -> Result<PathBuf, PlatformError> {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let path = std::env::temp_dir().join(format!("veil-syl-{ts}-{}.png", std::process::id()));
    fs::write(&path, png_bytes)
        .map_err(|e| PlatformError::Syl(format!("failed writing temp image: {e}")))?;

    // Open Syl's Spotlight overlay if available and pass the screenshot path via `syl ask` in background.
    let prompt_text = format!("{} {}", prompt.trim(), path.display());
    let mut ask_cmd = Command::new("syl");
    crate::hide_console(&mut ask_cmd);
    let spawned = ask_cmd
        .arg("ask")
        .arg(&prompt_text)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();

    match spawned {
        Ok(_) => {
            let mut toggle_cmd = Command::new("syl");
            crate::hide_console(&mut toggle_cmd);
            let _ = toggle_cmd
                .arg("toggle-overlay")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
            Ok(path)
        }
        Err(e) => Err(PlatformError::Syl(format!(
            "failed to invoke `syl` (is syl on PATH?): {e}"
        ))),
    }
}
