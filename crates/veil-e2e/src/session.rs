//! A private headless compositor: its own runtime directory, home, config and clipboard, so
//! nothing reaches (or comes from) the session of the person running the tests.

use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Variables of the real session that must not leak into the nested one.
const LEAKS: [&str; 12] = [
    "WAYLAND_DISPLAY",
    "DISPLAY",
    "SWAYSOCK",
    "HYPRLAND_INSTANCE_SIGNATURE",
    "NIRI_SOCKET",
    "DBUS_SESSION_BUS_ADDRESS",
    "DITOX_SOCKET",
    "VEIL_CONFIG",
    "VEIL_CLIPBOARD_MOCK",
    "PULSE_SERVER",
    "PIPEWIRE_REMOTE",
    // The desktop may be on another graphics card.
    "LIBVA_DRIVER_NAME",
];

/// Those of `LEAKS` that tell which compositor this is.
const HOSTS: [&str; 5] = [
    "WAYLAND_DISPLAY",
    "SWAYSOCK",
    "HYPRLAND_INSTANCE_SIGNATURE",
    "NIRI_SOCKET",
    "DBUS_SESSION_BUS_ADDRESS",
];

pub struct Nested {
    root: Root,
    /// The sway of this run. `None` when the compositor was there already.
    own: Option<Sway>,
}

/// A headless sway with a folder of its own, gone when this is dropped.
pub struct Sway {
    _process: Leashed,
    /// The socket for its clients, and the one it takes orders at.
    pub display: PathBuf,
    pub orders: PathBuf,
}

/// A program that ends, with all that it started, when this is dropped.
pub struct Leashed {
    process: Child,
    leash: Child,
}

/// Ends the process group `$1` as soon as its standard input closes. That happens when a run is
/// over, and also when it is killed half way, so no compositor is ever left behind. Killing `sway`
/// itself is not enough: some systems start it through a wrapper that would be the one to die.
const LEASH: &str = "cat > /dev/null
kill -TERM -$1
for _ in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20; do
    kill -0 -$1 2> /dev/null || exit 0
    sleep 0.1
done
kill -KILL -$1";

/// The one folder a run writes to. It is created new, so nothing in it can belong to anybody
/// else, and it is the only thing a run ever deletes.
pub struct Root(PathBuf);

impl Root {
    const PREFIX: &str = "veil-e2e-";

    fn create() -> io::Result<Self> {
        let tmp = fs::canonicalize(std::env::temp_dir())?;
        let path = tmp.join(format!("{}{}", Self::PREFIX, std::process::id()));
        // `create_dir` fails when the folder already exists, which is the point.
        fs::create_dir(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
        Ok(Self(path))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// Delete the folder, refusing anything that is not exactly what [`Root::create`] makes.
    fn discard(self) {
        let tmp = fs::canonicalize(std::env::temp_dir());
        let ours = fs::canonicalize(&self.0).is_ok_and(|real| {
            real == self.0
                && tmp.is_ok_and(|tmp| real.parent() == Some(tmp.as_path()))
                && real
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with(Self::PREFIX))
        });
        if ours {
            let _ = fs::remove_dir_all(&self.0);
        } else {
            eprintln!("veil-e2e: not deleting {}", self.0.display());
        }
    }
}

/// A home folder of its own for one scenario, so none sees another's config or files.
#[derive(Clone, Debug)]
pub struct Home {
    path: PathBuf,
    cache: PathBuf,
}

/// Where in the cache what is compiled for a graphics card is kept: by the drivers of NVIDIA and
/// Mesa, and by Rune.
const COMPILED: [&str; 5] = [
    "nvidia",
    "mesa_shader_cache",
    "mesa_shader_cache_db",
    "radv_builtin_shaders",
    "rune",
];

/// The folder for that. `VEIL_E2E_COMPILED` is one to go on using in the next run.
fn compiled(root: &Path) -> PathBuf {
    std::env::var_os("VEIL_E2E_COMPILED").map_or_else(|| root.join("compiled"), PathBuf::from)
}

impl Home {
    /// All of them share what was compiled for the graphics card: only the first one waits for it,
    /// as with whoever uses Veil every day.
    pub fn create(root: &Path, name: &str) -> Self {
        let path = root.join("homes").join(name);
        let home = Self {
            cache: path.join(".cache"),
            path,
        };
        fs::create_dir_all(&home.cache).expect("cache folder");
        for name in COMPILED {
            let shared = compiled(root).join(name);
            fs::create_dir_all(&shared).expect("folder for what was compiled");
            std::os::unix::fs::symlink(shared, home.cache.join(name)).expect("link to it");
        }
        home
    }

