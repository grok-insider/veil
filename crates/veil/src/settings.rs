//! Minimalist Fabrials UI 0.12 Settings window (`veil settings`) editing
//! `~/.config/veil/config.toml` atomically.

use std::sync::Arc;

use rune::{
    Cursor, Cx, El, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, el, icon, row, spacer, text,
    text_input,
};
use veil_core::{
    AudioMode, Config, ExportScale, FramePreset, ImageFormat, OcrEngine, RedactMode, ThemeMode,
};

use crate::theme::{self, Palette};

pub const SETTINGS_SIZE: (f32, f32) = (600.0, 580.0);

#[cfg(target_os = "windows")]
const CONFIG_PATH_LABEL: &str = r"%APPDATA%\veil\config.toml";
#[cfg(not(target_os = "windows"))]
const CONFIG_PATH_LABEL: &str = "~/.config/veil/config.toml";

#[cfg(target_os = "windows")]
const CLIPBOARD_COPY_SUBTITLE: &str = "Also place the saved capture on the Windows clipboard";
#[cfg(not(target_os = "windows"))]
const CLIPBOARD_COPY_SUBTITLE: &str = "Also place the saved capture on the Wayland clipboard";

#[cfg(target_os = "windows")]
const WINDOW_SNAP_TITLE: &str = "Hover window snap (Windows DWM)";
#[cfg(not(target_os = "windows"))]
const WINDOW_SNAP_TITLE: &str = "Hover window snap (Compositor IPC / 2D)";

pub type SaveCallback = Arc<dyn Fn(&Config) -> Result<(), String> + Send + Sync>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SettingsTab {
    #[default]
    General,
    Capture,
    Appearance,
    Shortcuts,
    Extras,
}

impl SettingsTab {
    const ALL: [SettingsTab; 5] = [
        SettingsTab::General,
        SettingsTab::Capture,
        SettingsTab::Appearance,
        SettingsTab::Shortcuts,
        SettingsTab::Extras,
    ];

    const fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Capture => "Capture",
            Self::Appearance => "Appearance",
            Self::Shortcuts => "Shortcuts",
            Self::Extras => "Extras",
        }
    }
}

pub struct SettingsState {
    pub tab: SettingsTab,
    pub config: Config,
    pub save_dir: TextEdit,
    pub filename_template: TextEdit,
    pub hk_capture: TextEdit,
    pub hk_screen: TextEdit,
    pub hk_window: TextEdit,
    pub hk_pin: TextEdit,
    pub hk_restore_pins: TextEdit,
    pub ocr_language: TextEdit,
    pub ocr_command: TextEdit,
    pub upload_endpoint: TextEdit,
    pub upload_public_base: TextEdit,
    pub dark: Option<bool>,
    pub status: Option<String>,
    pub on_save: Option<SaveCallback>,
}

impl Default for SettingsState {
    fn default() -> Self {
        Self::from_config(Config::default(), None)
    }
}

impl SettingsState {
    pub fn from_config(config: Config, on_save: Option<SaveCallback>) -> Self {
        let save_dir = TextEdit::new(&config.general.save_dir);
        let filename_template = TextEdit::new(&config.general.filename_template);
        let hk_capture = TextEdit::new(&config.hotkeys.capture);
        let hk_screen = TextEdit::new(&config.hotkeys.screen);
        let hk_window = TextEdit::new(&config.hotkeys.window);
        let hk_pin = TextEdit::new(&config.hotkeys.pin);
        let hk_restore_pins = TextEdit::new(&config.hotkeys.restore_pins);
        let ocr_language = TextEdit::new(&config.ocr.language);
        let ocr_command = TextEdit::new(&config.ocr.command);
        let upload_endpoint = TextEdit::new(&config.upload.endpoint);
        let upload_public_base = TextEdit::new(&config.upload.public_base_url);
        let dark = match config.appearance.theme {
            ThemeMode::System => None,
            ThemeMode::Dark => Some(true),
            ThemeMode::Light => Some(false),
        };
        Self {
            tab: SettingsTab::General,
            config,
            save_dir,
            filename_template,
            hk_capture,
            hk_screen,
            hk_window,
            hk_pin,
            hk_restore_pins,
            ocr_language,
            ocr_command,
            upload_endpoint,
            upload_public_base,
            dark,
            status: None,
            on_save,
        }
    }

