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

## Phase 5 — Layers, Pro Tool Options, Built-in OCR, Image Transforms & Video/GIF Trimmer
- [x] **Ordered Layer Stack (`Alt+L`), Clipboard & Ditox Image Picker (`Ctrl+V` / `Ctrl+Shift+V` / `Alt+D` / drag-drop)**: Z-ordered `Layer` model (`visible`, `locked`, per-layer `opacity`, `Forward`/`Back` reordering, lock/hide/delete filters, paste clipboard image, pick any stored image directly from running `ditoxd` clipboard history, or drop image files onto crop) rendered with 1:1 Z-order parity across GPU preview and `veil-export`.
- [x] **Expanded Contextual Tool Options Row + Eyedropper (`I`) + Custom HSV/Hex Picker**: Arrow (Single / Double head, Solid / Dashed), Shape (Rectangle / Ellipse, `Outline` / `Tint` / `Solid` fill, radius `0/6/12 px`, Dashed), Pen/Highlighter opacity presets, Redact (`Pixelate` / `Blur` / Solid `Black` + strength stepper), Text (`Sans` / `Mono` font family, `Plain` / `Dark` / `Tint` pill badge, size stepper), Step size stepper + reset `#1`, Spotlight dim presets, Aspect presets (`Free` / `1:1` / `4:3` / `16:9` / `9:16`), non-destructive Eyedropper sampling (`I`), and custom SV-square + Hue + Hex (`#RRGGBB`) popover.
- [x] **Built-in Offline OCR & Inline Editable Drawer (`Ctrl+Shift+C` / `Ctrl+O`)**: Enabled by default via `OcrEngine::Auto` (native WinRT `Windows.Media.Ocr` on Windows, bundled `tesseract` on Linux/Nix, or custom `CommandOcr`), configurable language tag in Settings → Extras, and inline OCR drawer copying extracted text without dismissing the overlay.
- [x] **Photo Transforms, Lanczos3 Resize & Centered Obsidian `veil edit`**: Non-destructive D4 rotate/flip (`]`/`[`, `Shift+H`/`Shift+V`, `Alt+0`), live crop resize presets (`50%`/`100%`/`150%`/`200%` + custom `W × H`) exported via Lanczos3 filtering, 10 curated Clean Frame gradients + custom solid backdrop with padding/radius/shadow controls, and centered `#0B0D11` canvas framing in `veil edit`.
- [x] **Fast Video & GIF Trimmer (`veil trim` / post-recording Toast `Trim` button / Tray)**: Non-destructive responsive timeline with `ffmpeg` filmstrip scrubber, draggable In/Out handles, directly resizable & movable middle cuts (`Cut [X]` + drag edges/body + `Del`), playback preview (`ffmpeg` stream + smooth `image` crate GIF playback), lossless MP4 `-c copy` / accurate H.264 / mute audio / 2-pass Bayer palette GIF export (FPS + max width), and atomic `Save Copy` / `Replace Original`.

## Phase 6 — Speed, Resources & Edge Cases
- [x] **Freeze before the editor is ready**: screens photographed in parallel and shown from shared memory before the graphics card is ready (`wayland/cover.rs`), pictures shared instead of copied, shaders compiled ahead of time (`warm_up.rs`), and only the graphics driver in use loaded.
- [x] **Idle resource use**: release GPU resources when a surface hides and the device after five minutes idle. Measure idle CPU and private vs. resident memory with `--bench`.
- [x] **One renderer for the screen and the file** (`veil_export::Renderer`), which draws only what changed, with its own exact rasteriser and Rune's text engine. A long text goes on below at the edge of its region, with the same lines in both.
- [x] **Several screens as one**: one region, one keyboard, one set of tools and one undo, whatever screen they are on, with exact fractional scales, and screens that sleep, vanish, appear or turn in the middle of it.
- [x] **Whatever fails is told, and nothing that was chosen is lost**: a graphics card that starts again, a compositor that does not answer, a full disk, a dead `wl-copy`, a recorder that ends early, a closed terminal, a configuration with mistakes.
- [x] **Redactions**: pixelate and blur use visible surroundings or a neutral pattern, not the underlying pixels. The magnifier, QR and OCR follow the rendered result.
- [x] **Scrolling capture**: reject uncertain matches, keep the last good view and show how to recover when the overlap is lost.
- [x] **Recording that survives**: the raw file plays up to where it got, sound by a program of its own, regions and named screens, countdown, and recordings left behind by a crash found again.
- [x] **A trimmer that cuts at exactly the picture it shows**, plays, and never loses the clip.
- [x] **Adopted from other tools**: copy or save as soon as a region is chosen (`on_release`), format and quality next to Save, a program that runs with every capture (`[after_capture]`), a real preview of the frame with two colours, zoom for opened pictures, moving a region with Space, delays that are counted down, and capture times in `veil status`.
- [x] **Setup that works everywhere it says so**: shortcuts taken in the settings as they are pressed; Hyprland's Lua, Sway and niri, taken back whole with `--uninstall`; a Home Manager module for the three; packages tried on the distributions they are for; an installer for Windows.
- [x] **`veil-e2e`**: the real program in a real compositor with a simulated person, and a graphics card that can be lost.

## Ideas that wait
- `ddagrab` for recording and DXGI for capturing on Windows, which GDI does with more processor.
- Windows of niri, River, Wayfire, LabWC and COSMIC for the snap and for `veil capture --window`, once they tell where those are. Until then a click takes the panel found in the picture.
- One capture session during a whole scrolling capture instead of one for each picture.
- The side of a text as a handle that says where its lines end.

## Known limits
- Very short views, narrow logs and feeds with repeated captions can match the wrong rows without a warning. Include distinctive content in the selection and check the joins before sharing.
- Clipboard change notifications depend on the compositor. Without Wayland data control, an application that is not focused may not learn of a newer copy in another program.
- On Linux the bar and the outline of a recording are in the screenshots that other programs take meanwhile, as no protocol of Wayland leaves a surface out of a picture. They are in none of Veil's own, nor in the recording.
- A text taller than its region is cut at the lower edge, in the preview as well as in the file.
- With `ecosystem.enforce_permissions`, Hyprland asks before every capture until the rule in the README is in its configuration. Answered while nothing moves on a screen, the picture of that one comes only after about 16 seconds.
- In the file that `veil setup` writes, a key that somebody changed by hand is the one of the settings again the next time that Veil starts or saves them. The generated file carries a checksum so even an edit to one existing binding is backed up first.
