//! The toolbar: what is on it, and what it looks like.

use rune::{Color, Cursor, El, Icon, Side, Tx, col, icon, row, text};
use veil_core::document::ImageResize;
use veil_core::{
    AudioMode, PALETTE_6, RecordKind, Rgba8, STROKE_PRESETS, SelectionSession, SessionAction, Tool,
};

use super::OverlayState;
use super::cards::{Card, card, grip};
use super::clean_frame::frame_row;
use super::colors::Picked;
use super::commands::{Command, keycaps};
use super::controls::{keycap, keycap_on, line, rule};
use super::file::file_row;
use super::options::tool_options;
use super::transform::transform_row;
use crate::theme::{self, Palette};

/// Where there is less room than this, what is done at the end has no name on its button.
const ROOM_FOR_NAMES: f32 = 880.0;

const COLOR_NAMES: [&str; PALETTE_6.len()] = [
    "Garnet Red",
    "Amber",
    "Yellow",
    "Verdigris Green",
    "Stormlight Blue",
    "Ink White",
];

/// What was opened in the row below the buttons.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ToolbarDrawer {
    /// Nothing: there is what can be chosen for the selected layer or for the tool in hand.
    #[default]
    None,
    Transform,
    CleanFrame,
    File,
}

/// What a button does.
#[derive(Clone, Copy)]
enum Does {
    Run(Command),
    /// Takes that one of the colours.
    Color(usize),
    OtherColor,
    /// Takes that one of the widths.
    Width(usize),
    NextLayout,
    NextSound,
    Open(ToolbarDrawer),
    Cancel,
}

/// What it looks like.
enum Face {
    Icon,
    /// With the key of the tool.
    Tool,
    Count(usize),
    Word(String),
    Color(Rgba8),
    /// The key is on it, and the name where there is room.
    Action {
        named: bool,
        main: bool,
    },
}

struct Button {
    key: String,
    does: Does,
    face: Face,
    on: bool,
    /// There is nothing it could do now.
    off: bool,
}

enum Item {
    Button(Button),
    Line,
}

/// The buttons at the left and at the right end of a row.
type Strip = [Vec<Item>; 2];

fn button(key: impl Into<String>, does: Does, face: Face) -> Button {
    Button {
        key: key.into(),
        does,
        face,
        on: false,
        off: false,
    }
}

impl Button {
    fn on(self, on: bool) -> Self {
        Self { on, ..self }
    }

    fn off(self, off: bool) -> Self {
        Self { off, ..self }
    }
}

/// What is drawn with, and what is done with the region and the layers.
fn first_strip(state: &OverlayState, session: &SelectionSession) -> Strip {
    let run = |key: &str, command| button(key, Does::Run(command), Face::Icon);
    let tools = [Tool::Select]
        .into_iter()
        .chain(Tool::ALL_DRAW)
        .map(|tool| {
            let key = format!("tool-{}", tool.label());
            button(key, Does::Run(Command::Use(tool)), Face::Tool).on(session.tools.active == tool)
        });
    let many = session.region_count() > 1;
    let mut left: Vec<Item> = tools.map(Item::Button).collect();
    left.push(Item::Line);
    let more = run("btn-multi", Command::MoreRegions).on(session.multi_region_mode || many);
    left.push(Item::Button(more));
    if many {
        let layout = Face::Word(session.multi_layout.label().into());
        let layout = button("btn-multi-layout", Does::NextLayout, layout).on(true);
        left.push(Item::Button(layout));
    }
    let count = Face::Count(session.layers.len());
    let steps = [
        run("btn-undo", Command::Undo).off(!session.can_undo()),
        run("btn-redo", Command::Redo).off(!session.can_redo()),
        button("btn-layers", Does::Run(Command::Layers), count).on(state.layers_panel_open),
    ];
    left.extend(steps.map(Item::Button));

    let mut right = Vec::new();
    if state.offers(Command::Scroll) {
        let gif = Does::Run(Command::Record(RecordKind::Gif));
        let sound = Face::Word(session.record_audio.label().into());
        let records = [
            run("btn-scroll", Command::Scroll),
            run("btn-rec-video", Command::Record(RecordKind::Video)),
            button("btn-rec-gif", gif, Face::Word("GIF".into())),
            button("btn-sound", Does::NextSound, sound).on(session.record_audio != AudioMode::None),
        ];
        right.extend(records.map(Item::Button));
    }
    [left, right]
}

