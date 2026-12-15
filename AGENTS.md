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
  (arrow geometry, double/dashed arrows, rounded rect/ellipse polygons,
  Douglas-Peucker + Catmull-Rom smoothing, annotation hit-testing, 2D panel
  detection, scrolling stitcher), D4 image transforms (`TransformOp`) + Lanczos3
  resize spec + HSV color conversions, `Document`, ordered `Layer` stack
  (`visible`, `locked`, `opacity`, Z-order) wrapping all `Annotation` variants
  (including `Annotation::Image`, `RedactKind::Solid`, extended `TextBg` & shape
  styles) + expanded `CleanFrameStyle` (`FramePreset` + padding/radius/shadow),
  `SelectionSession` (window/panel snap + multi-region + aspect presets +
  non-destructive Eyedropper + in-place editor + undo/redo), `TrimSession`
  (In/Out markers, middle-cut spans, undo/redo, MP4/GIF export settings), and
  `Config` (TOML). Zero I/O, zero Rune.
- **`veil-export`** (`crates/veil-export`): CPU 1:1 crop + D4 pixel/vector
  transform + Lanczos3 `image::imageops::resize` + destructive redaction
  (pixelate/blur/solid black strictly inside rect) + Spotlight + SmartErase +
  `tiny-skia` vector & pasted-image Z-ordered compositing + `ab_glyph` IBM Plex
  Sans SemiBold & IBM Plex Mono Medium text & step numbers + QR decoding
  (`rqrr`) + Clean Frame card wrapper (10 built-in gradients + Custom solid) +
  fast PNG/WebP/JPEG encoder.
- **`veil-platform`** (`crates/veil-platform`): OS adapters. Linux/Wayland
  (Hyprland, Sway, Niri, River, Wayfire, LabWC, COSMIC, KDE Plasma 6): parallel
  multi-monitor capture via `ext-image-copy-capture-v1` with fallback to
  `zwlr-screencopy-v1`, KDE Plasma 6 native `org.kde.KWin.ScreenShot2` D-Bus
  pipe (`CaptureScreen`/`CaptureArea`/`CaptureActiveWindow`), and raw-PPM
  `spectacle -b -n`; direct compositor
  IPC sockets for Hyprland (`j/monitors`, `j/clients`, `j/activewindow`,
  `j/cursorpos`), Sway (`$SWAYSOCK` `GET_OUTPUTS`/`GET_TREE`), and Niri
  (`$NIRI_SOCKET` `Outputs`/`FocusedOutput`), with generic `wl_output` +
  `xdg-output` fallback; Wayland clipboard (`wl-copy`/`wl-paste` image write,
  text copy, image PNG read + `VEIL_CLIPBOARD_MOCK`);
  `wf-recorder`/`wl-screenrec`/`gpu-screen-recorder` + `ffmpeg` MP4 & GIF
  recording + `trim` adapter (`ffprobe` inspection, `ffmpeg` filmstrip/preview/
  stream decode, lossless `-c copy` / accurate x264 / `xfade`/concat multi-cut,
  2-pass Bayer palette GIF, `image` crate decoded GIF preview, atomic save).
  Windows 10/11: Per-Monitor-V2 multi-monitor
  capture (`BitBlt` top-down 32-bit DIB + cursor compositing + persistent
  `OutputCapturer`), DWM `DWMWA_EXTENDED_FRAME_BOUNDS` / `DWMWA_CLOAKED` window
  snap & O(1) active window/cursor, zero-decode Win32 clipboard (`PNG` + direct
  `HGLOBAL` `CF_DIB` + `CF_UNICODETEXT`), `ffmpeg` `gdigrab` MP4 & 2-pass GIF
  recording, embedded PE icon/manifest/`VERSIONINFO`, and MSIX packaging.
  Cross-platform default-enabled offline `OcrPort` (`OcrEngine::Auto`: native
  WinRT `Windows.Media.Ocr` on Windows, `tesseract` on Linux/Unix, or
  `CommandOcr`), opt-in `UploadPort`
  (`CurlUpload` + `FabrialsCloudUpload` for `POST /v1/shares` with E2EE
  XChaCha20-Poly1305 `#<key>` fragment and public modes), non-blocking
  `ditox_bridge` (`clipboard.ingest` JSON-RPC sibling sync for OCR & QR plus
  `entries.list`/`entries.get_thumb`/`entries.get_image` history picker), and
  Syl integration.
- **`veil-ipc`** (`crates/veil-ipc`): Newline-framed JSON protocol over
  `$XDG_RUNTIME_DIR/veil/ipc.sock` (mode `0600` on Unix) or authenticated
  `127.0.0.1` loopback TCP (`%LOCALAPPDATA%\veil\ipc.addr` on Windows) for
  `capture`, `pin`, `edit`, `record`, `scroll`, `trim`, `settings`, `status`,
  `stop`.
- **`veil`** (`crates/veil`, Rune): Single binary with `daemon`, `capture`,
  `pin`, `edit`, `record`, `scroll`, `trim`, `settings`, `setup`, `status`,
  `stop`, `--snap`, and `--list-scenes`. Resident daemon uses
  `App::windowless().keep_running()` + `rune::tray::Tray` + fullscreen
  `veil-overlay` (incl. `overlay_panels` floating Layers panel, built-in Ditox
  History image picker, contextual Row 3 Tool Options / Transform & Resize /
  Clean Frame drawers, HSV+Hex color picker, and inline OCR drawer), floating `veil-pin`, bottom-right `veil-toast` (with
  quick `Trim` button on saved recordings), top-center `veil-hud`, click-through
  `veil-frame` slots (all `release_gpu_when_hidden()` = 0 MB idle VRAM), and
  floating `veil-trim` secondary window (`release_gpu_when_closed()`).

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
cargo run -p veil -- --snap /tmp/veil-layers.png --scene layers-panel
cargo run -p veil -- --snap /tmp/veil-options.png --scene tool-options
cargo run -p veil -- --snap /tmp/veil-transform.png --scene photo-transform
cargo run -p veil -- --snap /tmp/veil-ocr.png --scene ocr-drawer
cargo run -p veil -- --snap /tmp/veil-clean.png --scene clean-frame
cargo run -p veil -- pin --snap /tmp/veil-pin.png --scene pin-floating
cargo run -p veil -- toast --snap /tmp/veil-toast.png --scene toast-copied
cargo run -p veil -- toast --snap /tmp/veil-toast-rec.png --scene toast-recorded
cargo run -p veil -- trim --snap /tmp/veil-trim-video.png --scene trim-video
cargo run -p veil -- trim --snap /tmp/veil-trim-gif.png --scene trim-gif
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
