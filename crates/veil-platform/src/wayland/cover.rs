//! The frozen screens, on screen the moment there are pictures of them. What comes to stay needs
//! the graphics card, which takes from a tenth of a second to some seconds to be ready, and until
//! then nothing would seem to happen and clicks would go to the programs below.
//!
//! It is no work: the compositor shows the same memory it has just written the pictures to, with
//! one dark pixel stretched over it.

use std::sync::{Arc, Mutex, PoisonError};

use veil_core::pixels_per_point;
use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::protocol::wl_output::Transform;
use wayland_client::protocol::wl_subcompositor::WlSubcompositor;
use wayland_client::protocol::wl_subsurface::WlSubsurface;
use wayland_client::protocol::wl_surface::{self, WlSurface};
use wayland_client::{Connection, Dispatch, QueueHandle, delegate_noop};
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;
use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::Layer,
    zwlr_layer_surface_v1::{self, Anchor, KeyboardInteractivity, ZwlrLayerSurfaceV1},
};

use super::link::Link;
use super::shots::{Buffer, Shot};
use super::state::State;
use crate::CoverStyle;

/// The pictures over the screens they are of. Dropping it takes away those that are left.
pub struct Cover(Mutex<Link>);

impl Cover {
    /// What is over the screens of `link`, unless that is nothing.
    pub(super) fn over(link: Link) -> Option<Self> {
        let any = link.state.sheets.iter().any(|sheet| sheet.shown.is_some());
        any.then(|| Self(Mutex::new(link)))
    }

    /// Uncover the screen known by `display_id`: there is something else over it by now.
    pub fn lift(&self, display_id: i64) {
        self.lift_those(|id| id == display_id);
    }

    fn lift_those(&self, which: impl Fn(i64) -> bool) {
        let mut link = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let State {
            outputs, sheets, ..
        } = &mut link.state;
        for sheet in sheets {
            if which(i64::from(outputs[sheet.output].id)) {
                sheet.lift();
            }
        }
        link.send();
    }
}

impl Drop for Cover {
    fn drop(&mut self) {
        self.lift_those(|_| true);
    }
}

/// What is over one screen, or will be.
pub struct Sheet {
    /// Which one of `State::outputs` it is for.
    output: usize,
    picture: Plane,
    veil: Plane,
    place: WlSubsurface,
    layer: ZwlrLayerSurfaceV1,
    /// The pixel of `veil`.
    dark: Buffer,
    /// The size of the screen in points, once the compositor has said it.
    size: Option<(i32, i32)>,
    /// What `picture` shows. It has to stay for as long as it can be seen.
    shown: Option<Arc<Buffer>>,
}

struct Plane {
    surface: WlSurface,
    stretch: WpViewport,
}

/// Marks what belongs to the sheet of the output of that number.
pub struct OfSheet(usize);

impl Plane {
    fn new(
        compositor: &WlCompositor,
        stretcher: &WpViewporter,
        handle: &QueueHandle<State>,
        output: usize,
    ) -> Self {
        let surface = compositor.create_surface(handle, OfSheet(output));
        let stretch = stretcher.get_viewport(&surface, handle, ());
        Self { surface, stretch }
    }

    /// Show `part` of `buffer`, in pixels from its corner, or all of it.
    fn show(&self, buffer: &Buffer, part: Option<(f64, f64)>, (width, height): (i32, i32)) {
        if let Some((across, down)) = part {
            self.stretch.set_source(0.0, 0.0, across, down);
        }
        self.stretch.set_destination(width, height);
        self.surface.attach(Some(buffer.proxy()), 0, 0);
        self.surface.damage(0, 0, i32::MAX, i32::MAX);
        self.surface.commit();
    }
}

impl Drop for Plane {
    fn drop(&mut self) {
        self.stretch.destroy();
        self.surface.destroy();
    }
}

impl Drop for Sheet {
    fn drop(&mut self) {
        // The rest of it is only seen through this one.
        self.layer.destroy();
        self.place.destroy();
    }
}

impl Sheet {
    /// Out of sight, and out of the memory, but still there: when one of them is destroyed, sway
    /// gives the keyboard to another one of the same program that can be seen, whoever has it.
    fn lift(&mut self) {
        if self.shown.is_some() {
            self.picture.surface.attach(None, 0, 0);
            self.picture.surface.commit();
            self.shown = None;
        }
    }
}

