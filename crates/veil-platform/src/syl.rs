//! Quick integration with Syl (`syl ask` / `syl toggle-overlay`), sending a captured
//! PNG on disk so the user can ask Syl about any screenshot with one shortcut (`Ctrl+I`).

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::PlatformError;

/// Returns true when the `syl` executable is discoverable on `PATH`.
///
/// Checked in-process without spawning a child so Veil hides the Ask Syl button and
/// disables `Ctrl+I` cleanly on machines where Syl is not installed.
pub fn is_available() -> bool {
    std::env::var_os("PATH").is_some_and(|p| is_available_in(&p))
}

fn is_available_in(path_var: &OsStr) -> bool {
    std::env::split_paths(path_var).any(|dir| has_syl_binary(&dir))
}

fn has_syl_binary(dir: &Path) -> bool {
    #[cfg(windows)]
    {
        const CANDIDATES: &[&str] = &["syl.exe", "syl.cmd", "syl.bat", "syl"];
        CANDIDATES.iter().any(|name| dir.join(name).is_file())
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        let candidate = dir.join("syl");
        fs::metadata(&candidate)
            .is_ok_and(|meta| meta.is_file() && (meta.permissions().mode() & 0o111 != 0))
    }
}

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
        Err(e) => {
            let _ = fs::remove_file(&path);
            Err(PlatformError::Syl(format!(
                "failed to invoke `syl` (is syl on PATH?): {e}"
            )))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_syl_presence_in_path_dirs() {
        let dir = std::env::temp_dir().join(format!("veil-syl-detect-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let path_var = std::env::join_paths([&dir]).unwrap();
        assert!(!is_available_in(&path_var));

        #[cfg(windows)]
        let bin = dir.join("syl.exe");
        #[cfg(not(windows))]
        let bin = dir.join("syl");

        fs::write(&bin, b"stub").unwrap();
        #[cfg(not(windows))]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(&bin).unwrap().permissions();
            perms.set_mode(0o644);
            fs::set_permissions(&bin, perms).unwrap();
            assert!(!is_available_in(&path_var));

            let mut perms = fs::metadata(&bin).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&bin, perms).unwrap();
        }
        assert!(is_available_in(&path_var));

        let _ = fs::remove_dir_all(&dir);
    }
}
