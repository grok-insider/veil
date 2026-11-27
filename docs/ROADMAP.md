# Veil — Roadmap

> Freeze-first native screenshot & in-place annotation tool in Rust + Rune (`anomalyco/rune`).

## Decisions locked before Phase 0

- **Name & repo:** `veil` in `~/dev/fabrials/opensource/veil` (MIT, `master`).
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
- [ ] Windows backend (`DXGI/WGC` + Win32 clipboard + DWM bounds + `rune::shortcuts`) — deferred per Linux-first scope.

## Phase 3 — Opt-in Extras
- [x] **OCR (`Ctrl+O`)** behind `OcrPort` (`CommandOcr`, default `tesseract stdin stdout --psm 6`, disabled by default, 0 mandatory build deps).
- [x] **Optional Upload (`Ctrl+U`)** behind `UploadPort` (`CurlUpload`, PUT/POST via `curl`, auth header from env var only, disabled by default).
- [x] **Clean Frame (`K`)**: toggleable architectural card wrapper (padding + subtle obsidian backdrop + soft shadow + 8 px corners) with live preview hint and 1:1 CPU export.
