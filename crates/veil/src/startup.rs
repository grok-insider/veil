//! Early startup tuning before any GPU or worker thread starts:
//! select only the active DRM Vulkan driver (avoiding loading unused ICDs/LLVM)
//! and configure glibc malloc thresholds so captured frames return to the OS.

#[cfg(target_os = "linux")]
use std::path::Path;

#[cfg(target_os = "linux")]
const SELECT: &str = "VK_LOADER_DRIVERS_SELECT";
#[cfg(target_os = "linux")]
const EVERY_DRIVER: &str = "VEIL_ALL_GPU_DRIVERS";
#[cfg(target_os = "linux")]
const USER_CHOICES: [&str; 5] = [
    SELECT,
    "VK_LOADER_DRIVERS_DISABLE",
    "VK_DRIVER_FILES",
    "VK_ICD_FILENAMES",
    "VK_ADD_DRIVER_FILES",
];

#[cfg(any(target_os = "linux", test))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Card {
    pub driver: String,
    pub connected: bool,
}

/// Call first in `main`, before spawning any thread.
pub fn prepare() {
    veil_platform::prepare_process();
    return_freed_memory();
    #[cfg(target_os = "linux")]
    {
        let chosen = USER_CHOICES
            .iter()
            .chain([&EVERY_DRIVER])
            .any(|name| std::env::var_os(name).is_some());
        if chosen {
            return;
        }
        if let Some(drivers) = vulkan_drivers(&cards(Path::new("/sys/class/drm"))) {
            // SAFETY: called at startup before any threads exist.
            #[allow(unsafe_code)]
            unsafe {
                std::env::set_var(SELECT, drivers);
            }
        }
    }
}

#[cfg(any(target_os = "linux", test))]
pub fn vulkan_drivers(cards: &[Card]) -> Option<String> {
    let lit: Vec<&Card> = cards.iter().filter(|card| card.connected).collect();
    let used = if lit.is_empty() {
        cards.iter().collect()
    } else {
        lit
    };
    let mut drivers: Vec<&str> = Vec::new();
    for card in used {
        let named: &[&str] = match card.driver.as_str() {
            "nvidia" => &["nvidia*"],
            "amdgpu" | "radeon" => &["radeon*", "amd_icd*"],
            "i915" | "xe" => &["intel*"],
            "nouveau" => &["nouveau*"],
            _ => return None,
        };
        for driver in named {
            if !drivers.contains(driver) {
                drivers.push(driver);
            }
        }
    }
    (!drivers.is_empty()).then(|| drivers.join(","))
}

#[cfg(target_os = "linux")]
pub fn cards(drm: &Path) -> Vec<Card> {
    let names: Vec<String> = std::fs::read_dir(drm)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    let mut out = Vec::new();
    for name in &names {
        let Some(number) = name.strip_prefix("card") else {
            continue;
        };
        if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let driver = std::fs::read_link(drm.join(name).join("device/driver"))
            .ok()
            .and_then(|link| link.file_name().map(|n| n.to_string_lossy().into_owned()))
            .unwrap_or_default();
        let prefix = format!("{name}-");
        let connected = names
            .iter()
            .filter(|other| other.starts_with(&prefix))
            .any(|other| {
                std::fs::read_to_string(drm.join(other).join("status"))
                    .is_ok_and(|s| s.trim() == "connected")
            });
        out.push(Card { driver, connected });
    }
    out
}

fn return_freed_memory() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: called at startup before any threads exist.
    #[allow(unsafe_code)]
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 2);
        libc::mallopt(libc::M_MMAP_THRESHOLD, 128 * 1024);
        libc::mallopt(libc::M_TRIM_THRESHOLD, 256 * 1024);
    }
}

/// Ask the platform allocator/memory manager to release free heap pages back to the OS
/// after hiding overlays or finishing multi-megabyte capture exports.
pub fn trim_heap() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: `malloc_trim(0)` is thread-safe in glibc and releases unused heap pages.
    #[allow(unsafe_code)]
    unsafe {
        let _ = libc::malloc_trim(0);
    }
    veil_platform::trim_heap();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_only_connected_gpu_driver() {
        let cards = [
            Card {
                driver: "amdgpu".into(),
                connected: false,
            },
            Card {
                driver: "nvidia".into(),
                connected: true,
            },
        ];
        assert_eq!(vulkan_drivers(&cards).as_deref(), Some("nvidia*"));
    }
}