/// How it is drawn, and what is done with the picture.
fn second_strip(state: &OverlayState, session: &SelectionSession, named: bool) -> Strip {
    let (_, now) = session.options();
    let colors = PALETTE_6.into_iter().enumerate().map(|(at, color)| {
        let swatch = button(format!("color-{at}"), Does::Color(at), Face::Color(color));
        swatch.on(now.color == color)
    });
    let mut left: Vec<Item> = colors.map(Item::Button).collect();
    let other = !PALETTE_6.contains(&now.color);
    let shown = if other { now.color } else { state.custom_color };
    let choosing = state.color_picker_open && state.picked == Picked::Layer;
    let custom = button("color-custom", Does::OtherColor, Face::Color(shown));
    left.push(Item::Button(custom.on(other || choosing)));
    left.push(Item::Line);
    let lit = session.width_among(&STROKE_PRESETS);
    let widths = ["S", "M", "L"].into_iter().enumerate();
    left.extend(widths.map(|(at, name)| {
        let name = Face::Word(name.into());
        let width = button(format!("stroke-{at}"), Does::Width(at), name);
        Item::Button(width.on(lit == Some(at)).off(!session.has_width()))
    }));
    left.push(Item::Line);
    // What it is for is in use, or can be chosen now.
    let opens = |key: &str, drawer: ToolbarDrawer, face: Face, used: bool| {
        button(key, Does::Open(drawer), face).on(used || state.active_drawer == drawer)
    };
    let turned = !session.transform.is_identity() || session.resize != ImageResize::Original;
    let (transform, frame) = (ToolbarDrawer::Transform, ToolbarDrawer::CleanFrame);
    let picture = [
        opens("btn-transform", transform, Face::Icon, turned),
        opens("btn-clean-frame", frame, Face::Icon, session.clean_frame),
    ];
    left.extend(picture.map(Item::Button));
    if state.offers(Command::ZoomToFit) {
        let run = |key: &str, command, face| Item::Button(button(key, Does::Run(command), face));
        let percent = Face::Word(format!("{}%", session.zoom_percent()));
        left.extend([
            Item::Line,
            run("zoom-out", Command::ZoomOut, Face::Icon),
            run("zoom-fit", Command::ZoomToFit, percent),
            run("zoom-in", Command::ZoomIn, Face::Icon),
        ]);
    }

    let action = |key: &str, command: Command| {
        let main = command == Command::Copy;
        button(key, Does::Run(command), Face::Action { named, main })
    };
    let format = Face::Word(session.export_format.label().into());
    let mut right = Vec::new();
    if session.detected_qr.is_some() {
        right.push(action("btn-qr", Command::CopyCode));
    }
    right.extend([
        action("btn-copy", Command::Copy),
        action("btn-save", Command::Save),
        opens("btn-format", ToolbarDrawer::File, format, false),
        action("btn-pin", Command::Pin),
    ]);
    for (key, command, open) in [
        ("btn-ocr", Command::ReadText, state.ocr_drawer_visible),
        ("btn-upload", Command::Upload, false),
    ] {
        if state.offers(command) {
            right.push(action(key, command).on(open));
        }
    }
    right.extend([
        button("btn-keys", Does::Run(Command::Keys), Face::Icon).on(state.keys_open),
        button("btn-cancel", Does::Cancel, Face::Icon),
    ]);
    [left, right.into_iter().map(Item::Button).collect()]
}

const fn tool_icon(tool: Tool) -> &'static Icon {
    match tool {
        Tool::Select => &theme::ICON_SELECT,
        Tool::Arrow => &theme::ICON_ARROW,
        Tool::Rect => &theme::ICON_RECT,
        Tool::Freehand => &theme::ICON_PEN,
        Tool::Highlighter => &theme::ICON_HIGHLIGHT,
        Tool::Redact => &theme::ICON_REDACT,
        Tool::Text => &theme::ICON_TEXT,
        Tool::Step => &theme::ICON_STEP,
        Tool::Spotlight => &theme::ICON_SPOTLIGHT,
        Tool::SmartErase => &theme::ICON_HEAL,
        Tool::Eyedropper => &theme::ICON_EYEDROPPER,
        Tool::Eraser => &theme::ICON_ERASE,
    }
}

