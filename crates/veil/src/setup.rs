//! Zero-friction desktop integration (`veil setup` and live sync from `veil settings`).
//!
//! Writes an isolated drop-in file (`~/.config/{hypr,sway,niri}/veil.{conf,kdl}`) and
//! registers a single idempotent `source`/`include` line without altering the user's
//! existing compositor configuration. Respects read-only NixOS / Home Manager symlinks.

use std::fs;
use std::path::{Path, PathBuf};

use veil_core::config::{HotkeysConfig, config_path, user_home_dir};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compositor {
    Hyprland,
    Sway,
    Niri,
    Kde,
    GenericWayland,
    Windows,
}

impl Compositor {
    pub fn detect() -> Self {
        #[cfg(target_os = "windows")]
        {
            Self::Windows
        }
        #[cfg(not(target_os = "windows"))]
        {
            if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some_and(|v| !v.is_empty()) {
                return Self::Hyprland;
            }
            if std::env::var_os("SWAYSOCK").is_some_and(|v| !v.is_empty()) {
                return Self::Sway;
            }
            if std::env::var_os("NIRI_SOCKET").is_some_and(|v| !v.is_empty()) {
                return Self::Niri;
            }
            if std::env::var("KDE_FULL_SESSION")
                .ok()
                .is_some_and(|v| v.eq_ignore_ascii_case("true") || v == "1")
                || std::env::var("XDG_CURRENT_DESKTOP")
                    .ok()
                    .is_some_and(|v| v.to_ascii_uppercase().contains("KDE"))
            {
                return Self::Kde;
            }
            Self::GenericWayland
        }
    }

    pub fn parse_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::detect()),
            "hyprland" | "hypr" => Some(Self::Hyprland),
            "sway" => Some(Self::Sway),
            "niri" => Some(Self::Niri),
            "kde" | "plasma" | "kwin" => Some(Self::Kde),
            "wayland" => Some(Self::GenericWayland),
            "windows" | "win" => Some(Self::Windows),
            _ => None,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Hyprland => "Hyprland",
            Self::Sway => "Sway",
            Self::Niri => "Niri",
            Self::Kde => "KDE Plasma 6",
            Self::GenericWayland => "Wayland",
            Self::Windows => "Windows",
        }
    }

    pub const fn supports_dropin(self) -> bool {
        matches!(self, Self::Hyprland | Self::Sway | Self::Niri)
    }
}

/// Convert a universal shortcut (e.g. `"Super+Shift+P"`, `"Print"`) to Hyprland `"MODS, KEY"`.
pub fn to_hyprland_combo(combo: &str) -> Option<String> {
    let parts: Vec<&str> = combo
        .split('+')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    let (&key, mods) = parts.split_last()?;
    let hypr_mods: Vec<&str> = mods
        .iter()
        .map(|m| match m.to_ascii_lowercase().as_str() {
            "super" | "mod4" | "meta" | "win" => "SUPER",
            "ctrl" | "control" => "CTRL",
            "shift" => "SHIFT",
            "alt" | "mod1" => "ALT",
            _ => m,
        })
        .collect();
    let hypr_key = match key.to_ascii_lowercase().as_str() {
        "printscreen" | "prtsc" | "prtscr" | "print" => "Print",
        _ => key,
    };
    Some(format!("{}, {}", hypr_mods.join(" "), hypr_key))
}

/// Convert a universal shortcut to Sway `bindsym` syntax (e.g. `"Mod4+Shift+p"`).
pub fn to_sway_combo(combo: &str) -> Option<String> {
    let parts: Vec<&str> = combo
        .split('+')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    let (&raw_key, mods) = parts.split_last()?;
    let mut out: Vec<String> = mods
        .iter()
        .map(|m| match m.to_ascii_lowercase().as_str() {
            "super" | "meta" | "win" => "Mod4".into(),
            "ctrl" | "control" => "Control".into(),
            "shift" => "Shift".into(),
            "alt" => "Mod1".into(),
            other => other.to_string(),
        })
        .collect();
    let key = match raw_key.to_ascii_lowercase().as_str() {
        "printscreen" | "prtsc" | "prtscr" | "print" => "Print".into(),
        s if s.len() == 1 => s.to_string(),
        _ => raw_key.to_string(),
    };
    out.push(key);
    Some(out.join("+"))
}

