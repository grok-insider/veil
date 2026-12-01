<p align="center">
  <img src="packaging/windows/assets/veil-icon.svg" width="84" height="84" alt="Veil logo" />
</p>

<h1 align="center">Veil</h1>

<p align="center">
  <strong>Freeze-first native screenshot, annotation, pinning, scrolling capture, and screen recording in Rust + Rune.</strong>
</p>

<p align="center">
  <img src="https://img.shields.io/badge/capture-~15_ms-38bdf8?style=flat-square&labelColor=181c24" alt="~15 ms capture" />
  <img src="https://img.shields.io/badge/idle_RAM-2.4%E2%80%933.8_MB-38bdf8?style=flat-square&labelColor=181c24" alt="2.4–3.8 MB idle RAM" />
  <img src="https://img.shields.io/badge/idle_VRAM-0_MB-38bdf8?style=flat-square&labelColor=181c24" alt="0 MB idle VRAM" />
  <img src="https://img.shields.io/badge/license-MIT-64748b?style=flat-square&labelColor=181c24" alt="MIT License" />
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Hyprland-%E2%9C%93-22c55e?style=flat-square&labelColor=181c24" alt="Hyprland supported" />
  <img src="https://img.shields.io/badge/Sway-%E2%9C%93-22c55e?style=flat-square&labelColor=181c24" alt="Sway supported" />
  <img src="https://img.shields.io/badge/Niri-%E2%9C%93-22c55e?style=flat-square&labelColor=181c24" alt="Niri supported" />
  <img src="https://img.shields.io/badge/KDE_Plasma_6-%E2%9C%93-22c55e?style=flat-square&labelColor=181c24" alt="KDE Plasma 6 supported" />
  <img src="https://img.shields.io/badge/wlroots_%2F_COSMIC-%E2%9C%93-22c55e?style=flat-square&labelColor=181c24" alt="wlroots and COSMIC supported" />
  <img src="https://img.shields.io/badge/Windows_10%2F11-%E2%9C%93-22c55e?style=flat-square&labelColor=181c24" alt="Windows 10 and 11 supported" />
  <img src="https://img.shields.io/badge/GNOME_%2F_X11-%E2%9C%97-475569?style=flat-square&labelColor=181c24" alt="GNOME and X11 not supported" />
</p>

<p align="center">
  <img src="docs/assets/annotated-all.png" alt="Veil freeze-first overlay with 1:1 annotations and floating toolbar" width="880" />
</p>

---

## Highlights

- **Freeze-first & pixel-exact:** captures every monitor in parallel before you drag; pixels inside your crop are never altered and live preview matches CPU export 1:1.
- **9 tools + Clean Frame:** Arrow, Rect, Line, Highlighter, Destructive Pixelate/Blur, Text, Step Counter, Spotlight, Smart Erase, Eraser, plus Clean Frame cards and multi-region (`Shift`+drag).
- **Window snap & pixel loupe:** native compositor IPC (Hyprland, Sway) + Win32 DWM + universal 2D panel detector, paired with an 11×11 magnifying loupe (`C` copies `#RRGGBB`).
- **Pins, scrolling & recording:** floating always-on-top pins with click-through Ghost Mode (`Ctrl+T`), live vertical scrolling capture (`veil scroll`), and MP4 / 2-pass GIF recording (`veil record`).
- **Zero-bloat daemon:** automatic QR detection, opt-in OCR/upload, no history database, **0 MB idle VRAM**, and **0.0% idle CPU**.

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/assets/idle-select.png" alt="Window snap and 11x11 loupe" />
      <p align="center"><sub>Window &amp; 2D panel snap + 11×11 loupe</sub></p>
    </td>
    <td width="50%" valign="top">
      <img src="docs/assets/settings-shortcuts.png" alt="Veil Settings Shortcuts tab" />
      <p align="center"><sub>Visual Shortcuts tab with live compositor sync</sub></p>
    </td>
  </tr>
</table>

---

## Install & Setup

