<p align="center">
  <img src="packaging/windows/assets/veil-icon.svg" width="84" height="84" alt="Veil logo" />
</p>

<h1 align="center">Veil</h1>

<p align="center">
  <strong>Screenshots that freeze the screen first: annotate, pin, scroll, record and trim. Native, in Rust + Rune.</strong>
</p>

<p align="center">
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

- **Freeze-first and exact.** Every screen is taken at once, before you choose anything. Nothing inside the region is
  touched, and the program that writes the file also draws the preview, so what you see is what you get, pixel by pixel.
- **All it takes to explain something.** Arrows, shapes, pen, highlighter, text, numbered steps, spotlight, and pixelate,
  blur or black for what nobody should read. Layers with undo, several regions in one capture, pasted images, rotating
  and resizing, and a frame with a background around it all.
- **It finds what you mean.** A click takes the window under the pointer, or the panel inside it. A magnifier shows the
  pixels and copies their color, and a ruler measures the space between things.
- **More than one screenful.** Pages taller than the screen while you scroll them, MP4 video with optional sound, silent GIFs,
  a trimmer with fast keyframe cuts or precise re-encoding, and floating pins.
- **It reads.** Text and QR codes, on your computer. Uploading, and running a program of yours with every capture, are
  there for whoever turns them on.
- **Out of the way.** Hidden overlays release their GPU resources. Rune keeps the device warm for the next capture,
  then releases it after five minutes of inactivity. Veil has no capture history of its own.

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/assets/idle-select.png" alt="The window under the pointer, and the magnifier" />
      <p align="center"><sub>A click takes the window or the panel under the pointer</sub></p>
    </td>
    <td width="50%" valign="top">
      <img src="docs/assets/settings-shortcuts.png" alt="The shortcuts in the settings of Veil" />
      <p align="center"><sub>Shortcuts are taken as they are pressed, and given to the compositor</sub></p>
    </td>
  </tr>
</table>

---

## Install