/// Convert a universal shortcut to Niri KDL `binds` key syntax (e.g. `"Mod+Shift+P"`).
pub fn to_niri_combo(combo: &str) -> Option<String> {
    let parts: Vec<&str> = combo
        .split('+')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    let (&raw_key, mods) = parts.split_last()?;
    let mut out: Vec<String> = mods
        .iter()
        .map(|m| match m.to_ascii_lowercase().as_str() {
            "super" | "mod4" | "meta" | "win" => "Mod".into(),
            "ctrl" | "control" => "Ctrl".into(),
            "shift" => "Shift".into(),
            "alt" | "mod1" => "Alt".into(),
            other => other.to_string(),
        })
        .collect();
    let key = match raw_key.to_ascii_lowercase().as_str() {
        "printscreen" | "prtsc" | "prtscr" | "print" => "Print".into(),
        s if s.len() == 1 => s.to_ascii_uppercase(),
        _ => raw_key.to_string(),
    };
    out.push(key);
    Some(out.join("+"))
}

pub fn render_hyprland_dropin(hk: &HotkeysConfig) -> String {
    let mut out = String::from(
        "# Managed by Veil (`veil setup` / `veil settings`).\n\
         # Edit shortcuts inside `veil settings` -> Shortcuts, or customize freely.\n\n\
         layerrule = no_anim on, match:namespace ^veil-(overlay|pin|toast|hud|frame)$\n",
    );
    if !hk.enabled {
        return out;
    }
    out.push('\n');
    let entries = [
        (&hk.capture, "veil"),
        (&hk.screen, "veil capture --screen"),
        (&hk.window, "veil capture --window"),
        (&hk.pin, "veil pin --clipboard"),
        (&hk.restore_pins, "veil pin --restore"),
    ];
    for (combo, cmd) in entries {
        if let Some(c) = to_hyprland_combo(combo) {
            out.push_str(&format!("bind = {c}, exec, {cmd}\n"));
        }
    }
    out
}

pub fn render_sway_dropin(hk: &HotkeysConfig) -> String {
    let mut out = String::from(
        "# Managed by Veil (`veil setup` / `veil settings`).\n\
         # Edit shortcuts inside `veil settings` -> Shortcuts, or customize freely.\n",
    );
    if !hk.enabled {
        return out;
    }
    out.push('\n');
    let entries = [
        (&hk.capture, "veil"),
        (&hk.screen, "veil capture --screen"),
        (&hk.window, "veil capture --window"),
        (&hk.pin, "veil pin --clipboard"),
        (&hk.restore_pins, "veil pin --restore"),
    ];
    for (combo, cmd) in entries {
        if let Some(c) = to_sway_combo(combo) {
            out.push_str(&format!("bindsym {c} exec {cmd}\n"));
        }
    }
    out
}

pub fn render_niri_dropin(hk: &HotkeysConfig) -> String {
    let mut out = String::from(
        "// Managed by Veil (`veil setup` / `veil settings`).\n\
         // Edit shortcuts inside `veil settings` -> Shortcuts, or customize freely.\n",
    );
    if !hk.enabled {
        return out;
    }
    out.push_str("\nbinds {\n");
    let entries: &[(&String, &[&str])] = &[
        (&hk.capture, &["veil"]),
        (&hk.screen, &["veil", "capture", "--screen"]),
        (&hk.window, &["veil", "capture", "--window"]),
        (&hk.pin, &["veil", "pin", "--clipboard"]),
        (&hk.restore_pins, &["veil", "pin", "--restore"]),
    ];
    for (combo, argv) in entries {
        if let Some(c) = to_niri_combo(combo) {
            let quoted: Vec<String> = argv.iter().map(|a| format!("\"{a}\"")).collect();
            out.push_str(&format!("    {c} {{ spawn {}; }}\n", quoted.join(" ")));
        }
    }
    out.push_str("}\n");
    out
}

fn xdg_config_dir() -> PathBuf {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|s| !s.is_empty()) {
        return PathBuf::from(xdg);
    }
    user_home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".config")
}

/// Returns true if `path` is a symlink pointing into `/nix/store` (immutable Home Manager config).
fn is_nix_store_managed(path: &Path) -> bool {
    fs::read_link(path)
        .ok()
        .is_some_and(|target| target.to_string_lossy().starts_with("/nix/store/"))
}

struct DropinPaths {
    dropin: PathBuf,
    main_cfg: PathBuf,
    include_line: String,
    content: String,
}