impl Does {
    /// The icon, for those that have one.
    fn icon(self) -> Option<&'static Icon> {
        Some(match self {
            Self::Run(Command::Use(tool)) => tool_icon(tool),
            Self::Run(Command::MoreRegions) => &theme::ICON_MULTI,
            Self::Run(Command::Undo) => &theme::ICON_UNDO,
            Self::Run(Command::Redo) => &theme::ICON_REDO,
            Self::Run(Command::Layers) => &theme::ICON_LAYERS,
            Self::Run(Command::Scroll) => &theme::ICON_SCROLL,
            Self::Run(Command::Record(_)) => &theme::ICON_VIDEO,
            Self::Run(Command::ZoomIn) => &theme::ICON_PLUS,
            Self::Run(Command::ZoomOut) => &theme::ICON_MINUS,
            Self::Run(Command::CopyCode) => &theme::ICON_QR,
            Self::Run(Command::Copy) => &theme::ICON_COPY,
            Self::Run(Command::Save) => &theme::ICON_SAVE,
            Self::Run(Command::Pin) => &theme::ICON_PIN,
            Self::Run(Command::ReadText) => &theme::ICON_OCR,
            Self::Run(Command::Upload) => &theme::ICON_UPLOAD,
            Self::Run(Command::Keys) => &theme::ICON_KEYBOARD,
            Self::Open(ToolbarDrawer::Transform) => &theme::ICON_RESIZE,
            Self::Open(ToolbarDrawer::CleanFrame) => &theme::ICON_FRAME,
            Self::Cancel => &theme::ICON_CLOSE,
            _ => return None,
        })
    }

    /// Its name, what it does, and its keys if it has some.
    fn told(self) -> (&'static str, &'static str, Option<&'static str>) {
        let as_listed = |command: Command| {
            let entry = command.entry();
            (entry.name, entry.does, entry.keys.first().copied())
        };
        match self {
            Self::Run(command) => as_listed(command),
            Self::Open(ToolbarDrawer::CleanFrame) => as_listed(Command::Frame),
            Self::Color(at) => (COLOR_NAMES[at], COLOR_NAMES[at], None),
            Self::OtherColor => ("Custom color", "Choose any other color", None),
            Self::Width(0) => ("Thin", "Thin, or turn the wheel", None),
            Self::Width(1) => ("Medium", "Medium, or turn the wheel", None),
            Self::Width(_) => ("Thick", "Thick, or turn the wheel", None),
            Self::NextLayout => (
                "Layout of the regions",
                "As on the screen, side by side or one below the other",
                Some("Tab"),
            ),
            Self::NextSound => (
                "Sound of recordings",
                "Record what the computer plays, the microphone, both or nothing",
                None,
            ),
            Self::Open(ToolbarDrawer::Transform) => (
                "Transform",
                "Rotate, flip, resize or keep an aspect ratio",
                None,
            ),
            Self::Open(_) => ("File", "Format, quality and size of the file", None),
            Self::Cancel => ("Cancel", "Close without taking anything", Some("Esc")),
        }
    }
}

impl Button {
    fn draw(&self, tips: Side, p: Palette) -> El {
        let does = self.does;
        let (name, tip, keys) = does.told();
        let button = row()
            .key(self.key.as_str())
            .center()
            .radius(theme::RADIUS_CONTROL)
            .label(name)
            .help(tip)
            .help_side(tips);
        let button = self.face(button, name, keys, p).role("button");
        let button = match keys {
            Some(keys) => button.help_keys(keycaps(keys)),
            None => button,
        };
        if self.off {
            return button.disabled(true).cursor(Cursor::Default);
        }
        button
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut OverlayState, tx: &mut Tx| {
                tx.instant();
                s.pressed(does);
            })
    }

    fn face(&self, button: El, name: &'static str, keys: Option<&'static str>, p: Palette) -> El {
        let ink = match self {
            Self { off: true, .. } => p.off,
            Self { on: true, .. } => p.stormlight,
            _ => p.ink,
        };
        let quiet = if self.on { p.stormlight } else { p.ink_muted };
        let (fill, edge) = match self.on {
            true => (p.active, p.stormlight),
            false => (p.surface, p.surface),
        };
        let icon = |size: f32, ink: Color| self.does.icon().map(|ic| icon(ic, size).color(ink));
        let lively = |button: El| match self.off {
            true => button,
            false => button.hover(p.raised),
        };
        let plain = |button: El| lively(button.h(28.0).fill(fill).border(1.0, edge));
        match &self.face {
            Face::Icon => plain(button).w(28.0).children(icon(14.0, ink)),
            Face::Tool => plain(button)
                .px(5.0)
                .gap(3.0)
                .children(icon(14.0, ink))
                .children(keys.map(|keys| text(keys).font(theme::KEYCAP).color(p.ink_muted))),
            Face::Count(count) => plain(button)
                .px(6.0)
                .gap(4.0)
                .children(icon(14.0, ink))
                .child(text(count.to_string()).font(theme::KEYCAP).color(quiet)),
            Face::Word(word) => lively(button)
                .h(22.0)
                .min_w(20.0)
                .px(5.0)
                .fill(if self.on { p.active } else { p.well })
                .border(1.0, if self.on { p.stormlight } else { p.border })
                .child(text(word.as_str()).font(theme::KEYCAP).color(ink)),
            Face::Color(color) => {
                let plus = text("+")
                    .font(theme::KEYCAP)
                    .color(theme::contrasting_ink(*color));
                let (width, edge) = if self.on {
                    (2.0, p.stormlight)
                } else {
                    (1.0, p.border)
                };
                button
                    .size(18.0, 18.0)
                    .fill(theme::rgba8_to_color(*color))
                    .border(width, edge)
                    .children(matches!(self.does, Does::OtherColor).then_some(plus))
            }
            Face::Action { named, main } => {
                let (fill, hover, ink) = match main {
                    true => (p.stormlight, p.stormlight, p.on_stormlight),
                    false => (fill, p.raised, ink),
                };
                let name = named.then(|| text(name).font(theme::LABEL).color(ink));
                // Written short where the tooltip has it in full.
                let hint = keys.map(|keys| match keys.strip_prefix("Ctrl+") {
                    Some(key) => format!("^{key}"),
                    None => keys.to_string(),
                });
                let hint = hint.map(|hint| match main {
                    true => keycap_on(Color::BLACK.alpha(0.18), hint, ink),
                    false => keycap(hint, p),
                });
                button
                    .h(26.0)
                    .px(7.0)
                    .gap(5.0)
                    .fill(fill)
                    .hover(hover)
                    .children(icon(13.0, ink))
                    .children(name)
                    .children(hint)
            }
        }
    }
}