    pub fn sync_fields(&mut self) {
        self.config.general.save_dir = self.save_dir.text.trim().to_string();
        self.config.general.filename_template = self.filename_template.text.trim().to_string();
        self.config.hotkeys.capture = self.hk_capture.text.trim().to_string();
        self.config.hotkeys.screen = self.hk_screen.text.trim().to_string();
        self.config.hotkeys.window = self.hk_window.text.trim().to_string();
        self.config.hotkeys.pin = self.hk_pin.text.trim().to_string();
        self.config.hotkeys.restore_pins = self.hk_restore_pins.text.trim().to_string();
        self.config.ocr.language = self.ocr_language.text.trim().to_string();
        self.config.ocr.command = self.ocr_command.text.trim().to_string();
        self.config.upload.endpoint = self.upload_endpoint.text.trim().to_string();
        self.config.upload.public_base_url = self.upload_public_base.text.trim().to_string();
        self.config.clamp();
    }

    pub fn save(&mut self, tx: &mut Tx) {
        self.sync_fields();
        if let Some(cb) = &self.on_save {
            match cb(&self.config) {
                Ok(()) => {
                    self.status = Some("Saved config.toml".into());
                    tx.close_window();
                }
                Err(err) => {
                    self.status = Some(err);
                }
            }
        } else {
            self.status = Some("Saved".into());
        }
    }
}

fn checkbox_row(
    key: &'static str,
    title: &'static str,
    subtitle: &'static str,
    checked: bool,
    p: Palette,
    on_toggle: impl Fn(&mut SettingsState) + 'static,
) -> El {
    let box_fill = if checked { p.stormlight } else { p.well };
    let box_border = if checked { p.stormlight } else { p.border };
    row()
        .key(key)
        .role("checkbox")
        .label(title)
        .checked(checked)
        .focusable(true)
        .w_full()
        .px(8.0)
        .py(6.0)
        .gap(10.0)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .fill(p.page)
        .hover(p.raised)
        .cursor(Cursor::Pointer)
        .on_press_tx(move |s: &mut SettingsState, tx| {
            tx.instant();
            on_toggle(s);
        })
        .child(
            row()
                .size(16.0, 16.0)
                .center()
                .radius(theme::RADIUS_KEYCAP)
                .fill(box_fill)
                .border(1.0, box_border)
                .child(if checked {
                    icon(&theme::ICON_CHECK, 11.0).color(p.on_stormlight)
                } else {
                    el().size(1.0, 1.0)
                }),
        )
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(text(title).font(theme::LABEL).color(p.ink))
                .child(
                    text(subtitle)
                        .font(theme::MONO_READOUT)
                        .color(p.ink_muted)
                        .wrap(),
                ),
        )
}

fn text_field_row(
    key: &'static str,
    label_str: &'static str,
    edit: &TextEdit,
    p: Palette,
    getter: impl for<'a> Fn(&'a mut SettingsState) -> &'a mut TextEdit + 'static,
) -> El {
    col()
        .w_full()
        .gap(4.0)
        .child(text(label_str).font(theme::LABEL).color(p.ink_muted))
        .child(
            el().w_full()
                .h(30.0)
                .px(8.0)
                .center_y()
                .radius(theme::RADIUS_CONTROL)
                .fill(p.well)
                .border(1.0, p.border)
                .child(
                    text_input(edit, theme::MONO_READOUT)
                        .key(key)
                        .label(label_str)
                        .single_line()
                        .color(p.ink)
                        .on_edit(getter),
                ),
        )
}

