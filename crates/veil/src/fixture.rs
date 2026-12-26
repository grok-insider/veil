//! Deterministic headless `--snap --scene` fixtures covering every phase:
//! idle/window-snap + loupe, selection + flip, all 9 annotation tools, Clean Frame,
//! floating pin, post-capture toast, and dark/light settings.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use rune::{Icon, Tx};
use veil_core::document::{FillStyle, ShapeKind, TextBg, TransformOp};
use veil_core::trim::{self, Container, MediaInfo, Pictures, TrimQualityMode, TrimSession};
use veil_core::{
    Annotation, AudioMode, CaptureFrame, Config, FramePreset, HotkeyAction, ImageFormat,
    LogicalRect, MonitorGeometry, MonitorTransform, PALETTE_6, Pt, RecordKind, RectF, RedactKind,
    Rgba8, ThemeMode, UploadProvider, WindowCandidate,
};
use veil_platform::ocr::Language;
use veil_platform::record::Trouble;

use crate::overlay::{DitoxImage, OverlayState, Picked, ToolbarDrawer};
use crate::picture::{pixels_of, pixels_within};
use crate::pin::{PinLinks, PinState};
use crate::record_hud::{HudMode, HudState};
use crate::settings::{Field, Languages, Section, SettingsState, Start, Told};
use crate::setup::Shortcuts;
use crate::theme;
use crate::toast::{THUMB_SIDE, Toast, ToastButton, ToastState};
use crate::trim::TrimState;

pub const VIEWPORT: (f32, f32) = (1280.0, 720.0);

