# AGENTS.md — Veil

Guidance for AI coding agents working in `veil`.

> This file is the source of truth for the architecture. Keep it in sync with
> the code. Every module says at its top what it is for, so here is only what
> no single one of them can say. `docs/ROADMAP.md` tracks progress, and
> `docs/rune.md` has what Rune does that is easy to get wrong.

## What Veil is

A freeze-first native screenshot and in-place annotation tool in Rust + Rune
(`anomalyco/rune`), designed for Fabrials UI 0.12 aesthetics and zero bloat. It
also pins, stitches pages that scroll, records and trims. Named after Shallan's
observant persona *Veil* and the capture veil drawn over the frozen screen.

One Cargo workspace, hexagonal boundaries:

- **`veil-core`**: the domain, with no I/O and no Rune. `session/` is what a
  person does with one frozen screen: regions, tools, layers and one history of
  it all. `Timeline` joins the histories of several screens, and `Choices` goes
  along from one to the next. What comes out is a `Document` (`document.rs`).
  Then `geometry/`, `frame.rs` (`CaptureFrame`, whose pixels are shared and not
  copied), `pixel.rs`, `stitch/` (pages that scroll), `trim.rs`, `shortcut.rs`,
  `filename.rs`, `folders.rs`, and `config.rs` with `config_file.rs`, which
  reads a file with mistakes in it without losing the rest.
- **`veil-export`**: from a `Document` to pixels and files, on the CPU.
  `Renderer` draws all of a document for a file, or parts of it for the screen,
  with the same pixels. Outlines (`fill.rs`, `shapes.rs`) are counted in whole
  numbers, and text goes through `rune-text`, as on the screen. `redact.rs`,
  `heal.rs` (Smart Erase), `clean_frame.rs`, `resize.rs`, `qr.rs`, `encode.rs`,
  `save.rs`.
- **`veil-platform`**: the system it runs on.
  - `wayland/`: pictures of all screens at once (`ext-image-copy-capture-v1`,
    or `zwlr-screencopy-v1`), and `cover.rs`, which has them on screen before
    the graphics card is ready. `kde.rs` for KWin, which has neither protocol.
    `desktop.rs` asks the compositor for what Wayland does not tell (the screen
    in use, windows): `hyprland.rs`, `sway.rs`, `niri.rs`, over `socket.rs`.
  - `windows/`: GDI, DWM, Win32 clipboard, shortcuts, job objects, the console.
  - `record/` and `trim/` over `ffmpeg.rs`, `companion.rs` (a program that goes
    on until told to stop) and `programs.rs` (one that has to end).
  - `clipboard.rs`, `ocr.rs`, `upload/`, `ditox_bridge.rs`, `bus.rs`,
    `private_file.rs`, `folders.rs`, `console.rs`.
- **`veil-ipc`**: how the `veil` command talks to the daemon, one line of JSON
  each way: a private socket, or on Windows a loopback port with a token.
- **`veil`**: the program. `daemon/` is Veil while it runs, `overlay/` the
  frozen screen, and `pin/`, `toast.rs` and `record_hud.rs` the small things
  that float. `trim/` and `settings/` are ordinary windows, each in a process of
  its own that gives everything back when it is closed. `setup/` does
  `veil setup`, `startup.rs` picks the graphics driver and handles signals, and
  `warm_up.rs` has the driver compile what Veil draws with ahead of time.
- **`veil-e2e`**: the real program, a real compositor and a simulated person.
  Not part of what is released.

## How a capture goes

1. A shortcut runs `veil`, which tells the daemon (`daemon/requests.rs`), or
   does the work itself when there is none. The code is the same. One that has
   to do it itself beside a daemon (`--screen -o -`, `--oneshot`) has that one take
   its notices away (`Request::StepAside`). A region for `-o -` is chosen in the
   daemon, which has everything ready, and handed on to the command.
2. `daemon/capture.rs` has every screen photographed in parallel, and
   `wayland/cover.rs` shows the pictures at once from shared memory.
3. `daemon/screens.rs` opens one Rune overlay per screen behind that cover. A
   `Board` keeps them together: one region, one keyboard, one set of tools and
   modifiers, one undo.
4. What is finished on a capture is drawn by the exporter on a thread of its own
   (`overlay/preview.rs`), and what is still changing by the GPU
   (`overlay/paint.rs`), with outlines and text from the same place.
5. `daemon/actions.rs` turns the decision into a clipboard, a file, a pin or an
   upload. Then come the notice (`notices.rs`), the program of
   `[after_capture]` (`after.rs`) and Ditox.

## What holds everywhere

- **One renderer.** Whatever draws a layer belongs in `veil-export/src/steps.rs`,
  and in `overlay/paint.rs` only for as long as it changes. `tests/parts.rs`
  holds what the screen gets and what the file gets equal to the byte. Sizes that
  are constants are in points, times `Document.px_per_pt`.
- **Layers in their order**, always. A spotlight dims the capture and never what
  is drawn on it.
- **Layers stay on their pixels.** They are kept in pixels of the picture and
  shown in points of the screen, and only `show` in `session/view.rs` changes the
  view, so nothing drifts and nothing hidden comes to light. Nothing of a drag is
  kept before the button is let go.
- **Redactions.** Pixelate and blur use only visible surroundings or a neutral
  pattern (`Cover` in `redact.rs`). `tests/hiding.rs` compares the results for
  different secrets. The magnifier, eyedropper, QR and OCR must respect masks.
- **Nothing of Veil's is in a picture.** Whatever takes one has the bar of a
  recording leave the screen and the corner of the notices kept clear. Processes
  of Veil's tell each other through a lock beside the socket when they cover the
  screens or read them (`veil-ipc/src/screens.rs`), and the tray waits until its
  menu has faded.
