//! Early startup tuning before any GPU or worker thread starts:
//! select only the active DRM Vulkan driver (avoiding loading unused ICDs/LLVM)
//! and configure glibc malloc thresholds so captured frames return to the OS.

use std::env::{join_paths, split_paths};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The folders of the programs that come with Veil, which a package can name when it builds it.
/// Usually a wrapper adds them to the path. But then the process that runs is not the program its
/// `.desktop` file names, and KWin gives no pictures to it.
const HELPERS: Option<&str> = option_env!("VEIL_HELPERS");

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
    if let Some(path) = HELPERS.and_then(|own| with_helpers(std::env::var_os("PATH"), own)) {
        // SAFETY: called at startup before any threads exist.
        #[allow(unsafe_code)]
        unsafe {
            std::env::set_var("PATH", path);
        }
    }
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

/// `path` and then the folders in `helpers`: what is installed goes before what came with Veil.
fn with_helpers(path: Option<OsString>, helpers: &str) -> Option<OsString> {
    let path = path.filter(|path| !path.is_empty());
    let installed = path.iter().flat_map(split_paths);
    join_paths(installed.chain(split_paths(helpers))).ok()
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

/// Run `leave` when the session ends, the service stops or Ctrl+C is pressed. The second time it
/// happens the process ends there and then.
#[cfg(unix)]
pub fn when_told_to_stop(leave: impl FnOnce() + Send + 'static) {
    use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
    use signal_hook::iterator::Signals;

    // `nohup` and shells that run something in the background have some of them ignored, and then
    // they mean nothing here.
    let heeded: Vec<i32> = [SIGTERM, SIGINT, SIGHUP]
        .into_iter()
        .filter(|signal| !is_ignored(*signal))
        .collect();
    // This one is waited for all the same. Whatever is ignored here is ignored by the programs Veil
    // starts too, and a recorder has to hear it to finish its file.
    let mut signals = match Signals::new(heeded.iter().chain([&SIGINT])) {
        Ok(signals) => signals,
        Err(err) => return veil_platform::complain!("signals cannot be waited for: {err}"),
    };
    let waiting = std::thread::Builder::new()
        .name("veil-signals".into())
        .spawn(move || {
            let mut signals = signals.forever().filter(|signal| heeded.contains(signal));
            if signals.next().is_some() {
                std::thread::spawn(leave);
            }
            if let Some(signal) = signals.next() {
                std::process::exit(128 + signal);
            }
        });
    if let Err(err) = waiting {
        veil_platform::complain!("signals cannot be waited for: {err}");
    }
}

#[cfg(not(unix))]
pub fn when_told_to_stop(_leave: impl FnOnce() + Send + 'static) {}

#[cfg(unix)]
fn is_ignored(signal: i32) -> bool {
    let mut now = std::mem::MaybeUninit::<libc::sigaction>::uninit();
    // SAFETY: with no new action given it only writes the present one to `now`, which is large
    // enough, and says with 0 that it did.
    #[allow(unsafe_code)]
    unsafe {
        libc::sigaction(signal, std::ptr::null(), now.as_mut_ptr()) == 0
            && now.assume_init().sa_sigaction == libc::SIG_IGN
    }
}

/// This very program, to start it again. It may have been replaced by a newer version while
/// running, which Linux tells with a mark after its name.
pub fn own_program() -> PathBuf {
    std::env::current_exe().map_or_else(|_| "veil".into(), |path| still_there(&path, Path::exists))
}

fn still_there(program: &Path, exists: impl Fn(&Path) -> bool) -> PathBuf {
    if exists(program) {
        return program.to_path_buf();
    }
    let newer = program
        .to_str()
        .and_then(|name| name.strip_suffix(" (deleted)"))
        .map(PathBuf::from);
    newer
        .filter(|newer| exists(newer))
        .unwrap_or_else(|| "veil".into())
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

    #[cfg(unix)]
    #[test]
    fn what_is_installed_goes_before_what_came_with_veil() {
        let with = |path: &str| with_helpers(Some(path.into()), "/own/a/bin:/own/b/bin").unwrap();
        assert_eq!(with("/usr/bin:/bin"), "/usr/bin:/bin:/own/a/bin:/own/b/bin");
        // An empty folder in a path is the one Veil was started in.
        assert_eq!(with(""), "/own/a/bin:/own/b/bin");
        assert_eq!(with_helpers(None, "/own/bin").unwrap(), "/own/bin");
    }

    #[test]
    fn a_program_that_was_replaced_is_found_again() {
        let there = |names: &'static [&'static str]| {
            move |path: &Path| names.iter().any(|name| path == Path::new(name))
        };
        let running = Path::new("/usr/bin/veil");
        let replaced = Path::new("/usr/bin/veil (deleted)");
        assert_eq!(still_there(running, there(&["/usr/bin/veil"])), running);
        assert_eq!(still_there(replaced, there(&["/usr/bin/veil"])), running);
        assert_eq!(still_there(replaced, there(&[])), Path::new("veil"));
    }
}
