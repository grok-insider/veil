# What to know about Rune

What cost time to find out while working on Veil, for the revision pinned in `Cargo.toml`. Rune's own guide is
`docs/api-index.md` in its repository.

## Overlays

- `close()` is for good. The loop drops the surface with its state on the next turn, and updates or `after_hidden`
  callbacks that still wait are dropped without running. `hide()` keeps the state and gives the GPU memory back.
- `update` always queues, also on the UI thread and while the overlay is hidden, and keeps the order.
- After a `show()` that fails, Rune hides the overlay and does not try again by itself. `failure()` is cleared as soon
  as the next surface begins to be made, so "no failure" does not mean that it works. `availability` does.
  `daemon/again.rs` shows it again until it is there.
- What an overlay had on the graphics card is dropped when it is hidden (`release_gpu_when_hidden`), and the device five
  minutes after the last one.
- The keyboard comes some time after it is asked for. `El::on_window_focus` on the root says when. Rune's watchdog gives
  an exclusive keyboard back when the loop stands still for two seconds, and does not ask for it again.
- Pictures with a side above 8192 pixels are not drawn. `Pixels::from_shared` takes them without a copy.
- An overlay goes elsewhere with the next picture drawn for it, once per frame at most, while every motion of the
  pointer is an event of its own. Nobody says when it is there, and compositors do not agree on what they count the
  pointer from while a button is held. `pin/drag.rs` has what to do about it. On Hyprland the pointer may
  have moved by the time the press is handled: use the grip from the event and subtract the display origin
  from later global samples. `daemon/pins.rs` coalesces them off the UI thread. A second press without any
  motion can repeat the last window-local coordinates from before the overlay moved, even outside the new
  bounds. Veil remembers the grip and handles a missed press there without changing the system pointer.
- On Wayland all overlays are on the topmost layer, and the one shown last is above the others.
- `OverlayInput::Regions` asks where the pointer is again and again on Windows and macOS.

## Views

- Rune animates every change of the layout unless the handler or the `update` closure calls `tx.instant()`. In a test
  with `rt.frame(0.0)` an animation stands still at its beginning.
- `memo(id, version, …)`: whatever the closure reads has to be in `version`.
  `rt.verify_memos(MemoVerifyMode::STRICT)` can check this in headless tests. The overlay no longer uses memos.
- Only elements with a handler are found by the pointer, and the topmost of them in painting order gets it.
- Siblings that come and go need a `.key(…)`, or those after them take over each other's state.
- `Color` is linear light. `theme::rgba8_to_color` makes one from the colours people write.

## Keys

- `Key::Command` has its letters in lower case. Only chords with Ctrl are mapped to the keys of the US layout on a
  keyboard with another alphabet; Veil does the rest with `on_any_layout`.
- A field that has the keyboard also takes `Ctrl+C` with nothing marked in it.
- Escape during a drag is Rune's, before any handler sees it.
- `Key::Modifier` only comes to an element with `.modifier_keys()`.
- A wheel has `dy > 0` when it is turned up, away from the person. `wheel.rs` is the one place that knows.

## In tests

- Keys, focus and motions of the pointer wait for the next `rt.frame(0.0)`.
- What is changed in `rt.state` is not drawn. What `rt.update(|state, tx| …)` changes is.
- `click(key)` fails for what is outside of the window, and `find(key)` gives the middle of an element. Its box is in
  `rt.elements()`.

## The rest

- `--snap` and `--list-scenes` are only in debug builds.
- Rune prints with `eprintln!`, which ends the program once nobody reads stderr. `console.rs` takes care of that.
- Rune takes issues and no pull requests. Never edit its checkout in `~/.cargo`: other projects build from it.
