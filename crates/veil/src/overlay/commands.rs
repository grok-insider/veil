//! Everything that can be asked for with a key or a button. The keys, the tooltips, the card with all
//! of them and the table in the README come from the one list in here.

use rune::{Key, KeyEvent, PhysicalKeyCode};
use veil_core::document::TransformOp;
use veil_core::geometry::Pt;
use veil_core::{RecordKind, SelectionSession, SessionAction, Tool, Travel};

use super::{OverlayState, PasteFrom, ToolbarDrawer};

/// How much larger one key press or one notch of the wheel makes an opened picture.
pub(super) const ZOOM_STEP: f32 = 1.25;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    Use(Tool),
    WholeScreen,
    LastRegion,
    MoreRegions,
    NextAspect,
    Ruler,
    Magnifier,
    CopyColor,
    Undo,
    Redo,
    Delete,
    Duplicate,
    Raise,
    Lower,
    NextStyle,
    Layers,
    Paste,
    History,
    Turn(TransformOp),
    Straighten,
    NextScale,
    Frame,
    ZoomIn,
    ZoomOut,
    ZoomToFit,
    ActualSize,
    Copy,
    Save,
    SaveAs,
    Pin,
    ReadText,
    CopyCode,
    Upload,
    Record(RecordKind),
    Scroll,
    Keys,
}

pub struct Entry {
    /// `None` for what is more than a press of a key.
    pub command: Option<Command>,
    /// The first ones are on the button.
    pub keys: &'static [&'static str],
    pub name: &'static str,
    pub does: &'static str,
}

const fn entry(
    command: Command,
    keys: &'static [&'static str],
    name: &'static str,
    does: &'static str,
) -> Entry {
    Entry {
        command: Some(command),
        keys,
        name,
        does,
    }
}

const fn hint(keys: &'static [&'static str], name: &'static str, does: &'static str) -> Entry {
    Entry {
        command: None,
        keys,
        name,
        does,
    }
}

const fn tool(tool: Tool, keys: &'static [&'static str], does: &'static str) -> Entry {
    entry(Command::Use(tool), keys, tool.label(), does)
}

pub struct Group {
    pub name: &'static str,
    pub entries: &'static [Entry],
}