fn strip([left, right]: &Strip, first: Option<El>, tips: Side, p: Palette) -> El {
    let end = |items: &[Item], first: Option<El>| {
        let items = items.iter().map(|item| match item {
            Item::Button(button) => button.draw(tips, p),
            Item::Line => line(p),
        });
        row()
            .shrink()
            .min_w(0.0)
            .flex_wrap()
            .gaps(2.0, 3.0)
            .center_y()
            .children(first.into_iter().chain(items))
    };
    row()
        .w_full()
        .min_h(32.0)
        .px(6.0)
        .flex_wrap()
        .gaps(2.0, 8.0)
        .justify_between()
        .center_y()
        .child(end(left, first))
        .child(end(right, None))
}

/// As wide as what is on it, or as `room`: then what is on it takes more rows.
pub(super) fn toolbar(
    state: &OverlayState,
    session: &SelectionSession,
    room: f32,
    p: Palette,
) -> El {
    let first = first_strip(state, session);
    let second = second_strip(state, session, room >= ROOM_FOR_NAMES);
    let dots = icon(&theme::ICON_GRIP, 14.0).color(p.ink_muted);
    let handle = row().size(14.0, 28.0).center().child(dots);
    let handle = grip(Card::Toolbar, handle);
    let buttons = col()
        .key("toolbar-buttons")
        .w_full()
        .gap(2.0)
        .child(strip(&first, Some(handle), Side::Top, p))
        .child(rule(p))
        .child(strip(&second, None, Side::Bottom, p));
    let below = drawer(state, session, p).map(|drawer| [rule(p), drawer]);
    card(Card::Toolbar, p)
        .max_w(room)
        .py(3.0)
        .gap(2.0)
        .child(buttons)
        .children(below.into_iter().flatten())
}

fn drawer(state: &OverlayState, session: &SelectionSession, p: Palette) -> Option<El> {
    match state.active_drawer {
        ToolbarDrawer::None => tool_options(session, p),
        ToolbarDrawer::Transform => Some(transform_row(state, session, p)),
        ToolbarDrawer::CleanFrame => Some(frame_row(session, p)),
        ToolbarDrawer::File => Some(file_row(session, p)),
    }
}

impl OverlayState {
    fn pressed(&mut self, does: Does) {
        self.hush();
        match does {
            Does::Run(command) => {
                self.run(command);
            }
            Does::Color(at) => self.style(|session| session.set_color(PALETTE_6[at])),
            Does::OtherColor => {
                if self.color_picker_open && self.picked == Picked::Layer {
                    self.color_picker_open = false;
                    return;
                }
                // The one that is on the button, to begin with.
                let custom = self.custom_color;
                self.style(|session| {
                    if PALETTE_6.contains(&session.options().1.color) {
                        session.set_color(custom);
                    }
                });
                self.open_color_picker(Picked::Layer);
            }
            Does::Width(at) => self.style(|session| session.set_stroke_width(STROKE_PRESETS[at])),
            Does::NextLayout => self.style(SelectionSession::cycle_multi_layout),
            Does::NextSound => self.style(SelectionSession::cycle_record_audio),
            Does::Open(drawer) => {
                self.apply_custom_resize_edits();
                if self.active_drawer == drawer {
                    self.close_drawer();
                    return;
                }
                self.active_drawer = drawer;
                if drawer == ToolbarDrawer::CleanFrame
                    && let Some(session) = &mut self.session
                    && !session.clean_frame
                {
                    session.toggle_clean_frame();
                }
            }
            Does::Cancel => self.emit(SessionAction::Cancel),
        }
    }

    pub(super) fn close_drawer(&mut self) {
        self.active_drawer = ToolbarDrawer::None;
        self.show_size();
    }
}
