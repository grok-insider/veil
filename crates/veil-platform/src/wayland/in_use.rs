//! Which screen is in use, for the compositors that cannot be asked. What does not say where it
//! goes is put on the screen its user was last busy with, and then the compositor tells which one
//! that is.

use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::protocol::wl_region::WlRegion;
use wayland_client::protocol::wl_surface::{self, WlSurface};
use wayland_client::{Connection, Dispatch, QueueHandle, delegate_noop};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::{Layer, ZwlrLayerShellV1},
    zwlr_layer_surface_v1::{self, ZwlrLayerSurfaceV1},
};

use super::shots::Buffer;
use super::state::State;

/// One clear pixel, on screen only for as long as it takes to learn on which.
pub struct Feeler {
    surface: WlSurface,
    layer: ZwlrLayerSurfaceV1,
    pixel: Buffer,
}

impl Feeler {
    /// `None` where there is no way to put one out.
    pub fn new(state: &State, handle: &QueueHandle<State>) -> Option<Self> {
        let (compositor, layers) = (state.compositor.as_ref()?, state.layers.as_ref()?);
        let pixel = Buffer::clear_pixel(state.shm.as_ref()?, handle).ok()?;
        let surface = compositor.create_surface(handle, ());
        let layer = layers.get_layer_surface(
            &surface,
            None,
            Layer::Overlay,
            "veil-probe".into(),
            handle,
            (),
        );
        layer.set_size(1, 1);
        // Out of nobody's way: neither the bars nor the pointer notice it.
        layer.set_exclusive_zone(-1);
        let nowhere = compositor.create_region(handle, ());
        surface.set_input_region(Some(&nowhere));
        nowhere.destroy();
        surface.commit();
        Some(Self {
            surface,
            layer,
            pixel,
        })
    }
}

impl Drop for Feeler {
    fn drop(&mut self) {
        self.layer.destroy();
        self.surface.destroy();
    }
}

impl Dispatch<ZwlrLayerSurfaceV1, ()> for State {
    fn event(
        state: &mut Self,
        layer: &ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let (Some(feeler), zwlr_layer_surface_v1::Event::Configure { serial, .. }) =
            (&state.feeler, event)
        else {
            return;
        };
        layer.ack_configure(serial);
        feeler.surface.attach(Some(feeler.pixel.proxy()), 0, 0);
        feeler.surface.commit();
    }
}

impl Dispatch<WlSurface, ()> for State {
    fn event(
        state: &mut Self,
        _: &WlSurface,
        event: wl_surface::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_surface::Event::Enter { output } = event {
            state.in_use = state.outputs.iter().position(|other| other.proxy == output);
        }
    }
}

delegate_noop!(State: ignore WlCompositor);
delegate_noop!(State: ignore WlRegion);
delegate_noop!(State: ignore ZwlrLayerShellV1);
