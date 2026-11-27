# AGENTS.md — Veil

Guidance for AI coding agents working in `opensource/veil`.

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
  `2101010`), `MonitorGeometry`, logical↔physical mapping, `Document`,
  `Annotation`, `SelectionState`, `Config` (TOML), loupe raster helper. Zero I/O,
  zero Rune.
- **`veil-export`** (`crates/veil-export`): CPU 1:1 crop + destructive redaction
  (pixelate/blur) + `tiny-skia` vector rasterizer + PNG/WebP/JPEG encoder.
- **`veil-platform`** (`crates/veil-platform`): OS adapters. Phase 0–1 target
  Linux/Wayland (Hyprland): parallel multi-monitor capture via
  `ext-image-copy-capture-v1` with fallback to `zwlr-screencopy-v1`, direct
  Hyprland IPC socket (`j/monitors`, `j/clients`, `j/activewindow`,
  `j/cursorpos`), and Wayland clipboard (`wl-copy` detached handoff +
  `VEIL_CLIPBOARD_MOCK` for isolated tests).
- **`veil-ipc`** (`crates/veil-ipc`): Newline-framed JSON protocol over
  `$XDG_RUNTIME_DIR/veil/ipc.sock` (mode `0600`) so `veil capture` wakes the
  resident `veil daemon` in < 1 ms.
- **`veil`** (`crates/veil`, Rune): Single binary with `daemon`, `capture`,
  `--snap`, and `--list-scenes`. Resident daemon uses `App::windowless()` +
  fullscreen `ConfiguredOverlay` with `release_gpu_when_hidden()` (0 MB VRAM
  when idle).

## Build and test

```bash
cargo test --workspace
cargo clippy --workspace --all-targets
```

Headless UI verification (needs Vulkan, never touches the live desktop):

```bash
cargo run -p veil -- --list-scenes
cargo run -p veil -- --snap /tmp/veil-idle.png --scene idle-select
cargo run -p veil -- --snap /tmp/veil-region.png --scene region-toolbar-bottom
cargo run -p veil -- --snap /tmp/veil-flip.png --scene region-toolbar-flip
```

## Rules

- **Never open a live overlay on the user's desktop during testing.** Use
  `cargo test --workspace` (which exercises `rune::Runtime` headless) and
  `--snap --scene`.
- **Never alter pixels inside the crop rectangle.** The dark veil
  (`rgba(0, 0, 0, 0.48)`) is drawn strictly as 4 exterior quads around the crop.
- **2-step Escape by default** (`escape_always_cancels = false`): first `Esc`
  clears an active tool/selection; second `Esc` closes the overlay.
- **No internal history database:** clipboard history is delegated to `ditox`;
  Veil only copies to clipboard or saves files into `save_dir`
  (`~/Pictures/Screenshots/`).
- **Hyprland `no_anim`:** overlays use the namespace `veil-overlay` so Hyprland
  suppresses fade/slide animations via `layerrule`.
- **Design tokens:** Fabrials UI 0.12 (`fabrials-theme`) + embedded IBM Plex
  Sans / IBM Plex Mono (`tabular-nums`). Text on screen is English.