- **What matters is told to the end.** There is room for one notice, and what is
  new takes it at once. A mistake, and a link that is nowhere else, come back
  after that (`daemon/corner.rs`), also when they came over frozen screens or in
  the middle of a recording.
- **The UI thread waits for nobody.** Files, programs, encoding and sockets go
  on other threads (`Daemon::work_on`, `background`), and an answer that comes
  too late to mean anything changes nothing.
- **Nothing waits for ever.** Programs run through `programs::Run`, which limits
  their time and what they write and ends them with Veil. Sockets, the bus and
  the compositor have limits as well. A command that somebody waits for does not
  take over what stays on screen (`Response::Declined`), and one that comes while
  the daemon ends is told how it ended what it was doing, or does it itself.
- **Nothing that was chosen is lost.** What cannot be copied is saved, and the
  other way round. A screen that goes hands its drawing to another one, an image
  that cannot be pinned is copied, and so is one whose command is gone by the time
  it is there. What was chosen last stays in the clipboard, however late an older
  capture is done (`Clipboard::turn`).
- **Rather lost than wrong.** The stitcher of long pages answers `Lost` instead
  of guessing. Its rules are balanced on many kinds of page: hold a change
  against all of `veil-core/tests/scrolling.rs`.
- **Files are whole or not there** (`save_atomic`, `save_new`), and no name is
  taken from an older file unless somebody asked for exactly that one. The file
  that `veil setup` writes beside a compositor's configuration is Veil's and is
  written anew with every change of a shortcut. What others put in it goes to a
  copy first, and whoever writes it says where.
- **`say!` and `complain!`, never `println!`.** The release build aborts on a
  panic, and printing to a terminal that was closed is one. Clippy denies it.
- **Colours** go through `theme::rgba8_to_color`: Rune's are linear.
- **One list of commands** (`overlay/commands.rs`) makes the keys, the tooltips,
  the card with the keys and the table in the README. **One list of settings**
  (`config.rs`) is held against `config.example.toml` and the settings window.
- **Secrets** are named in the configuration as `$NAME` and come from the
  environment. They reach `curl` through its input, not in its arguments.

## What it may cost

Hidden surfaces free their GPU resources. The graphics device stays warm for
five minutes. Measure before and after with `--bench` below: frozen and ready
are separate milestones, and private memory is not resident memory.

## Build and test

```bash
nix develop
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

On a shared Linux machine with systemd, run `scripts/check-light.sh` in the
shell instead of the default test command. It runs one Cargo job and one test
thread, at low priority, with a CPU quota of one core for the whole process
group including subprocesses. For other checks use e.g. `scripts/check-light.sh
cargo clippy --locked --workspace --all-targets -- -D warnings`. Run one heavy
command at a time. Concurrent calls wait for the same per-user lock for up to
one hour. The wrapper requires `flock` and a user systemd manager and fails
rather than running uncapped.

Pictures of every state, without a window (a debug build, and Vulkan):

```bash
cargo run -p veil -- --list-scenes
cargo run -p veil -- --snap /tmp/veil.png --scene annotated-all
cargo run -p veil -- settings --snap /tmp/veil.png --scene settings-dark
```

`pin`, `toast`, `hud` and `trim` have scenes of their own, like `settings`.

The program itself, in a headless Sway of its own with a simulated person. It
never reaches the desktop, the clipboard or the files of whoever runs it:

```bash
cargo build --release -p veil
cargo e2e target/release/veil               # everything, or --list
cargo e2e target/release/veil escape        # those with "escape" in their name
cargo e2e target/release/veil --bench       # latency and memory
```

`--here` runs in another nested compositor, such as a headless Hyprland.
For other wlroots compositors, such as labwc, put `wlr-randr` with `--json`
support on PATH. Scenarios that need sway or Hyprland commands are left out.
`VEIL_E2E_GPU=nvidia` picks a graphics card, and `VEIL_E2E_COMPILED=<folder>`
keeps the compiled shaders between runs, which saves most of the processor.
Any bug that a unit test cannot show gets a scenario in `scenarios/`.

What a person can do with a session is also done at random, by a seed that a
failure prints. `cargo test -p veil-core walk -- --ignored` goes on with new ones
for three minutes. Whatever is added to the session goes into `act` in
`session/tests/walk.rs` too.

`scripts/check-windows.sh` does for Windows what can be done from Linux: clippy,
and the tests in Wine. `nix flake check` builds the package and checks the
scripts.

## Rules

- **Never open a live overlay on the user's desktop during testing.** Use the
  tests, `--snap`, and `veil-e2e`.
- **Never alter pixels inside the crop rectangle.** The dark veil
  (`rgba(0, 0, 0, 0.48)`) is drawn strictly outside of the regions.
- **2-step Escape by default** (`escape_always_cancels = false`): it closes what
  is open, then goes a step back (text, selection, tool, region), and only then
  closes the capture.
- **No history of captures.** The one of the clipboard is Ditox's. Veil copies,
  or saves files into `save_dir` (`~/Pictures/Screenshots/`).
- **Hyprland `no_anim`:** layer surfaces use the namespaces `veil-overlay`,
  `veil-pin`, `veil-toast`, `veil-hud` and `veil-frame`. `veil setup` and the
  Home Manager module have a rule for them.
- **Design tokens:** Fabrials UI 0.12 (`fabrials-theme`) and the embedded IBM
  Plex Sans and Mono (`tabular-nums`). Text on screen is English.
- **`packaging/`, the README and the example configuration ship.** Change them
  with what they describe. Shortcuts are written in four places: `config.rs`,
  `setup/compositor.rs`, `packaging/nix/home-manager.nix` and the README.
