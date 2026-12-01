//! Lightweight persistence of the last captured region (`last-region.json`)
//! to power `veil capture --last` and the `L` quick-reselect shortcut.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use veil_core::PhysicalRect;

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastRegion {
    pub monitor_name: String,
    pub rect: PhysicalRect,
}

pub fn last_region_path() -> PathBuf {
    if let Some(xdg) = std::env::var_os("XDG_CACHE_HOME").filter(|s| !s.is_empty()) {
        return PathBuf::from(xdg).join("veil").join("last-region.json");
    }
    #[cfg(target_os = "windows")]
    if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|s| !s.is_empty()) {
        return PathBuf::from(local).join("veil").join("last-region.json");
    }
    let home = veil_core::config::user_home_dir().unwrap_or_else(std::env::temp_dir);
    home.join(".cache").join("veil").join("last-region.json")
}

pub fn load() -> Option<LastRegion> {
    let raw = fs::read_to_string(last_region_path()).ok()?;
    let parsed: LastRegion = serde_json::from_str(&raw).ok()?;
    (!parsed.rect.is_empty()).then_some(parsed)
}

pub fn save(region: &LastRegion) {
    if region.rect.is_empty() {
        return;
    }
    let path = last_region_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string(region) {
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = path.with_extension(format!("json.tmp-{}-{seq}", std::process::id()));
        if fs::write(&tmp, json).is_ok() {
            let renamed = match fs::rename(&tmp, &path) {
                Ok(()) => true,
                #[cfg(target_os = "windows")]
                Err(_) if path.exists() => {
                    let _ = fs::remove_file(&path);
                    fs::rename(&tmp, &path).is_ok()
                }
                Err(_) => false,
            };
            if !renamed {
                let _ = fs::remove_file(&tmp);
            }
        }
    }
}
