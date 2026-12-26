//! What the file will be like: its format, quality and size.

use rune::El;
use veil_core::{ExportScale, GeneralConfig, ImageFormat, SelectionSession};

use super::commands::Command;
use super::controls::{caption, choice, drawer_row, line, mini_pill, stepper};
use crate::theme::Palette;

pub(super) fn file_row(session: &SelectionSession, p: Palette) -> El {
    let mut strip = drawer_row("drawer-file").child(caption("Format", p));
    for (format, tip) in [
        (ImageFormat::Png, "PNG: every pixel as it is"),
        (
            ImageFormat::Webp,
            "WebP: every pixel as it is, in less space",
        ),
        (
            ImageFormat::Jpeg,
            "JPEG: the smallest, and not every pixel as it is",
        ),
    ] {
        strip = strip.child(choice(
            format!("file-{}", format.extension()),
            format.label(),
            tip,
            session.export_format == format,
            p,
            move |session| session.set_export_format(format),
        ));
    }
    if session.export_format == ImageFormat::Jpeg {
        let quality = session.jpeg_quality;
        strip = strip.child(caption("Quality", p)).children(stepper(
            "file-quality",
            ["Smaller file", "Better picture"],
            quality.to_string(),
            p,
            |session, way| {
                let (least, most) = GeneralConfig::JPEG_QUALITY.into_inner();
                let next = (i32::from(session.jpeg_quality) + way * 5)
                    .clamp(i32::from(least), i32::from(most));
                session.set_jpeg_quality(u8::try_from(next).unwrap_or(most));
            },
        ));
    }
    strip = strip.child(line(p)).child(caption("Size", p));
    for (scale, name, tip) in [
        (ExportScale::Native, "Pixels", "Every pixel of the screen"),
        (
            ExportScale::Logical1x,
            "@1x",
            "As large as it looks on the screen",
        ),
        (ExportScale::Half, "50%", "Half as wide and as high"),
    ] {
        strip = strip.child(mini_pill(
            format!("file-scale-{}", scale.label()),
            name,
            tip,
            session.usual_size() == Some(scale),
            p,
            move |s, _| {
                s.style(|session| session.set_export_scale(scale));
                s.sync_resize_edits();
            },
        ));
    }
    let save_as = Command::SaveAs.entry();
    strip.child(line(p)).child(
        mini_pill(
            "file-save-as",
            "Save as…",
            save_as.does,
            false,
            p,
            |s, _| {
                s.run(Command::SaveAs);
            },
        )
        .help_keys(super::commands::keycaps(save_as.keys[0])),
    )
}
