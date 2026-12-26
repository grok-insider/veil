//! What happens with every key.

use rune::{Key, KeyEvent, Mods, TextEdit, Tx};

use super::OverlayState;
use super::commands::{Command, command_for, on_any_layout};

pub fn on_key(state: &mut OverlayState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    // With the Super key they are for the desktop.
    if ev.mods.logo && !matches!(ev.key, Key::Modifier { .. }) {
        return false;
    }
    let (base, physical) = (tx.key_base(), tx.physical_key());
    let ev = on_any_layout(ev, base, physical, |command| state.offers(command));
    // Another screen could not tell a key that is held from one that is pressed again.
    if tx.key_repeat() && !repeats(&ev) {
        // It may have been pressed before the drag began.
        if is_space(&ev)
            && let Some(session) = &mut state.session
        {
            session.hold(true);
        }
        return is_space(&ev) || command_for(&ev).is_some();
    }
    if let Some(redirect) = state.on_key_redirect.clone()
        && redirect(&ev, true)
    {
        return true;
    }
    on_key_direct(state, &ev, tx)
}

/// A key was let go. Only the space bar, Shift and Alt mean something for as long as they are held.
pub fn on_key_up(state: &mut OverlayState, ev: &KeyEvent) -> bool {
    if !is_space(ev) && !matches!(ev.key, Key::Modifier { .. }) {
        return false;
    }
    if let Some(redirect) = state.on_key_redirect.clone()
        && redirect(ev, false)
    {
        return true;
    }
    on_key_up_direct(state, ev)
}

/// A key that was let go, for this screen.
pub fn on_key_up_direct(state: &mut OverlayState, ev: &KeyEvent) -> bool {
    if matches!(ev.key, Key::Modifier { .. }) {
        return state.hold_modifiers(ev.mods);
    }
    let session = state.session.as_mut();
    session.is_some_and(|session| session.hold(false))
}

/// A key for this screen, wherever it was pressed.
pub fn on_key_direct(state: &mut OverlayState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if state.session.is_none() {
        return false;
    }
    tx.instant();
    let shown = state.hold_modifiers(ev.mods);
    if matches!(ev.key, Key::Modifier { .. }) {
        return shown;
    }
    if ev.key == Key::Escape {
        state.step_back(false);
        return true;
    }
    let told = state.hush();
    let done = if state.is_editing() {
        while_typing(state, ev)
    } else if in_history(state, ev, tx) {
        true
    } else if is_space(ev) {
        if let Some(session) = &mut state.session
            && !session.hold(true)
        {
            session.toggle_window_snap();
        }
        true
    } else if let Some(way) = arrow(ev) {
        go(state, ev.mods, way, tx)
    } else {
        run(state, ev)
    };
    done || told
}

/// Does what the keys of `ev` stand for.
fn run(state: &mut OverlayState, ev: &KeyEvent) -> bool {
    let Some(command) = command_for(ev) else {
        return false;
    };
    let done = state.run(command);
    if command == Command::History {
        // Whoever opens it with the keys goes on with them.
        state.ditox_marked = state.ditox_picker_open.then_some(0);
    }
    done
}

/// What the text field did not take for itself.
fn while_typing(state: &mut OverlayState, ev: &KeyEvent) -> bool {
    match ev.key {
        Key::Enter if !ev.mods.shift => {
            state.commit_inline_text();
            true
        }
        // They have to do with all of the capture.
        Key::Command(_) | Key::Function(_) => run(state, ev),
        _ => false,
    }
}

/// While an image of the history is marked, the arrows go to another one and Enter takes it.
fn in_history(state: &mut OverlayState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(marked) = state.marked_image().filter(|_| ev.mods == Mods::NONE) else {
        return false;
    };
    let last = state.ditox_items.len().saturating_sub(1);
    let to = match ev.key {
        Key::Left => marked.saturating_sub(1),
        Key::Right => (marked + 1).min(last),
        Key::Up if marked > 1 => marked - 2,
        Key::Down if marked / 2 < last / 2 => (marked + 2).min(last),
        Key::Up | Key::Down => marked,
        Key::Enter => {
            state.pick_marked_image();
            return true;
        }
        _ => return false,
    };
    state.ditox_marked = Some(to);
    if let Some(image) = state.ditox_items.get(to) {
        tx.scroll_into_view(format!("ditox-item-{}", image.id));
    }
    true
}

