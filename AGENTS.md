# AGENTS.md — Veil

Guidance for AI coding agents working in `veil`.

> This file is the source of truth for the architecture. Keep it in sync with
> the code. `docs/ROADMAP.md` tracks phase progress.

## What Veil is

A freeze-first native screenshot and in-place annotation tool in Rust + Rune
(`anomalyco/rune`), designed for Fabrials UI 0.12 aesthetics and zero bloat.
Named after Shallan's observant persona *Veil* and the capture veil drawn over
the frozen screen.

One Cargo workspace, hexagonal boundaries:

- **`veil-core`** (`crates/veil-core`): Pure domain — `CaptureFrame`, DRM/Wayland
  pixel unpacking (`XRGB8888`/`ARGB8888`/`XBGR8888`/`ABGR8888` + 10-bit
  `2101010`), `MonitorGeometry`, logical↔physical mapping, shared vector math
  (arrow geometry, Douglas-Peucker + Catmull-Rom smoothing, annotation
  hit-testing, 2D panel detection, scrolling stitcher), `Document`, `Annotation`
  (all 9 tools + Clean Frame), `SelectionSession` (window/panel snap +
  multi-region + in-place editor + undo/redo), `Config` (TOML). Zero I/O, zero Rune.
- **`veil-export`** (`crates/veil-export`): CPU 1:1 crop + destructive redaction
  (pixelate/blur strictly inside rect) + Spotlight + SmartErase + `tiny-skia`
  vector rasterizer + `ab_glyph` IBM Plex Sans SemiBold text & step numbers +
  QR decoding (`rqrr`) + Clean Frame wrapper + fast PNG/WebP/JPEG encoder.
- **`veil-platform`** (`crates/veil-platform`): OS adapters. Linux/Wayland
  (Hyprland, Sway, Niri, River, Wayfire, LabWC, COSMIC, KDE Plasma 6): parallel
  multi-monitor capture via `ext-image-copy-capture-v1` with fallback to
  `zwlr-screencopy-v1`, KDE Plasma 6 native `org.kde.KWin.ScreenShot2` D-Bus
  pipe (`CaptureScreen`/`CaptureArea`/`CaptureActiveWindow`), and raw-PPM
  `spectacle -b -n`; direct compositor
  IPC sockets for Hyprland (`j/monitors`, `j/clients`, `j/activewindow`,
  `j/cursorpos`), Sway (`$SWAYSOCK` `GET_OUTPUTS`/`GET_TREE`), and Niri
  (`$NIRI_SOCKET` `Outputs`/`FocusedOutput`), with generic `wl_output` +
  `xdg-output` fallback; Wayland clipboard (`wl-copy`/`wl-paste` +
  `VEIL_CLIPBOARD_MOCK`); `wf-recorder`/`wl-screenrec`/`gpu-screen-recorder` +
  `ffmpeg` MP4 & GIF recording. Windows 10/11: Per-Monitor-V2 multi-monitor
  capture (`BitBlt` top-down 32-bit DIB + cursor compositing + persistent
  `OutputCapturer`), DWM `DWMWA_EXTENDED_FRAME_BOUNDS` / `DWMWA_CLOAKED` window
  snap & O(1) active window/cursor, zero-decode Win32 clipboard (`PNG` + direct
  `HGLOBAL` `CF_DIB` + `CF_UNICODETEXT`), `ffmpeg` `gdigrab` MP4 & 2-pass GIF
  recording, embedded PE icon/manifest/`VERSIONINFO`, and MSIX packaging.
  Cross-platform opt-in `OcrPort` (`CommandOcr`), opt-in `UploadPort`
  (`CurlUpload` + `FabrialsCloudUpload` for `POST /v1/shares` with E2EE
  XChaCha20-Poly1305 `#<key>` fragment and public modes), non-blocking
  `ditox_bridge` (`clipboard.ingest` JSON-RPC sibling sync for OCR & QR), and
  Syl integration.
- **`veil-ipc`** (`crates/veil-ipc`): Newline-framed JSON protocol over
  `$XDG_RUNTIME_DIR/veil/ipc.sock` (mode `0600` on Unix) or authenticated
  `127.0.0.1` loopback TCP (`%LOCALAPPDATA%\veil\ipc.addr` on Windows) for
  `capture`, `pin`, `edit`, `record`, `scroll`, `settings`, `status`, `stop`.
- **`veil`** (`crates/veil`, Rune): Single binary with `daemon`, `capture`,
  `pin`, `edit`, `record`, `scroll`, `settings`, `setup`, `status`, `stop`,
  `--snap`, and `--list-scenes`. Resident daemon uses `App::windowless().keep_running()` +
  `rune::tray::Tray` + fullscreen `veil-overlay`, floating `veil-pin`,
  bottom-right `veil-toast`, top-center `veil-hud`, and click-through
  `veil-frame` slots (all with `release_gpu_when_hidden()` = 0 MB idle VRAM).

## Build and test

```bash
nix develop
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

Headless UI verification (needs Vulkan, never touches the live desktop):

```bash
cargo run -p veil -- --list-scenes
cargo run -p veil -- --snap /tmp/veil-idle.png --scene idle-select
cargo run -p veil -- --snap /tmp/veil-annotated.png --scene annotated-all
cargo run -p veil -- --snap /tmp/veil-clean.png --scene clean-frame
cargo run -p veil -- pin --snap /tmp/veil-pin.png --scene pin-floating
cargo run -p veil -- toast --snap /tmp/veil-toast.png --scene toast-copied
cargo run -p veil -- settings --snap /tmp/veil-settings-dark.png --scene settings-dark
```

## Rules

- **Never open a live overlay on the user's desktop during testing.** Use
  `cargo test --workspace` (`rune::Runtime` headless) and `--snap --scene`.
- **Never alter pixels inside the crop rectangle.** The dark veil
  (`rgba(0, 0, 0, 0.48)`) is drawn strictly as 4 exterior quads around the crop.
- **1:1 GPU/CPU parity:** redactions apply `veil_export::apply_redact` directly
  to the preview buffer, and arrows/strokes share exact geometry in `veil-core`.
- **2-step Escape by default** (`escape_always_cancels = false`): clears inline
  text → annotation selection → active tool → crop → closes overlay.
- **No internal history database:** clipboard history is delegated to `ditox`;
  Veil copies to clipboard or saves files into `save_dir`
  (`~/Pictures/Screenshots/`).
- **Hyprland `no_anim`:** layer surfaces use namespaces `veil-overlay`,
  `veil-pin`, `veil-toast`, `veil-hud`, and `veil-frame`.
- **Design tokens:** Fabrials UI 0.12 (`fabrials-theme`) + embedded IBM Plex
  Sans / IBM Plex Mono (`tabular-nums`). Text on screen is English.
