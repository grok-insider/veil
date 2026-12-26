//! What the window shows, section by section.

use std::path::Path;

use chrono::{DateTime, Local};
use rune::{Cx, El, LiveRegion, ScrollSpec, Tx, col, el, row, spacer, text};
use veil_core::{
    AudioMode, CaptureEvent, CleanFrameStyle, Config, ExportScale, FramePreset, HotkeyAction,
    ImageFormat, OcrEngine, OnRelease, RecordEncoder, RedactMode, ShareExpiry, ShareMode,
    ThemeMode, UploadMethod, UploadProvider,
};
use veil_platform::ocr::{self, Language};

use super::controls::{
    HEIGHT, button, check, choice, line, note, problem, rule, segment, swatch, tab, text_box, tick,
};
use super::fields::Field;
use super::pressed::Waiting;
use super::{Languages, Section, SettingsState, Told};
use crate::autostart::Switch;
use crate::setup::Shortcuts;
use crate::theme::{self, Palette};

const SIDEBAR_WIDTH: f32 = 156.0;
const PADDING: f32 = 24.0;
/// What a form is comfortable to read in. A larger window leaves the rest empty.
const MOST_WIDTH: f32 = 680.0;
/// Below this there is no room for a label beside its control.
const LEAST_WIDTH: f32 = 380.0;
/// A list shows a little more than so many of its rows, to tell that there are others.
const ROWS: f32 = 5.0;
const ROW_HEIGHT: f32 = 28.0;

const SCROLL: ScrollSpec = ScrollSpec {
    stick_bottom: false,
};

pub fn view(state: &SettingsState, cx: &mut Cx<SettingsState>) -> El {
    let theme = state.config.appearance.theme.dark();
    let p = theme::palette(theme.unwrap_or_else(|| cx.system_dark()));
    cx.focus_ring(2.0, 1.0, p.stormlight);
    cx.press_on_return();
    let width = cx.window_size().0 - SIDEBAR_WIDTH - 2.0 * PADDING;
    let (config, problems) = state.read();
    let page = Page {
        state,
        config,
        problems,
        p,
        is_narrow: width < LEAST_WIDTH,
        now: cx.wall_time().into(),
    };
    row()
        .key("settings")
        .on_window_focus(|state: &mut SettingsState, has_it, tx| {
            if has_it {
                state.look_again(tx);
            }
        })
        .w_full()
        .h_full()
        .fill(p.page)
        .child(sidebar(state, p))
        .child(el().w(1.0).h_full().fill(p.separator))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .h_full()
                .child(
                    col()
                        .key(format!("page-{}", state.section.label()))
                        .role("tabpanel")
                        .label(state.section.label())
                        .w_full()
                        .grow(1.0)
                        .shrink()
                        .min_h(0.0)
                        .scroll(SCROLL)
                        .scroll_margin(PADDING)
                        .child(page.content()),
                )
                .child(rule(p))
                .child(footer(state, p, page.is_narrow)),
        )
}

fn sidebar(state: &SettingsState, p: Palette) -> El {
    let tabs = Section::ALL.map(|section| {
        let label = section.label();
        let is_on = state.section == section;
        tab(p, format!("tab-{label}"), label, section.icon(), is_on).on_press(
            move |state: &mut SettingsState, tx: &mut Tx| {
                tx.instant();
                state.go_to(section, tx);
            },
        )
    });
    col()
        .w(SIDEBAR_WIDTH)
        .h_full()
        .px(10.0)
        .py(16.0)
        .fill(p.sidebar)
        .child(
            text("Veil settings")
                .px(10.0)
                .pb(12.0)
                .font(theme::HEADING)
                .color(p.ink),
        )
        .child(
            col()
                .key("sections")
                .role("tablist")
                .label("Sections")
                .focus_group()
                .w_full()
                .gap(2.0)
                .children(tabs),
        )
        .child(spacer())
        .child(
            text(env!("CARGO_PKG_VERSION"))
                .px(10.0)
                .font(theme::MONO_READOUT)
                .color(p.ink_muted),
        )
}