fn hotkey_field_row(
    key: &'static str,
    label_str: &'static str,
    edit: &TextEdit,
    p: Palette,
    getter: fn(&mut SettingsState) -> &mut TextEdit,
) -> El {
    row()
        .w_full()
        .gap(10.0)
        .center_y()
        .child(text(label_str).font(theme::LABEL).color(p.ink))
        .child(spacer())
        .child(
            row()
                .w(210.0)
                .h(30.0)
                .px(8.0)
                .center_y()
                .radius(theme::RADIUS_CONTROL)
                .fill(p.well)
                .border(1.0, p.border)
                .child(
                    text_input(edit, theme::MONO_READOUT)
                        .key(key)
                        .label(label_str)
                        .single_line()
                        .color(p.ink)
                        .on_edit(getter),
                ),
        )
}

fn choice_pill(
    key: impl Into<String>,
    label_str: &'static str,
    active: bool,
    p: Palette,
    on_press: impl Fn(&mut SettingsState) + 'static,
) -> El {
    row()
        .key(key)
        .role("button")
        .label(label_str)
        .h(26.0)
        .px(10.0)
        .center()
        .radius(theme::RADIUS_CONTROL)
        .fill(if active { p.stormlight } else { p.well })
        .border(1.0, if active { p.stormlight } else { p.border })
        .cursor(Cursor::Pointer)
        .on_press(on_press)
        .child(
            text(label_str)
                .font(theme::LABEL)
                .color(if active { p.on_stormlight } else { p.ink }),
        )
}