fn dropin_paths(comp: Compositor, cfg_root: &Path, hk: &HotkeysConfig) -> Option<DropinPaths> {
    match comp {
        Compositor::Hyprland => Some(DropinPaths {
            dropin: cfg_root.join("hypr").join("veil.conf"),
            main_cfg: cfg_root.join("hypr").join("hyprland.conf"),
            include_line: "source = ~/.config/hypr/veil.conf".into(),
            content: render_hyprland_dropin(hk),
        }),
        Compositor::Sway => Some(DropinPaths {
            dropin: cfg_root.join("sway").join("veil.conf"),
            main_cfg: cfg_root.join("sway").join("config"),
            include_line: "include ~/.config/sway/veil.conf".into(),
            content: render_sway_dropin(hk),
        }),
        Compositor::Niri => Some(DropinPaths {
            dropin: cfg_root.join("niri").join("veil.kdl"),
            main_cfg: cfg_root.join("niri").join("config.kdl"),
            include_line: "include \"veil.kdl\"".into(),
            content: render_niri_dropin(hk),
        }),
        _ => None,
    }
}

fn ensure_include_line(main_cfg: &Path, include_line: &str) -> Result<bool, String> {
    if is_nix_store_managed(main_cfg) {
        return Err(format!(
            "{} is managed by Nix/Home Manager (read-only); configure `programs.veil.enable = true;` in Home Manager instead",
            main_cfg.display()
        ));
    }
    let existing = fs::read_to_string(main_cfg).unwrap_or_default();
    if existing.lines().any(|l| l.trim() == include_line) {
        return Ok(false);
    }
    if let Some(parent) = main_cfg.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let mut updated = existing;
    if !updated.is_empty() && !updated.ends_with('\n') {
        updated.push('\n');
    }
    updated.push_str("\n# Veil screenshot tool\n");
    updated.push_str(include_line);
    updated.push('\n');
    fs::write(main_cfg, updated).map_err(|e| format!("failed updating {}: {e}", main_cfg.display()))?;
    Ok(true)
}

#[cfg(any(not(target_os = "windows"), test))]
fn remove_include_line(main_cfg: &Path, include_line: &str) -> Result<bool, String> {
    if !main_cfg.exists() || is_nix_store_managed(main_cfg) {
        return Ok(false);
    }
    let existing = fs::read_to_string(main_cfg).map_err(|e| e.to_string())?;
    let mut changed = false;
    let lines: Vec<&str> = existing
        .lines()
        .filter(|l| {
            let trimmed = l.trim();
            if trimmed == include_line || trimmed == "# Veil screenshot tool" {
                changed = true;
                false
            } else {
                true
            }
        })
        .collect();
    if changed {
        let mut out = lines.join("\n");
        if !out.is_empty() {
            out.push('\n');
        }
        fs::write(main_cfg, out).map_err(|e| e.to_string())?;
    }
    Ok(changed)
}

