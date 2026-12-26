//! Fabrials UI 0.12 design tokens, embedded IBM Plex fonts, stroke icons, and
//! procedural RGBA tray icon.

use std::ops::Range;

use fabrials_theme::{Oklch, families, palette as house_palette, radii};
use rune::tok::{Family, TextStyle};
use rune::tray::TrayIcon;
use rune::{Color, Icon, Shadow, oklcha};

fn color(c: Oklch) -> Color {
    oklcha(c.l, c.c, c.h, c.a)
}

pub const FONTS: &[&[u8]] = &[
    include_bytes!("../assets/fonts/IBMPlexSans-Regular.ttf"),
    include_bytes!("../assets/fonts/IBMPlexSans-Medium.ttf"),
    veil_export::FONT_SEMIBOLD,
    include_bytes!("../assets/fonts/IBMPlexMono-Regular.ttf"),
    include_bytes!("../assets/fonts/IBMPlexMono-Medium.ttf"),
];
pub const FAMILIES: (&str, &str) = families::PAIR;

/// What is behind a picture that does not fill the screen, or that lets it show.
pub const GROUND: veil_core::Rgba8 = veil_core::Rgba8::rgb(11, 13, 17);

/// A window for tests, with the fonts it has on screen: without any, words have no width.
#[cfg(test)]
pub fn runtime<S: 'static>(
    state: S,
    view: fn(&S, &mut rune::Cx<S>) -> rune::El,
    size: (f32, f32),
    env: rune::Env,
) -> rune::Runtime<S> {
    let mut runtime = rune::Runtime::new(state, view, size, env);
    for font in FONTS {
        runtime.add_static_font(font);
    }
    runtime.set_font_families(FAMILIES.0, FAMILIES.1);
    runtime
}

pub const RADIUS_KEYCAP: f32 = radii::TAG; // 2 px
pub const RADIUS_CONTROL: f32 = radii::CONTROL; // 4 px
pub const RADIUS_BAR: f32 = radii::MENU; // 6 px

pub const HEADING: TextStyle = TextStyle::new(15.0, 600.0).lh(20.0);
pub const LABEL: TextStyle = TextStyle::new(12.0, 500.0).lh(16.0);
/// For what explains something: a reason, or what a setting does.
pub const NOTE: TextStyle = TextStyle::new(12.0, 400.0).lh(16.0);
/// For what is read in a window.
pub const BODY: TextStyle = TextStyle::new(14.0, 400.0).lh(20.0);
/// For what is pressed in a window.
pub const CONTROL: TextStyle = TextStyle::new(13.0, 500.0).lh(18.0);
/// For paths, commands and addresses.
pub const CODE: TextStyle = TextStyle::new(13.0, 400.0)
    .lh(18.0)
    .family(Family::Mono)
    .features("'tnum' 1");
pub const MONO_READOUT: TextStyle = TextStyle::new(11.0, 500.0)
    .lh(15.0)
    .family(Family::Mono)
    .features("'tnum' 1");
pub const KEYCAP: TextStyle = TextStyle::new(10.0, 500.0)
    .lh(13.0)
    .family(Family::Mono)
    .features("'tnum' 1");

#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub page: Color,
    pub sidebar: Color,
    pub surface: Color,
    pub raised: Color,
    pub well: Color,
    pub border: Color,
    /// Around what is typed in or ticked, which has to be seen to be found.
    pub edge: Color,
    pub separator: Color,
    /// Over what the pointer is on.
    pub hover: Color,
    pub ink: Color,
    pub ink_muted: Color,
    pub stormlight: Color,
    pub on_stormlight: Color,
    pub active: Color,
    pub danger: Color,
    /// What cannot be pressed now, but can still be seen.
    pub off: Color,
}

pub fn palette(dark: bool) -> Palette {
    let t = house_palette(dark);
    let (surface, ink_muted) = (color(t.surface), color(t.ink_muted));
    Palette {
        dark: t.dark,
        page: color(t.page),
        sidebar: color(t.sidebar),
        surface,
        raised: color(t.raised),
        well: color(t.sunken),
        border: color(t.border),
        edge: color(t.ink_muted.alpha(0.5)),
        separator: color(t.separator),
        hover: color(t.hover),
        ink: color(t.ink),
        ink_muted,
        stormlight: color(t.brand_ink),
        on_stormlight: color(t.on_brand),
        active: color(t.active),
        danger: color(t.danger),
        off: surface.mix(ink_muted, if t.dark { 0.5 } else { 0.87 }),
    }
}