/// The buttons stay where they are, however long the words are.
fn footer(state: &SettingsState, p: Palette, is_narrow: bool) -> El {
    let (words, color) = match &state.told {
        Some(Told::Bad(words)) => (words, p.danger),
        Some(Told::Good(words)) => (words, p.ink),
        None => (&state.file, p.ink_muted),
    };
    let words = text(words)
        .key("told")
        .live_region(LiveRegion::Polite)
        .font(theme::NOTE)
        .color(color)
        .wrap_anywhere()
        .max_lines(8);
    let cancel = button(p, "cancel", "Cancel", false, !state.is_busy)
        .on_press(|_: &mut SettingsState, tx: &mut Tx| tx.close_window());
    let save = button(p, "save", "Save", true, state.can_save())
        .on_press(|state: &mut SettingsState, tx: &mut Tx| state.save(tx));
    let buttons = row().gap(16.0).child(cancel).child(save);
    let footer = if is_narrow {
        col().gap(8.0).child(words.w_full())
    } else {
        let beside = words.grow(1.0).shrink().min_w(0.0);
        row().gap(16.0).child(beside.py((HEIGHT - 16.0) / 2.0))
    };
    footer
        .w_full()
        .px(PADDING)
        .py(12.0)
        .items_end()
        .child(buttons)
}

/// The section that is open, with everything that was typed in its place.
struct Page<'a> {
    state: &'a SettingsState,
    config: Config,
    problems: Vec<(Field, String)>,
    p: Palette,
    is_narrow: bool,
    now: DateTime<Local>,
}