From [**GitHub Releases**](https://github.com/grok-insider/veil/releases), with their checksums in `SHA256SUMS.txt`:

| System | |
|---|---|
| **Arch, CachyOS** | `sudo pacman -U veil-*.pkg.tar.zst`, or `makepkg -si` with the `PKGBUILD` |
| **Debian, Ubuntu** | `sudo apt install ./veil-*.deb` |
| **Fedora, openSUSE** | `sudo dnf install ./veil-*.rpm`, or `sudo zypper install ./veil-*.rpm` |
| **Other Linux** | `veil-*-linux-x86_64.tar.gz` has everything in its place under `usr` |
| **Windows 10, 11** | `Veil-*-windows-x64-setup.exe`, or `Veil-*-windows-x64.zip`, which runs from any folder |
| **NixOS, Home Manager** | `programs.veil.enable = true;` with `veil.homeManagerModules.default`, [see below](#nix) |

Then run **`veil setup`** once, except with Home Manager and the Windows installer, which do it themselves. It starts
Veil with your session and gives Hyprland, Sway or niri its shortcuts, in a file of its own next to their configuration.
`--dry-run` shows what it would write, and `--uninstall` takes it back. On other desktops it prints the commands to put
on keys. Use `veil setup --compositor sway --dry-run` to preview a specific compositor. niri needs `include` (25.11 or
later). Keep your own bindings in the main configuration. Veil regenerates its companion file from Settings and backs
up edits to that file beside it (`.veil-backup`, then numbered copies).

On Linux it needs Wayland, and a compositor that lets a program take the screens and draw over them: Hyprland, Sway,
niri, River, Wayfire, LabWC, COSMIC and KDE Plasma 6 do. GNOME does not, and X11 is not supported.

---

## Default Shortcuts

| | Linux | Windows |
|---|---|---|
| Capture a region | `Print` | `Alt+Shift+S` |
| Capture the screen in use | `Shift+Print` | `Alt+Shift+F` |
| Capture the active window | `Ctrl+Print` | `Alt+Shift+W` |
| Pin the image in the clipboard | `Super+Shift+P` | `Alt+Shift+P` |
| Reach the click-through pins again | `Super+Shift+G` | `Alt+Shift+G` |

`veil settings` changes them, written or as they are pressed, and everything else.

The picture of a window is what can be seen of it, on the screen that shows most of it. Hyprland, Sway and KDE Plasma
provide what Veil needs for that. On niri, River, Wayfire, LabWC and COSMIC use a region instead: Veil can detect
panels from pixels, but does not have reliable window bounds.

> **KDE Plasma 6** has them added by hand, in *System Settings → Keyboard → Shortcuts*, with the commands that
> `veil settings` has there to copy. KWin gives its pictures to a Veil that was installed as a package; to any other one,
> through `spectacle`.

---

## Reference

<details>
<summary><strong>CLI commands &amp; in-overlay shortcuts</strong></summary>

```bash
veil                          # capture a region: choose it, annotate it, copy it
veil capture --screen         # the screen in use; also --window and --last
veil capture --copy           # copy the region as soon as it is chosen; also --save
veil capture -o shot.webp     # to a file, by its name; -o - writes a PNG to a pipe
veil capture --delay 3        # after three seconds, counted down on the screen
veil edit shot.png            # annotate a file, what comes from a pipe (-), or the clipboard
veil pin shot.png             # keep it over everything; also --restore and --close-all
veil scroll                   # a page taller than the screen; again when it is done
veil record                   # the screen in use, as MP4; --gif, --last, --region, --screen DP-1
veil record --stop
veil trim clip.mp4            # cut a video or a GIF
veil settings
veil status                   # what it is doing, and how long the last capture took; --json
veil setup                    # start with the session, and have shortcuts
veil daemon | veil stop
```

Every command says more with `--help`. `veil capture` waits when it is asked for a result, prints where it saved it, and
ends with an error when there is none, so that scripts can go by it: `grim -g "$(slurp)" - | veil edit -`,
`veil capture --window -o - | wl-copy`. `veil record` and `veil scroll` answer once they have begun, and whichever ends
them once the file is there.

For a scrolling capture, select an area at least 64 pixels high. Leave some of the previous view visible after
each scroll. If Veil says **Too far · scroll back a little**, go back until it finds the overlap. Repeated rows,
animations and sticky headers can still confuse the join. The stitched image is limited to 268,435,456 pixels.

WebP supports sides up to 16,383 pixels and JPEG up to 65,500. Veil falls back to PNG for automatically named
images that exceed the chosen format's limit. An explicit file extension is respected or reported as an error.
JPEG uses white behind transparent pixels.

Keys while the capture is open. `?` shows them there too, and they also work with other alphabets
and keyboard layouts:

| Keys | |
|---|---|
| **Region** | |
| `F` | Select the whole screen |
| `L` | Select the same region as the last time |
| `M` | Add more regions, as Shift and a drag do |
| `G` | Keep the region in another aspect ratio |
| `Space` | Turn window snap on or off, or hold it to move a region that is being dragged or a picture larger than the screen |
| `Arrows` | Move the region or the selected layer by a pixel, or by ten with Shift |
| `Ctrl`+`Arrows` | Resize the region by a pixel, or by ten with Shift |
| `U` | Measure the space around the pointer, as holding Alt does |
| `Z` | Show or hide the magnifier |
| `C` | Copy the color under the pointer |
| **Tools** | |
| `V` | Move and resize what is drawn |
| `1`, `A` | Draw an arrow |
| `2`, `R` | Draw a rectangle or an ellipse |
| `3`, `D` | Draw by hand |
| `4`, `H` | Mark like a highlighter |
| `5`, `B` | Pixelate, blur or black out |
| `6`, `T` | Write a text |
| `7`, `N` | Put numbered steps |
| `8`, `S` | Dim everything around a part |
| `9`, `W` | Remove something and fill the place with what is around it |
| `0`, `E` | Remove what is drawn |
| `I` | Pick a color from the picture |
| **Layers** | |
| `Ctrl`+`Z` | Take the last step back |
| `Ctrl`+`Y`, `Ctrl`+`Shift`+`Z` | Do again what was undone |
| `Delete`, `Backspace` | Delete the selected layer |
| `Ctrl`+`D` | Duplicate the selected layer |
| `Ctrl`+`]`, `Ctrl`+`PageUp` | Bring the selected layer forward |
| `Ctrl`+`[`, `Ctrl`+`PageDown` | Send the selected layer backward |
| `Alt`+`Arrows` | Select the layer above or below the selected one |
| `Tab` | Next style of the tool or the selected layer, or next layout of the regions |
| `Wheel` | Make lines thicker or thinner, or snap to a part of the window before there is a region |
| `Alt`+`L` | Show or hide the list of layers |
| `Ctrl`+`V` | Put the image in the clipboard on the capture |
| `Alt`+`D`, `Ctrl`+`Shift`+`V` | Put an image from the clipboard history on the capture |
| **Picture** | |
| `]` | Rotate 90° clockwise |
| `[` | Rotate 90° counterclockwise |
| `Shift`+`H` | Mirror from left to right |
| `Shift`+`V` | Mirror from top to bottom |
| `Alt`+`0` | Undo rotating, flipping and resizing |
| `X` | Next size of the file: as on the screen, @1x or half |
| `K` | Put a frame with a background and a shadow around the picture |
| `Ctrl`+`=`, `Ctrl`+`+` | See an opened picture larger, as Ctrl and the wheel do |
| `Ctrl`+`-` | See an opened picture smaller, as Ctrl and the wheel do |
| `Ctrl`+`0` | See all of an opened picture |
| `Ctrl`+`1` | See an opened picture pixel by pixel |
| **Finish** | |
| `Enter`, `Ctrl`+`C` | Copy the picture to the clipboard |
| `Ctrl`+`S` | Save the picture in the folder for screenshots |
| `Ctrl`+`Shift`+`S` | Save the picture where you want |
| `Ctrl`+`P` | Keep the picture on top of all windows |
| `Ctrl`+`O`, `Ctrl`+`Shift`+`C` | Read the text in the picture and copy it |
| `Q` | Copy what the QR codes in the region say |
| `Ctrl`+`U` | Upload the picture and copy its link |
| `Ctrl`+`R` | Record the region as a video |
| `Ctrl`+`G` | Record the region as an animated GIF |
| `Ctrl`+`L` | Capture what is longer than the region while you scroll it |
| `Esc` | Close what is open, then go a step back, then close the capture |
| `?`, `F1` | Show or hide this list |

A floating pin: drag to move it, also to another screen, the wheel or `+`, `-` and `0` for its size,
`Alt`+wheel for its opacity, `R` to rotate it, `H` and `V` to flip it, `Ctrl`+`T` for Ghost Mode,
`Ctrl`+`C` to copy it and `Esc` to close it.

</details>

<details id="nix">
<summary><strong>Home Manager, and compositors configured by hand</strong></summary>

```nix
# flake.nix: inputs.veil.url = "github:grok-insider/veil";
imports = [ inputs.veil.homeManagerModules.default ];

programs.veil = {
  enable = true;
  # The shortcuts go into Hyprland, Sway and niri when Home Manager configures them.
  keybindings.capture = "Print";
  keybindings.pin = null; # none
  # Without `settings`, `veil settings` can change the file itself.
  # settings.general.format = "webp";
};
```

The flake has its builds at `https://cache.fabrials.com/fabrials`.

**Hyprland** since 0.55 (`~/.config/hypr/hyprland.lua`):
```lua
hl.on("hyprland.start", function() hl.exec_cmd("veil daemon") end)
hl.layer_rule({
    name = "veil",
    match = { namespace = "^veil-(overlay|pin|toast|hud|frame)$" },
    no_anim = true,
})
hl.bind("Print", hl.dsp.exec_cmd("veil"))
hl.bind("SHIFT + Print", hl.dsp.exec_cmd("veil capture --screen"))
-- Only with `ecosystem.enforce_permissions`, and it counts from the next start of Hyprland:
hl.permission(".*/bin/veil", "screencopy", "allow")
```

**Sway** (`~/.config/sway/config`):
```ini
exec veil daemon
bindsym --to-code --no-repeat --no-warn Print exec veil
bindsym --to-code --no-repeat --no-warn Shift+Print exec veil capture --screen
```

**niri** (`~/.config/niri/config.kdl`):
```kdl
spawn-at-startup "veil" "daemon"
binds {
    Print repeat=false { spawn "veil"; }
    Shift+Print repeat=false { spawn "veil" "capture" "--screen"; }
}
```

The other commands to put on keys are `veil capture --window` (only in Hyprland, Sway and KDE Plasma),
`veil pin --clipboard` and `veil pin --restore`.

</details>

<details>
<summary><strong>Measuring performance</strong></summary>

`veil status --json` reports the last capture. For a repeatable comparison on Linux, run `cargo build --release -p veil`
then `cargo e2e target/release/veil --bench` in the development shell. The benchmark starts a private two-screen Sway.
It separates the time to see the frozen screen from the time to interact with it. It also measures copying, PNG output,
pointer movement, idle CPU time, and both private and resident memory. Compare like builds on the same GPU, with the
same CPU quota and shader cache state. A screen capture to stdout is not the latency of the interactive overlay.

</details>

<details>
<summary><strong>Configuration, the programs it works with, and building it</strong></summary>

Use `veil settings` for common choices, or edit `~/.config/veil/config.toml`
(`%APPDATA%\veil\config.toml` on Windows). [`config.example.toml`](config.example.toml) has every setting with its
default and what it does. Veil reads it again whenever it changes, tells you what it does not understand in it, and
keeps your comments when it writes, or a copy of the file when it cannot.

```toml
[general]
format = "webp"

[capture]
on_release = "copy"         # copy a region as soon as it is chosen; Shift keeps it open

[after_capture]             # with every file that is saved
command = "rclone copy {file} remote:captures"
```

Upload credentials belong in environment variables available to the process that starts Veil, not in this file.
Uploading and post-capture commands are opt-in. The command receives `{file}` as an argument and `VEIL_EVENT` in its
environment. Veil does not start a shell for it. With `copy_link = true`, Veil copies the first link the program
prints unless it detects a newer copy. In that case the link appears in the notification, or on standard error
for a command without a notification. Set `copy_link = false` to leave the clipboard alone.

OCR and QR detection run locally by default. When Ditox is running, it can also index the text and QR contents of
copied images. Set `[ditox] enabled = false` to disable this integration. Very large images are skipped for automatic
indexing. Tesseract runs with one thread and only enlarges smaller images (up to 2.5 megapixels, below 1.5× scale).

Cover the entire sensitive area, including the edges of letters. Pixelate and Blur draw replacement patterns or a
flat fill based on the visible surroundings, not a reversible filter over the hidden pixels. Use solid black for an
explicit opaque box and check the exported result before sharing.

**Programs it works with** on Linux. The packages bring them or name them, and Veil says so when it lacks one:

| For | |
|---|---|
| The clipboard | `wl-clipboard` |
| Recording, trimming | `ffmpeg`, and `wf-recorder`, `wl-screenrec` or, on KDE Plasma and COSMIC, `gpu-screen-recorder` |
| Reading text | `tesseract` with the data of your languages |
| Uploading | `curl` |
| Opening files, folders and links | `xdg-utils` |

Windows has what it takes to read text and to upload; `winget install ffmpeg` is for recording and trimming.

**Building it.** `cargo build --release -p veil`, in `nix develop` on NixOS, and with the Build Tools of Visual Studio on
Windows. On a shared Linux desktop with systemd and `flock`, run `scripts/check-light.sh` in the development shell
for the workspace tests, or prefix another check with it. It queues checks, lowers their priority and limits each
run, including its child processes, to one CPU core. [`AGENTS.md`](AGENTS.md) describes the other checks.

</details>

---

Built with Rust, [Rune](https://github.com/anomalyco/rune), and [Fabrials UI](https://github.com/grok-insider/fabrials-ui) · [MIT License](LICENSE)