Download packages from [**GitHub Releases**](https://github.com/grok-insider/veil/releases) (`SHA256SUMS.txt` included):

| Platform | Install & Ready |
|---|---|
| **Arch / CachyOS** | `sudo pacman -U veil-*-x86_64.pkg.tar.zst && veil setup` *(AUR template in [`packaging/linux/PKGBUILD`](packaging/linux/PKGBUILD))* |
| **Debian / Ubuntu** | `sudo apt install ./veil-*.deb && veil setup` |
| **Fedora / openSUSE** | `sudo dnf install ./veil-*.rpm && veil setup` |
| **Windows 10 / 11** | Extract `Veil-*-windows-x64.zip` (or install `.msix`) and run `veil daemon` |
| **NixOS / Home Manager** | Add `programs.veil.enable = true;` via `inputs.veil.homeManagerModules.default` *(auto-detects Hyprland/Sway; zero pollution on Niri/KDE/COSMIC)* |

- **`veil setup`** auto-detects your compositor, writes an isolated drop-in (`~/.config/{hypr,sway,niri}/veil.{conf,kdl}`), enables `veil.service`, and reloads live (`--dry-run` / `--uninstall` supported).
- **`veil settings` → Shortcuts** lets you edit all 5 global shortcuts visually and sync them live on Hyprland, Sway, Niri, and Windows.

---

## Default Shortcuts

| Action | Linux (`veil setup` / Home Manager) | Windows (`veil daemon`) |
|---|---|---|
| Interactive region capture | `Print` | `Alt+Shift+S` |
| Focused monitor capture | `Shift+Print` | `Alt+Shift+F` |
| Active window capture | `Ctrl+Print` | `Alt+Shift+W` |
| Pin clipboard image | `Super+Shift+P` | `Alt+Shift+P` |
| Restore ghost pins | `Super+Shift+G` | `Alt+Shift+G` |

> **KDE Plasma 6:** install via package so KWin grants native `ScreenShot2` (~15 ms without `spectacle`), run `veil setup`, and bind `veil` in *System Settings → Keyboard → Shortcuts*.

---

## Reference

<details>
<summary><strong>CLI commands &amp; in-overlay shortcuts</strong></summary>

```bash
veil                               # Interactive region capture
veil daemon                        # Start resident tray daemon (0 MB idle VRAM)
veil setup [--dry-run|--uninstall] # Auto-configure compositor + systemd user service
veil settings                      # Open Settings UI
veil capture --screen | --window | --last [-o out.png] [--delay N]
veil pin --clipboard | <file> | --restore | --close-all
veil edit [path]                   # Annotate clipboard image or file
veil scroll [-o out.png]           # Vertical scrolling screenshot
veil record [--gif] [--stop]       # MP4 or 2-pass GIF recording
veil status | veil stop
```

- **Overlay:** `V` select · `1`–`9`/`E` tools · `F` Clean Frame · `C` copy hex · `Shift`+drag multi-region · `Enter`/`Ctrl+C` copy · `Ctrl+S` save · `Ctrl+P` pin · `Ctrl+Z` undo · `Ctrl+O`/`U` OCR/upload · `Esc` 2-step cancel
- **Floating Pin:** Drag move · Scroll zoom · `Shift`+Scroll opacity · `R` rotate · `Ctrl+T` Ghost Mode · `Ctrl+C` copy · `Esc` close

</details>

<details>
<summary><strong>NixOS / Home Manager options &amp; manual compositor configs</strong></summary>

```nix
# Home Manager — hyprland.enable & sway.enable auto-detect by default.
# Omit `settings` to keep ~/.config/veil/config.toml writable from `veil settings`.
programs.veil = {
  enable = true;
  keybindings = {
    capture = "Print";
    screen = "Shift+Print";
    window = "Ctrl+Print";
    pin = "Super+Shift+P";
    restorePins = "Super+Shift+G";
  };
  # settings.general.format = "webp";
};
```

**Hyprland** (`~/.config/hypr/hyprland.conf`):
```ini
exec-once = veil daemon
layerrule = no_anim on, match:namespace ^veil-(overlay|pin|toast|hud|frame)$
bind = , Print, exec, veil
bind = SHIFT, Print, exec, veil capture --screen
bind = CTRL, Print, exec, veil capture --window
bind = SUPER SHIFT, P, exec, veil pin --clipboard
bind = SUPER SHIFT, G, exec, veil pin --restore
```

**Sway** (`~/.config/sway/config`):
```ini
exec veil daemon
bindsym Print exec veil
bindsym Shift+Print exec veil capture --screen
bindsym Control+Print exec veil capture --window
bindsym Mod4+Shift+p exec veil pin --clipboard
bindsym Mod4+Shift+g exec veil pin --restore
```

**Niri** (`~/.config/niri/config.kdl`):
```kdl
spawn-at-startup "veil" "daemon"
binds {
    Print { spawn "veil"; }
    Shift+Print { spawn "veil" "capture" "--screen"; }
    Ctrl+Print { spawn "veil" "capture" "--window"; }
    Mod+Shift+P { spawn "veil" "pin" "--clipboard"; }
    Mod+Shift+G { spawn "veil" "pin" "--restore"; }
}
```

</details>

<details>
<summary><strong>Benchmarks (production <code>--release</code> builds)</strong></summary>

| Environment | Resolution | Median Capture (`--screen`) | Idle Private RAM | Idle VRAM |
|---|---|---|---|---|
| **Sway** (`1.5×` HiDPI) | `1920×1080` | **15 ms** | **2.40 MB** | **0 MB** |
| **KDE Plasma 6** (`ScreenShot2`) | `1920×1080` | **15 ms** | **2.93 MB** | **0 MB** |
| **River / Wayfire / LabWC** | `1280×720` | **15 ms** | **2.40 MB** | **0 MB** |
| **Niri 26.04** | `1916×1053` | **18 ms** *(min 17 ms)* | **2.40 MB** | **0 MB** |
| **Windows 11** *(KVM VM)* | `1920×1080` | **61 ms** (`48 ms` `--window`) | **3.80–4.82 MB** | **0 MB** |

</details>

<details>
<summary><strong>Configuration (<code>config.toml</code>), optional tools &amp; building from source</strong></summary>

Config lives at `~/.config/veil/config.toml` (Linux) or `%APPDATA%\veil\config.toml` (Windows):

```toml
[general]
save_dir = "~/Pictures/Screenshots"
format = "png"                 # "png" | "webp" | "jpeg"
export_scale = "native"        # "native" | "logical1x" | "half"
copy_after_save = true
show_toast = true
escape_always_cancels = false

[capture]
include_cursor = false
window_snap = true
loupe_enabled = true

[record]
fps = 60
gif_fps = 15
audio = "system"               # "none" | "system" | "mic" | "both"

[hotkeys]
enabled = true
capture = "Print"              # Windows: "Alt+Shift+S"
screen = "Shift+Print"         # Windows: "Alt+Shift+F"
window = "Ctrl+Print"          # Windows: "Alt+Shift+W"
pin = "Super+Shift+P"          # Windows: "Alt+Shift+P"
restore_pins = "Super+Shift+G" # Windows: "Alt+Shift+G"
```

- **Optional runtime tools:** `wl-clipboard` (required on Wayland), `wf-recorder`/`wl-screenrec` or `gpu-screen-recorder` + `ffmpeg` (recording), `tesseract` (OCR), `curl` (upload).
- **Build from source:** `cargo build --release -p veil` (on NixOS: `nix develop` first; on Windows: Rust MSVC + Visual Studio Build Tools; local MSIX dev build: `.\packaging\windows\msix\build-msix.ps1 -SelfSignDev`).

</details>

---

Built with Rust, [Rune](https://github.com/anomalyco/rune), and [Fabrials UI](https://github.com/grok-insider/fabrials-ui) · [MIT License](LICENSE)
