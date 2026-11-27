//! Deterministic headless `--snap --scene` fixtures for visual QA.

use std::sync::Arc;

use veil_core::{
    CaptureFrame, Config, LogicalRect, MonitorGeometry, MonitorTransform, Pt, RectF,
    SelectionPhase,
};

use crate::overlay::OverlayState;

pub const VIEWPORT: (f32, f32) = (1280.0, 720.0);

pub type Scene = (&'static str, fn(&mut OverlayState));

pub const SCENES: &[Scene] = &[
    ("idle-select", |s| *s = idle_select()),
    ("region-toolbar-bottom", |s| *s = region_toolbar_bottom()),
    ("region-toolbar-flip", |s| *s = region_toolbar_flip()),
    ("region-tight-inside", |s| *s = region_tight_inside()),
    ("light-hud", |s| *s = light_hud()),
];

fn base_state(dark: bool) -> OverlayState {
    let mut state = OverlayState::default();
    let frame = Arc::new(synthetic_desktop(1280, 720));
    let monitor = MonitorGeometry {
        wayland_name: 1,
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
    state.load_capture(monitor, frame, &Config::default(), None);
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
        session.crop = Some(RectF::new(260.0, 140.0, 620.0, 360.0));
        session.phase = SelectionPhase::Selected;
    }
    s
}

fn region_toolbar_flip() -> OverlayState {
    let mut s = base_state(true);
    if let Some(session) = &mut s.session {
        session.crop = Some(RectF::new(340.0, 440.0, 560.0, 272.0));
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

fn light_hud() -> OverlayState {
    let mut s = base_state(false);
    if let Some(session) = &mut s.session {
        session.crop = Some(RectF::new(260.0, 140.0, 620.0, 360.0));
        session.phase = SelectionPhase::Selected;
    }
    s
}

/// Deterministic synthetic desktop wallpaper + two mock windows (editor + terminal)
/// with sharp high-contrast lines so veil cutout and 11x11 loupe are easy to inspect.
pub fn synthetic_desktop(w: u32, h: u32) -> CaptureFrame {
    let mut rgba = vec![0u8; (w * h * 4) as usize];

    // Subtle dark topographic gradient backdrop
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
    fill_rect(w - 110, 9, 92, 12, [46, 52, 64]);

    // Left mock code window
    fill_rect(84, 72, 620, 520, [18, 20, 24]);
    fill_rect(84, 72, 620, 32, [24, 27, 33]);
    fill_rect(84, 104, 140, 488, [14, 16, 20]);
    // Mock syntax-highlighted code lines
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