impl Page<'_> {
    fn content(&self) -> El {
        let content = col()
            .w_full()
            .max_w(MOST_WIDTH + 2.0 * PADDING)
            .px(PADDING)
            .py(20.0)
            .gap(20.0);
        match self.state.section {
            Section::General => content
                .child(self.saving())
                .child(rule(self.p))
                .child(self.veil()),
            Section::Capture => content.child(self.capture()),
            Section::Editor => content
                .child(self.redactions())
                .child(rule(self.p))
                .child(self.clean_frame()),
            Section::Recording => content.child(self.recording()),
            Section::Text => content
                .child(self.reading())
                .child(rule(self.p))
                .child(self.ditox()),
            Section::Sharing => content
                .child(self.upload())
                .child(rule(self.p))
                .child(self.program()),
            Section::Shortcuts => content.child(self.shortcuts()),
        }
    }

    fn saving(&self) -> El {
        let general = &self.config.general;
        let folder = self.state.folders.for_captures(&general.save_dir);
        let next = self
            .config
            .next_save_path(&self.state.folders, self.now, general.format);
        let next = next.strip_prefix(&folder).unwrap_or(&next).display();
        self.group("Captures")
            .child(self.folder(Field::SaveDir, "Folder", &folder))
            .child(self.text(
                Field::FileName,
                "File name",
                "",
                &format!("The next one would be {next}"),
            ))
            .child(self.choice(
                "format",
                "Format",
                "",
                general.format,
                &[ImageFormat::Png, ImageFormat::Webp, ImageFormat::Jpeg],
                ImageFormat::label,
                |config, format| config.general.format = format,
            ))
            .children((general.format == ImageFormat::Jpeg).then(|| {
                self.number(
                    Field::Quality,
                    "Quality",
                    "%",
                    "Less of it makes smaller files",
                )
            }))
            .child(self.choice(
                "size",
                "Size",
                match general.export_scale {
                    ExportScale::Native => "Every pixel of the screen",
                    ExportScale::Logical1x => "As large as it looks on a scaled screen",
                    ExportScale::Half => "Half as wide and half as high",
                },
                general.export_scale,
                &[
                    ExportScale::Native,
                    ExportScale::Logical1x,
                    ExportScale::Half,
                ],
                ExportScale::label,
                |config, scale| config.general.export_scale = scale,
            ))
            .child(self.check(
                "copy-after-save",
                "Clipboard",
                "Copy what is saved as well",
                "",
                general.copy_after_save,
                |config| flip(&mut config.general.copy_after_save),
            ))
    }

    fn veil(&self) -> El {
        let general = &self.config.general;
        let autostart = self.state.autostart.as_ref().map(|switch| {
            let words = "The shortcuts work as soon as you sign in";
            let check = check(self.p, "autostart", "Start with Windows", words, switch.on);
            self.line(
                "Start",
                check.on_press(|state: &mut SettingsState, tx: &mut Tx| {
                    tx.instant();
                    if let Some(Switch { on, .. }) = &mut state.autostart {
                        flip(on);
                    }
                    state.touched();
                }),
            )
        });
        self.group("Veil")
            .child(self.choice(
                "theme",
                "Theme",
                "",
                self.config.appearance.theme,
                &[ThemeMode::System, ThemeMode::Dark, ThemeMode::Light],
                ThemeMode::label,
                |config, theme| config.appearance.theme = theme,
            ))
            .child(self.check(
                "notices",
                "Notices",
                "Say where each capture went",
                "What goes wrong is always told",
                general.show_toast,
                |config| flip(&mut config.general.show_toast),
            ))
            .child(self.check(
                "escape",
                "Escape",
                "Escape closes the overlay at once",
                "Otherwise it first lets go of the tool, and then of the region",
                general.escape_always_cancels,
                |config| flip(&mut config.general.escape_always_cancels),
            ))
            .children(autostart)
    }

    fn capture(&self) -> El {
        let capture = &self.config.capture;
        self.group("Capture")
            .child(self.choice(
                "on-release",
                "After choosing",
                match capture.on_release {
                    OnRelease::Edit => "The region stays open to draw on it",
                    OnRelease::Copy => "The region is copied, and Veil closes",
                    OnRelease::Save => "The region is saved, and Veil closes",
                },
                capture.on_release,
                &[OnRelease::Edit, OnRelease::Copy, OnRelease::Save],
                OnRelease::label,
                |config, on_release| config.capture.on_release = on_release,
            ))
            .child(self.check(
                "window-snap",
                "Window snap",
                "Snap to the window under the pointer",
                "A click takes all of it. Space turns this off and on",
                capture.window_snap,
                |config| flip(&mut config.capture.window_snap),
            ))
            .child(self.check(
                "loupe",
                "Magnifier",
                "Show the pixels around the pointer",
                "Z shows and hides it, and C copies the color in the middle",
                capture.loupe_enabled,
                |config| flip(&mut config.capture.loupe_enabled),
            ))
            .children(
                capture
                    .loupe_enabled
                    .then(|| self.number(Field::Zoom, "", "times as large", "")),
            )
            .child(self.check(
                "cursor",
                "Pointer",
                "Keep the pointer in the picture",
                "",
                capture.include_cursor,
                |config| flip(&mut config.capture.include_cursor),
            ))
            .child(self.check(
                "remember-tools",
                "Tools",
                "Start with the color and sizes used last",
                "",
                capture.remember_tools,
                |config| flip(&mut config.capture.remember_tools),
            ))
    }

    fn redactions(&self) -> El {
        self.group("Editor").child(self.choice(
            "redact",
            "Redact with",
            "What the tool starts with",
            self.config.appearance.redact_mode,
            &[RedactMode::Pixelate, RedactMode::Blur, RedactMode::Solid],
            RedactMode::label,
            |config, mode| config.appearance.redact_mode = mode,
        ))
    }

    fn clean_frame(&self) -> El {
        let look = &self.config.appearance;
        let style = look.clean_frame_style();
        // Colors of one's own are picked on a capture or written in the file, and few have any.
        let own = [style, self.state.saved.appearance.clean_frame_style()]
            .iter()
            .any(CleanFrameStyle::has_own_ground)
            .then_some(FramePreset::Custom);
        let swatches = FramePreset::ALL_BUILTINS
            .into_iter()
            .chain(own)
            .map(|preset| {
                let key = format!("preset-{}", preset.label());
                let is_on = style.preset == preset;
                swatch(self.p, key, &CleanFrameStyle { preset, ..style }, is_on).on_press(
                    move |state: &mut SettingsState, tx: &mut Tx| {
                        tx.instant();
                        state.change(|config| config.appearance.clean_frame_preset = preset);
                    },
                )
            });
        let presets = row()
            .key("presets")
            .role("radiogroup")
            .label("Background")
            .focus_group()
            .w_full()
            .flex_wrap()
            .gap(6.0)
            .children(swatches);
        self.group("Clean Frame")
            .child(self.check(
                "clean-frame",
                "Frame",
                "Start with a frame around the capture",
                "K puts it on and takes it off",
                look.clean_frame,
                |config| flip(&mut config.appearance.clean_frame),
            ))
            .child(self.line("Background", presets))
            .child(self.number(Field::Margin, "Margin", "pixels", ""))
            .child(self.number(Field::Corners, "Corners", "pixels round", ""))
            .child(self.check(
                "clean-shadow",
                "Shadow",
                "Cast a shadow on the background",
                "",
                look.clean_frame_shadow,
                |config| flip(&mut config.appearance.clean_frame_shadow),
            ))
    }

    fn recording(&self) -> El {
        let record = &self.config.record;
        let folder = self.state.folders.for_recordings(&record.save_dir);
        self.group("Recording")
            .child(self.folder(Field::RecordDir, "Folder", &folder))
            .child(self.number(Field::Fps, "Video", "frames a second", ""))
            .child(self.number(Field::GifFps, "GIF", "frames a second", ""))
            .child(self.choice(
                "sound",
                "Sound",
                "",
                record.audio,
                &[
                    AudioMode::None,
                    AudioMode::System,
                    AudioMode::Mic,
                    AudioMode::Both,
                ],
                |audio| match audio {
                    AudioMode::None => "None",
                    AudioMode::System => "System",
                    AudioMode::Mic => "Microphone",
                    AudioMode::Both => "Both",
                },
                |config, audio| config.record.audio = audio,
            ))
            .child(self.choice(
                "encoder",
                "Encode with",
                match record.encoder {
                    RecordEncoder::Auto => {
                        "The graphics card where it can, which spares the processor"
                    }
                    RecordEncoder::Software => {
                        "The processor, for when the graphics card gets it wrong"
                    }
                },
                record.encoder,
                &[RecordEncoder::Auto, RecordEncoder::Software],
                |encoder| match encoder {
                    RecordEncoder::Auto => "Auto",
                    RecordEncoder::Software => "Processor",
                },
                |config, encoder| config.record.encoder = encoder,
            ))
            .child(self.number(
                Field::Countdown,
                "Countdown",
                "seconds",
                "Counted down on screen before it begins",
            ))
            .child(self.check(
                "open-trimmer",
                "Afterwards",
                "Open the recording in the trimmer",
                "",
                record.open_trim_after_record,
                |config| flip(&mut config.record.open_trim_after_record),
            ))
    }

    fn reading(&self) -> El {
        let ocr = &self.config.ocr;
        let group = self.group("Text in captures").child(self.check(
            "ocr",
            "Text",
            "Read the text in captures",
            "On this computer. Nothing is sent anywhere",
            ocr.enabled,
            |config| flip(&mut config.ocr.enabled),
        ));
        if !ocr.enabled {
            return group;
        }
        let system = if cfg!(target_os = "windows") {
            "Windows"
        } else {
            "tesseract"
        };
        let group = group.child(self.choice(
            "engine",
            "Read with",
            match ocr.engine {
                OcrEngine::Auto => "Whatever this computer has",
                OcrEngine::System | OcrEngine::Command => "",
            },
            ocr.engine,
            &[OcrEngine::Auto, OcrEngine::System, OcrEngine::Command],
            move |engine| match engine {
                OcrEngine::System => system,
                engine => engine.label(),
            },
            |config, engine| config.ocr.engine = engine,
        ));
        if ocr.engine == OcrEngine::Command {
            let words = "It is given a PNG to read, and writes the text out";
            return group.child(self.text(Field::OcrCommand, "Command", "", words));
        }
        group.child(self.line("Languages", self.languages()))
    }

    fn languages(&self) -> El {
        let written = &self.config.ocr.language;
        let (missing, installed) = match &self.state.languages {
            Languages::Unasked | Languages::Asked => {
                return note(self.p, "Looking for them…").py(8.0);
            }
            Languages::Unknown(reason) => return problem(self.p, reason).py(8.0),
            Languages::Found { missing, installed } => (missing, installed),
        };
        let rows = missing.len() + installed.len();
        let mut list = col()
            .key("languages")
            .role("listbox")
            .label("Languages")
            .focus_group()
            .w_full()
            .padding(2.0);
        let mut is_first = true;
        for language in missing.iter().chain(installed) {
            let is_on = ocr::is_written(language, written, installed);
            let is_missing = missing.contains(language);
            list = list.child(self.language(language, is_on, is_missing, is_on && is_first));
            is_first &= !is_on;
        }
        let most = (ROWS + 0.5) * ROW_HEIGHT;
        let none = || {
            if cfg!(target_os = "windows") {
                return "those of Windows".to_string();
            }
            let names = ocr::by_default(installed)
                .iter()
                .map(|own| own.name.as_str());
            names.collect::<Vec<_>>().join(", ")
        };
        let words = match ocr::codes(written).next() {
            None => format!("With none chosen, {}", none()),
            Some(_) => String::new(),
        };
        col()
            .w_full()
            .gap(4.0)
            .child(
                col()
                    .key("languages-scroll")
                    .w_full()
                    .h((rows as f32 * ROW_HEIGHT + 4.0).min(most))
                    .scroll(SCROLL)
                    .radius(theme::RADIUS_CONTROL)
                    .fill(self.p.well)
                    .border(1.0, self.p.border)
                    .child(list),
            )
            .children((!words.is_empty()).then(|| note(self.p, words)))
    }

    fn language(&self, language: &Language, is_on: bool, is_missing: bool, is_first: bool) -> El {
        let p = self.p;
        let chosen = language.clone();
        let row = row()
            .key(format!("language-{}", language.code))
            .role("option")
            .label(&language.name)
            .checked(is_on)
            .focusable(true)
            .focus_selected(is_first)
            .w_full()
            .h(ROW_HEIGHT)
            .px(8.0)
            .gap(10.0)
            .center_y()
            .radius(theme::RADIUS_KEYCAP)
            .hover(p.hover)
            .cursor(rune::Cursor::Pointer)
            .on_press(move |state: &mut SettingsState, tx: &mut Tx| {
                tx.instant();
                state.choose_language(&chosen);
            })
            .child(tick(p, is_on))
            .child(text(&language.name).font(theme::BODY).color(p.ink));
        if is_missing {
            row.child(text("not installed").font(theme::NOTE).color(p.danger))
        } else {
            row
        }
    }

    fn ditox(&self) -> El {
        let ditox = &self.config.ditox;
        let group = self.group("Ditox").child(self.check(
            "ditox",
            "History",
            "Find copied captures by what is in them",
            "Ditox keeps what was copied, and searches it",
            ditox.enabled,
            |config| flip(&mut config.ditox.enabled),
        ));
        if !ditox.enabled {
            return group;
        }
        group.child(
            self.line(
                "By",
                self.checks()
                    .child(self.tick_box(
                        "ditox-text",
                        "Their text",
                        ditox.ingest_ocr_sibling,
                        |config| flip(&mut config.ditox.ingest_ocr_sibling),
                    ))
                    .child(self.tick_box(
                        "ditox-qr",
                        "Their QR codes",
                        ditox.ingest_qr_sibling,
                        |config| flip(&mut config.ditox.ingest_qr_sibling),
                    )),
            ),
        )
    }

    fn upload(&self) -> El {
        let upload = &self.config.upload;
        let group = self.group("Upload").child(self.check(
            "upload",
            "Upload",
            "Offer to upload a capture and copy its link",
            "Ctrl+U does it in the overlay",
            upload.enabled,
            |config| flip(&mut config.upload.enabled),
        ));
        if !upload.enabled {
            return group;
        }
        let group = group.child(self.choice(
            "server",
            "Server",
            "",
            upload.provider,
            &[UploadProvider::Generic, UploadProvider::FabrialsCloud],
            UploadProvider::label,
            |config, provider| config.upload.provider = provider,
        ));
        let token = "The variable of the environment that has it. The token itself is never kept";
        if upload.provider == UploadProvider::FabrialsCloud {
            return group
                .child(self.text(Field::Endpoint, "Address", "https://", ""))
                .child(self.text(Field::Token, "Token", "SHARE_TOKEN", token))
                .child(self.choice(
                    "share-mode",
                    "Seen by",
                    match upload.share_mode {
                        ShareMode::E2ee => "Only the link has the key to see it",
                        ShareMode::Public => "The server sees it too, and can show a preview",
                    },
                    upload.share_mode,
                    &[ShareMode::E2ee, ShareMode::Public],
                    |mode| match mode {
                        ShareMode::E2ee => "Who has the link",
                        ShareMode::Public => "Everyone",
                    },
                    |config, mode| config.upload.share_mode = mode,
                ))
                .child(self.choice(
                    "share-expiry",
                    "Kept for",
                    "",
                    upload.share_expiry,
                    &[
                        ShareExpiry::Hours24,
                        ShareExpiry::Days7,
                        ShareExpiry::Days30,
                        ShareExpiry::BurnAfterRead,
                    ],
                    ShareExpiry::label,
                    |config, expiry| config.upload.share_expiry = expiry,
                ));
        }
        group
            .child(self.text(
                Field::Endpoint,
                "Address",
                "https://example.com/{filename}",
                "{filename} stands for the name of the image",
            ))
            .child(self.choice(
                "method",
                "Method",
                "",
                upload.method,
                &[UploadMethod::Put, UploadMethod::Post],
                UploadMethod::label,
                |config, method| config.upload.method = method,
            ))
            .child(self.text(
                Field::FormName,
                "Form field",
                "file",
                "For a server that takes a form, always as a POST. Empty for the image alone",
            ))
            .child(self.text(
                Field::Headers,
                "Headers",
                "X-Api-Key: $SHARE_KEY",
                "One in each line. What begins with $ comes from the environment",
            ))
            .child(self.text(Field::Token, "Token", "SHARE_TOKEN", token))
            .child(self.text(
                Field::LinkPath,
                "Link in answer",
                "url",
                "Where it is in an answer in JSON, such as files.0.url",
            ))
            .child(self.text(
                Field::LinkBase,
                "Link base",
                "https://example.com/",
                "What goes before the name of the image when the answer has no link",
            ))
    }

    fn program(&self) -> El {
        let after = &self.config.after_capture;
        let events = CaptureEvent::ALL.map(|event| {
            let label = event.label();
            let is_on = after.on.contains(&event);
            check(self.p, format!("after-{label}"), label, "", is_on).on_press(
                move |state: &mut SettingsState, tx: &mut Tx| {
                    tx.instant();
                    state.change(|config| {
                        let on = &mut config.after_capture.on;
                        // In the order they are always in, so that both ways lead back.
                        let has = |other: &CaptureEvent| on.contains(other) != (*other == event);
                        *on = CaptureEvent::ALL.into_iter().filter(has).collect();
                    });
                },
            )
        });
        self.group("Program")
            .child(self.text(
                Field::Command,
                "Command",
                "rclone copy {file} remote:shots",
                "Run with every capture. {file} stands for its path, and no shell sees it",
            ))
            .child(self.line("Run after", self.checks().children(events)))
            .child(self.number(
                Field::TimeLimit,
                "Time limit",
                "seconds",
                "0 not to wait for it, as when it opens a window",
            ))
            .child(self.check(
                "copy-link",
                "Link",
                "Copy the first link it writes out",
                "",
                after.copy_link,
                |config| flip(&mut config.after_capture.copy_link),
            ))
    }

    fn shortcuts(&self) -> El {
        let group = self.group("Shortcuts");
        let compositor = match &self.state.shortcuts {
            Shortcuts::ByHand(advice) => {
                let commands = self.state.actions.iter().map(|action| {
                    let (command, label) = (action.command(), action.label());
                    let words = text(command)
                        .key(format!("command-{label}"))
                        .font(theme::CODE)
                        .color(self.p.ink)
                        .selectable(true)
                        .w(200.0);
                    let copy = button(self.p, format!("copy-{label}"), "Copy", false, true)
                        .label(format!("Copy the command for {label}"))
                        .on_press(move |state: &mut SettingsState, tx: &mut Tx| {
                            state.copy(command, tx);
                        });
                    self.line(label, row().gap(8.0).center_y().child(words).child(copy))
                });
                return group.child(note(self.p, advice)).children(commands);
            }
            Shortcuts::Written(compositor) => Some(*compositor),
            Shortcuts::Taken => None,
        };
        let is_on = self.config.hotkeys.enabled;
        let mut group = group.child(self.check(
            "hotkeys",
            "Shortcuts",
            "Use shortcuts anywhere on the desktop",
            "",
            is_on,
            |config| flip(&mut config.hotkeys.enabled),
        ));
        if is_on {
            for action in HotkeyAction::ALL {
                let words = match action {
                    HotkeyAction::Region => "Choose a part of the screen",
                    HotkeyAction::Screen => "Copy the whole screen",
                    HotkeyAction::Window if !self.state.actions.contains(&action) => {
                        "Not here: the compositor does not say where its windows are"
                    }
                    HotkeyAction::Window => "Copy the window in use",
                    HotkeyAction::Pin => "Pin what is in the clipboard",
                    HotkeyAction::RestorePins => "Take hold again of pins that let clicks through",
                };
                group = group.child(self.shortcut(action, words));
            }
        }
        let Some(compositor) = compositor else {
            return group;
        };
        let give = button(
            self.p,
            "give-shortcuts",
            &format!("Set up in {compositor}"),
            false,
            self.state.can_save(),
        )
        .self_start()
        .on_press(|state: &mut SettingsState, tx: &mut Tx| state.give_shortcuts(tx));
        let words = "Saves, and has the configuration of the compositor read them from a file of \
                     Veil. Once that is done, Save keeps them right";
        group.child(
            self.line(
                "",
                col()
                    .w_full()
                    .gap(6.0)
                    .child(give)
                    .child(note(self.p, words)),
            ),
        )
    }

    /// The keys for `action`, to be written or to be pressed.
    fn shortcut(&self, action: HotkeyAction, words: &str) -> El {
        let field = Field::Shortcut(action);
        let is_waiting = self.waiting(field).is_some();
        let label = if is_waiting {
            "Press them now"
        } else {
            "Press keys…"
        };
        let button = button(self.p, format!("press-{}", field.key()), label, false, true)
            .label(format!("Press the keys for {}", action.label()))
            .w(128.0)
            .on_press(move |state: &mut SettingsState, tx: &mut Tx| {
                state.wait_for_keys(field, tx);
                tx.focus_when_shown(format!("press-{}", field.key()), true);
            })
            .on_key_preview(move |state: &mut SettingsState, event, tx| {
                state.take_keys(field, event, tx)
            })
            .on_focus_lost(|state: &mut SettingsState, tx| {
                state.stop_waiting(tx);
            });
        let button = if is_waiting {
            button.border(1.0, self.p.stormlight)
        } else {
            button
        };
        let control = row()
            .gap(8.0)
            .center_y()
            .child(self.box_for(field, action.label(), "None").w(200.0))
            .child(button);
        let words = if is_waiting {
            "Escape leaves it the way it is"
        } else {
            words
        };
        self.with_words(field, action.label(), control, words)
    }

    /// Set when `field` waits for keys to be pressed.
    fn waiting(&self, field: Field) -> Option<&Waiting> {
        let waiting = self.state.waiting.as_ref();
        waiting.filter(|waiting| waiting.field == field)
    }

    fn group(&self, title: &str) -> El {
        let title = text(title)
            .role("heading")
            .font(theme::HEADING)
            .color(self.p.ink);
        col().w_full().gap(12.0).child(title)
    }

    fn line(&self, label: &str, control: El) -> El {
        line(self.p, self.is_narrow, label, control)
    }

    /// Several check boxes for one thing.
    fn checks(&self) -> El {
        row().w_full().flex_wrap().gap(20.0)
    }

    fn tick_box(&self, key: &str, label: &str, is_on: bool, flip: fn(&mut Config)) -> El {
        check(self.p, key, label, "", is_on).on_press(
            move |state: &mut SettingsState, tx: &mut Tx| {
                tx.instant();
                state.change(flip);
            },
        )
    }

    /// `name` is only there to be found among the others. The box says it all by itself.
    fn check(
        &self,
        key: &str,
        name: &str,
        label: &str,
        words: &str,
        is_on: bool,
        flip: fn(&mut Config),
    ) -> El {
        let check = check(self.p, key, label, words, is_on).on_press(
            move |state: &mut SettingsState, tx: &mut Tx| {
                tx.instant();
                state.change(flip);
            },
        );
        self.line(if self.is_narrow { "" } else { name }, check)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "each says one thing about one line"
    )]
    fn choice<T: Copy + PartialEq + 'static>(
        &self,
        key: &'static str,
        name: &str,
        words: &str,
        chosen: T,
        all: &[T],
        label: impl Fn(T) -> &'static str,
        choose: fn(&mut Config, T),
    ) -> El {
        let segments = all.iter().map(|&one| {
            let label = label(one);
            segment(self.p, format!("{key}-{label}"), label, one == chosen).on_press(
                move |state: &mut SettingsState, tx: &mut Tx| {
                    tx.instant();
                    state.change(|config| choose(config, one));
                },
            )
        });
        let choice = choice(self.p, key, name).children(segments);
        let below = (!words.is_empty()).then(|| note(self.p, words));
        self.line(name, col().w_full().gap(4.0).child(choice).children(below))
    }

    /// Something to type in, by itself. `usual` is what it means when it is empty.
    fn box_for(&self, field: Field, name: &str, usual: &str) -> El {
        let is_wrong = self.problem(field).is_some();
        let field_box = text_box(self.p, self.state.edit(field), field, name, is_wrong)
            .placeholder(usual, self.p.ink_muted);
        if field == Field::Headers {
            field_box
        } else {
            field_box.single_line()
        }
    }

    /// What is wrong with what is in `field`, unless it is still being typed.
    fn problem(&self, field: Field) -> Option<&str> {
        if let Some(waiting) = self.waiting(field) {
            return waiting.refused.as_deref();
        }
        if self.state.typing == Some(field) {
            return None;
        }
        let problem = self.problems.iter().find(|(other, _)| *other == field);
        problem.map(|(_, reason)| reason.as_str())
    }

    /// A line for `control`, which has `field` in it, over what is wrong with it or else `words`.
    fn with_words(&self, field: Field, name: &str, control: El, words: &str) -> El {
        let below = match self.problem(field) {
            Some(reason) => Some(problem(self.p, reason)),
            None => (!words.is_empty()).then(|| note(self.p, words)),
        };
        let below = below.map(|below| below.key(format!("{}-words", field.key())));
        self.line(name, col().w_full().gap(4.0).child(control).children(below))
    }

    fn text(&self, field: Field, name: &str, usual: &str, words: &str) -> El {
        let control = self.box_for(field, name, usual).w_full();
        self.with_words(field, name, control, words)
    }

    fn number(&self, field: Field, name: &str, unit: &str, words: &str) -> El {
        // A screen reader has no use for the line it is on.
        let label = if name.is_empty() { unit } else { name };
        let control = row()
            .gap(8.0)
            .center_y()
            .child(self.box_for(field, label, "").w(72.0))
            .child(text(unit).font(theme::BODY).color(self.p.ink_muted));
        self.with_words(field, name, control, words)
    }

    /// `folder` is the one that what is written there leads to.
    fn folder(&self, field: Field, name: &str, folder: &Path) -> El {
        let shown = self.state.folders.short(folder);
        let is_other = !self.state.edit(field).text.trim().is_empty()
            && self.state.edit(field).text.trim() != shown;
        let now = folder.to_path_buf();
        let choose = button(self.p, choose_key(field), "Choose…", false, true).on_press(
            move |state: &mut SettingsState, tx: &mut Tx| state.choose_folder(field, &now, tx),
        );
        let control = row()
            .w_full()
            .gap(8.0)
            .child(
                self.box_for(field, name, &shown)
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0),
            )
            .child(choose);
        self.with_words(field, name, control, if is_other { &shown } else { "" })
    }
}

const fn choose_key(field: Field) -> &'static str {
    match field {
        Field::RecordDir => "choose-recordings",
        _ => "choose-captures",
    }
}

fn flip(value: &mut bool) {
    *value = !*value;
}