    /// The same home where nothing was compiled yet.
    pub fn with_nothing_compiled(&self, name: &str) -> Self {
        let cache = self.join(name);
        fs::create_dir(&cache).expect("cache folder");
        Self {
            path: self.path.clone(),
            cache,
        }
    }

    pub fn join(&self, sub: &str) -> PathBuf {
        self.path.join(sub)
    }

    pub fn cache(&self) -> &Path {
        &self.cache
    }

    /// Environment that makes a program live in this home.
    pub fn env(&self) -> [(&'static str, PathBuf); 5] {
        [
            ("HOME", self.path.clone()),
            ("XDG_CONFIG_HOME", self.join(".config")),
            ("XDG_CACHE_HOME", self.cache.clone()),
            ("XDG_DATA_HOME", self.join(".local/share")),
            ("XDG_STATE_HOME", self.join(".local/state")),
        ]
    }
}

impl Nested {
    /// Work in the compositor this process was started in, which cannot be the one of a session:
    /// those keep their sockets in `/run/user`.
    pub fn here() -> io::Result<Self> {
        let run = std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_default();
        if run.is_empty() || fs::canonicalize(&run)?.starts_with("/run/user") {
            return Err(io::Error::other("this is somebody's session"));
        }
        let root = Root::create()?;
        for name in LEAKS {
            if !HOSTS.contains(&name) {
                remove_env(name);
            }
        }
        for (var, dir) in Home::create(root.path(), "here").env() {
            set_env(var, &dir);
        }
        Ok(Self { root, own: None })
    }

    /// Start sway with `outputs` headless outputs and point this process' environment at it. What
    /// it calls `veil` is `binary`. Must run before any thread is spawned.
    pub fn start(outputs: u32, binary: &Path) -> io::Result<Self> {
        let root = Root::create()?;
        LEAKS.into_iter().for_each(remove_env);
        set_env("XDG_CURRENT_DESKTOP", Path::new("sway"));
        for (var, dir) in Home::create(root.path(), "sway").env() {
            set_env(var, &dir);
        }
        // The nested compositor and Veil must draw on the same GPU to share buffers.
        if let Some((_, drivers)) = render_node()
            && std::env::var_os("VK_LOADER_DRIVERS_SELECT").is_none()
        {
            set_env("VK_LOADER_DRIVERS_SELECT", Path::new(drivers));
        }
        let sway = Sway::start(root.path(), outputs, binary)?;
        set_env("XDG_RUNTIME_DIR", &root.path().join("run"));
        set_env(
            "WAYLAND_DISPLAY",
            Path::new(sway.display.file_name().unwrap_or_default()),
        );
        set_env("SWAYSOCK", &sway.orders);
        Ok(Self {
            root,
            own: Some(sway),
        })
    }

    pub fn root(&self) -> &Path {
        self.root.path()
    }