pub static GROUPS: [Group; 5] = [
    Group {
        name: "Region",
        entries: &[
            entry(
                Command::WholeScreen,
                &["F"],
                "Whole screen",
                "Select the whole screen",
            ),
            entry(
                Command::LastRegion,
                &["L"],
                "Last region",
                "Select the same region as the last time",
            ),
            entry(
                Command::MoreRegions,
                &["M"],
                "Multi-region",
                "Add more regions, as Shift and a drag do",
            ),
            entry(
                Command::NextAspect,
                &["G"],
                "Aspect ratio",
                "Keep the region in another aspect ratio",
            ),
            hint(
                &["Space"],
                "Window snap",
                "Turn window snap on or off, or hold it to move a region that is being dragged or a picture larger than the screen",
            ),
            hint(
                &["Arrows"],
                "Move",
                "Move the region or the selected layer by a pixel, or by ten with Shift",
            ),
            hint(
                &["Ctrl+Arrows"],
                "Resize",
                "Resize the region by a pixel, or by ten with Shift",
            ),
            entry(
                Command::Ruler,
                &["U"],
                "Ruler",
                "Measure the space around the pointer, as holding Alt does",
            ),
            entry(
                Command::Magnifier,
                &["Z"],
                "Magnifier",
                "Show or hide the magnifier",
            ),
            entry(
                Command::CopyColor,
                &["C"],
                "Copy color",
                "Copy the color under the pointer",
            ),
        ],
    },
    Group {
        name: "Tools",
        entries: &[
            tool(Tool::Select, &["V"], "Move and resize what is drawn"),
            tool(Tool::Arrow, &["1", "A"], "Draw an arrow"),
            tool(Tool::Rect, &["2", "R"], "Draw a rectangle or an ellipse"),
            tool(Tool::Freehand, &["3", "D"], "Draw by hand"),
            tool(Tool::Highlighter, &["4", "H"], "Mark like a highlighter"),
            tool(Tool::Redact, &["5", "B"], "Pixelate, blur or black out"),
            tool(Tool::Text, &["6", "T"], "Write a text"),
            tool(Tool::Step, &["7", "N"], "Put numbered steps"),
            tool(Tool::Spotlight, &["8", "S"], "Dim everything around a part"),
            tool(
                Tool::SmartErase,
                &["9", "W"],
                "Remove something and fill the place with what is around it",
            ),
            tool(Tool::Eraser, &["0", "E"], "Remove what is drawn"),
            tool(Tool::Eyedropper, &["I"], "Pick a color from the picture"),
        ],
    },
    Group {
        name: "Layers",
        entries: &[
            entry(
                Command::Undo,
                &["Ctrl+Z"],
                "Undo",
                "Take the last step back",
            ),
            entry(
                Command::Redo,
                &["Ctrl+Y", "Ctrl+Shift+Z"],
                "Redo",
                "Do again what was undone",
            ),
            entry(
                Command::Delete,
                &["Delete", "Backspace"],
                "Delete",
                "Delete the selected layer",
            ),
            entry(
                Command::Duplicate,
                &["Ctrl+D"],
                "Duplicate",
                "Duplicate the selected layer",
            ),
            entry(
                Command::Raise,
                &["Ctrl+]", "Ctrl+PageUp"],
                "Forward",
                "Bring the selected layer forward",
            ),
            entry(
                Command::Lower,
                &["Ctrl+[", "Ctrl+PageDown"],
                "Backward",
                "Send the selected layer backward",
            ),
            hint(
                &["Alt+Arrows"],
                "Next layer",
                "Select the layer above or below the selected one",
            ),
            entry(
                Command::NextStyle,
                &["Tab"],
                "Style",
                "Next style of the tool or the selected layer, or next layout of the regions",
            ),
            hint(
                &["Wheel"],
                "Size",
                "Make lines thicker or thinner, or snap to a part of the window before there is a region",
            ),
            entry(
                Command::Layers,
                &["Alt+L"],
                "Layers",
                "Show or hide the list of layers",
            ),
            entry(
                Command::Paste,
                &["Ctrl+V"],
                "Paste",
                "Put the image in the clipboard on the capture",
            ),
            entry(
                Command::History,
                &["Alt+D", "Ctrl+Shift+V"],
                "Ditox",
                "Put an image from the clipboard history on the capture",
            ),
        ],
    },
    Group {
        name: "Picture",
        entries: &[
            entry(
                Command::Turn(TransformOp::RotateCw),
                &["]"],
                "Rotate right",
                "Rotate 90° clockwise",
            ),
            entry(
                Command::Turn(TransformOp::RotateCcw),
                &["["],
                "Rotate left",
                "Rotate 90° counterclockwise",
            ),
            entry(
                Command::Turn(TransformOp::FlipH),
                &["Shift+H"],
                "Flip horizontally",
                "Mirror from left to right",
            ),
            entry(
                Command::Turn(TransformOp::FlipV),
                &["Shift+V"],
                "Flip vertically",
                "Mirror from top to bottom",
            ),
            entry(
                Command::Straighten,
                &["Alt+0"],
                "Reset",
                "Undo rotating, flipping and resizing",
            ),
            entry(
                Command::NextScale,
                &["X"],
                "Export scale",
                "Next size of the file: as on the screen, @1x or half",
            ),
            entry(
                Command::Frame,
                &["K"],
                "Clean Frame",
                "Put a frame with a background and a shadow around the picture",
            ),
            entry(
                Command::ZoomIn,
                &["Ctrl+=", "Ctrl++"],
                "Zoom in",
                "See an opened picture larger, as Ctrl and the wheel do",
            ),
            entry(
                Command::ZoomOut,
                &["Ctrl+-"],
                "Zoom out",
                "See an opened picture smaller, as Ctrl and the wheel do",
            ),
            entry(
                Command::ZoomToFit,
                &["Ctrl+0"],
                "Zoom to fit",
                "See all of an opened picture",
            ),
            entry(
                Command::ActualSize,
                &["Ctrl+1"],
                "Actual size",
                "See an opened picture pixel by pixel",
            ),
        ],
    },
    Group {
        name: "Finish",
        entries: &[
            entry(
                Command::Copy,
                &["Enter", "Ctrl+C"],
                "Copy",
                "Copy the picture to the clipboard",
            ),
            entry(
                Command::Save,
                &["Ctrl+S"],
                "Save",
                "Save the picture in the folder for screenshots",
            ),
            entry(
                Command::SaveAs,
                &["Ctrl+Shift+S"],
                "Save as",
                "Save the picture where you want",
            ),
            entry(
                Command::Pin,
                &["Ctrl+P"],
                "Pin",
                "Keep the picture on top of all windows",
            ),
            entry(
                Command::ReadText,
                &["Ctrl+O", "Ctrl+Shift+C"],
                "OCR",
                "Read the text in the picture and copy it",
            ),
            entry(
                Command::CopyCode,
                &["Q"],
                "QR",
                "Copy what the QR codes in the region say",
            ),
            entry(
                Command::Upload,
                &["Ctrl+U"],
                "Upload",
                "Upload the picture and copy its link",
            ),
            entry(
                Command::Record(RecordKind::Video),
                &["Ctrl+R"],
                "Record video",
                "Record the region as a video",
            ),
            entry(
                Command::Record(RecordKind::Gif),
                &["Ctrl+G"],
                "Record GIF",
                "Record the region as an animated GIF",
            ),
            entry(
                Command::Scroll,
                &["Ctrl+L"],
                "Scrolling capture",
                "Capture what is longer than the region while you scroll it",
            ),
            hint(
                &["Esc"],
                "Back",
                "Close what is open, then go a step back, then close the capture",
            ),
            entry(
                Command::Keys,
                &["?", "F1"],
                "Keys",
                "Show or hide this list",
            ),
        ],
    },
];