pub fn view(state: &SettingsState, cx: &mut Cx<SettingsState>) -> El {
    let dark = state.dark.unwrap_or_else(|| cx.system_dark());
    let p = theme::palette(dark);

    let mut tabs = row()
        .key("settings-tabs")
        .w_full()
        .px(16.0)
        .pt(12.0)
        .pb(10.0)
        .gap(6.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], p.separator);
    for tab in SettingsTab::ALL {
        let active = state.tab == tab;
        tabs = tabs.child(
            row()
                .key(format!("tab-{}", tab.label()))
                .role("tab")
                .label(tab.label())
                .h(28.0)
                .px(10.0)
                .center()
                .radius(theme::RADIUS_CONTROL)
                .fill(if active { p.raised } else { p.page })
                .hover(p.raised)
                .border(1.0, if active { p.border } else { p.page })
                .cursor(Cursor::Pointer)
                .on_press_tx(move |s: &mut SettingsState, tx| {
                    tx.instant();
                    s.tab = tab;
                })
                .child(
                    text(tab.label())
                        .font(theme::LABEL)
                        .color(if active { p.ink } else { p.ink_muted }),
                ),
        );
    }

    let body = match state.tab {
        SettingsTab::General => col()
            .w_full()
            .gap(10.0)
            .child(text_field_row(
                "field-save-dir",
                "Save directory",
                &state.save_dir,
                p,
                |s| &mut s.save_dir,
            ))
            .child(text_field_row(
                "field-template",
                "Filename template (chrono)",
                &state.filename_template,
                p,
                |s| &mut s.filename_template,
            ))
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(text("Image format").font(theme::LABEL).color(p.ink_muted))
                    .child(spacer())
                    .child(choice_pill(
                        "fmt-png",
                        ImageFormat::Png.label(),
                        state.config.general.format == ImageFormat::Png,
                        p,
                        |s| s.config.general.format = ImageFormat::Png,
                    ))
                    .child(choice_pill(
                        "fmt-webp",
                        ImageFormat::Webp.label(),
                        state.config.general.format == ImageFormat::Webp,
                        p,
                        |s| s.config.general.format = ImageFormat::Webp,
                    ))
                    .child(choice_pill(
                        "fmt-jpeg",
                        ImageFormat::Jpeg.label(),
                        state.config.general.format == ImageFormat::Jpeg,
                        p,
                        |s| s.config.general.format = ImageFormat::Jpeg,
                    )),
            )
            .child(checkbox_row(
                "chk-copy-save",
                "Copy PNG after saving",
                CLIPBOARD_COPY_SUBTITLE,
                state.config.general.copy_after_save,
                p,
                |s| s.config.general.copy_after_save = !s.config.general.copy_after_save,
            ))
            .child(checkbox_row(
                "chk-toast",
                "Show post-capture toast",
                "Discreet bottom-right thumbnail with quick Pin action",
                state.config.general.show_toast,
                p,
                |s| s.config.general.show_toast = !s.config.general.show_toast,
            ))
            .child(checkbox_row(
                "chk-esc",
                "Escape always closes immediately",
                "Off (default): 1st Esc clears tool/selection, 2nd Esc closes",
                state.config.general.escape_always_cancels,
                p,
                |s| {
                    s.config.general.escape_always_cancels =
                        !s.config.general.escape_always_cancels
                },
            )),
        SettingsTab::Capture => col()
            .w_full()
            .gap(10.0)
            .child(checkbox_row(
                "chk-window-snap",
                WINDOW_SNAP_TITLE,
                "Highlight windows under cursor; click snaps, drag selects free region, Space toggles",
                state.config.capture.window_snap,
                p,
                |s| s.config.capture.window_snap = !s.config.capture.window_snap,
            ))
            .child(checkbox_row(
                "chk-loupe",
                "Show 11x11 magnifying loupe",
                "Pixel-exact zoom reticle + #RRGGBB readout (C copies hex)",
                state.config.capture.loupe_enabled,
                p,
                |s| s.config.capture.loupe_enabled = !s.config.capture.loupe_enabled,
            ))
            .child(checkbox_row(
                "chk-cursor",
                "Include hardware cursor in capture",
                "Composite pointer onto the frozen monitor frame",
                state.config.capture.include_cursor,
                p,
                |s| s.config.capture.include_cursor = !s.config.capture.include_cursor,
            )),
        SettingsTab::Appearance => col()
            .w_full()
            .gap(12.0)
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(text("Theme").font(theme::LABEL).color(p.ink_muted))
                    .child(spacer())
                    .child(choice_pill(
                        "theme-sys",
                        ThemeMode::System.label(),
                        state.config.appearance.theme == ThemeMode::System,
                        p,
                        |s| {
                            s.config.appearance.theme = ThemeMode::System;
                            s.dark = None;
                        },
                    ))
                    .child(choice_pill(
                        "theme-dark",
                        ThemeMode::Dark.label(),
                        state.config.appearance.theme == ThemeMode::Dark,
                        p,
                        |s| {
                            s.config.appearance.theme = ThemeMode::Dark;
                            s.dark = Some(true);
                        },
                    ))
                    .child(choice_pill(
                        "theme-light",
                        ThemeMode::Light.label(),
                        state.config.appearance.theme == ThemeMode::Light,
                        p,
                        |s| {
                            s.config.appearance.theme = ThemeMode::Light;
                            s.dark = Some(false);
                        },
                    )),
            )
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(
                        text("Default redaction mode")
                            .font(theme::LABEL)
                            .color(p.ink_muted),
                    )
                    .child(spacer())
                    .child(choice_pill(
                        "redact-pix",
                        RedactMode::Pixelate.label(),
                        state.config.appearance.redact_mode == RedactMode::Pixelate,
                        p,
                        |s| s.config.appearance.redact_mode = RedactMode::Pixelate,
                    ))
                    .child(choice_pill(
                        "redact-blur",
                        RedactMode::Blur.label(),
                        state.config.appearance.redact_mode == RedactMode::Blur,
                        p,
                        |s| s.config.appearance.redact_mode = RedactMode::Blur,
                    ))
                    .child(choice_pill(
                        "redact-solid",
                        RedactMode::Solid.label(),
                        state.config.appearance.redact_mode == RedactMode::Solid,
                        p,
                        |s| s.config.appearance.redact_mode = RedactMode::Solid,
                    )),
            )
            .child(checkbox_row(
                "chk-clean-frame",
                "Clean Frame enabled by default (K)",
                "Wrap exported crop with architectural padding, gradient backdrop, and soft shadow",
                state.config.appearance.clean_frame,
                p,
                |s| s.config.appearance.clean_frame = !s.config.appearance.clean_frame,
            ))
            .child({
                let mut row_presets = row()
                    .w_full()
                    .gap(5.0)
                    .center_y()
                    .child(text("Frame preset").font(theme::LABEL).color(p.ink_muted))
                    .child(spacer());
                for preset in FramePreset::ALL_BUILTINS {
                    let active = state.config.appearance.clean_frame_preset == preset;
                    row_presets = row_presets.child(choice_pill(
                        format!("cf-preset-{}", preset.label()),
                        preset.label(),
                        active,
                        p,
                        move |s| s.config.appearance.clean_frame_preset = preset,
                    ));
                }
                row_presets
            })
            .child(
                row()
                    .w_full()
                    .gap(6.0)
                    .center_y()
                    .child(text("Frame padding / radius").font(theme::LABEL).color(p.ink_muted))
                    .child(spacer())
                    .child(choice_pill(
                        "cf-pad-16",
                        "16px",
                        state.config.appearance.clean_frame_padding == 16,
                        p,
                        |s| s.config.appearance.clean_frame_padding = 16,
                    ))
                    .child(choice_pill(
                        "cf-pad-32",
                        "32px",
                        state.config.appearance.clean_frame_padding == 32,
                        p,
                        |s| s.config.appearance.clean_frame_padding = 32,
                    ))
                    .child(choice_pill(
                        "cf-pad-48",
                        "48px",
                        state.config.appearance.clean_frame_padding == 48,
                        p,
                        |s| s.config.appearance.clean_frame_padding = 48,
                    ))
                    .child(choice_pill(
                        "cf-rad-0",
                        "Sharp",
                        state.config.appearance.clean_frame_radius == 0,
                        p,
                        |s| s.config.appearance.clean_frame_radius = 0,
                    ))
                    .child(choice_pill(
                        "cf-rad-8",
                        "8px",
                        state.config.appearance.clean_frame_radius == 8,
                        p,
                        |s| s.config.appearance.clean_frame_radius = 8,
                    ))
                    .child(choice_pill(
                        "cf-rad-16",
                        "16px",
                        state.config.appearance.clean_frame_radius == 16,
                        p,
                        |s| s.config.appearance.clean_frame_radius = 16,
                    )),
            )
            .child(checkbox_row(
                "chk-clean-shadow",
                "Clean Frame drop shadow",
                "Draw soft ambient elevation shadow behind wrapped card",
                state.config.appearance.clean_frame_shadow,
                p,
                |s| s.config.appearance.clean_frame_shadow = !s.config.appearance.clean_frame_shadow,
            )),
        SettingsTab::Shortcuts => {
            let comp = crate::setup::Compositor::detect();
            let subtitle = match comp {
                crate::setup::Compositor::Windows => {
                    "Registered live by veil daemon via Win32 RegisterHotKey (0% idle CPU)"
                }
                crate::setup::Compositor::Hyprland
                | crate::setup::Compositor::Sway
                | crate::setup::Compositor::Niri => {
                    "Click Apply below (or run `veil setup`) to sync directly into your compositor"
                }
                _ => "Bind `veil` in your desktop keyboard settings (or use `veil setup`)",
            };
            let mut body_col = col()
                .w_full()
                .gap(8.0)
                .child(checkbox_row(
                    "chk-hotkeys-enabled",
                    "Enable global shortcuts",
                    subtitle,
                    state.config.hotkeys.enabled,
                    p,
                    |s| s.config.hotkeys.enabled = !s.config.hotkeys.enabled,
                ))
                .child(hotkey_field_row(
                    "field-hk-capture",
                    "Interactive region capture",
                    &state.hk_capture,
                    p,
                    |s| &mut s.hk_capture,
                ))
                .child(hotkey_field_row(
                    "field-hk-screen",
                    "Focused monitor capture",
                    &state.hk_screen,
                    p,
                    |s| &mut s.hk_screen,
                ))
                .child(hotkey_field_row(
                    "field-hk-window",
                    "Active window capture",
                    &state.hk_window,
                    p,
                    |s| &mut s.hk_window,
                ))
                .child(hotkey_field_row(
                    "field-hk-pin",
                    "Pin clipboard image",
                    &state.hk_pin,
                    p,
                    |s| &mut s.hk_pin,
                ))
                .child(hotkey_field_row(
                    "field-hk-restore",
                    "Restore click-through (ghost) pins",
                    &state.hk_restore_pins,
                    p,
                    |s| &mut s.hk_restore_pins,
                ));
            if comp.supports_dropin() {
                let apply_label = format!("Apply to {}", comp.label());
                body_col = body_col.child(
                    row()
                        .w_full()
                        .pt(2.0)
                        .center_y()
                        .child(
                            text(format!("Detected compositor: {}", comp.label()))
                                .font(theme::MONO_READOUT)
                                .color(p.ink_muted),
                        )
                        .child(spacer())
                        .child(
                            row()
                                .key("btn-apply-compositor")
                                .role("button")
                                .h(28.0)
                                .px(12.0)
                                .center()
                                .radius(theme::RADIUS_CONTROL)
                                .fill(p.surface)
                                .hover(p.raised)
                                .border(1.0, p.border)
                                .cursor(Cursor::Pointer)
                                .on_press(move |s: &mut SettingsState| {
                                    s.sync_fields();
                                    match crate::setup::apply_compositor_config(
                                        comp,
                                        &s.config.hotkeys,
                                        false,
                                    ) {
                                        Ok(msg) => s.status = Some(msg),
                                        Err(err) => s.status = Some(err),
                                    }
                                })
                                .child(text(apply_label).font(theme::LABEL).color(p.ink)),
                        ),
                );
            }
            body_col
        }
        SettingsTab::Extras => col()
            .w_full()
            .gap(8.0)
            .child(
                row()
                    .w_full()
                    .gap(6.0)
                    .center_y()
                    .child(text("Recording audio").font(theme::LABEL).color(p.ink_muted))
                    .child(spacer())
                    .child(choice_pill(
                        "rec-aud-none",
                        AudioMode::None.label(),
                        state.config.record.audio == AudioMode::None,
                        p,
                        |s| s.config.record.audio = AudioMode::None,
                    ))
                    .child(choice_pill(
                        "rec-aud-sys",
                        AudioMode::System.label(),
                        state.config.record.audio == AudioMode::System,
                        p,
                        |s| s.config.record.audio = AudioMode::System,
                    ))
                    .child(choice_pill(
                        "rec-aud-mic",
                        AudioMode::Mic.label(),
                        state.config.record.audio == AudioMode::Mic,
                        p,
                        |s| s.config.record.audio = AudioMode::Mic,
                    ))
                    .child(choice_pill(
                        "rec-aud-both",
                        AudioMode::Both.label(),
                        state.config.record.audio == AudioMode::Both,
                        p,
                        |s| s.config.record.audio = AudioMode::Both,
                    )),
            )
            .child(
                row()
                    .w_full()
                    .gap(6.0)
                    .center_y()
                    .child(text("Export scale").font(theme::LABEL).color(p.ink_muted))
                    .child(spacer())
                    .child(choice_pill(
                        "scale-native",
                        ExportScale::Native.label(),
                        state.config.general.export_scale == ExportScale::Native,
                        p,
                        |s| s.config.general.export_scale = ExportScale::Native,
                    ))
                    .child(choice_pill(
                        "scale-1x",
                        ExportScale::Logical1x.label(),
                        state.config.general.export_scale == ExportScale::Logical1x,
                        p,
                        |s| s.config.general.export_scale = ExportScale::Logical1x,
                    ))
                    .child(choice_pill(
                        "scale-half",
                        ExportScale::Half.label(),
                        state.config.general.export_scale == ExportScale::Half,
                        p,
                        |s| s.config.general.export_scale = ExportScale::Half,
                    )),
            )
            .child(checkbox_row(
                "chk-open-trim",
                "Open Video / GIF Trimmer after recording",
                "Launches the fast trimmer window automatically once a recording finishes",
                state.config.record.open_trim_after_record,
                p,
                |s| s.config.record.open_trim_after_record = !s.config.record.open_trim_after_record,
            ))
            .child(checkbox_row(
                "chk-syl",
                "Enable Ask Syl shortcut (Ctrl+I)",
                "Auto-shown when `syl` is installed on PATH",
                state.config.syl.enabled,
                p,
                |s| s.config.syl.enabled = !s.config.syl.enabled,
            ))
            .child(el().w_full().h(1.0).fill(p.separator))
            .child(checkbox_row(
                "chk-ocr",
                "Enable inline OCR (Ctrl+Shift+C / Ctrl+O)",
                "Offline recognition (Windows Media OCR or Tesseract) + copyable OCR drawer",
                state.config.ocr.enabled,
                p,
                |s| s.config.ocr.enabled = !s.config.ocr.enabled,
            ))
            .child(
                row()
                    .w_full()
                    .gap(6.0)
                    .center_y()
                    .child(text("OCR engine").font(theme::LABEL).color(p.ink_muted))
                    .child(spacer())
                    .child(choice_pill(
                        "ocr-eng-auto",
                        OcrEngine::Auto.label(),
                        state.config.ocr.engine == OcrEngine::Auto,
                        p,
                        |s| s.config.ocr.engine = OcrEngine::Auto,
                    ))
                    .child(choice_pill(
                        "ocr-eng-sys",
                        OcrEngine::System.label(),
                        state.config.ocr.engine == OcrEngine::System,
                        p,
                        |s| s.config.ocr.engine = OcrEngine::System,
                    ))
                    .child(choice_pill(
                        "ocr-eng-cmd",
                        OcrEngine::Command.label(),
                        state.config.ocr.engine == OcrEngine::Command,
                        p,
                        |s| s.config.ocr.engine = OcrEngine::Command,
                    )),
            )
            .child(text_field_row(
                "field-ocr-lang",
                "OCR language (e.g. eng, spa, jpn)",
                &state.ocr_language,
                p,
                |s| &mut s.ocr_language,
            ))
            .child(text_field_row(
                "field-ocr-cmd",
                "Custom OCR command",
                &state.ocr_command,
                p,
                |s| &mut s.ocr_command,
            ))
            .child(el().w_full().h(1.0).fill(p.separator))
            .child(checkbox_row(
                "chk-upload",
                "Enable optional upload (Ctrl+U)",
                "Uploads via curl PUT/POST; auth token read from VEIL_UPLOAD_AUTH env",
                state.config.upload.enabled,
                p,
                |s| s.config.upload.enabled = !s.config.upload.enabled,
            ))
            .child(text_field_row(
                "field-upload-endpoint",
                "Upload endpoint URL",
                &state.upload_endpoint,
                p,
                |s| &mut s.upload_endpoint,
            ))
            .child(text_field_row(
                "field-upload-public-base",
                "Upload public base URL (optional)",
                &state.upload_public_base,
                p,
                |s| &mut s.upload_public_base,
            )),
    };

    col()
        .key("settings-root")
        .w_full()
        .h_full()
        .fill(p.page)
        .child(
            row()
                .w_full()
                .px(16.0)
                .pt(14.0)
                .pb(4.0)
                .center_y()
                .child(text("Veil Settings").font(theme::HEADING).color(p.ink))
                .child(spacer())
                .child(
                    text(CONFIG_PATH_LABEL)
                        .font(theme::MONO_READOUT)
                        .color(p.ink_muted),
                ),
        )
        .child(tabs)
        .child(
            col()
                .key(format!("body-{}", state.tab.label()))
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .px(16.0)
                .py(14.0)
                .scroll(ScrollSpec::default())
                .child(body),
        )
        .child(
            row()
                .w_full()
                .px(16.0)
                .py(12.0)
                .gap(8.0)
                .center_y()
                .border_sides([1.0, 0.0, 0.0, 0.0], p.separator)
                .child(
                    text(state.status.as_deref().unwrap_or(""))
                        .font(theme::MONO_READOUT)
                        .color(p.ink_muted),
                )
                .child(spacer())
                .child(
                    row()
                        .key("settings-cancel")
                        .role("button")
                        .h(30.0)
                        .px(14.0)
                        .center()
                        .radius(theme::RADIUS_CONTROL)
                        .fill(p.surface)
                        .hover(p.raised)
                        .border(1.0, p.border)
                        .cursor(Cursor::Pointer)
                        .on_press_tx(|_: &mut SettingsState, tx| tx.close_window())
                        .child(text("Cancel").font(theme::LABEL).color(p.ink)),
                )
                .child(
                    row()
                        .key("settings-save")
                        .role("button")
                        .h(30.0)
                        .px(14.0)
                        .center()
                        .radius(theme::RADIUS_CONTROL)
                        .fill(p.stormlight)
                        .cursor(Cursor::Pointer)
                        .on_press_tx(|s: &mut SettingsState, tx| s.save(tx))
                        .child(text("Save").font(theme::LABEL).color(p.on_stormlight)),
                ),
        )
}

