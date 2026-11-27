# Veil — Roadmap

> Freeze-first native screenshot & in-place annotation tool in Rust + Rune (`anomalyco/rune`).

## Decisions locked before Phase 0

- **Name & repo:** `veil` in `~/dev/fabrials/opensource/veil` (MIT, `master`).
- **Initial platform scope:** Phase 0 + Phase 1 target 100% Linux/Wayland (Hyprland); Windows backend arrives in Phase 2.
- **Escape flow:** 2-step by default (`escape_always_cancels = false`: 1st `Esc` clears active tool/selection, 2nd `Esc` closes; configurable).
- **History:** No built-in SQLite history DB; clipboard history is delegated to `ditox`, and saved files land in `~/Pictures/Screenshots/`.

## Phase 0 — MVP "Freeze & Copy"
- [x] Cargo workspace scaffolding (`veil-core`, `veil-export`, `veil-platform`, `veil-ipc`, `veil`) + `flake.nix` (`cache.fabrials.com/fabrials` + Home Manager module with Hyprland `layerrule no_anim`).
- [x] Linux Wayland in-memory capture (`ext-image-copy-capture-v1` → `zwlr-screencopy-v1`) with multi-monitor + `XRGB8888`/`ARGB8888`/`XBGR8888`/`ABGR8888`/10-bit `2101010` unpack.
- [x] Resident daemon (`veil daemon`) + Unix socket IPC + `--oneshot` fallback.
- [x] Fullscreen Rune overlay (`OverlayPlacement::FullScreen`, `release_gpu_when_hidden()`).
- [x] Rectangular selection, 4-quad exact cutout veil, 1 px Stormlight border, 8 resize handles, arrow nudge (1 px / Shift = 10 px), `W × H` tabular mono badge, 11×11 pixel-perfect loupe + `C` copy hex.
- [x] CPU PNG/WebP/JPEG export (`veil-export`) → clipboard (`Enter`/`Ctrl+C`) or save (`Ctrl+S`).
- [x] Headless `rune::Runtime` UI tests + deterministic `--snap --scene` fixtures.

## Phase 1 — In-Place Annotation
- [ ] Contextual floating annotation toolbar with the 7 tools (`Arrow`, `Rect`, `Freehand`, `Highlighter`, `Redact`, `Text`, `Step`).
- [ ] Live preview + 1:1 CPU export parity for all 7 tools.
- [ ] Unlimited undo/redo, selection/move/delete of annotations, 6-color palette, scroll-wheel stroke width.
- [ ] Headless `--snap` scenes (`annotated-all`) and `Runtime` tests covering all 7 tools.

## Phase 2 — Floating Pins, Window Snap & Cross-Platform
- [ ] `Ctrl+P` floating Rune pins (drag, wheel zoom, `Alt+wheel` opacity, double-click copy, `drag_out`).
- [ ] Automatic window-under-cursor snap via Hyprland IPC (`j/clients`).
- [ ] Post-capture toast with thumbnail & quick actions.
- [ ] System tray (`rune::tray`) + compact settings window.
- [ ] Windows backend (`DXGI/WGC` + Win32 clipboard + DWM bounds + `rune::shortcuts`).

## Phase 3 — Opt-in Extras
- [ ] Optional OCR (`Ctrl+O`) behind `OcrPort`.
- [ ] Optional S3 / HTTP upload (`Ctrl+U`, disabled by default).
- [ ] Optional Clean Frame wrapper (padding + subtle backdrop).
