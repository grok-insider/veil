# Veil — Roadmap

> Freeze-first native screenshot & in-place annotation tool in Rust + Rune (`anomalyco/rune`).

## Decisions locked before Phase 0

- **Name & repo:** `veil` in `~/dev/fabrials/veil` (MIT, `master`).
- **Initial platform scope:** Linux/Wayland (Hyprland) first; Windows backend deferred.
- **Escape flow:** Multi-step by default (`escape_always_cancels = false`: clears inline text / selection / active tool / crop before closing; configurable).
- **History:** No built-in SQLite history DB; clipboard history is delegated to `ditox`, and saved files land in `~/Pictures/Screenshots/`.

## Phase 0 — MVP "Freeze & Copy"
- [x] Cargo workspace scaffolding (`veil-core`, `veil-export`, `veil-platform`, `veil-ipc`, `veil`) + `flake.nix` (`cache.fabrials.com/fabrials` + Home Manager module).
- [x] Linux Wayland parallel in-memory capture (`ext-image-copy-capture-v1` → `zwlr-screencopy-v1`) with 8-bit & 10-bit HDR unpack.
- [x] Resident daemon (`veil daemon`) + Unix socket IPC + `--oneshot` fallback.
- [x] Fullscreen Rune overlay (`OverlayPlacement::FullScreen`, `release_gpu_when_hidden()`).
- [x] Rectangular selection, 4-quad exact cutout veil, 1 px Stormlight border, 8 resize handles, arrow nudge (1 px / Shift = 10 px), `W × H` tabular mono badge, 11×11 pixel-perfect loupe + `C` copy hex.
- [x] CPU PNG/WebP/JPEG export (`veil-export`) → clipboard (`Enter`/`Ctrl+C`) or save (`Ctrl+S`).
- [x] Headless `rune::Runtime` UI tests + deterministic `--snap --scene` fixtures.

## Phase 1 — In-Place Annotation
- [x] Contextual two-row floating toolbar with all 7 tools (`1`/`A` Arrow, `2`/`R` Rect, `3`/`D` Freehand, `4`/`H` Highlighter, `5`/`B` Redact with `Tab` Pixelate ↔ Blur, `6`/`T` inline Text via `rune::TextEdit`, `7`/`N` auto-increment Step) + `V` Select/move/recolor/delete.
- [x] Live preview + 1:1 CPU export parity (shared arrow & Catmull-Rom geometry in `veil-core`, live CPU `apply_redact` parity, embedded IBM Plex Sans SemiBold glyphs in `veil-export`).
- [x] Unlimited undo/redo (`Ctrl+Z` / `Ctrl+Shift+Z`), 6-color Fabrials palette, `S/M/L` & scroll-wheel stroke width, `Shift` 45°/square constraints.
- [x] Headless `--snap` scenes (`annotated-all`, `clean-frame`) and `Runtime` tests covering the full annotation flow.

## Phase 2 — Floating Pins, Window Snap, Toast, Tray & Settings (Linux/Wayland)
- [x] `Ctrl+P` & `veil pin <file.png>` floating always-on-top Rune pins (drag, wheel zoom 50–400%, `Alt+wheel` opacity 20–100%, double-click/`Ctrl+C` copy, `Esc`/right-click close).
- [x] Automatic hover window snap via Hyprland IPC socket (`j/clients` + `j/monitors`, single-click snaps, `Space` toggles).
- [x] Discreet bottom-right post-capture toast overlay (`veil-toast`) with thumbnail, status, quick `Pin`, and 4 s auto-dismiss.
- [x] System tray (`rune::tray::Tray` SNI) + minimalist Fabrials UI 0.12 Settings window (`veil settings`, dark/light themes, atomic `config.toml` save).
- [x] Windows 10/11 backend (Per-Monitor-V2 multi-monitor GDI/DIB freeze capture + `OutputCapturer` scrolling, Win32 `PNG` + `CF_DIB` + `CF_UNICODETEXT` clipboard, DWM `DWMWA_EXTENDED_FRAME_BOUNDS` / `DWMWA_CLOAKED` window snap & active window, authenticated loopback TCP IPC, FFmpeg `gdigrab` MP4/GIF recording, `rune::tray` + `rune::shortcuts` global hotkeys).

## Phase 3 — Opt-in Extras
- [x] **OCR (`Ctrl+O`)** behind `OcrPort` (`CommandOcr`, default `tesseract stdin stdout --psm 6`, disabled by default, 0 mandatory build deps).
- [x] **Optional Upload (`Ctrl+U`)** behind `UploadPort` (`CurlUpload`, PUT/POST via `curl`, auth header from env var only, disabled by default).
- [x] **Clean Frame (`K`)**: toggleable architectural card wrapper (padding + subtle obsidian backdrop + soft shadow + 8 px corners) with live preview hint and 1:1 CPU export.

## Phase 4 — Multi-Region, Pro Tools, Scrolling Capture & Video/GIF Recording
- [x] **Multi-Region selection (`Shift+drag` / `M`)**: exact Y-band sweep veil cutout (`compute_veil_quads`), numbered region badges, `Tab` layout cycle (`Row` / `Col` / `Map`), and `Ctrl+P` `Multi-Pin` spawning independent pins at each region's screen position.
- [x] **Repeat Last Region (`veil capture --last` / `L`)**: persists last `(monitor, PhysicalRect)` in `$XDG_CACHE_HOME/veil/last-region.json`.
- [x] **Upgraded Floating Pins**: spawn on captured monitor & exact crop position, `R` rotate 90°, `H`/`V` flip, `Ctrl+T` native Wayland click-through ghost mode (`OverlayInput::None`), `veil pin --clipboard` / `--restore` / `--close-all`, and `veil edit` (re-annotate clipboard or disk images).
- [x] **Auto Pixel Ruler (`Alt` / `U`)** & **Smart Hierarchy Wheel**: 4-ray color-edge pixel ruler + scroll-wheel stepping across Hyprland windows, visual UI boxes, and display bounds.
- [x] **Spotlight (`8`)**, **Smart Erase (`9`)**, **Aspect Ratio Lock (`G`: 16:9 / 4:3 / 1:1)**, **Export Scale (`X`: Native / `@1x` / 50%)**, **Auto QR Code Detector (`rqrr`, `Q`)**, and **Ask Syl (`Ctrl+I`)**.
- [x] **Vertical Scrolling Capture (`veil scroll` / toolbar Scroll)**: pure-Rust `ScrollingStitcher` with live `veil-hud` frame/height readout.
- [x] **Video MP4 & Animated GIF Recording with PipeWire Audio (`veil record` / `Ctrl+R` MP4 / `Ctrl+G` GIF)**: `wf-recorder` + `ffmpeg` 2-pass palette GIF + `Mute`/`System`/`Mic`/`Sys+Mic` audio + live top-center `veil-hud` timer & Stop pill.