impl Palette {
    /// The chosen one of several, which lies on top of the others.
    pub const fn plate(&self) -> Color {
        if self.dark { self.active } else { self.surface }
    }

    /// The shadows of what has a window of its own.
    pub fn floating(&self) -> [Shadow; 2] {
        self.shadows(8.0, 24.0)
    }

    /// The shadows of what is on the overlay. They end within the gap between a region and what is
    /// beside it: nothing in a region may look darker than it will be in the file.
    pub fn close_by(&self) -> [Shadow; 2] {
        self.shadows(2.0, 4.0)
    }

    fn shadows(&self, down: f32, blur: f32) -> [Shadow; 2] {
        let (contact, drop) = if self.dark {
            (0.55, 0.48)
        } else {
            (0.10, 0.16)
        };
        [
            Shadow {
                x: 0.0,
                y: 1.0,
                blur: 2.0,
                spread: 0.0,
                color: oklcha(0.0, 0.0, 0.0, contact),
                inset: false,
            },
            Shadow {
                x: 0.0,
                y: down,
                blur,
                spread: 0.0,
                color: oklcha(0.0, 0.0, 0.0, drop),
                inset: false,
            },
        ]
    }
}

/// A line of that `width` and a shadow around an image that can lie on anything. One of them is
/// seen on whatever is dark, and the other on the rest.
pub fn outline(width: f32) -> [Shadow; 3] {
    let line = Shadow {
        spread: width,
        color: oklcha(1.0, 0.0, 0.0, 0.34),
        ..Shadow::default()
    };
    let [contact, drop] = palette(true).close_by();
    [line, contact, drop]
}

pub fn veil_color(opacity: f32) -> Color {
    Color {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: opacity.clamp(0.0, 0.92),
    }
}

/// The colour a file would have, for the screen. Rune keeps the light of a colour, not its bytes.
pub fn rgba8_to_color(c: veil_core::Rgba8) -> Color {
    let light = |byte: u8| rune::color::srgb_decode(f32::from(byte) / 255.0);
    Color {
        r: light(c.r),
        g: light(c.g),
        b: light(c.b),
        a: f32::from(c.a) / 255.0,
    }
}

pub fn contrasting_ink(bg: veil_core::Rgba8) -> Color {
    let luma = 0.299 * f32::from(bg.r) + 0.587 * f32::from(bg.g) + 0.114 * f32::from(bg.b);
    rgba8_to_color(if luma > 160.0 {
        veil_core::Rgba8::rgb(14, 14, 16)
    } else {
        veil_core::Rgba8::rgb(245, 245, 247)
    })
}

/// The sides that icons in trays usually have. What is stretched to another one looks uneven.
const TRAY_SIZES: [u32; 5] = [16, 20, 24, 32, 48];

/// The icon in the tray: architectural viewfinder brackets + Stormlight center dot, which is larger
/// and red while `recording`. Windows has it all white or all black otherwise, whichever can be
/// seen on its taskbar.
pub fn tray_icon(recording: bool) -> TrayIcon {
    let [first, rest @ ..] = TRAY_SIZES.map(|side| {
        let pixels = tray_pixels(side as usize, recording);
        TrayIcon::rgba(side, side, pixels)
    });
    rest.into_iter()
        .fold(first, TrayIcon::with_representation)
        .template(!recording)
}

fn tray_pixels(side: usize, recording: bool) -> Vec<u8> {
    let mut rgba = vec![0u8; side * side * 4];
    let mut fill = |across: Range<usize>, down: Range<usize>, color: [u8; 4]| {
        for y in down {
            for x in across.clone() {
                let at = (y * side + x) * 4;
                rgba[at..at + 4].copy_from_slice(&color);
            }
        }
    };
    let ink = if recording && rune::tray::taskbar_dark() == Some(false) {
        [31, 33, 36, 255]
    } else {
        [240, 242, 245, 255]
    };
    let part = |of: usize| (side + of / 2) / of;
    let (edge, arm, thick) = (side / 8, side / 4, part(12));
    let far = side - edge;
    for along in [edge..edge + arm, far - arm..far] {
        for across in [edge..edge + thick, far - thick..far] {
            fill(along.clone(), across.clone(), ink);
            fill(across, along.clone(), ink);
        }
    }
    let (reach, color) = if recording {
        (part(6), [239, 68, 68, 255])
    } else {
        (part(12), [156, 196, 255, 255])
    };
    let middle = side / 2 - reach..side / 2 + reach;
    fill(middle.clone(), middle, color);
    rgba
}