/// Moves the region or the selected layer, or resizes the region, or selects another layer.
fn go(state: &mut OverlayState, mods: Mods, (dx, dy): (i32, i32), tx: &mut Tx) -> bool {
    if mods.cmd || mods.ctrl {
        return state.change(|session| session.resize_region(dx, dy));
    }
    if !mods.alt {
        return state.change(|session| session.nudge(dx, dy));
    }
    let above = dx > 0 || dy < 0;
    let selected = state.change(|session| session.select_next_layer(above));
    if state.layers_panel_open
        && let Some(session) = &state.session
        && let Some(id) = session.selected
        && let Some(at) = session.layers.iter().position(|layer| layer.id == id)
    {
        tx.scroll_into_view(format!("layer-row-{at}"));
    }
    selected
}

/// The keys that a field with the keyboard would take for itself, or that would only take the
/// keyboard away from it.
pub(super) fn before_a_field(state: &mut OverlayState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    match ev.key {
        Key::Escape => {
            tx.instant();
            state.step_back(false);
            true
        }
        Key::Tab if tx.focused() == Some("inline-text-input") => {
            tx.instant();
            state.run(Command::NextStyle);
            true
        }
        // A field takes it also when nothing is marked in it that could be copied.
        Key::Command('c') if !ev.mods.shift && !ev.mods.alt => {
            let reading = tx.focused() == Some("ocr-text-input");
            let field = tx.focused().and_then(|key| state.field(key));
            if field.is_none_or(|edit| edit.anchor != edit.focus) {
                return false;
            }
            tx.instant();
            if reading {
                // It would go away with the capture.
                state.copy_read_text();
                return true;
            }
            state.run(Command::Copy)
        }
        _ => false,
    }
}

fn is_space(ev: &KeyEvent) -> bool {
    matches!(&ev.key, Key::Text(typed) if typed == " ")
}

/// How far an arrow key goes.
fn arrow(ev: &KeyEvent) -> Option<(i32, i32)> {
    let step = if ev.mods.shift { 10 } else { 1 };
    match ev.key {
        Key::Left => Some((-step, 0)),
        Key::Right => Some((step, 0)),
        Key::Up => Some((0, -step)),
        Key::Down => Some((0, step)),
        _ => None,
    }
}

/// Whether a key that is held does it again and again.
fn repeats(ev: &KeyEvent) -> bool {
    arrow(ev).is_some()
        || command_for(ev).is_some_and(|command| {
            matches!(
                command,
                Command::Undo
                    | Command::Redo
                    | Command::Raise
                    | Command::Lower
                    | Command::ZoomIn
                    | Command::ZoomOut
            )
        })
}

impl OverlayState {
    /// Shift and Alt change what the pointer does, and Alt shows the ruler. Returns whether that
    /// changes what is shown.
    pub fn hold_modifiers(&mut self, mods: Mods) -> bool {
        let session = self.session.as_mut();
        session.is_some_and(|session| session.hold_modifiers(mods.shift, mods.alt))
    }

    /// Whether a text is being typed on the capture.
    pub(super) fn is_editing(&self) -> bool {
        let session = self.session.as_ref();
        session.is_some_and(|session| session.editing.is_some())
    }

    /// Whether anything is being typed, on the capture or in a card.
    pub fn is_typing(&self) -> bool {
        let mut fields = FIELDS.iter().filter_map(|key| self.field(key));
        self.is_editing() || fields.any(|edit| edit.focused)
    }

    /// What is in the field with this key.
    fn field(&self, key: &str) -> Option<&TextEdit> {
        Some(match key {
            "inline-text-input" => &self.text_edit,
            "xform-w-input" => &self.resize_w_edit,
            "xform-h-input" => &self.resize_h_edit,
            "picker-hex-input" => &self.picker_hex_edit,
            "ocr-text-input" => &self.ocr_text_edit,
            _ => return None,
        })
    }
}

const FIELDS: [&str; 5] = [
    "inline-text-input",
    "xform-w-input",
    "xform-h-input",
    "picker-hex-input",
    "ocr-text-input",
];
