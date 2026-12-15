//! Deterministic headless `--snap --scene` fixtures covering every phase:
//! idle/window-snap + loupe, selection + flip, all 9 annotation tools, Clean Frame,
//! floating pin, post-capture toast, and dark/light settings.

use std::path::PathBuf;
use std::sync::Arc;

use veil_core::document::{FillStyle, ShapeKind, TextBg, TransformOp};
use veil_core::{
    Annotation, CaptureFrame, Config, FramePreset, LogicalRect, MediaInfo, MonitorGeometry,
    MonitorTransform, PALETTE_6, Pt, RectF, RedactKind, SelectionPhase, TrimMediaKind,
    WindowCandidate,
};

use crate::overlay::{DitoxThumbRaw, OverlayState, ToolbarDrawer};
use crate::pin::PinState;
use crate::settings::{SettingsState, SettingsTab};
use crate::toast::ToastState;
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
    ("light-hud", |s| *s = light_hud()),
];

pub type SettingsScene = (&'static str, fn(&mut SettingsState));

pub const SETTINGS_SCENES: &[SettingsScene] = &[
    ("settings-dark", |s| {
        *s = SettingsState::from_config(Config::default(), None);
        s.dark = Some(true);
    }),
    ("settings-light", |s| {
        *s = SettingsState::from_config(Config::default(), None);
        s.dark = Some(false);
    }),
    ("settings-shortcuts", |s| {
        *s = SettingsState::from_config(Config::default(), None);
        s.tab = SettingsTab::Shortcuts;
        s.dark = Some(true);
    }),
    ("settings-extras", |s| {
        *s = SettingsState::from_config(Config::default(), None);
        s.tab = SettingsTab::Extras;
        s.dark = Some(true);
    }),
];

pub type PinScene = (&'static str, fn(&mut PinState));

pub const PIN_SCENES: &[PinScene] = &[("pin-floating", |s| {
    let frame = Arc::new(synthetic_desktop(480, 300));
    s.load(frame, (0.0, 0.0), 1.0, None, None, None, None);
    s.hovered = true;
    s.dark = Some(true);
})];

pub type ToastScene = (&'static str, fn(&mut ToastState));

pub const TOAST_SCENES: &[ToastScene] = &[
    ("toast-copied", |s| {
        let frame = Arc::new(synthetic_desktop(480, 300));
        s.show_capture(
            "Copied 620 × 360",
            "PNG ready on clipboard",
            Some(frame),
            false,
            None,
            None,
        );
        s.dark = Some(true);
    }),
    ("toast-recorded", |s| {
        s.show_capture(
            "Saved MP4",
            "recording_2026.mp4",
            None,
            false,
            None,
            None,
        );
        s.set_trim(
            PathBuf::from("/tmp/recording_2026.mp4"),
            Arc::new(|_| {}),
        );
        s.dark = Some(true);
    }),
];

pub type TrimScene = (&'static str, fn(&mut TrimState));

pub const TRIM_SCENES: &[TrimScene] = &[
    ("trim-video", |s| {
        let media = MediaInfo {
            path: PathBuf::from("/home/friend/Videos/veil-demo-capture.mp4"),
            kind: TrimMediaKind::Video,
            duration_ms: 12_400,
            width: 1920,
            height: 1080,
            fps: 60.0,
            frame_count: 744,
            has_audio: true,
            codec: "h264".into(),
            file_size_bytes: 4_820_000,
        };
        let thumbs = (0..12)
            .map(|i| Arc::new(synthetic_thumb(96, 46, i)))
            .collect();
        s.load_mock(
            media,
            Arc::new(synthetic_desktop(640, 360)),
            thumbs,
            |sess| {
                sess.set_in(1_600);
                sess.set_out(10_400);
                let _ = sess.add_cut(4_800, 6_200);
                sess.set_playhead(3_450);
            },
        );
        s.dark = Some(true);
    }),
    ("trim-gif", |s| {
        let media = MediaInfo {
            path: PathBuf::from("/home/friend/Pictures/ui-hover-loop.gif"),
            kind: TrimMediaKind::Gif,
            duration_ms: 4_600,
            width: 960,
            height: 600,
            fps: 15.0,
            frame_count: 69,
            has_audio: false,
            codec: "gif".into(),
            file_size_bytes: 940_000,
        };
        let thumbs = (0..12)
            .map(|i| Arc::new(synthetic_thumb(96, 46, i + 4)))
            .collect();
        s.load_mock(
            media,
            Arc::new(synthetic_desktop(576, 360)),
            thumbs,
            |sess| {
                sess.set_in(400);
                sess.set_out(3_900);
                sess.set_playhead(1_850);
                sess.set_gif_fps(15);
                sess.set_gif_max_width(720);
            },
        );
        s.dark = Some(true);
    }),
];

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
    let mut state = OverlayState::default();
    let frame = Arc::new(synthetic_desktop(1280, 720));
    let monitor = MonitorGeometry {
        display_id: 1,
        name: "DP-1".into(),
        logical: LogicalRect {
            x: 0,
            y: 0,
            width: 1280,
            height: 720,
        },
        physical_width: 1280,
        physical_height: 720,
        scale: 1.0,
        transform: MonitorTransform::Normal,
        focused: true,
    };
    state.load_capture(monitor, frame, mock_windows(), &Config::default(), None);
    state.syl_enabled = false;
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

fn region_toolbar_bottom() -> OverlayState {
    let mut s = base_state(true);
    if let Some(session) = &mut s.session {
        session.crop = Some(RectF::new(260.0, 120.0, 660.0, 380.0));
        session.phase = SelectionPhase::Selected;
    }
    s
}

fn region_toolbar_flip() -> OverlayState {
    let mut s = base_state(true);
    if let Some(session) = &mut s.session {
        session.crop = Some(RectF::new(300.0, 430.0, 600.0, 280.0));
        session.phase = SelectionPhase::Selected;
    }
    s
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
        });
        // 7. Text (Mono dark pill)
        session.push_annotation(Annotation::Text {
            pos: Pt::new(470.0, 315.0),
            text: "Freeze-first 1:1".into(),
            color: PALETTE_6[5],
            size: 16.0,
            bg: TextBg::DarkPill,
            mono: true,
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
    s.active_drawer = ToolbarDrawer::ToolOptions;
    s.sync_redacts();
    s
}

fn layers_panel_scene() -> OverlayState {
    let mut s = annotated_all();
    if let Some(sess) = &mut s.session {
        let patch = Arc::new(synthetic_thumb(120, 80, 2));
        sess.paste_image_layer(patch, Some(Pt::new(560.0, 260.0)));
        sess.select_tool(veil_core::Tool::Select);
        sess.selected_annotation = Some(sess.layers.len().saturating_sub(1));
    }
    s.ditox_installed = true;
    s.layers_panel_open = true;
    s.active_drawer = ToolbarDrawer::None;
    s.sync_image_layers();
    s.sync_redacts();
    s
}

fn ditox_picker_scene() -> OverlayState {
    let mut s = layers_panel_scene();
    s.ditox_installed = true;
    s.ditox_available = true;
    s.ditox_picker_open = true;
    let items: Vec<DitoxThumbRaw> = [
        (1, 640, 360, "firefox", 0u32),
        (2, 1280, 720, "veil", 1),
        (3, 420, 280, "kitty", 2),
        (4, 800, 500, "figma", 0),
    ]
    .into_iter()
    .map(|(id, w, h, app, kind)| {
        let th = synthetic_thumb(120, 72, kind);
        DitoxThumbRaw {
            id,
            width: w,
            height: h,
            source_app: Some(app.into()),
            thumb_w: th.width,
            thumb_h: th.height,
            thumb_rgba: th.rgba,
        }
    })
    .collect();
    s.receive_ditox_list(Ok(items));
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
    s.active_drawer = ToolbarDrawer::ToolOptions;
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
    s.sync_redacts();
    s.sync_resize_edits();
    s
}

fn ocr_drawer_scene() -> OverlayState {
    let mut s = annotated_all();
    s.ocr_enabled = true;
    s.ocr_drawer_visible = true;
    s.ocr_busy = false;
    s.ocr_copied_flash = true;
    s.ocr_text = "cargo test --workspace\n39 passed · 0 failed".into();
    s.ocr_text_edit = rune::TextEdit::new(&s.ocr_text);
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
    let mut s = base_state(false);
    if let Some(session) = &mut s.session {
        session.crop = Some(RectF::new(260.0, 120.0, 660.0, 380.0));
        session.phase = SelectionPhase::Selected;
    }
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
        fill_rect(246 + indent, y, len, 8, colors[(row as usize) % colors.len()]);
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
