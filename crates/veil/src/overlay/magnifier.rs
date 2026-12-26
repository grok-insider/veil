//! What is right under the pointer: its colour, and the pixels around it enlarged. All of it with
//! what is drawn on the capture, so nobody sees here what is hidden on the screen.

use std::sync::PoisonError;

use rune::{El, ImageFilter, SurfaceFit, col, el, row, text};
use veil_core::pixel::build_loupe_into;
use veil_core::{CaptureFrame, Rgba8, SelectionPhase, SelectionSession, Tool};

use super::controls::keycap;
use super::preview::{on_ground, pixel_at};
use super::{OverlayState, lifted};
use crate::theme::{self, Palette};

/// How large the pixels are shown together, in points.
const PICTURE: f32 = 132.0;
const PAD: f32 = 6.0;
pub(super) const LOUPE_W: f32 = PICTURE + PAD * 2.0;
pub(super) const LOUPE_H: f32 = PICTURE + PAD * 2.0 + 44.0;

/// How many pixels fit across when each is about `zoom` points wide. One of them is in the middle.
pub(super) fn loupe_across(zoom: u32) -> u32 {
    let half = PICTURE as u32 / 2 / zoom.max(1);
    half * 2 + 1
}

/// The picture as it is turned, and its pixel under the pointer.
fn under_pointer<'a>(
    session: &'a SelectionSession,
    turned: Option<&'a CaptureFrame>,
) -> Option<(&'a CaptureFrame, (i32, i32))> {
    let (x, y, _) = session.cursor_pixel()?;
    let turned = turned.filter(|_| {
        let shown = session.crop.zip(session.cursor);
        shown.is_some_and(|(crop, at)| crop.contains(at))
    });
    Some(match turned {
        Some(turned) => (turned, pixel_at(session, session.cursor?)),
        None => (&session.frame, (x as i32, y as i32)),
    })
}

impl OverlayState {
    /// Whether the magnifier is wanted: by itself while a region is made or a colour is picked, and
    /// otherwise when it was asked for.
    pub(super) fn magnifies(&self) -> bool {
        self.magnifier.unwrap_or_else(|| self.magnifies_by_itself())
    }

    fn magnifies_by_itself(&self) -> bool {
        let Some(session) = self.session.as_ref().filter(|_| self.loupe_enabled) else {
            return false;
        };
        match session.phase {
            SelectionPhase::Idle | SelectionPhase::DraggingNew => true,
            SelectionPhase::Selected => session.tools.active == Tool::Eyedropper,
            _ => false,
        }
    }

    /// Show the magnifier, or stop showing it.
    pub(super) fn toggle_magnifier(&mut self) {
        let wanted = !self.magnifies();
        self.magnifier = (wanted != self.magnifies_by_itself()).then_some(wanted);
        self.refresh_loupe();
    }

    /// Brings the enlarged pixels up to date, if anybody sees them.
    pub fn refresh_loupe(&mut self) {
        if !self.magnifies() {
            return;
        }
        let preview = self.preview.get_mut();
        let preview = preview.unwrap_or_else(PoisonError::into_inner);
        let Some(session) = &self.session else {
            return;
        };
        let turned = self.transformed_crop_frame.as_deref();
        let Some((frame, at)) = under_pointer(session, turned) else {
            return;
        };
        let (picture, layers) = (session.transform_rev, session.annotations_rev);
        let shown = Some((at, [picture, layers, preview.number()]));
        if self.magnified == shown {
            return;
        }
        let across = self.loupe_across;
        let mut pixels = std::mem::take(&mut self.loupe_spare);
        build_loupe_into(frame, at.0, at.1, across, &mut pixels);
        let half = across as i32 / 2;
        let corner = (at.0 - half, at.1 - half);
        preview.draw_on(session, corner, across as i32, &mut pixels);
        for pixel in pixels.as_chunks_mut::<4>().0 {
            *pixel = on_ground(*pixel);
        }
        self.loupe_spare = self.loupe_pixels.replace(across, across, pixels);
        self.magnified = shown;
    }

    /// The colour under the pointer as it is on the screen, with what is drawn there.
    pub fn color_under_pointer(&self) -> Option<Rgba8> {
        let session = self.session.as_ref()?;
        let (frame, at) = under_pointer(session, self.transformed_crop_frame.as_deref())?;
        let Rgba8 { r, g, b, a } = frame.sample(at.0 as u32, at.1 as u32);
        let mut pixel = [r, g, b, a];
        let preview = self.preview.lock().unwrap_or_else(PoisonError::into_inner);
        preview.draw_on(session, at, 1, &mut pixel);
        let [r, g, b, a] = pixel;
        Some(Rgba8 { r, g, b, a })
    }
}

pub(super) fn loupe_card(
    state: &OverlayState,
    (px, py): (u32, u32),
    rgba: Rgba8,
    p: Palette,
) -> El {
    let cell = PICTURE / state.loupe_across as f32;
    let middle = cell * (state.loupe_across / 2) as f32;
    let hex = rgba.to_hex();
    let coords = format!("X:{px} Y:{py}");
    lifted(
        col()
            .key("loupe")
            .w(LOUPE_W)
            .padding(PAD)
            .gap(6.0)
            .radius(theme::RADIUS_BAR)
            .fill(p.surface)
            .border(1.0, p.border)
            .child(
                el().key("loupe-grid")
                    .size(PICTURE, PICTURE)
                    .radius(theme::RADIUS_KEYCAP)
                    .border(1.0, p.border)
                    .pixels_fit(&state.loupe_pixels, SurfaceFit::Fill)
                    .image_filter(ImageFilter::Nearest)
                    .child(
                        el().key("loupe-reticle")
                            .pin(Some(middle), Some(middle), None, None)
                            .size(cell, cell)
                            .border(1.5, p.stormlight),
                    ),
            )
            .child(
                col()
                    .gap(2.0)
                    .child(
                        row()
                            .w_full()
                            .gap(6.0)
                            .center_y()
                            .child(
                                el().size(10.0, 10.0)
                                    .radius(2.0)
                                    .fill(theme::rgba8_to_color(rgba))
                                    .border(1.0, p.border),
                            )
                            .child(text(hex).font(theme::MONO_READOUT).color(p.ink).grow(1.0))
                            .child(keycap("C", p)),
                    )
                    .child(text(coords).font(theme::MONO_READOUT).color(p.ink_muted)),
            ),
        p,
    )
}
