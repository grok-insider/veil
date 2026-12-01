<p align="center">
  <img src="packaging/windows/assets/veil-icon.svg" width="96" height="96" alt="Veil logo" />
</p>

<h1 align="center">Veil</h1>

<p align="center">
  <strong>Freeze-first native screenshot, in-place annotation, pinning, scrolling capture, and screen recording in Rust + Rune.</strong><br/>
  Zero bloat &middot; 0 MB idle VRAM &middot; 2.4–3.8 MB idle private RAM &middot; ~15 ms capture latency.
</p>

<p align="center">
  <a href="#installation">Installation</a> &bull;
  <a href="#supported-platforms">Supported Platforms</a> &bull;
  <a href="#benchmarks">Benchmarks</a> &bull;
  <a href="#desktop-setup">Desktop Setup</a> &bull;
  <a href="#cli--shortcuts">CLI &amp; Shortcuts</a> &bull;
  <a href="#configuration">Configuration</a>
</p>

---

## Highlights

- **Freeze-first, pixel-exact capture:** freezes every active display in parallel before you drag, keeping every pixel inside your crop 100% untouched (the dark veil is rendered strictly as 4 exterior quads).
- **1:1 GPU/CPU parity:** what you draw on screen is byte-for-byte what gets exported. Arrows, Catmull-Rom smoothed strokes, destructive Pixelate/Blur redactions, Smart Erase, Spotlight, Text, and Step badges share exact geometry between live preview and CPU export.
- **9 annotation tools + Clean Frame:** Select/Transform (`V`), Arrow (`1`), Rectangle (`2`), Line (`3`), Highlighter (`4`), Redact Pixelate/Blur (`5`), Text (`6`), Step Counter (`7`), Spotlight (`8`), Smart Erase (`9`), Canvas Eraser (`E`), plus one-click Clean Frame cards (`F`).
- **Window & 2D panel snap:** instant window snapping via native compositor IPC (Hyprland, Sway) or Win32 DWM, plus a built-in 2D visual panel detector that works on every desktop.
- **Multi-region compositing:** hold `Shift` to capture multiple regions in one shot (spatial bounding box, horizontal stack, or vertical stack).
- **Floating Pins + Ghost Mode:** pin any capture or clipboard image on top of your desktop (`Ctrl+P` / `veil pin --clipboard`), zoom, adjust opacity, rotate, and toggle click-through Ghost Mode (`Ctrl+T`, restore anytime via `veil pin --restore` or tray menu).
- **Vertical Scrolling Capture:** real-time stitched long screenshots (`veil scroll`) with persistent zero-allocation capture buffers.
- **Screen Recording (MP4 & 2-pass GIF):** region video and high-palette GIF recording with optional system + microphone audio.
- **Extras without bloat:** instant QR code detection, opt-in OCR (`tesseract`), opt-in HTTP/S3 upload (`curl`), 2-step `Esc` workflow, no internal history database, and **0 MB idle VRAM** (`release_gpu_when_hidden()`).

---

## Supported Platforms

| Platform / Desktop | Capture & Scrolling | Window Snap / `--window` | Screen Recording | Notes |
|---|---|---|---|---|
| **Hyprland** (Linux/Wayland) | `ext-image-copy-capture-v1` / `zwlr-screencopy-v1` | Direct IPC (`j/clients`, `j/activewindow`) + 2D visual | `wf-recorder` / `wl-screenrec` | Full feature parity |
| **Windows 10 / 11** (x64) | Per-Monitor-V2 GDI DIB + SIMD (`OutputCapturer`) | Win32 DWM (`DWMWA_EXTENDED_FRAME_BOUNDS`) + 2D visual | `ffmpeg` (`gdigrab`) | Full parity, zero-decode `PNG`+`CF_DIB` clipboard, global hotkeys, MSIX |
| **Sway** (Linux/Wayland) | `ext-image-copy-capture-v1` / `zwlr-screencopy-v1` | Direct `$SWAYSOCK` IPC (`GET_TREE`) + 2D visual | `wf-recorder` / `wl-screenrec` | Full capture & snap parity |
| **KDE Plasma 6** (CachyOS, Fedora KDE, Arch) | Native `org.kde.KWin.ScreenShot2` D-Bus pipe *(raw-PPM `spectacle` fallback if uninstalled)* | Native `--window` (`CaptureActiveWindow`) + 2D visual in overlay | `gpu-screen-recorder` | Install via package so `.desktop` grants `ScreenShot2` automatically |
| **Niri** (Linux/Wayland) | `ext-image-copy-capture-v1` / `zwlr-screencopy-v1` | 2D visual panel detector (`$NIRI_SOCKET` outputs) | `wf-recorder` / `wl-screenrec` | Native Wayland `wlr-layer-shell` |
| **River, Wayfire, LabWC, COSMIC** | `ext-image-copy-capture-v1` / `zwlr-screencopy-v1` | 2D visual panel detector (`wl_output` + `xdg-output`) | `wf-recorder` / `wl-screenrec` / `gpu-screen-recorder` | Native Wayland `wlr-layer-shell` |