macro_rules! stroke_icon {
    ($name:ident, $id:literal, $body:literal) => {
        pub static $name: Icon = Icon {
            name: $id,
            view: 24.0,
            body: concat!(
                r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">"#,
                $body,
                "</g>"
            ),
        };
    };
}

stroke_icon!(
    ICON_SELECT,
    "veil-select",
    r#"<path d="M4 4l7.07 17 2.51-7.39L21 11.07z"/>"#
);
stroke_icon!(
    ICON_ARROW,
    "veil-arrow",
    r#"<path d="M5 19L19 5"/><path d="M9 5h10v10"/>"#
);
stroke_icon!(
    ICON_RECT,
    "veil-rect",
    r#"<rect x="4" y="5" width="16" height="14" rx="1"/>"#
);
stroke_icon!(
    ICON_PEN,
    "veil-pen",
    r#"<path d="M12 20h9"/><path d="M16.5 3.5a2.12 2.12 0 0 1 3 3L7 19l-4 1 1-4Z"/>"#
);
stroke_icon!(
    ICON_HIGHLIGHT,
    "veil-highlight",
    r#"<path d="m9 11-6 6v3h9l3-3"/><path d="m22 12-4.6 4.6a2 2 0 0 1-2.8 0l-5.2-5.2a2 2 0 0 1 0-2.8L14 4"/>"#
);
stroke_icon!(
    ICON_REDACT,
    "veil-redact",
    r#"<rect x="3" y="3" width="6" height="6"/><rect x="15" y="3" width="6" height="6"/><rect x="9" y="9" width="6" height="6"/><rect x="3" y="15" width="6" height="6"/><rect x="15" y="15" width="6" height="6"/>"#
);
stroke_icon!(
    ICON_TEXT,
    "veil-text",
    r#"<path d="M4 7V4h16v3"/><path d="M9 20h6"/><path d="M12 4v16"/>"#
);
stroke_icon!(
    ICON_STEP,
    "veil-step",
    r#"<circle cx="12" cy="12" r="9"/><path d="M10.5 9.5 12 8v8"/><path d="M10 16h4"/>"#
);
stroke_icon!(
    ICON_UNDO,
    "veil-undo",
    r#"<path d="M3 7v6h6"/><path d="M21 17a9 9 0 0 0-9-9 9 9 0 0 0-6 2.3L3 13"/>"#
);
stroke_icon!(
    ICON_REDO,
    "veil-redo",
    r#"<path d="M21 7v6h-6"/><path d="M3 17a9 9 0 0 1 9-9 9 9 0 0 1 6 2.3L21 13"/>"#
);
stroke_icon!(
    ICON_FRAME,
    "veil-frame",
    r#"<rect x="3" y="3" width="18" height="18" rx="2"/><rect x="7" y="7" width="10" height="10" rx="1"/>"#
);
stroke_icon!(
    ICON_PIN,
    "veil-pin",
    r#"<path d="M12 17v5"/><path d="M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16h14v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z"/>"#
);
stroke_icon!(
    ICON_OCR,
    "veil-ocr",
    r#"<path d="M3 7V5a2 2 0 0 1 2-2h2"/><path d="M17 3h2a2 2 0 0 1 2 2v2"/><path d="M21 17v2a2 2 0 0 1-2 2h-2"/><path d="M7 21H5a2 2 0 0 1-2-2v-2"/><path d="M7 9h10"/><path d="M7 12h10"/><path d="M7 15h6"/>"#
);
stroke_icon!(
    ICON_UPLOAD,
    "veil-upload",
    r#"<path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><polyline points="17 8 12 3 7 8"/><line x1="12" x2="12" y1="3" y2="15"/>"#
);
stroke_icon!(
    ICON_COPY,
    "veil-copy",
    r#"<rect width="14" height="14" x="8" y="8" rx="2" ry="2"/><path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2"/>"#
);
stroke_icon!(
    ICON_SAVE,
    "veil-save",
    r#"<path d="M15.2 3a2 2 0 0 1 1.4.6l3.8 3.8a2 2 0 0 1 .6 1.4V19a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2z"/><path d="M17 21v-7a1 1 0 0 0-1-1H8a1 1 0 0 0-1 1v7"/><path d="M7 3v4a1 1 0 0 0 1 1h7"/>"#
);
stroke_icon!(
    ICON_CLOSE,
    "veil-close",
    r#"<path d="M18 6 6 18"/><path d="m6 6 12 12"/>"#
);
stroke_icon!(ICON_CHECK, "veil-check", r#"<path d="M20 6 9 17l-5-5"/>"#);
stroke_icon!(
    ICON_SPOTLIGHT,
    "veil-spotlight",
    r#"<circle cx="12" cy="12" r="5"/><path d="M12 2v2"/><path d="M12 20v2"/><path d="M4.93 4.93l1.41 1.41"/><path d="M17.66 17.66l1.41 1.41"/><path d="M2 12h2"/><path d="M20 12h2"/>"#
);
stroke_icon!(
    ICON_HEAL,
    "veil-heal",
    r#"<path d="M15 4V2"/><path d="M15 16v-2"/><path d="M8 9h2"/><path d="M20 9h2"/><path d="M17.8 11.8 19 13"/><path d="M15 9h.01"/><path d="M17.8 6.2 19 5"/><path d="m3 21 9-9"/><path d="M12.2 6.2 11 5"/>"#
);
stroke_icon!(
    ICON_ERASE,
    "veil-erase",
    r#"<path d="m7 21-4.3-4.3c-1-1-1-2.5 0-3.4l9.6-9.6c1-1 2.5-1 3.4 0l5.6 5.6c1 1 1 2.5 0 3.4L13 21"/><path d="M22 21H7"/><path d="m5 11 9 9"/>"#
);
stroke_icon!(
    ICON_MULTI,
    "veil-multi",
    r#"<rect x="3" y="3" width="11" height="11" rx="1.5"/><path d="M10 14v5a2 2 0 0 0 2 2h7a2 2 0 0 0 2-2v-7a2 2 0 0 0-2-2h-5"/>"#
);
stroke_icon!(
    ICON_QR,
    "veil-qr",
    r#"<rect x="3" y="3" width="6" height="6"/><rect x="15" y="3" width="6" height="6"/><rect x="3" y="15" width="6" height="6"/><path d="M15 15h2v2h-2z"/><path d="M19 19h2v2h-2z"/><path d="M19 15h2"/><path d="M15 21h2"/>"#
);
stroke_icon!(
    ICON_VIDEO,
    "veil-video",
    r#"<rect x="2" y="6" width="14" height="12" rx="2"/><path d="m16 10 6-3v10l-6-3"/>"#
);
stroke_icon!(
    ICON_SCROLL,
    "veil-scroll",
    r#"<path d="M12 3v18"/><path d="m8 7 4-4 4 4"/><path d="m8 17 4 4 4-4"/>"#
);
stroke_icon!(
    ICON_ROTATE,
    "veil-rotate",
    r#"<path d="M21 12a9 9 0 1 1-3-6.7L21 8"/><path d="M21 3v5h-5"/>"#
);
stroke_icon!(
    ICON_GHOST,
    "veil-ghost",
    r#"<path d="M9 10h.01"/><path d="M15 10h.01"/><path d="M12 2a8 8 0 0 0-8 8v12l3-3 2.5 2.5L12 19l2.5 2.5L17 19l3 3V10a8 8 0 0 0-8-8z"/>"#
);
stroke_icon!(
    ICON_STOP,
    "veil-stop",
    r#"<rect x="6" y="6" width="12" height="12" rx="2"/>"#
);
stroke_icon!(
    ICON_LAYERS,
    "veil-layers",
    r#"<path d="m12 2 9 4.5-9 4.5L3 6.5Z"/><path d="m3 12 9 4.5 9-4.5"/><path d="m3 17.5 9 4.5 9-4.5"/>"#
);
stroke_icon!(
    ICON_EYE,
    "veil-eye",
    r#"<path d="M2 12s3.6-7 10-7 10 7 10 7-3.6 7-10 7-10-7-10-7Z"/><circle cx="12" cy="12" r="3"/>"#
);
stroke_icon!(
    ICON_EYE_OFF,
    "veil-eye-off",
    r#"<path d="M9.9 4.2A10.9 10.9 0 0 1 12 4c6.4 0 10 8 10 8a17 17 0 0 1-4.2 5"/><path d="M14.1 14.1A3 3 0 0 1 9.9 9.9"/><path d="m2 2 20 20"/><path d="M6.6 6.6A17 17 0 0 0 2 12s3.6 7 10 7a9.7 9.7 0 0 0 5.4-1.6"/>"#
);
stroke_icon!(
    ICON_LOCK,
    "veil-lock",
    r#"<rect x="5" y="11" width="14" height="10" rx="2"/><path d="M8 11V7a4 4 0 0 1 8 0v4"/>"#
);
stroke_icon!(
    ICON_UNLOCK,
    "veil-unlock",
    r#"<rect x="5" y="11" width="14" height="10" rx="2"/><path d="M8 11V7a4 4 0 0 1 7.6-1.7"/>"#
);
stroke_icon!(ICON_UP, "veil-up", r#"<path d="m18 15-6-6-6 6"/>"#);
stroke_icon!(ICON_DOWN, "veil-down", r#"<path d="m6 9 6 6 6-6"/>"#);
stroke_icon!(
    ICON_FLIP_H,
    "veil-flip-h",
    r#"<path d="M12 3v18"/><path d="m8 7-5 5 5 5Z"/><path d="m16 7 5 5-5 5Z"/>"#
);
stroke_icon!(
    ICON_FLIP_V,
    "veil-flip-v",
    r#"<path d="M3 12h18"/><path d="m7 8 5-5 5 5Z"/><path d="m7 16 5 5 5-5Z"/>"#
);
stroke_icon!(
    ICON_ROTATE_CCW,
    "veil-rotate-ccw",
    r#"<path d="M3 12a9 9 0 1 0 3-6.7L3 8"/><path d="M3 3v5h5"/>"#
);
stroke_icon!(
    ICON_EYEDROPPER,
    "veil-eyedropper",
    r#"<path d="m13 2 9 9-2.8 2.8-1.4-1.4-8.3 8.3H5v-4.5l8.3-8.3-1.4-1.4Z"/><path d="m3 21 2-2"/>"#
);
stroke_icon!(
    ICON_SLIDERS,
    "veil-sliders",
    r#"<path d="M4 7h10"/><path d="M18 7h2"/><circle cx="16" cy="7" r="2"/><path d="M4 17h2"/><path d="M10 17h10"/><circle cx="8" cy="17" r="2"/>"#
);
stroke_icon!(
    ICON_CAPTURE,
    "veil-capture",
    r#"<path d="M4 8V5a1 1 0 0 1 1-1h3"/><path d="M16 4h3a1 1 0 0 1 1 1v3"/><path d="M20 16v3a1 1 0 0 1-1 1h-3"/><path d="M8 20H5a1 1 0 0 1-1-1v-3"/><circle cx="12" cy="12" r="1"/>"#
);
stroke_icon!(
    ICON_KEYBOARD,
    "veil-keyboard",
    r#"<rect x="2" y="6" width="20" height="12" rx="2"/><path d="M6 10h.01"/><path d="M10 10h.01"/><path d="M14 10h.01"/><path d="M18 10h.01"/><path d="M8 14h8"/>"#
);
stroke_icon!(
    ICON_IMAGE,
    "veil-image",
    r#"<rect x="3" y="4" width="18" height="16" rx="2"/><circle cx="8.5" cy="9.5" r="1.5"/><path d="m21 15-5-5-8 8"/>"#
);
stroke_icon!(
    ICON_ELLIPSE,
    "veil-ellipse",
    r#"<ellipse cx="12" cy="12" rx="9" ry="7"/>"#
);
stroke_icon!(
    ICON_PLAY,
    "veil-play",
    r#"<polygon points="6 4 20 12 6 20 6 4"/>"#
);
stroke_icon!(
    ICON_PAUSE,
    "veil-pause",
    r#"<rect x="6" y="4" width="4" height="16"/><rect x="14" y="4" width="4" height="16"/>"#
);
stroke_icon!(
    ICON_SCISSORS,
    "veil-scissors",
    r#"<circle cx="6" cy="6" r="3"/><circle cx="6" cy="18" r="3"/><path d="M20 4 8.1 15.9"/><path d="M14.5 14.5 20 20"/><path d="M8.1 8.1 12 12"/>"#
);
stroke_icon!(
    ICON_TRIM,
    "veil-trim",
    r#"<path d="M6 3v18"/><path d="M18 3v18"/><rect x="6" y="6" width="12" height="12"/>"#
);
stroke_icon!(
    ICON_LOOP,
    "veil-loop",
    r#"<path d="m17 2 4 4-4 4"/><path d="M3 11V9a4 4 0 0 1 4-4h14"/><path d="m7 22-4-4 4-4"/><path d="M21 13v2a4 4 0 0 1-4 4H3"/>"#
);
stroke_icon!(
    ICON_VOLUME,
    "veil-volume",
    r#"<polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5"/><path d="M15.5 8.5a5 5 0 0 1 0 7"/><path d="M19 5a9 9 0 0 1 0 14"/>"#
);
stroke_icon!(
    ICON_VOLUME_OFF,
    "veil-volume-off",
    r#"<polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5"/><path d="m22 9-6 6"/><path d="m16 9 6 6"/>"#
);
stroke_icon!(
    ICON_PLUS,
    "veil-plus",
    r#"<path d="M12 5v14"/><path d="M5 12h14"/>"#
);
stroke_icon!(ICON_MINUS, "veil-minus", r#"<path d="M5 12h14"/>"#);
stroke_icon!(
    ICON_RESET,
    "veil-reset",
    r#"<path d="M3 12a9 9 0 1 0 3-6.7L3 8"/><path d="M3 3v5h5"/>"#
);
stroke_icon!(
    ICON_RESIZE,
    "veil-resize",
    r#"<path d="M15 3h6v6"/><path d="M9 21H3v-6"/><path d="m21 3-7 7"/><path d="m3 21 7-7"/>"#
);
stroke_icon!(
    ICON_GRIP,
    "veil-grip",
    r#"<circle cx="9" cy="5" r="1"/><circle cx="9" cy="12" r="1"/><circle cx="9" cy="19" r="1"/><circle cx="15" cy="5" r="1"/><circle cx="15" cy="12" r="1"/><circle cx="15" cy="19" r="1"/>"#
);
stroke_icon!(
    ICON_NONE,
    "veil-none",
    r#"<circle cx="12" cy="12" r="9"/><path d="m5.6 5.6 12.8 12.8"/>"#
);

#[cfg(test)]
mod tests {
    use super::*;

    /// How much one stands out from the other, as WCAG counts it.
    fn contrast(one: Color, other: Color) -> f32 {
        let light = |c: Color| 0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b + 0.05;
        let (one, other) = (light(one), light(other));
        one.max(other) / one.min(other)
    }

    #[test]
    fn everything_on_a_panel_can_be_seen() {
        for dark in [false, true] {
            let p = palette(dark);
            for (what, colour, least) in [
                ("text", p.ink, 7.0),
                ("small text", p.ink_muted, 4.5),
                ("chosen", p.stormlight, 4.5),
                ("what is wrong", p.danger, 4.5),
                ("what cannot be pressed", p.off, 3.0),
            ] {
                let found = contrast(colour, p.surface);
                assert!(found >= least, "{what}: {found}, dark: {dark}");
            }
            assert!(contrast(p.off, p.ink) > 2.0);
        }
    }

    #[test]
    fn the_icon_in_the_tray_is_even_at_every_size() {
        for side in TRAY_SIZES.map(|side| side as usize) {
            for pixels in [false, true].map(|recording| tray_pixels(side, recording)) {
                let at = |x: usize, y: usize| &pixels[(y * side + x) * 4..][..4];
                for (x, y) in (0..side * side).map(|at| (at % side, at / side)) {
                    assert_eq!(at(x, y), at(side - 1 - x, y), "{x},{y} of {side}");
                    assert_eq!(at(x, y), at(y, x), "{x},{y} of {side}");
                }
                assert_eq!([at(0, 0)[3], at(side / 2, side / 2)[3]], [0, 255]);
            }
        }
    }

    #[test]
    fn no_shadow_on_the_overlay_reaches_what_is_beside() {
        for shadow in palette(true).close_by() {
            // Half of the blur is the standard deviation: after three of them nothing is left.
            let reach = shadow.y + shadow.spread + 1.5 * shadow.blur;
            assert!(reach <= veil_core::geometry::GAP, "{reach}");
        }
    }
}