pub type Scene = (&'static str, fn(&mut OverlayState));

pub const SCENES: &[Scene] = &[
    ("idle-select", |s| *s = idle_select()),
    ("region-toolbar-bottom", |s| *s = region_toolbar_bottom()),
    ("region-toolbar-flip", |s| *s = region_toolbar_flip()),
    ("region-tight-inside", |s| *s = region_tight_inside()),
    ("annotated-all", |s| *s = annotated_all()),
    ("layers-panel", |s| *s = layers_panel_scene()),
    ("ditox-picker", |s| *s = ditox_picker_scene()),
    ("tool-options", |s| *s = tool_options_scene()),
    ("photo-transform", |s| *s = photo_transform_scene()),
    ("ocr-drawer", |s| *s = ocr_drawer_scene()),
    ("clean-frame", |s| *s = clean_frame()),
    ("frame-colors", |s| *s = frame_colors()),
    ("light-hud", |s| *s = light_hud()),
    ("light-page", |s| *s = light_page()),
    ("small-screen", |s| *s = small_screen()),
    ("file-drawer", |s| *s = file_drawer()),
    ("keys-card", |s| *s = keys_card()),
];

pub type SettingsScene = (&'static str, fn(&mut SettingsState));

/// Those that say nothing of the theme are drawn in either, with `--theme`.
pub const SETTINGS_SCENES: &[SettingsScene] = &[
    ("settings-dark", |s| {
        s.config.appearance.theme = ThemeMode::Dark;
    }),
    ("settings-light", |s| {
        s.config.appearance.theme = ThemeMode::Light;
    }),
    ("settings-general", |s| {
        s.config.general.format = ImageFormat::Jpeg
    }),
    ("settings-capture", |s| s.section = Section::Capture),
    ("settings-editor", |s| s.section = Section::Editor),
    ("settings-recording", |s| s.section = Section::Recording),
    ("settings-text", |s| {
        s.section = Section::Text;
        s.config.ocr.language = "spa+fra".into();
        let installed = ["spa", "eng", "chi_sim", "deu", "jpn", "cat"].map(Language::of);
        s.languages = Languages::found(installed.into(), &s.config.ocr.language);
    }),
    ("settings-sharing", |s| {
        s.section = Section::Sharing;
        s.config.upload.enabled = true;
    }),
    ("settings-cloud", |s| {
        s.section = Section::Sharing;
        s.config.upload.enabled = true;
        s.config.upload.provider = UploadProvider::FabrialsCloud;
    }),
    ("settings-shortcuts", |s| {
        *s = SettingsState::new(Start {
            shortcuts: Shortcuts::Written("Sway"),
            ..Start::default()
        });
        s.section = Section::Shortcuts;
    }),
    ("settings-press-keys", |s| {
        s.section = Section::Shortcuts;
        s.wait_for_keys(Field::Shortcut(HotkeyAction::Screen), &mut Tx::default());
    }),
    ("settings-by-hand", |s| {
        *s = SettingsState::new(Start {
            shortcuts: Shortcuts::ByHand(
                "Veil cannot set the shortcuts of KDE Plasma. Add these commands in System \
                 Settings, under Keyboard and Shortcuts"
                    .into(),
            ),
            ..Start::default()
        });
        s.section = Section::Shortcuts;
    }),
    ("settings-problem", |s| {
        let mut config = Config::default();
        config.hotkeys.pin = "Ctrl+Print".into();
        config.hotkeys.window = "Hyper+W".into();
        *s = SettingsState::new(Start {
            config,
            shortcuts: Shortcuts::Written("Hyprland"),
            ..Start::default()
        });
        s.section = Section::Shortcuts;
        s.told = Some(Told::Bad(
            "Saved, but the shortcuts did not change: Hyprland did not take the shortcuts, so \
             nothing was changed: /home/someone/.config/hypr/veil.conf, line 7: there is no \
             dispatcher called “exec-once”, and the key “Hyper” is not one that this keyboard has"
                .into(),
        ));
    }),
];

pub type PinScene = (&'static str, fn(&mut PinState));

pub const PIN_SCENES: &[PinScene] = &[("pin-floating", |s| {
    let frame = Arc::new(synthetic_desktop(480, 300));
    let pixels = pixels_of(&frame);
    s.load(
        frame,
        pixels,
        (480.0, 300.0),
        (0.0, 0.0),
        PinLinks::default(),
    );
    s.hovered = true;
    s.dark = Some(true);
})];

pub type ToastScene = (&'static str, fn(&mut ToastState));

pub const TOAST_SCENES: &[ToastScene] = &[
    ("toast-copied", |s| {
        s.show(Toast {
            button: Some(button("Pin", &theme::ICON_PIN)),
            ..toast("Copied 620 × 360", "PNG ready on clipboard")
        });
    }),
    ("toast-recorded", |s| {
        s.show(Toast {
            thumb: None,
            button: Some(button("Trim", &theme::ICON_TRIM)),
            ..toast(
                "Saved MP4",
                "2026-12-25_18-30-00 a recording with a long name.mp4",
            )
        });
    }),
    ("toast-uploading", |s| {
        s.show(Toast {
            button: Some(button("Cancel", &theme::ICON_STOP)),
            ..toast("Uploading…", "share.example.com")
        });
    }),
    ("toast-link", |s| {
        s.show(Toast {
            button: Some(button("Copy link", &theme::ICON_COPY)),
            ..toast(
                "Uploaded",
                "https://share.example.com/s/2026/12/25/8f3a2c91d0",
            )
        });
    }),
    ("toast-failed", |s| {
        s.show(Toast {
            is_error: true,
            button: Some(button("Pin", &theme::ICON_PIN)),
            ..toast(
                "Upload failed",
                "share.example.com answered 413: the image is larger than the 5 MB it takes. \
                 Choose another format in the settings, or a smaller area. The image is in the \
                 clipboard",
            )
        });
    }),
    ("toast-failed-light", |s| {
        s.show(Toast {
            is_error: true,
            thumb: None,
            dark: Some(false),
            ..toast(
                "Could not save",
                "/home/someone/Pictures/Screenshots/2026-12-25_18-30-00.png: No space left on device",
            )
        });
    }),
];

fn toast(title: &str, detail: &str) -> Toast {
    Toast {
        title: title.into(),
        detail: detail.into(),
        thumb: Some(pixels_within(&synthetic_desktop(480, 300), THUMB_SIDE)),
        dark: Some(true),
        ..Toast::default()
    }
}

fn button(label: &'static str, icon: &'static Icon) -> ToastButton {
    ToastButton {
        label,
        icon,
        press: Arc::new(|| {}),
    }
}

pub type HudScene = (&'static str, fn(&mut HudState));

pub const HUD_SCENES: &[HudScene] = &[
    ("hud-recording", |s| {
        *s = hud(recording(AudioMode::Both, None))
    }),
    ("hud-recording-light", |s| {
        *s = hud(recording(AudioMode::System, None));
        s.dark = Some(false);
    }),
    ("hud-no-sound", |s| {
        let reason = "no sound server is running".into();
        *s = hud(recording(AudioMode::Mic, Some(Trouble::NoSound(reason))));
    }),
    ("hud-falling-behind", |s| {
        let behind = Trouble::Behind(Duration::from_secs(9));
        *s = hud(recording(AudioMode::None, Some(behind)));
    }),
    ("hud-saving", |s| {
        *s = hud(HudMode::Saving {
            kind: RecordKind::Gif,
            percent: 42,
        });
    }),
    ("hud-scrolling", |s| {
        *s = hud(HudMode::Scrolling {
            width: 1280,
            height: 24_310,
            frames: 1204,
            lost: false,
        });
    }),
    ("hud-scrolled-too-far", |s| {
        *s = hud(HudMode::Scrolling {
            width: 1280,
            height: 24_310,
            frames: 1204,
            lost: true,
        });
    }),
    ("hud-countdown", |s| {
        *s = hud(HudMode::Countdown {
            what: "Recording in",
            note: "veil record stops it",
            seconds: 3,
        });
    }),
];

fn hud(mode: HudMode) -> HudState {
    let mut state = HudState::default();
    state.mode = mode;
    state.dark = Some(true);
    state
}

fn recording(audio: AudioMode, trouble: Option<Trouble>) -> HudMode {
    HudMode::Recording {
        kind: RecordKind::Video,
        audio,
        elapsed_secs: 3723,
        trouble,
    }
}

pub type TrimScene = (&'static str, fn(&mut TrimState));

pub const TRIM_SCENES: &[TrimScene] = &[
    ("trim-empty", |s| s.dark = Some(true)),
    ("trim-video", |s| {
        *s = trimmer(demo_video("veil-demo-capture.mp4"), |session| {
            session.set_in(1_600);
            session.set_out(10_400);
            let _ = session.add_cut(4_800, 6_200);
            session.set_playhead(3_450);
        });
    }),
    ("trim-gif", |s| {
        *s = trimmer(demo_gif(), |session| {
            session.set_in(400);
            session.set_out(3_900);
            session.set_playhead(1_850);
        });
    }),
    ("trim-to-gif", |s| {
        *s = trimmer(demo_video("veil-demo-capture.mp4"), |session| {
            session.output = RecordKind::Gif;
            session.gif_max_width = Some(720);
            for start in [1_000, 4_000, 7_000] {
                let _ = session.add_cut(start, start + 1_200);
            }
            session.selected_cut = None;
        });
        s.dark = Some(false);
    }),
    ("trim-copy", |s| {
        *s = trimmer(demo_video("veil-demo-capture.mp4"), |session| {
            let pictures = (0..744).map(|n| trim::Picture {
                at: n * 1_000_000 / 60,
                lasts: 1_000_000 / 60,
                is_whole: n % 120 == 0,
            });
            if let Some(pictures) = Pictures::new(pictures) {
                session.learn(Arc::new(pictures));
            }
            session.set_in(2_840);
            session.set_playhead(2_840);
            session.quality = Some(TrimQualityMode::FastCopy);
        });
    }),
    ("trim-exporting", |s| {
        *s = trimmer(demo_video("veil-demo-capture.mp4"), |session| {
            session.set_out(8_000);
        })
        .exporting(0.42);
    }),
    ("trim-problem", |s| {
        let name = "Screen recording of the quarterly review with everybody's cameras on 2026-12-25 at 14.11.07 (final, really).mp4";
        *s = trimmer(demo_video(name), |session| session.set_in(500)).failed(
            "ffmpeg: [out#0/mp4 @ 0x55d0c8a4a2c0] Error writing trailer: No space left on device. Error \
             muxing a packet: No space left on device. Task finished with error code: -28 (No space left \
             on device). Terminating thread with return code -28 (No space left on device)",
        );
    }),
];

/// The trimmer with `media` in it, after `set` has cut something off.
fn trimmer(media: MediaInfo, set: impl FnOnce(&mut TrimSession)) -> TrimState {
    let stage = synthetic_desktop(media.width / 3, media.height / 3);
    let mut session = TrimSession::new(media);
    set(&mut session);
    let strip = (0..12).map(|slot| synthetic_thumb(96, 46, slot));
    let mut state = TrimState::staged(session, &stage, strip);
    state.dark = Some(true);
    state
}

fn demo_video(name: &str) -> MediaInfo {
    MediaInfo {
        path: PathBuf::from("/home/friend/Videos").join(name),
        kind: RecordKind::Video,
        container: Container::Mp4,
        codec: "h264".into(),
        begins: 0.0,
        duration_ms: 12_400,
        width: 1920,
        height: 1080,
        fps: 60.0,
        is_reordered: false,
        is_rgb: false,
        audio: vec!["aac".into()],
        has_subtitles: false,
    }
}

fn demo_gif() -> MediaInfo {
    MediaInfo {
        path: "/home/friend/Pictures/ui-hover-loop.gif".into(),
        kind: RecordKind::Gif,
        container: Container::Gif,
        codec: "gif".into(),
        duration_ms: 4_600,
        width: 960,
        height: 600,
        fps: 15.0,
        is_rgb: true,
        audio: Vec::new(),
        ..demo_video("")
    }
}

pub fn mock_windows() -> Vec<WindowCandidate> {
    vec![
        WindowCandidate {
            address: "0x101".into(),
            class: "zed".into(),
            title: "veil/crates/veil/src/overlay.rs".into(),
            rect: RectF::new(84.0, 72.0, 620.0, 520.0),
        },
        WindowCandidate {
            address: "0x102".into(),
            class: "ghostty".into(),
            title: "cargo test --workspace".into(),
            rect: RectF::new(738.0, 130.0, 460.0, 410.0),
        },
    ]
}

fn base_state(dark: bool) -> OverlayState {
    screen_with(dark, synthetic_desktop(1280, 720))
}

/// A screen as large as the picture that is on it.
fn screen_with(dark: bool, frame: CaptureFrame) -> OverlayState {
    let mut state = OverlayState::default();
    let (width, height) = (frame.width, frame.height);
    let frame = Arc::new(frame);
    let monitor = MonitorGeometry {
        display_id: 1,
        name: "DP-1".into(),
        logical: LogicalRect {
            x: 0,
            y: 0,
            width,
            height,
        },
        physical_width: width,
        physical_height: height,
        scale: 1.0,
        transform: MonitorTransform::Normal,
        focused: true,
        picture: None,
    };
    let pixels = pixels_of(&frame);
    state.load_capture(
        monitor,
        frame,
        pixels,
        mock_windows(),
        &Config::default(),
        None,
    );
    state.dark = Some(dark);
    state
}

pub fn idle_select() -> OverlayState {
    let mut s = base_state(true);
    if let Some(session) = &mut s.session {
        session.on_pointer_move(Pt::new(430.0, 265.0));
    }
    s.refresh_loupe();
    s
}

/// A capture with a region chosen, in points.
fn region(dark: bool, rect: RectF) -> OverlayState {
    chosen(base_state(dark), rect)
}

fn chosen(mut s: OverlayState, rect: RectF) -> OverlayState {
    if let Some(session) = &mut s.session {
        session.open_with(session.monitor.logical_to_physical(rect));
    }
    s.sync_resize_edits();
    s
}

fn region_toolbar_bottom() -> OverlayState {
    region(true, RectF::new(260.0, 120.0, 660.0, 380.0))
}

fn region_toolbar_flip() -> OverlayState {
    region(true, RectF::new(300.0, 430.0, 600.0, 280.0))
}

fn region_tight_inside() -> OverlayState {
    let mut s = base_state(true);
    if let Some(session) = &mut s.session {
        session.select_fullscreen();
    }
    s
}

fn annotated_all() -> OverlayState {
    let mut s = region_toolbar_bottom();
    if let Some(session) = &mut s.session {
        // 1. Arrow (single)
        session.push_annotation(Annotation::Arrow {
            from: Pt::new(300.0, 180.0),
            to: Pt::new(425.0, 258.0),
            color: PALETTE_6[0],
            width: 3.5,
            double_headed: false,
            dashed: false,
        });
        // 2. Rounded Rect (Tinted)
        session.push_annotation(Annotation::Rect {
            rect: RectF::new(455.0, 165.0, 190.0, 86.0),
            color: PALETTE_6[4],
            width: 3.0,
            fill: FillStyle::Tinted,
            corner_radius: 8.0,
            dashed: false,
            shape: ShapeKind::Rect,
        });
        // 3. Ellipse dashed
        session.push_annotation(Annotation::Rect {
            rect: RectF::new(660.0, 370.0, 180.0, 74.0),
            color: PALETTE_6[1],
            width: 2.5,
            fill: FillStyle::Outline,
            corner_radius: 0.0,
            dashed: true,
            shape: ShapeKind::Ellipse,
        });
        // 4. Freehand
        session.push_annotation(Annotation::Freehand {
            points: vec![
                Pt::new(295.0, 420.0),
                Pt::new(340.0, 395.0),
                Pt::new(395.0, 435.0),
                Pt::new(460.0, 405.0),
            ],
            color: PALETTE_6[3],
            width: 3.5,
            opacity: 1.0,
        });
        // 5. Highlighter
        session.push_annotation(Annotation::Highlighter {
            points: vec![Pt::new(750.0, 232.0), Pt::new(895.0, 232.0)],
            color: PALETTE_6[2],
            width: 16.0,
            opacity: 0.34,
        });
        // 6. Redact (Pixelate)
        session.push_annotation(Annotation::Redact {
            rect: RectF::new(750.0, 286.0, 145.0, 62.0),
            kind: RedactKind::Pixelate { block_px: 10 },
            inverse: false,
        });
        // 7. Text (Mono dark pill)
        session.push_annotation(Annotation::Text {
            pos: Pt::new(470.0, 315.0),
            text: "Freeze-first 1:1".into(),
            color: PALETTE_6[5],
            size: 16.0,
            bg: TextBg::DarkPill,
            mono: true,
            wrap: None,
            extent: None,
        });
        // 8. Steps 1 & 2
        session.push_annotation(Annotation::Step {
            pos: Pt::new(305.0, 175.0),
            number: 1,
            color: PALETTE_6[0],
            radius: 14.0,
        });
        session.push_annotation(Annotation::Step {
            pos: Pt::new(665.0, 175.0),
            number: 2,
            color: PALETTE_6[1],
            radius: 14.0,
        });
        session.select_tool(veil_core::Tool::Arrow);
    }
    s
}

fn layers_panel_scene() -> OverlayState {
    let mut s = annotated_all();
    if let Some(sess) = &mut s.session {
        let patch = Arc::new(synthetic_thumb(120, 80, 2));
        sess.paste_image_layer(patch, Some(Pt::new(560.0, 260.0)));
        sess.select_tool(veil_core::Tool::Select);
    }
    s.ditox_installed = true;
    s.layers_panel_open = true;
    s.active_drawer = ToolbarDrawer::None;
    s
}

fn ditox_picker_scene() -> OverlayState {
    let mut s = layers_panel_scene();
    s.ditox_installed = true;
    s.ditox_available = true;
    s.ditox_picker_open = true;
    let items: Vec<DitoxImage> = [
        (1, 640, 360, "firefox", 0u32),
        (2, 1280, 720, "veil", 1),
        (3, 420, 280, "kitty", 2),
        (4, 800, 500, "figma", 0),
    ]
    .into_iter()
    .map(|(id, w, h, app, kind)| DitoxImage {
        id,
        width: w,
        height: h,
        source_app: Some(app.into()),
        thumbnail: pixels_of(&synthetic_thumb(120, 72, kind)),
    })
    .collect();
    let asked = s.ditox.ask();
    s.receive_ditox_list(&asked, Ok(items));
    s
}

fn tool_options_scene() -> OverlayState {
    let mut s = annotated_all();
    if let Some(sess) = &mut s.session {
        sess.select_tool(veil_core::Tool::Rect);
        sess.set_shape_kind(ShapeKind::Ellipse);
        sess.set_rect_fill(FillStyle::Tinted);
        sess.set_rect_dashed(true);
    }
    s
}

fn photo_transform_scene() -> OverlayState {
    let mut s = annotated_all();
    if let Some(sess) = &mut s.session {
        sess.apply_transform(TransformOp::RotateCw);
        sess.set_resize_percent(150);
    }
    s.active_drawer = ToolbarDrawer::Transform;
    s.sync_transform_preview();
    s.sync_resize_edits();
    s
}

fn ocr_drawer_scene() -> OverlayState {
    let mut s = annotated_all();
    s.ocr_enabled = true;
    s.ocr_drawer_visible = true;
    s.ocr_copied_flash = true;
    s.ocr_text_edit = rune::TextEdit::new("cargo test --workspace\n39 passed · 0 failed");
    s
}

fn clean_frame() -> OverlayState {
    let mut s = annotated_all();
    if let Some(session) = &mut s.session {
        session.clean_frame = true;
        session.clean_frame_style.preset = FramePreset::Stormlight;
        session.clean_frame_style.padding = 24;
    }
    s.active_drawer = ToolbarDrawer::CleanFrame;
    s
}

fn frame_colors() -> OverlayState {
    let mut s = clean_frame();
    if let Some(session) = &mut s.session {
        session.clean_frame_style.custom_color = Rgba8::rgb(255, 122, 89);
        session.clean_frame_style.custom_color_to = Some(Rgba8::rgb(120, 60, 220));
        session.clean_frame_style.preset = FramePreset::Custom;
    }
    s.open_color_picker(Picked::FrameEnd);
    s
}

fn synthetic_thumb(w: u32, h: u32, seed: u32) -> CaptureFrame {
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let idx = (y * w + x) as usize * 4;
            let bar = ((x + seed * 11) % 32 < 12) as u8;
            rgba[idx] = 24 + bar * 40;
            rgba[idx + 1] = 36 + ((y * 120 / h.max(1)) as u8) / 2;
            rgba[idx + 2] = 64 + (seed as u8 * 17) % 120;
            rgba[idx + 3] = 255;
        }
    }
    CaptureFrame::new(w, h, rgba).expect("synthetic thumb dimensions valid")
}

fn light_hud() -> OverlayState {
    region(false, RectF::new(260.0, 120.0, 660.0, 380.0))
}

/// White paper with lines of writing, one of them on a dark ground.
fn page(w: u32, h: u32) -> CaptureFrame {
    let color = |x: u32, y: u32| -> [u8; 3] {
        let (row, below) = (y / 24, y % 24);
        let (word, right) = (x / 78, x % 78);
        let dark = row == 12;
        let long = 30 + (row * 7 + word * 13) % 38;
        let written = (6..17).contains(&below) && right < long;
        match (dark, written) {
            (false, false) => [250, 250, 248],
            (false, true) => [52, 56, 64],
            (true, false) => [24, 27, 33],
            (true, true) => [220, 224, 230],
        }
    };
    let rgba: Vec<u8> = (0..h)
        .flat_map(|y| (0..w).map(move |x| (x, y)))
        .flat_map(|(x, y)| {
            let [r, g, b] = color(x, y);
            [r, g, b, 255]
        })
        .collect();
    CaptureFrame::new(w, h, rgba).expect("as many bytes as pixels")
}

/// What a marker does to light and to dark things.
fn light_page() -> OverlayState {
    let mut s = chosen(
        screen_with(false, page(1280, 720)),
        RectF::new(260.0, 120.0, 660.0, 380.0),
    );
    if let Some(session) = &mut s.session {
        for (row, color) in [
            (7.0, PALETTE_6[2]),
            (12.0, PALETTE_6[3]),
            (15.0, PALETTE_6[0]),
        ] {
            let y = 11.5 + row * 24.0;
            session.push_annotation(Annotation::Highlighter {
                points: vec![Pt::new(310.0, y), Pt::new(700.0, y)],
                color,
                width: 18.0,
                opacity: 0.6,
            });
        }
        session.select_tool(veil_core::Tool::Highlighter);
    }
    s
}

/// Where the toolbar takes all the room there is.
fn small_screen() -> OverlayState {
    let mut s = chosen(
        screen_with(true, synthetic_desktop(800, 600)),
        RectF::new(60.0, 60.0, 460.0, 260.0),
    );
    if let Some(session) = &mut s.session {
        session.select_tool(veil_core::Tool::Rect);
        session.detected_qr = Some("https://fabrials.com".into());
    }
    s.upload_enabled = true;
    s
}

fn file_drawer() -> OverlayState {
    let mut s = annotated_all();
    if let Some(session) = &mut s.session {
        session.export_format = ImageFormat::Jpeg;
    }
    s.active_drawer = ToolbarDrawer::File;
    s
}

fn keys_card() -> OverlayState {
    let mut s = annotated_all();
    s.upload_enabled = true;
    s.keys_open = true;
    s
}

/// Deterministic synthetic desktop wallpaper + two mock windows (editor + terminal)
/// with sharp high-contrast lines so veil cutout and 11x11 loupe are easy to inspect.
pub fn synthetic_desktop(w: u32, h: u32) -> CaptureFrame {
    let mut rgba = vec![0u8; (w * h * 4) as usize];

    for y in 0..h {
        for x in 0..w {
            let u = x as f32 / w as f32;
            let v = y as f32 / h as f32;
            let wave = (((u * 9.0 + v * 4.0).sin() * 0.5 + 0.5) * 14.0) as u8;
            let idx = (y * w + x) as usize * 4;
            rgba[idx] = 16 + wave / 2;
            rgba[idx + 1] = 20 + wave;
            rgba[idx + 2] = 30 + wave;
            rgba[idx + 3] = 255;
        }
    }

    let mut fill_rect = |x0: u32, y0: u32, rw: u32, rh: u32, c: [u8; 3]| {
        let x1 = (x0 + rw).min(w);
        let y1 = (y0 + rh).min(h);
        for y in y0.min(h)..y1 {
            for x in x0.min(w)..x1 {
                let idx = (y * w + x) as usize * 4;
                rgba[idx] = c[0];
                rgba[idx + 1] = c[1];
                rgba[idx + 2] = c[2];
                rgba[idx + 3] = 255;
            }
        }
    };

    // Top bar
    fill_rect(0, 0, w, 30, [13, 14, 18]);
    fill_rect(14, 9, 44, 12, [156, 196, 255]);
    fill_rect(w.saturating_sub(110), 9, 92, 12, [46, 52, 64]);

    // Left mock code window
    fill_rect(84, 72, 620, 520, [18, 20, 24]);
    fill_rect(84, 72, 620, 32, [24, 27, 33]);
    fill_rect(84, 104, 140, 488, [14, 16, 20]);
    let colors = [
        [156, 196, 255],
        [229, 72, 77],
        [236, 178, 46],
        [61, 188, 128],
        [210, 214, 222],
    ];
    for row in 0..18u32 {
        let y = 128 + row * 22;
        let indent = ((row * 3) % 4) * 18;
        let len = 90 + ((row * 47) % 260);
        fill_rect(
            246 + indent,
            y,
            len,
            8,
            colors[(row as usize) % colors.len()],
        );
    }

    // Right mock terminal window
    fill_rect(738, 130, 460, 410, [12, 13, 16]);
    fill_rect(738, 130, 460, 30, [22, 24, 29]);
    for row in 0..12u32 {
        let y = 180 + row * 24;
        fill_rect(760, y, 22, 8, [61, 188, 128]);
        fill_rect(792, y, 120 + ((row * 61) % 220), 8, [198, 202, 210]);
    }

    // Crisp calibration target near (430, 265) for the loupe
    fill_rect(424, 259, 12, 12, [229, 72, 77]);
    fill_rect(428, 263, 4, 4, [242, 242, 242]);

    CaptureFrame::new(w, h, rgba).expect("synthetic desktop dimensions valid")
}
