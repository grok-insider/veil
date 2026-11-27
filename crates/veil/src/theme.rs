//! Fabrials UI 0.12 design tokens, embedded IBM Plex fonts, and stroke icons.

use fabrials_theme::{Oklch, families, palette as house_palette, radii};
use rune::tok::{Family, TextStyle};
use rune::{Color, Icon, Shadow, oklcha};

fn color(c: Oklch) -> Color {
    oklcha(c.l, c.c, c.h, c.a)
}

pub const FONTS: &[&[u8]] = &[
    include_bytes!("../assets/fonts/IBMPlexSans-Regular.ttf"),
    include_bytes!("../assets/fonts/IBMPlexSans-Medium.ttf"),
    include_bytes!("../assets/fonts/IBMPlexSans-SemiBold.ttf"),
    include_bytes!("../assets/fonts/IBMPlexMono-Regular.ttf"),
    include_bytes!("../assets/fonts/IBMPlexMono-Medium.ttf"),
];
pub const FAMILIES: (&str, &str) = families::PAIR;

pub const RADIUS_KEYCAP: f32 = radii::TAG; // 2 px
pub const RADIUS_CONTROL: f32 = radii::CONTROL; // 4 px
pub const RADIUS_BAR: f32 = radii::MENU; // 6 px

pub const LABEL: TextStyle = TextStyle::new(12.0, 500.0).lh(16.0);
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
    pub surface: Color,
    pub raised: Color,
    pub well: Color,
    pub border: Color,
    pub separator: Color,
    pub ink: Color,
    pub ink_muted: Color,
    pub stormlight: Color,
    pub on_stormlight: Color,
}

pub fn palette(dark: bool) -> Palette {
    let t = house_palette(dark);
    Palette {
        dark: t.dark,
        surface: color(t.surface),
        raised: color(t.raised),
        well: color(t.sunken),
        border: color(t.border),
        separator: color(t.separator),
        ink: color(t.ink),
        ink_muted: color(t.ink_muted),
        stormlight: color(t.brand_ink),
        on_stormlight: color(t.on_brand),
    }
}

impl Palette {
    pub fn floating(&self) -> [Shadow; 2] {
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
                y: 8.0,
                blur: 24.0,
                spread: 0.0,
                color: oklcha(0.0, 0.0, 0.0, drop),
                inset: false,
            },
        ]
    }
}

pub fn veil_color(opacity: f32) -> Color {
    Color {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: opacity.clamp(0.0, 0.92),
    }
}

pub fn rgba8_to_color(c: veil_core::Rgba8) -> Color {
    Color {
        r: f32::from(c.r) / 255.0,
        g: f32::from(c.g) / 255.0,
        b: f32::from(c.b) / 255.0,
        a: f32::from(c.a) / 255.0,
    }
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
    ICON_FULLSCREEN,
    "veil-fullscreen",
    r#"<path d="M8 3H5a2 2 0 0 0-2 2v3"/><path d="M21 8V5a2 2 0 0 0-2-2h-3"/><path d="M3 16v3a2 2 0 0 0 2 2h3"/><path d="M16 21h3a2 2 0 0 0 2-2v-3"/>"#
);
stroke_icon!(
    ICON_CLOSE,
    "veil-close",
    r#"<path d="M18 6 6 18"/><path d="m6 6 12 12"/>"#
);