pub fn on_key(state: &mut SettingsState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    match ev.key {
        Key::Escape => {
            tx.close_window();
            true
        }
        Key::Command('s') => {
            state.save(tx);
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use rune::{Env, Runtime};

    use super::*;

    #[test]
    fn settings_tabs_and_toggles_work_headless() {
        let mut rt = Runtime::new(
            SettingsState::default(),
            view,
            SETTINGS_SIZE,
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        rt.on_key = Some(on_key);
        rt.frame(0.0);
        assert_eq!(rt.state.tab, SettingsTab::General);

        let (x, y) = rt.find("tab-Capture").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
        assert_eq!(rt.state.tab, SettingsTab::Capture);

        let (cx, cy) = rt.find("chk-window-snap").unwrap();
        assert!(rt.state.config.capture.window_snap);
        rt.pointer_down(cx, cy);
        rt.pointer_up(cx, cy);
        rt.frame(0.0);
        assert!(
            !rt.state.config.capture.window_snap,
            "click at ({cx},{cy}) did not toggle; elements={:#?}",
            rt.elements()
                .into_iter()
                .filter(|e| e.key.is_some())
                .map(|e| (e.key, e.rect))
                .collect::<Vec<_>>()
        );

        let (sx, sy) = rt.find("tab-Shortcuts").unwrap();
        rt.pointer_down(sx, sy);
        rt.pointer_up(sx, sy);
        rt.frame(0.0);
        assert_eq!(rt.state.tab, SettingsTab::Shortcuts);
        let (hx, hy) = rt.find("chk-hotkeys-enabled").unwrap();
        assert!(rt.state.config.hotkeys.enabled);
        rt.pointer_down(hx, hy);
        rt.pointer_up(hx, hy);
        rt.frame(0.0);
        assert!(!rt.state.config.hotkeys.enabled);
    }
}