> **Not supported (by design):** **GNOME** (Mutter lacks `wlr-layer-shell` for floating pins and requires interactive portal prompts) and **X11** (Wayland-only on Linux).

---

## Benchmarks

Measured with production `--release` binaries (fat LTO, stripped, `opt-level = 3` on pixel/export/platform crates):

### End-to-end capture latency (`veil capture --screen --oneshot -o out.png`)

| Environment | Resolution | Backend | Median Latency | CPU Time | Peak RSS |
|---|---|---|---|---|---|
| **Sway** (`1.5×` HiDPI) | `1920×1080` | `$SWAYSOCK` + `zwlr-screencopy-v1` | **15 ms** (`13–16 ms`) | **11.2 ms** | **24.1 MB** |
| **KDE Plasma 6** *(installed)* | `1920×1080` | `org.kde.KWin.ScreenShot2` D-Bus pipe | **15 ms** (`14–16 ms`) | **13.7 ms** | **25.6 MB** |
| **River / Wayfire / LabWC** | `1280×720` | `wl_output` + `zwlr-screencopy-v1` | **15 ms** (`7–16 ms`) | **7.5 ms** | **15.7 MB** |
| **Niri 26.04** | `1916×1053` | `$NIRI_SOCKET` + screencopy | **18 ms** *(min 17 ms)* | **13.9 ms** | **23.9 MB** |
| **Windows 11** *(KVM VM)* | `1920×1080` | GDI top-down DIB + AVX2/SSE2 SIMD | **61 ms** (`48 ms` `--window`) | — | — |

### Resident `veil daemon` idle footprint

| Platform | Private RAM | Total RSS / Working Set | Idle CPU | Idle VRAM |
|---|---|---|---|---|
| **Linux (Sway / wlroots / Hyprland)** | **2.40 MB** | **15.81 MB** | **0.0%** | **0 MB** |
| **Linux (KDE Plasma 6)** | **2.93 MB** | **16.49 MB** | **0.0%** | **0 MB** |
| **Windows 11** | **3.80–4.82 MB** | **15.32–17.02 MB** | **0.0%** | **0 MB** |

*(Windows 4K `3840×2160` direct-to-`HGLOBAL` `CF_DIB` clipboard swizzle: **3.17 ms / 10.46 GB/s**; `cursor_pos()`: **0.75 µs/call**.)*

---

## Installation