impl State {
    /// Get a sheet ready for each of `outputs`, where the compositor has all it takes. There is
    /// nothing to see of it yet. The one `in_use` takes the keyboard.
    pub fn lay_out(
        &mut self,
        outputs: &[usize],
        in_use: usize,
        style: CoverStyle<'_>,
        handle: &QueueHandle<Self>,
    ) {
        let (Some(compositor), Some(joiner), Some(stretcher), Some(layers), Some(shm)) = (
            &self.compositor,
            &self.joiner,
            &self.stretcher,
            &self.layers,
            &self.shm,
        ) else {
            return;
        };
        for output in outputs.iter().copied() {
            let Ok(dark) = Buffer::dark_pixel(shm, style.opacity, handle) else {
                return;
            };
            let picture = Plane::new(compositor, stretcher, handle, output);
            let veil = Plane::new(compositor, stretcher, handle, output);
            let place = joiner.get_subsurface(&veil.surface, &picture.surface, handle, ());
            let layer = layers.get_layer_surface(
                &picture.surface,
                Some(&self.outputs[output].proxy),
                Layer::Overlay,
                style.namespace.into(),
                handle,
                OfSheet(output),
            );
            layer.set_anchor(Anchor::all());
            layer.set_exclusive_zone(-1);
            if output == in_use {
                layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
            }
            picture.surface.commit();
            self.sheets.push(Sheet {
                output,
                picture,
                veil,
                place,
                layer,
                dark,
                size: None,
                shown: None,
            });
        }
    }

    /// Put what `shot` has over its screen, unless it was not to be covered or this compositor
    /// cannot show again what it wrote.
    pub fn cover(&mut self, shot: &Shot) {
        let sheet = self
            .sheets
            .iter_mut()
            .find(|sheet| sheet.output == shot.output);
        let Some((sheet, size)) = sheet.and_then(|sheet| sheet.size.map(|size| (sheet, size)))
        else {
            return;
        };
        let Some((buffer, transform)) = shot.as_written() else {
            return;
        };
        if !self.formats.contains(&buffer.format()) {
            return;
        }
        let (across, down) = buffer.size();
        let pixels = if transform.swaps_axes() {
            (down, across)
        } else {
            (across, down)
        };
        let part = part_seen(pixels, size);
        let transform = Transform::try_from(transform as u32).unwrap_or(Transform::Normal);
        sheet.veil.show(&sheet.dark, None, size);
        sheet.picture.surface.set_buffer_transform(transform);
        sheet.picture.show(buffer, part, size);
        sheet.shown = Some(Arc::clone(buffer));
    }
}

/// How many of the `pixels` of a screen are over that many `points` of it. Up to two of them are
/// beyond the last whole point, and with those the picture would be squeezed.
fn part_seen(pixels: (u32, u32), points: (i32, i32)) -> Option<(f64, f64)> {
    let whole = (points.0.max(0) as u32, points.1.max(0) as u32);
    let (sx, sy) = pixels_per_point(pixels, whole, 0.0)?;
    let side = |points: u32, scale: f64, most: u32| {
        (f64::from(points) * scale).round().min(f64::from(most))
    };
    Some((side(whole.0, sx, pixels.0), side(whole.1, sy, pixels.1)))
}

impl Dispatch<ZwlrLayerSurfaceV1, OfSheet> for State {
    fn event(
        state: &mut Self,
        layer: &ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        OfSheet(output): &OfSheet,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwlr_layer_surface_v1::Event::Configure {
            serial,
            width,
            height,
        } = event
        {
            layer.ack_configure(serial);
            let size = (width as i32, height as i32);
            if let Some(sheet) = state
                .sheets
                .iter_mut()
                .find(|sheet| sheet.output == *output)
                && size.0 > 0
                && size.1 > 0
            {
                sheet.size = Some(size);
            }
        }
    }
}

impl Dispatch<WlSurface, OfSheet> for State {
    fn event(
        _: &mut Self,
        _: &WlSurface,
        _: wl_surface::Event,
        _: &OfSheet,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(State: WlSubcompositor);
delegate_noop!(State: WlSubsurface);
delegate_noop!(State: WpViewporter);
delegate_noop!(State: WpViewport);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_never_stretched_over_its_screen() {
        for (pixels, points, seen) in [
            ((2560, 1440), (2560, 1440), (2560.0, 1440.0)),
            ((2560, 1440), (1280, 720), (2560.0, 1440.0)),
            ((2560, 1440), (1600, 900), (2560.0, 1440.0)),
            // 1706 and two thirds, which one compositor makes less and another one more.
            ((2560, 1440), (1706, 960), (2559.0, 1440.0)),
            ((2560, 1440), (1707, 960), (2560.0, 1440.0)),
            ((1440, 2560), (960, 1706), (1440.0, 2559.0)),
            ((1366, 768), (546, 307), (1365.0, 768.0)),
        ] {
            assert_eq!(
                part_seen(pixels, points),
                Some(seen),
                "{pixels:?} {points:?}"
            );
        }
        assert_eq!(part_seen((2560, 1440), (0, 0)), None);
    }
}