fn reload_compositor(comp: Compositor) {
    #[cfg(target_os = "linux")]
    match comp {
        Compositor::Hyprland => {
            let _ = veil_platform::hyprland::request("reload", std::time::Duration::from_millis(500));
        }
        Compositor::Sway => {
            let _ = std::process::Command::new("swaymsg")
                .arg("reload")
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
        Compositor::Niri => {
            // Niri automatically reloads config.kdl and included files on modification.
        }
        _ => {}
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = comp;
    }
}

/// Apply Veil's compositor drop-in (`~/.config/{hypr,sway,niri}/veil.{conf,kdl}`),
/// add the single `source`/`include` line, and hot-reload the compositor.
pub fn apply_compositor_config(
    comp: Compositor,
    hk: &HotkeysConfig,
    dry_run: bool,
) -> Result<String, String> {
    let cfg_root = xdg_config_dir();
    apply_compositor_config_in(comp, &cfg_root, hk, dry_run, !dry_run)
}

fn apply_compositor_config_in(
    comp: Compositor,
    cfg_root: &Path,
    hk: &HotkeysConfig,
    dry_run: bool,
    do_reload: bool,
) -> Result<String, String> {
    let Some(paths) = dropin_paths(comp, cfg_root, hk) else {
        return Ok(format!(
            "{} uses system/app shortcuts directly (no drop-in needed)",
            comp.label()
        ));
    };

    if dry_run {
        return Ok(format!(
            "[dry-run] Would write {}:\n{}\n[dry-run] Would ensure `{}` in {}",
            paths.dropin.display(),
            paths.content,
            paths.include_line,
            paths.main_cfg.display()
        ));
    }

    if is_nix_store_managed(&paths.dropin) {
        return Err(format!(
            "{} is managed by Nix/Home Manager; edit `programs.veil.keybindings` in Home Manager",
            paths.dropin.display()
        ));
    }
    if let Some(parent) = paths.dropin.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    fs::write(&paths.dropin, &paths.content)
        .map_err(|e| format!("failed writing {}: {e}", paths.dropin.display()))?;

    let included = ensure_include_line(&paths.main_cfg, &paths.include_line)?;
    if do_reload {
        reload_compositor(comp);
    }
    let inc_note = if included {
        format!(" + added include in {}", paths.main_cfg.display())
    } else {
        String::new()
    };
    Ok(format!(
        "Applied {} shortcuts to {}{inc_note}",
        comp.label(),
        paths.dropin.display()
    ))
}

/// If the user previously ran `veil setup` (drop-in already exists and is writable),
/// regenerate it and hot-reload the compositor whenever `veil settings` saves.
#[cfg(target_os = "linux")]
pub fn sync_if_installed(hk: &HotkeysConfig) -> Option<Result<String, String>> {
    let comp = Compositor::detect();
    let cfg_root = xdg_config_dir();
    let paths = dropin_paths(comp, &cfg_root, hk)?;
    if !paths.dropin.exists() || is_nix_store_managed(&paths.dropin) {
        return None;
    }
    Some(apply_compositor_config(comp, hk, false))
}

#[cfg(target_os = "linux")]
fn setup_systemd_user_service(dry_run: bool, uninstall: bool) -> Result<String, String> {
    let user_unit = xdg_config_dir().join("systemd").join("user").join("veil.service");
    let sys_unit = Path::new("/usr/lib/systemd/user/veil.service");

    if uninstall {
        if !dry_run {
            let _ = std::process::Command::new("systemctl")
                .args(["--user", "disable", "--now", "veil.service"])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
            if user_unit.exists() && !is_nix_store_managed(&user_unit) {
                let _ = fs::remove_file(&user_unit);
            }
            let _ = std::process::Command::new("systemctl")
                .args(["--user", "daemon-reload"])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
        return Ok("Disabled systemd user service `veil.service`".into());
    }

    if !sys_unit.exists() && !is_nix_store_managed(&user_unit) {
        let exe = std::env::current_exe()
            .ok()
            .and_then(|p| p.to_str().map(ToOwned::to_owned))
            .unwrap_or_else(|| "veil".into());
        let content = format!(
            "[Unit]\n\
             Description=Veil resident screenshot and annotation daemon\n\
             PartOf=graphical-session.target\n\
             After=graphical-session.target\n\n\
             [Service]\n\
             Type=simple\n\
             ExecStart={exe} daemon\n\
             Restart=on-failure\n\
             RestartSec=2\n\n\
             [Install]\n\
             WantedBy=graphical-session.target\n"
        );
        if dry_run {
            return Ok(format!("[dry-run] Would write {} and enable veil.service", user_unit.display()));
        }
        if let Some(parent) = user_unit.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        fs::write(&user_unit, content).map_err(|e| e.to_string())?;
    } else if dry_run {
        return Ok("[dry-run] Would enable existing systemd user service `veil.service`".into());
    }

    let _ = std::process::Command::new("systemctl")
        .args(["--user", "daemon-reload"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    let status = std::process::Command::new("systemctl")
        .args(["--user", "enable", "--now", "veil.service"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    match status {
        Ok(s) if s.success() => Ok("Enabled & started systemd user service `veil.service`".into()),
        _ => Ok("Wrote `veil.service` (start with `systemctl --user enable --now veil.service`)".into()),
    }
}

/// Entrypoint for `veil setup [--dry-run] [--uninstall] [--compositor ...]`.
pub fn run_cli(
    cfg: &veil_core::Config,
    compositor_override: Option<&str>,
    dry_run: bool,
    uninstall: bool,
) -> Result<(), String> {
    let comp = match compositor_override {
        Some(name) => Compositor::parse_name(name).ok_or_else(|| {
            format!("unknown compositor '{name}' (expected: auto, hyprland, sway, niri, kde)")
        })?,
        None => Compositor::detect(),
    };

    println!("Veil setup — detected environment: {}", comp.label());

    #[cfg(target_os = "windows")]
    {
        let _ = (dry_run, uninstall);
        println!(
            "Windows global hotkeys are registered natively by `veil daemon` ({}, {}, {}, {}, {}).",
            cfg.hotkeys.capture,
            cfg.hotkeys.screen,
            cfg.hotkeys.window,
            cfg.hotkeys.pin,
            cfg.hotkeys.restore_pins
        );
        println!("Edit shortcuts anytime via `veil settings` -> Shortcuts ({}).", config_path().display());
        Ok(())
    }

    #[cfg(not(target_os = "windows"))]
    {
        if uninstall {
            if let Some(paths) = dropin_paths(comp, &xdg_config_dir(), &cfg.hotkeys) {
                if dry_run {
                    println!("[dry-run] Would remove {} and include line in {}", paths.dropin.display(), paths.main_cfg.display());
                } else {
                    if paths.dropin.exists() && !is_nix_store_managed(&paths.dropin) {
                        fs::remove_file(&paths.dropin).map_err(|e| e.to_string())?;
                        println!("Removed {}", paths.dropin.display());
                    }
                    if remove_include_line(&paths.main_cfg, &paths.include_line)? {
                        println!("Removed include line from {}", paths.main_cfg.display());
                    }
                    reload_compositor(comp);
                }
            }
            let svc_msg = setup_systemd_user_service(dry_run, true)?;
            println!("{svc_msg}");
            return Ok(());
        }

        // Persist default config.toml if absent so `veil settings` and drop-in stay in sync.
        let cfg_file = config_path();
        if !cfg_file.exists() && !dry_run {
            if let Some(parent) = cfg_file.parent() {
                let _ = fs::create_dir_all(parent);
            }
            if let Ok(rendered) = cfg.render() {
                let _ = fs::write(&cfg_file, rendered);
            }
        }

        let comp_msg = apply_compositor_config(comp, &cfg.hotkeys, dry_run)?;
        println!("{comp_msg}");

        let svc_msg = setup_systemd_user_service(dry_run, false)?;
        println!("{svc_msg}");

        if comp == Compositor::Kde {
            println!("KDE Plasma 6 note: bind `veil` in System Settings -> Keyboard -> Shortcuts (install via package so KWin grants ScreenShot2 automatically).");
        }
        println!("Customize shortcuts anytime with `veil settings` -> Shortcuts.");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_universal_shortcuts_for_hyprland_sway_and_niri() {
        assert_eq!(to_hyprland_combo("Print").as_deref(), Some(", Print"));
        assert_eq!(
            to_hyprland_combo("Super+Shift+P").as_deref(),
            Some("SUPER SHIFT, P")
        );
        assert_eq!(to_sway_combo("Print").as_deref(), Some("Print"));
        assert_eq!(
            to_sway_combo("Super+Shift+P").as_deref(),
            Some("Mod4+Shift+p")
        );
        assert_eq!(to_niri_combo("Print").as_deref(), Some("Print"));
        assert_eq!(
            to_niri_combo("Super+Shift+P").as_deref(),
            Some("Mod+Shift+P")
        );
    }

    #[test]
    fn apply_and_uninstall_compositor_dropin_is_idempotent() {
        let dir = std::env::temp_dir().join(format!("veil-setup-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let hk = HotkeysConfig::default();

        for comp in [Compositor::Hyprland, Compositor::Sway, Compositor::Niri] {
            let msg1 = apply_compositor_config_in(comp, &dir, &hk, false, false).unwrap();
            assert!(msg1.contains("Applied"));
            let paths = dropin_paths(comp, &dir, &hk).unwrap();
            assert!(paths.dropin.exists());
            let main1 = fs::read_to_string(&paths.main_cfg).unwrap();
            assert_eq!(
                main1.lines().filter(|l| l.trim() == paths.include_line).count(),
                1
            );

            // Second apply must not duplicate the include line.
            let _ = apply_compositor_config_in(comp, &dir, &hk, false, false).unwrap();
            let main2 = fs::read_to_string(&paths.main_cfg).unwrap();
            assert_eq!(
                main2.lines().filter(|l| l.trim() == paths.include_line).count(),
                1
            );

            // Uninstall cleanly removes the include line.
            assert!(remove_include_line(&paths.main_cfg, &paths.include_line).unwrap());
            let main3 = fs::read_to_string(&paths.main_cfg).unwrap();
            assert!(!main3.contains(&paths.include_line));
        }

        let _ = fs::remove_dir_all(&dir);
    }
}