pub fn entries() -> impl Iterator<Item = &'static Entry> {
    GROUPS.iter().flat_map(|group| group.entries)
}

impl Command {
    pub fn entry(self) -> &'static Entry {
        entries()
            .find(|entry| entry.command == Some(self))
            .expect("every command is in the list")
    }
}

/// The keycaps of a combination: `Ctrl` and `+` for `Ctrl++`.
pub fn keycaps(keys: &'static str) -> impl Iterator<Item = &'static str> {
    let (before, last) = match keys.strip_suffix('+').unwrap_or(keys).rfind('+') {
        Some(plus) => (&keys[..plus], &keys[plus + 1..]),
        None => ("", keys),
    };
    before
        .split('+')
        .filter(|name| !name.is_empty())
        .chain([last])
}

/// How the list writes the keys of `ev`. A Shift that only made a capital or another character is
/// left out unless it is asked for.
fn written(ev: &KeyEvent, with_shift: bool) -> Option<String> {
    let key = match &ev.key {
        Key::Text(typed) => typed.to_uppercase(),
        Key::Command(typed) => typed.to_uppercase().collect(),
        Key::Enter => "Enter".into(),
        Key::Tab => "Tab".into(),
        Key::Delete => "Delete".into(),
        Key::Backspace => "Backspace".into(),
        Key::PageUp => "PageUp".into(),
        Key::PageDown => "PageDown".into(),
        Key::Function(number) => format!("F{number}"),
        _ => return None,
    };
    let ctrl = ev.mods.ctrl || ev.mods.cmd;
    // Windows tells AltGr as both of them. It is only how the character is typed.
    let alt_gr = ctrl && ev.mods.alt && matches!(ev.key, Key::Text(_));
    let mut name = String::new();
    for (held, modifier) in [
        (
            (ctrl && !alt_gr) || matches!(ev.key, Key::Command(_)),
            "Ctrl+",
        ),
        (with_shift, "Shift+"),
        (ev.mods.alt && !alt_gr, "Alt+"),
    ] {
        if held {
            name.push_str(modifier);
        }
    }
    Some(name + &key)
}

/// What the keys of `ev` stand for.
pub fn command_for(ev: &KeyEvent) -> Option<Command> {
    let stands_for = |name: String| {
        entries()
            .find(|entry| entry.keys.contains(&name.as_str()))
            .and_then(|entry| entry.command)
    };
    let shifted = ev.mods.shift.then(|| written(ev, true)).flatten();
    let plain = || written(ev, false).and_then(stands_for);
    shifted.and_then(stands_for).or_else(plain)
}

/// The character of a key on a US keyboard. The keys are called as in the UI Events of the W3C.
pub(crate) fn us_character(key: PhysicalKeyCode) -> Option<char> {
    let name = format!("{key:?}");
    let last = name.chars().last()?;
    match name.as_str() {
        "BracketLeft" => Some('['),
        "BracketRight" => Some(']'),
        "Minus" => Some('-'),
        "Equal" => Some('='),
        "Semicolon" => Some(';'),
        "Quote" => Some('\''),
        "Backquote" => Some('`'),
        "Backslash" => Some('\\'),
        "Comma" => Some(','),
        "Period" => Some('.'),
        "Slash" => Some('/'),
        _ if name.starts_with("Digit") => Some(last),
        _ if name.starts_with("Key") => Some(last.to_ascii_lowercase()),
        _ => None,
    }
}

/// The same key as it is on a US keyboard, when what it types means nothing here: the letters of
/// other alphabets, digits that need Shift, or the keys of something that is not offered now.
pub fn on_any_layout(
    ev: &KeyEvent,
    base: Option<char>,
    physical: Option<PhysicalKeyCode>,
    offered: impl Fn(Command) -> bool,
) -> KeyEvent {
    let means_something = |ev: &KeyEvent| command_for(ev).is_some_and(&offered);
    let typed = match &ev.key {
        Key::Text(typed) => typed.chars().next(),
        Key::Command(typed) => Some(*typed),
        _ => None,
    };
    let foreign = typed.is_some_and(|typed| {
        !typed.is_ascii() || (!ev.mods.shift && !typed.is_ascii_alphanumeric() && typed != ' ')
    });
    if !foreign || means_something(ev) {
        return ev.clone();
    }
    let there = physical.and_then(us_character);
    let others = base.into_iter().chain(there).map(|other| KeyEvent {
        key: match ev.key {
            Key::Command(_) => Key::Command(other),
            _ => Key::Text(other.into()),
        },
        mods: ev.mods,
    });
    others
        .into_iter()
        .find(means_something)
        .unwrap_or_else(|| ev.clone())
}

impl OverlayState {
    /// Whether it makes sense for this capture and with these settings.
    pub(super) fn offers(&self, command: Command) -> bool {
        let session = self.session.as_ref();
        match command {
            Command::ReadText => self.ocr_enabled,
            Command::Upload => self.upload_enabled,
            Command::Record(_) | Command::Scroll => {
                session.is_none_or(SelectionSession::can_record)
            }
            Command::ZoomIn | Command::ZoomOut | Command::ZoomToFit | Command::ActualSize => {
                session.is_some_and(SelectionSession::can_zoom)
            }
            _ => true,
        }
    }

    /// Do it. `false` when there is nothing to do.
    pub fn run(&mut self, command: Command) -> bool {
        if self.session.is_none() || !self.offers(command) {
            return false;
        }
        match command {
            Command::Use(tool) => {
                self.use_tool(tool);
                true
            }
            Command::WholeScreen => {
                self.change(SelectionSession::select_fullscreen);
                true
            }
            Command::LastRegion => {
                let Some(region) = self.last_region_hint else {
                    return false;
                };
                self.change(|session| session.select_physical_region(region));
                true
            }
            Command::MoreRegions => self.on_session(SelectionSession::toggle_multi_region),
            Command::NextAspect => {
                if !self.tell_why_not(SelectionSession::why_not_reshape) {
                    self.change(|session| {
                        session.cycle_aspect_preset();
                        true
                    });
                }
                true
            }
            Command::Ruler => self.on_session(SelectionSession::toggle_ruler),
            Command::Magnifier => {
                self.toggle_magnifier();
                true
            }
            Command::CopyColor => self.copy_color(),
            Command::Undo => self.travel(Travel::Undo),
            Command::Redo => self.travel(Travel::Redo),
            Command::Delete => self.change(SelectionSession::delete_selected_annotation),
            Command::Duplicate => self.change(SelectionSession::duplicate_selected_annotation),
            Command::Raise => self.change(SelectionSession::bring_selected_forward),
            Command::Lower => self.change(SelectionSession::send_selected_backward),
            Command::NextStyle => self.next_style(),
            Command::Layers => {
                let shown = self.has_region();
                self.layers_panel_open ^= shown;
                shown
            }
            Command::Paste => {
                self.take_typed();
                self.paste(PasteFrom::Clipboard, None);
                true
            }
            Command::History => {
                if self.ditox_picker_open {
                    self.close_ditox_picker();
                } else {
                    self.take_typed();
                    self.have_a_region();
                    self.open_ditox_picker();
                }
                true
            }
            Command::Turn(op) => {
                self.tell_why_not(SelectionSession::why_not_turn)
                    || self.change(|session| session.apply_transform(op))
            }
            Command::Straighten => self.change(SelectionSession::reset_transforms),
            Command::NextScale => {
                self.on_session(SelectionSession::cycle_export_scale);
                self.sync_resize_edits();
                true
            }
            Command::Frame => self.on_session(SelectionSession::toggle_clean_frame),
            Command::ZoomIn => self.zoom(|session, at| session.zoom_by(ZOOM_STEP, at)),
            Command::ZoomOut => self.zoom(|session, at| session.zoom_by(1.0 / ZOOM_STEP, at)),
            Command::ZoomToFit => self.zoom(|session, _| session.zoom_to_fit()),
            Command::ActualSize => self.zoom(SelectionSession::zoom_to_actual_size),
            Command::Copy => self.confirm(SelectionSession::confirm_copy),
            Command::Save => self.confirm(SelectionSession::confirm_save),
            Command::SaveAs => self.confirm(SelectionSession::confirm_save_as),
            Command::Pin => self.confirm(SelectionSession::confirm_pin),
            Command::ReadText => {
                self.have_a_region();
                self.trigger_inline_ocr();
                true
            }
            Command::CopyCode => self.copy_codes(),
            Command::Upload => self.confirm(SelectionSession::confirm_upload),
            Command::Record(kind) => self.confirm(|session| session.confirm_record(kind)),
            Command::Scroll => self.confirm(SelectionSession::confirm_scrolling),
            Command::Keys => {
                self.keys_open = !self.keys_open;
                true
            }
        }
    }

    fn has_region(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(SelectionSession::has_region)
    }

    /// Without a region, whatever is done with it is done with all of the screen.
    fn have_a_region(&mut self) {
        if self
            .session
            .as_ref()
            .is_some_and(|session| session.crop.is_none())
        {
            self.change(SelectionSession::select_fullscreen);
        }
    }

    /// Says why something cannot be done now. `false` when it can.
    fn tell_why_not(
        &mut self,
        why_not: impl FnOnce(&SelectionSession) -> Option<&'static str>,
    ) -> bool {
        let why = self.session.as_ref().and_then(why_not);
        if let Some(why) = why {
            self.trouble = Some(why.into());
        }
        why.is_some()
    }

    /// Something that has no step to undo and leaves the text alone that is being typed.
    fn on_session(&mut self, what: impl FnOnce(&mut SelectionSession)) -> bool {
        self.session.as_mut().map(what).is_some()
    }

    pub(super) fn use_tool(&mut self, tool: Tool) {
        self.commit_inline_text();
        self.on_session(|session| session.select_tool(tool));
        self.follow_color();
        self.refresh_loupe();
    }

    fn zoom(&mut self, how: impl FnOnce(&mut SelectionSession, Pt) -> bool) -> bool {
        self.change(|session| {
            let (width, height) = session.view_size();
            let at = session.cursor;
            how(session, at.unwrap_or(Pt::new(width * 0.5, height * 0.5)))
        })
    }

    fn copy_color(&mut self) -> bool {
        let Some(color) = self.color_under_pointer() else {
            let Some(far) = &self.on_far_color else {
                return false;
            };
            far();
            return true;
        };
        let is_begun = self
            .session
            .as_ref()
            .is_some_and(|session| session.crop.is_some() || !session.layers.is_empty());
        if is_begun {
            self.copy_this_color(color);
        } else {
            self.emit(SessionAction::CopyHex(color.to_hex()));
        }
        true
    }

    fn next_style(&mut self) -> bool {
        let Some(session) = &mut self.session else {
            return false;
        };
        if session.toggle_selected_style() {
            return true;
        }
        match session.tools.active {
            Tool::Redact => session.toggle_redact_mode(),
            Tool::Rect => session.toggle_rect_filled(),
            Tool::Text => session.toggle_text_bg(),
            _ if session.region_count() > 1 => session.cycle_multi_layout(),
            _ => return false,
        }
        true
    }

    /// Escape and the right button: close what is open, the last thing first, and only then go back
    /// in the session. A text that is being typed is lost with Escape and kept with the button.
    pub fn step_back(&mut self, keep_typed: bool) {
        self.said = None;
        if self.pasting.give_up() | self.trouble.take().is_some() {
            return;
        }
        let Some(session) = &mut self.session else {
            return;
        };
        let one_by_one = !session.escape_always_cancels;
        if session.editing.is_some() {
            if keep_typed {
                self.commit_inline_text();
            } else if one_by_one && (self.close_a_card() || self.leave_size()) {
                self.go_on_typing();
            } else {
                self.end_typing(|session, _| {
                    session.cancel_text();
                });
            }
            return;
        }
        if session.cancel_drag() {
            self.follow_session();
            return;
        }
        if one_by_one && self.close_something() {
            return;
        }
        let action = self.session.as_mut().and_then(SelectionSession::on_escape);
        self.follow_session();
        if let Some(action) = action {
            self.emit(action);
        }
    }

    /// Closes one of the cards that are in front of the others.
    fn close_a_card(&mut self) -> bool {
        if self.keys_open {
            self.keys_open = false;
        } else if self.color_picker_open {
            self.color_picker_open = false;
        } else if self.ocr_drawer_visible {
            self.close_ocr_drawer();
        } else if self.ditox_picker_open {
            self.close_ditox_picker();
        } else {
            return false;
        }
        true
    }

    fn close_something(&mut self) -> bool {
        if self.close_a_card() {
            return true;
        }
        // The others are only there with a region.
        if !self.has_region() {
            return false;
        }
        if self.active_drawer != ToolbarDrawer::None {
            self.close_drawer();
        } else if self.layers_panel_open {
            self.layers_panel_open = false;
        } else {
            return false;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use rune::Mods;

    use super::*;

    fn text(typed: &str, mods: Mods) -> KeyEvent {
        KeyEvent {
            key: Key::Text(typed.into()),
            mods,
        }
    }

    fn command(typed: char, mods: Mods) -> KeyEvent {
        KeyEvent {
            key: Key::Command(typed),
            mods,
        }
    }

    const NONE: Mods = Mods::NONE;
    const SHIFT: Mods = Mods::SHIFT;
    const ALT: Mods = Mods::ALT;

    #[test]
    fn no_two_commands_have_the_same_keys() {
        let mut all: Vec<&str> = entries().flat_map(|entry| entry.keys).copied().collect();
        let count = all.len();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), count);
        for entry in entries() {
            assert!(!entry.keys.is_empty() && !entry.name.is_empty());
            assert!(!entry.does.ends_with('.'), "{}", entry.does);
        }
    }

    #[test]
    fn every_command_can_be_found_by_its_keys() {
        for entry in entries() {
            let Some(command) = entry.command else {
                continue;
            };
            assert_eq!(command.entry().name, entry.name);
            for keys in entry.keys {
                let caps: Vec<&str> = keycaps(keys).collect();
                let (typed, held) = caps.split_last().unwrap();
                let mods = Mods {
                    shift: held.contains(&"Shift"),
                    alt: held.contains(&"Alt"),
                    ctrl: held.contains(&"Ctrl"),
                    ..NONE
                };
                let key = match *typed {
                    "Enter" => Key::Enter,
                    "Tab" => Key::Tab,
                    "Delete" => Key::Delete,
                    "Backspace" => Key::Backspace,
                    "PageUp" => Key::PageUp,
                    "PageDown" => Key::PageDown,
                    "F1" => Key::Function(1),
                    typed if held.contains(&"Ctrl") => {
                        Key::Command(typed.to_lowercase().chars().next().unwrap())
                    }
                    typed => Key::Text(typed.to_lowercase()),
                };
                assert_eq!(
                    command_for(&KeyEvent { key, mods }),
                    Some(command),
                    "{keys}"
                );
            }
        }
    }

    #[test]
    fn a_plus_can_be_one_of_the_keys() {
        assert!(keycaps("Ctrl++").eq(["Ctrl", "+"]));
        assert!(keycaps("Ctrl+Shift+Z").eq(["Ctrl", "Shift", "Z"]));
        assert!(keycaps("?").eq(["?"]));
    }

    #[test]
    fn capitals_and_shift_do_not_matter_where_nothing_else_is_meant() {
        let tool = |tool| Some(Command::Use(tool));
        assert_eq!(command_for(&text("A", NONE)), tool(Tool::Arrow));
        assert_eq!(command_for(&text("A", SHIFT)), tool(Tool::Arrow));
        assert_eq!(command_for(&text("h", NONE)), tool(Tool::Highlighter));
        let flip = Some(Command::Turn(TransformOp::FlipH));
        assert_eq!(command_for(&text("H", SHIFT)), flip);
        // With Caps Lock.
        assert_eq!(command_for(&text("h", SHIFT)), flip);
        assert_eq!(command_for(&text("?", SHIFT)), Some(Command::Keys));
        assert_eq!(command_for(&command('+', SHIFT)), Some(Command::ZoomIn));
        assert_eq!(command_for(&text("ä", NONE)), None);
    }

    #[test]
    fn a_character_typed_with_alt_gr_is_only_a_character() {
        let alt_gr = Mods {
            ctrl: true,
            alt: true,
            ..NONE
        };
        let turn = Some(Command::Turn(TransformOp::RotateCcw));
        assert_eq!(command_for(&text("[", alt_gr)), turn);
        assert_eq!(command_for(&text("l", ALT)), Some(Command::Layers));
    }

    #[test]
    fn other_alphabets_and_digits_with_shift_work_by_where_the_key_is() {
        // There is only something to zoom in an opened picture.
        let frozen = |command| command != Command::ZoomIn;
        let meant = |ev: KeyEvent, base, at| command_for(&on_any_layout(&ev, base, at, frozen));
        let tool = |tool| Some(Command::Use(tool));
        use PhysicalKeyCode as At;
        assert_eq!(
            meant(text("ф", NONE), Some('ф'), Some(At::KeyA)),
            tool(Tool::Arrow)
        );
        assert_eq!(
            meant(text("Р", SHIFT), Some('р'), Some(At::KeyH)),
            Some(Command::Turn(TransformOp::FlipH))
        );
        assert_eq!(
            meant(text("&", NONE), Some('&'), Some(At::Digit1)),
            tool(Tool::Arrow)
        );
        assert_eq!(
            meant(text("é", NONE), Some('é'), Some(At::Digit2)),
            tool(Tool::Rect)
        );
        assert_eq!(
            meant(text("д", ALT), Some('д'), Some(At::KeyL)),
            Some(Command::Layers)
        );
        // The plus of a German keyboard is where a US one has a bracket.
        let plus = || (command('+', NONE), Some('+'), Some(At::BracketRight));
        let (ev, base, at) = plus();
        assert_eq!(meant(ev, base, at), Some(Command::Raise));
        let (ev, base, at) = plus();
        let opened = on_any_layout(&ev, base, at, |_| true);
        assert_eq!(command_for(&opened), Some(Command::ZoomIn));
        // Where a Spanish keyboard has an accent, a US one has a bracket.
        assert_eq!(
            meant(command('`', NONE), Some('`'), Some(At::BracketLeft)),
            Some(Command::Lower)
        );
        // A Latin letter is that letter, wherever it is.
        assert_eq!(meant(text("y", NONE), Some('y'), Some(At::KeyT)), None);
        assert_eq!(
            meant(text("a", NONE), Some('a'), Some(At::KeyQ)),
            tool(Tool::Arrow)
        );
        // Not the tool of the digit.
        assert_eq!(meant(text("!", SHIFT), Some('1'), Some(At::Digit1)), None);
    }

    /// The README has the same table. When this fails, put what it prints there.
    #[test]
    fn the_readme_lists_the_same_keys() {
        let mut table = String::from("| Keys | |\n|---|---|\n");
        for group in &GROUPS {
            table += &format!("| **{}** | |\n", group.name);
            for entry in group.entries {
                let written = |keys: &&'static str| {
                    let caps: Vec<String> = keycaps(keys).map(|cap| format!("`{cap}`")).collect();
                    caps.join("+")
                };
                let keys: Vec<String> = entry.keys.iter().map(written).collect();
                table += &format!("| {} | {} |\n", keys.join(", "), entry.does);
            }
        }
        let readme = include_str!("../../../../README.md");
        assert!(readme.contains(&table), "README.md should have:\n{table}");
    }
}