Pre-built binaries and packages are published on [**GitHub Releases**](https://github.com/grok-insider/veil/releases) with `SHA256SUMS.txt`.

### Windows 10 / 11

- **Portable ZIP (ready to run today):** download `Veil-v<version>-windows-x64.zip`, extract `veil.exe`, and run `veil daemon`.
- **MSIX Package:** `Veil-v<version>-windows-x64.msix` is an unsigned Microsoft Store-ready bundle (includes Per-Monitor-V2 DPI, `runFullTrust`, and the `veil` CLI execution alias). To build and locally self-sign an MSIX for development/sideloading:
  ```powershell
  cargo build --release -p veil
  .\packaging\windows\msix\build-msix.ps1 -SelfSignDev
  ```
- **Optional for MP4/GIF recording on Windows:** install `ffmpeg` on your `PATH` (e.g. `winget install Gyan.FFmpeg`).

### Arch Linux / CachyOS / EndeavourOS

Download `veil-v<version>-linux-x86_64.pkg.tar.zst` from Releases and install:

```bash
sudo pacman -U veil-v*-linux-x86_64.pkg.tar.zst
```

An AUR-ready template is also included at [`packaging/linux/PKGBUILD`](packaging/linux/PKGBUILD).

### Debian / Ubuntu / Pop!_OS

```bash
sudo apt install ./veil-v*-linux-x86_64.deb
```

### Fedora / openSUSE / Nobara

```bash
sudo dnf install ./veil-v*-linux-x86_64.rpm
```

### NixOS / Home Manager

Run directly without installing:

```bash
nix run github:grok-insider/veil
```

Or enable the compositor-aware **Home Manager** module (`inputs.veil.homeManagerModules.default`):

```nix
{
  programs.veil.enable = true;
}
```

That single line installs `veil` (with `.desktop` entry, icons, `wl-clipboard`, `wf-recorder`, and `ffmpeg`), enables the `veil.service` systemd user daemon, and **automatically configures only the compositor you actually use**:

- If `wayland.windowManager.hyprland.enable = true`: adds Veil's `no_anim` `layerrule` and default shortcuts.
- If `wayland.windowManager.sway.enable = true`: adds Veil's default `keybindings`.
- On **Niri, KDE Plasma 6, River, Wayfire, or COSMIC**: emits **zero** Hyprland/Sway config (only the package + systemd user daemon).

Every option can be customized declaratively or left editable in-app via `veil settings` (when `programs.veil.settings` is omitted, `~/.config/veil/config.toml` stays writable):

```nix
{
  programs.veil = {
    enable = true;
    # hyprland.enable / sway.enable auto-detect by default; override explicitly if needed:
    # hyprland.enable = false;
    # sway.enable = false;
    keybindings = {
      capture = "Print";
      screen = "Shift+Print";
      window = "Ctrl+Print";
      pin = "Super+Shift+P";
      restorePins = "Super+Shift+G";
    };
    # Optional: omit to configure everything visually in `veil settings`
    # settings.general.format = "webp";
  };
}
```

### Generic Linux (`.tar.gz`)

```bash
tar -xzf veil-v*-linux-x86_64.tar.gz
cd veil-v*-linux-x86_64
install -Dm755 veil ~/.local/bin/veil
install -Dm644 dev.fabrials.veil.desktop ~/.local/share/applications/dev.fabrials.veil.desktop
```

### Optional Linux runtime tools

| Feature | Recommended package |
|---|---|
| Clipboard *(required on Wayland)* | `wl-clipboard` (`wl-copy` / `wl-paste`) |
| MP4/GIF recording (Hyprland, Sway, Niri, River, Wayfire, LabWC) | `wf-recorder` (or `wl-screenrec`) + `ffmpeg` |
| MP4/GIF recording (KDE Plasma 6, COSMIC) | `gpu-screen-recorder` + `ffmpeg` |
| OCR (`Ctrl+O`, opt-in in config) | `tesseract` |
| HTTP/S3 Upload (`Ctrl+U`, opt-in in config) | `curl` |

### Build from source

```bash
# NixOS / Nix
nix develop
cargo build --release -p veil

# Other Linux (requires Rust 1.85+, pkg-config, libxkbcommon-dev, libwayland-dev, libvulkan-dev)
cargo build --release -p veil

# Windows (requires Rust stable MSVC + Visual Studio Build Tools / Windows SDK)
cargo build --release -p veil
```

---

## Desktop Setup

### Zero-friction setup (`veil setup` + `veil settings`)

After installing Veil on **Hyprland, Sway, Niri, or KDE Plasma 6**, run:

```bash
veil setup            # auto-detects compositor, writes isolated drop-in + enables veil.service
veil setup --dry-run  # preview exact changes without touching any files
veil setup --uninstall
```

- **Hyprland / Sway / Niri:** writes a clean drop-in file (`~/.config/{hypr,sway,niri}/veil.{conf,kdl}`), adds one idempotent `source`/`include` line, enables `systemd --user` `veil.service`, and hot-reloads the compositor. Never overwrites read-only `/nix/store` Home Manager configs.
- **Live shortcut editing:** open **`veil settings` → Shortcuts** to customize all 5 shortcuts visually and click **Apply to \<Compositor\>** (or **Save** to sync automatically). On **Windows 10/11**, saving hot-reloads Win32 `RegisterHotKey` immediately without restarting `veil daemon`.

<details>
<summary>Manual compositor configuration (if you prefer managing dotfiles yourself)</summary>

#### Hyprland (`~/.config/hypr/hyprland.conf`)

```ini
exec-once = veil daemon
layerrule = no_anim on, match:namespace ^veil-(overlay|pin|toast|hud|frame)$

bind = , Print, exec, veil
bind = SHIFT, Print, exec, veil capture --screen
bind = CTRL, Print, exec, veil capture --window
bind = SUPER SHIFT, P, exec, veil pin --clipboard
bind = SUPER SHIFT, G, exec, veil pin --restore
```

#### Sway (`~/.config/sway/config`)

```ini
exec veil daemon
bindsym Print exec veil
bindsym Shift+Print exec veil capture --screen
bindsym Control+Print exec veil capture --window
bindsym Mod4+Shift+p exec veil pin --clipboard
bindsym Mod4+Shift+g exec veil pin --restore
```

#### Niri (`~/.config/niri/config.kdl`)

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

### KDE Plasma 6

1. Install Veil using the `.pkg.tar.zst`, `.rpm`, or `.deb` package so `/usr/share/applications/dev.fabrials.veil.desktop` registers `X-KDE-DBUS-Restricted-Interfaces=org.kde.KWin.ScreenShot2` with KWin (enabling ~15 ms zero-dialog captures without `spectacle`).
2. Run `veil setup` (or `systemctl --user enable --now veil.service`) to autostart the daemon.
3. Bind `veil` (and `veil capture --screen` / `veil capture --window`) under **System Settings → Keyboard → Shortcuts**.

### Windows 10 / 11

Start `veil daemon` (runs silently in the system tray). Global hotkeys are registered automatically via Win32 `RegisterHotKey` (0.0% idle CPU) and can be edited live in **`veil settings` → Shortcuts** (or under `[hotkeys]` in `%APPDATA%\veil\config.toml`):

| Default Windows Hotkey | Action |
|---|---|
| `Alt+Shift+S` | Interactive region capture overlay |
| `Alt+Shift+F` | Instant full-screen capture to clipboard |
| `Alt+Shift+W` | Instant active window capture to clipboard |
| `Alt+Shift+P` | Pin current clipboard image |
| `Alt+Shift+G` | Restore click-through (ghost) pins |

---

## CLI & Shortcuts

### CLI Commands

```bash
veil                              # Interactive region capture (wakes daemon or runs oneshot)
veil daemon                       # Start resident daemon (tray + IPC + 0-VRAM hidden slots)
veil capture --screen             # Instant focused monitor capture to clipboard
veil capture --window             # Instant active window capture to clipboard
veil capture --last               # Repeat previous crop region immediately
veil capture --screen -o out.png  # Save directly to file (or `-` for PNG bytes on stdout)
veil capture --delay 3            # Freeze screen after 3 seconds
veil pin --clipboard              # Pin clipboard image as floating overlay
veil pin image.png                # Pin an image file
veil pin --restore                # Restore click-through (ghost) pins
veil pin --close-all              # Close all floating pins
veil edit [path]                  # Open clipboard image (or file) in Veil's annotator
veil scroll [-o out.png]          # Live vertical scrolling screenshot
veil record [--gif] [--stop]      # Start/stop MP4 or 2-pass GIF recording
veil settings                     # Open settings window (including Shortcuts tab)
veil setup [--dry-run|--uninstall] # Auto-configure compositor drop-in + systemd user service
veil status / veil stop           # Query or stop resident daemon
```

### In-Overlay Shortcuts

| Key | Action |
|---|---|
| `V` | Select / Move / Resize annotations |
| `1` – `9`, `E` | Arrow, Rect, Line, Highlighter, Redact, Text, Step, Spotlight, Smart Erase, Eraser |
| `F` | Toggle Clean Frame card |
| `Shift` + drag | Add multi-region crop |
| `Enter` / `Ctrl+C` | Copy to clipboard |
| `Ctrl+S` | Save to `save_dir` |
| `Ctrl+P` | Pin selection as floating overlay |
| `Ctrl+Z` / `Ctrl+Shift+Z` | Undo / Redo |
| `Ctrl+O` / `Ctrl+U` | Run opt-in OCR / Upload |
| `Esc` | 2-step Escape: clears text → selection → tool → crop → closes |

### Floating Pin Shortcuts

| Key / Input | Action |
|---|---|
| Drag / Scroll | Move pin / Zoom |
| `Shift` + Scroll | Adjust opacity |
| `R` | Rotate 90° |
| `Ctrl+T` | Toggle click-through Ghost Mode (restore via tray or `veil pin --restore`) |
| `Ctrl+C` / `Esc` | Copy pin / Close pin |

---

## Configuration

Config lives at `~/.config/veil/config.toml` (Linux) or `%APPDATA%\veil\config.toml` (Windows), or can be edited visually via `veil settings`.

```toml
[general]
save_dir = "~/Pictures/Screenshots"
filename_template = "%Y-%m-%d_%H-%M-%S"
format = "png"              # "png" | "webp" | "jpeg"
jpeg_quality = 92
export_scale = "native"     # "native" | "logical1x" | "half"
copy_after_save = true
show_toast = true
escape_always_cancels = false

[capture]
include_cursor = false
window_snap = true
loupe_enabled = true
magnifier_zoom = 10

[record]
save_dir = "~/Videos/Recordings"
fps = 60
gif_fps = 15
audio = "system"            # "none" | "system" | "mic" | "both"

[hotkeys]                   # Used by `veil daemon` (Windows) and `veil setup` / `veil settings` (Linux)
enabled = true
capture = "Print"           # Windows default: "Alt+Shift+S"
screen = "Shift+Print"      # Windows default: "Alt+Shift+F"
window = "Ctrl+Print"       # Windows default: "Alt+Shift+W"
pin = "Super+Shift+P"       # Windows default: "Alt+Shift+P"
restore_pins = "Super+Shift+G" # Windows default: "Alt+Shift+G"
```

---

## Architecture

One Cargo workspace with strict hexagonal boundaries:

- **`veil-core`** — Pure domain: `CaptureFrame`, DRM/Wayland 8-bit & 10-bit pixel unpacking, vector geometry, 2D visual panel detector, scrolling stitcher, `Document`, `Annotation`, `SelectionSession`, `Config`. Zero I/O, zero GPU.
- **`veil-export`** — 1:1 CPU crop, destructive redaction, Spotlight, Smart Erase, `tiny-skia` rasterizer, `ab_glyph` IBM Plex Sans text, QR decoding (`rqrr`), Clean Frame, fast PNG/WebP/JPEG encoding.
- **`veil-platform`** — OS adapters for Linux/Wayland (Hyprland, Sway, Niri, River, Wayfire, LabWC, COSMIC, KDE Plasma 6) and Windows 10/11 (GDI, DWM, Win32 clipboard, global hotkeys, `gdigrab`), plus opt-in OCR/Upload/Syl.
- **`veil-ipc`** — Private newline-framed JSON protocol over `$XDG_RUNTIME_DIR/veil/ipc.sock` (`0600` on Linux) or authenticated `127.0.0.1` loopback TCP (`%LOCALAPPDATA%\veil\ipc.addr` on Windows).
- **`veil`** — Single binary powered by [Rune](https://github.com/anomalyco/rune) and [Fabrials UI](https://github.com/grok-insider/fabrials-ui).

## License

[MIT](LICENSE)