    /// Stop the compositor and, unless `keep`, delete what the run wrote.
    pub fn finish(self, keep: bool) {
        drop(self.own);
        if keep {
            eprintln!("logs and pictures kept in {}", self.root.path().display());
        } else {
            self.root.discard();
        }
    }
}

impl Sway {
    /// Start one with `outputs` screens side by side that keeps its things in `folder`. What it
    /// calls `veil` is `binary`.
    pub fn start(folder: &Path, outputs: u32, binary: &Path) -> io::Result<Self> {
        let run = folder.join("run");
        fs::create_dir_all(&run)?;
        fs::set_permissions(&run, fs::Permissions::from_mode(0o700))?;
        let conf = folder.join("sway.conf");
        // It tells of no mistake in here on the screen, where that would be in the way of all that
        // comes later.
        let mut lines = String::from(
            "swaynag_command -\nxwayland disable\ndefault_border none\nseat seat0 fallback true\n",
        );
        for i in 1..=outputs {
            // A high refresh rate keeps the compositor's own frame wait out of the latency numbers.
            lines.push_str(&format!(
                "output HEADLESS-{i} mode --custom 2560x1440@360Hz position {} 0\n",
                (i - 1) * 2560
            ));
        }
        fs::write(&conf, lines)?;

        let programs = folder.join("bin");
        fs::create_dir(&programs)?;
        std::os::unix::fs::symlink(binary, programs.join("veil"))?;
        let mut path = programs.into_os_string();
        path.push(":");
        path.push(std::env::var_os("PATH").unwrap_or_default());

        let log = folder.join("sway.log");
        let mut command = Command::new("sway");
        command
            .arg("--unsupported-gpu")
            .arg("-c")
            .arg(&conf)
            .env("XDG_RUNTIME_DIR", &run)
            .env("PATH", path)
            .env("WLR_BACKENDS", "headless")
            .env("WLR_LIBINPUT_NO_DEVICES", "1")
            .env("WLR_HEADLESS_OUTPUTS", outputs.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(fs::File::create(&log)?);
        for name in HOSTS {
            command.env_remove(name);
        }
        if let Some((node, _)) = render_node() {
            command.env("WLR_RENDER_DRM_DEVICE", node);
        }
        let mut sway = Self {
            _process: Leashed::start(&mut command)?,
            display: PathBuf::new(),
            orders: PathBuf::new(),
        };
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let display = first_match(&run, "wayland-", |n| !n.ends_with(".lock"));
            let orders = first_match(&run, "sway-ipc.", |_| true);
            if let (Some(display), Some(orders)) = (display, orders) {
                (sway.display, sway.orders) = (display, orders);
                return Ok(sway);
            }
            if Instant::now() > deadline {
                let log = log.display();
                return Err(io::Error::other(format!("sway did not start; see {log}")));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Leashed {
    pub fn start(command: &mut Command) -> io::Result<Self> {
        let process = command.process_group(0).spawn()?;
        let leash = Command::new("sh")
            .args(["-c", LEASH, "leash", &process.id().to_string()])
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        Ok(Self { process, leash })
    }
}

impl Drop for Leashed {
    fn drop(&mut self) {
        drop(self.leash.stdin.take());
        let _ = self.process.wait();
        let _ = self.leash.wait();
    }
}

fn remove_env(name: &str) {
    // SAFETY: as in `set_env`.
    #[allow(unsafe_code)]
    unsafe {
        std::env::remove_var(name)
    };
}

fn set_env(name: &str, value: &Path) {
    // SAFETY: only called while making a `Nested`, before any thread exists.
    #[allow(unsafe_code)]
    unsafe {
        std::env::set_var(name, value)
    };
}

fn first_match(dir: &Path, prefix: &str, keep: impl Fn(&str) -> bool) -> Option<PathBuf> {
    fs::read_dir(dir).ok()?.flatten().find_map(|e| {
        let name = e.file_name().into_string().ok()?;
        (name.starts_with(prefix) && keep(&name)).then(|| e.path())
    })
}

/// A GPU the nested compositor can draw with: the one whose driver `VEIL_E2E_GPU` names, or else
/// an AMD or Intel one before an NVIDIA one, which is usually busy driving the real desktop.
fn render_node() -> Option<(PathBuf, &'static str)> {
    let wanted = std::env::var("VEIL_E2E_GPU").unwrap_or_default();
    let mut nodes: Vec<(u8, PathBuf, &'static str)> = fs::read_dir("/dev/dri")
        .ok()?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            if !name.starts_with("renderD") {
                return None;
            }
            let driver = fs::read_link(format!("/sys/class/drm/{name}/device/driver")).ok()?;
            let driver = driver.file_name()?.to_str()?;
            if !driver.contains(&wanted) {
                return None;
            }
            let (rank, select) = match driver {
                "amdgpu" | "radeon" => (0, "radeon*,amd_icd*"),
                "i915" | "xe" => (1, "intel*"),
                "nvidia" => (2, "nvidia*"),
                _ => return None,
            };
            Some((rank, e.path(), select))
        })
        .collect();
    nodes.sort();
    nodes
        .into_iter()
        .next()
        .map(|(_, path, select)| (path, select))
}

pub struct NeedsCompositor(pub &'static str);

pub fn is_hyprland() -> bool {
    std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some()
}

fn need_hyprland() {
    if !is_hyprland() {
        std::panic::resume_unwind(Box::new(NeedsCompositor("sway or Hyprland")));
    }
}

pub fn is_sway() -> bool {
    std::env::var_os("SWAYSOCK").is_some()
}

/// Leave the scenario out in any other compositor.
fn need_sway() {
    if !is_sway() {
        // Unlike a panic of its own accord, this one says nothing.
        std::panic::resume_unwind(Box::new(NeedsCompositor("sway")));
    }
}

/// Run a sway command and return its reply, panicking when sway rejects it.
pub fn swaymsg(command: &str) -> String {
    need_sway();
    let out = Command::new("swaymsg")
        .arg(command)
        .output()
        .expect("swaymsg runs");
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        out.status.success(),
        "swaymsg {command}: {text}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    text
}

pub fn swaymsg_json(kind: &str) -> serde_json::Value {
    need_sway();
    json_of(Command::new("swaymsg").args(["-r", "-t", kind]))
}

/// Tell the compositor to do something, in the words of the one it is.
pub fn order(sway: &str, hyprland: &str) {
    if is_sway() {
        swaymsg(sway);
        return;
    }
    need_hyprland();
    let out = Command::new("hyprctl")
        .args(["eval", hyprland])
        .output()
        .expect("hyprctl runs");
    let said = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    assert!(said == "ok", "hyprctl eval {hyprland}: {said}");
}

/// While there is one of these, the keyboards of the compositor have other layouts than usual.
pub struct Layouts;

impl Layouts {
    pub fn new(layouts: &str) -> Self {
        order(
            &format!("input type:keyboard xkb_layout \"{layouts}\""),
            &format!("hl.config({{ input = {{ kb_layout = \"{layouts}\" }} }})"),
        );
        Self
    }
}

impl Drop for Layouts {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            std::mem::forget(Self::new("us"));
        }
    }
}

/// Whether there is a window called `title`.
pub fn has_window(title: &str) -> bool {
    let windows = if is_sway() {
        swaymsg_json("get_tree")
    } else {
        hyprctl_json("clients")
    };
    windows.to_string().contains(title)
}

/// Ask the window called `title` to close, whichever one is in use.
pub fn close_window(title: &str) {
    order(
        &format!("[title={title:?}] kill"),
        &format!(
            "hl.dispatch(hl.dsp.window.close({{ window = {:?} }}))",
            format!("title:{title}")
        ),
    );
}

pub fn hyprctl_json(what: &str) -> serde_json::Value {
    need_hyprland();
    json_of(Command::new("hyprctl").args(["-j", what]))
}

pub fn wlr_outputs() -> serde_json::Value {
    json_of(Command::new("wlr-randr").arg("--json"))
}

fn json_of(command: &mut Command) -> serde_json::Value {
    let out = command
        .output()
        .unwrap_or_else(|err| panic!("{command:?}: {err}"));
    assert!(
        out.status.success(),
        "{command:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|err| panic!("{command:?} did not return JSON: {err}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("{name}-{}", std::process::id()));
        fs::create_dir_all(path.join("inside")).unwrap();
        fs::canonicalize(path).unwrap()
    }

    #[test]
    fn a_run_only_deletes_the_folder_it_created() {
        let ours = Root::create().unwrap();
        let path = ours.path().to_path_buf();
        assert!(
            Root::create().is_err(),
            "an existing folder is never taken over"
        );
        ours.discard();
        assert!(!path.exists());

        let stranger = folder("somebody-else");
        Root(stranger.clone()).discard();
        assert!(stranger.exists(), "a folder with another name stays");

        // A folder with the right name, reached through a link or somewhere else, stays too.
        let link =
            std::env::temp_dir().join(format!("{}link-{}", Root::PREFIX, std::process::id()));
        std::os::unix::fs::symlink(&stranger, &link).unwrap();
        Root(link.clone()).discard();
        let nested = stranger.join(format!("{}deep", Root::PREFIX));
        fs::create_dir(&nested).unwrap();
        Root(nested.clone()).discard();
        Root(PathBuf::from("/")).discard();
        assert!(stranger.join("inside").exists() && nested.exists());

        fs::remove_file(link).unwrap();
        fs::remove_dir(nested).unwrap();
        fs::remove_dir(stranger.join("inside")).unwrap();
        fs::remove_dir(stranger).unwrap();
    }
}
