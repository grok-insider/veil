//! What the compositor has said so far about itself and its screens.

use veil_core::{LogicalRect, MonitorGeometry, MonitorTransform};
use wayland_client::protocol::wl_callback::{self, WlCallback};
use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::protocol::wl_output::{self, WlOutput};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_shm::{self, WlShm};
use wayland_client::protocol::wl_subcompositor::WlSubcompositor;
use wayland_client::{Connection, Dispatch, QueueHandle, WEnum, delegate_noop};
use wayland_protocols::ext::image_capture_source::v1::client::ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1;
use wayland_protocols::ext::image_copy_capture::v1::client::ext_image_copy_capture_manager_v1::ExtImageCopyCaptureManagerV1;
use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;
use wayland_protocols::xdg::xdg_output::zv1::client::{
    zxdg_output_manager_v1::ZxdgOutputManagerV1,
    zxdg_output_v1::{self, ZxdgOutputV1},
};
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::ZwlrLayerShellV1;
use wayland_protocols_wlr::screencopy::v1::client::zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1;

use super::cover::Sheet;
use super::in_use::Feeler;
use super::shots::Shot;
use crate::desktop::Screen;

#[derive(Default)]
pub struct State {
    /// How many times everything asked until then had been seen to.
    pub answered: u32,
    pub shm: Option<WlShm>,
    /// What the compositor can show from shared memory.
    pub formats: Vec<wl_shm::Format>,
    pub sources: Option<ExtOutputImageCaptureSourceManagerV1>,
    pub copies: Option<ExtImageCopyCaptureManagerV1>,
    /// What came before `sources` and `copies`.
    pub screencopy: Option<ZwlrScreencopyManagerV1>,
    pub outputs: Vec<Output>,
    /// The pictures asked for. Its place goes empty when one is taken away.
    pub shots: Vec<Option<Shot>>,
    pub compositor: Option<WlCompositor>,
    pub layers: Option<ZwlrLayerShellV1>,
    pub joiner: Option<WlSubcompositor>,
    pub stretcher: Option<WpViewporter>,
    pub sheets: Vec<Sheet>,
    pub feeler: Option<Feeler>,
    /// Which of `outputs` the compositor put `feeler` on.
    pub in_use: Option<usize>,
    describer: Option<ZxdgOutputManagerV1>,
}

pub struct Output {
    pub proxy: WlOutput,
    /// The name of its global, which is how Rune knows it.
    pub id: u32,
    pub name: String,
    pub transform: MonitorTransform,
    /// It was unplugged or turned off since.
    pub gone: bool,
    position: (i32, i32),
    /// Its picture in pixels, before `transform`.
    mode: (u32, u32),
    scale: i32,
    logical_position: Option<(i32, i32)>,
    logical_size: Option<(u32, u32)>,
}

impl State {
    pub fn can_capture(&self) -> bool {
        self.shm.is_some()
            && (self.screencopy.is_some() || (self.sources.is_some() && self.copies.is_some()))
    }

    /// Ask for what could not be asked before knowing every screen.
    pub fn ask_more(&mut self, handle: &QueueHandle<Self>) {
        if let Some(describer) = &self.describer {
            for (at, output) in self.outputs.iter().enumerate() {
                describer.get_xdg_output(&output.proxy, handle, at);
            }
        }
    }

    pub fn named(&self, name: &str) -> Option<usize> {
        self.outputs
            .iter()
            .position(|output| output.name == name && !output.gone)
    }
}

impl Output {
    /// Where it is and how large, for a picture of `pixels` of it. `told` is what the compositor
    /// says over its own socket.
    pub fn geometry(&self, pixels: Option<(u32, u32)>, told: Option<&Screen>) -> MonitorGeometry {
        let factor = self.scale.max(1) as u32;
        let (width, height) = pixels.unwrap_or_else(|| {
            let (width, height) = if self.transform.swaps_axes() {
                (self.mode.1, self.mode.0)
            } else {
                self.mode
            };
            if width > 0 && height > 0 {
                return (width, height);
            }
            self.logical_size
                .map_or((1, 1), |(width, height)| (width * factor, height * factor))
        });
        let (x, y) = self.logical_position.unwrap_or(self.position);
        let (logical_width, logical_height) = self
            .logical_size
            .unwrap_or(((width / factor).max(1), (height / factor).max(1)));
        MonitorGeometry {
            display_id: i64::from(self.id),
            name: self.name.clone(),
            logical: LogicalRect {
                x,
                y,
                width: logical_width,
                height: logical_height,
            },
            physical_width: width,
            physical_height: height,
            scale: told.map_or(f64::from(width) / f64::from(logical_width), |told| {
                told.geometry.scale
            }),
            transform: self.transform,
            focused: told.is_some_and(|told| told.geometry.focused),
            picture: None,
        }
        .with_exact_scale()
    }

    /// How the picture of `size` that the compositor sent has to be turned. Hyprland sends that of
    /// a screen on its side already upright over the older protocol.
    pub fn transform_of(&self, size: (u32, u32)) -> MonitorTransform {
        let upright = self.transform.swaps_axes()
            && self.mode.0 != self.mode.1
            && size == (self.mode.1, self.mode.0);
        if upright {
            MonitorTransform::Normal
        } else {
            self.transform
        }
    }
}

impl Dispatch<WlRegistry, ()> for State {
    fn event(
        state: &mut Self,
        registry: &WlRegistry,
        event: wl_registry::Event,
        (): &(),
        _: &Connection,
        handle: &QueueHandle<Self>,
    ) {
        let (name, interface, version) = match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } => (name, interface, version),
            wl_registry::Event::GlobalRemove { name } => {
                for output in state.outputs.iter_mut().filter(|output| output.id == name) {
                    output.gone = true;
                }
                return;
            }
            _ => return,
        };
        match interface.as_str() {
            "wl_shm" => state.shm = Some(registry.bind(name, 1, handle, ())),
            "wl_output" => {
                let at = state.outputs.len();
                state.outputs.push(Output {
                    proxy: registry.bind(name, version.min(4), handle, at),
                    id: name,
                    name: format!("output-{name}"),
                    transform: MonitorTransform::Normal,
                    gone: false,
                    position: (0, 0),
                    mode: (0, 0),
                    scale: 1,
                    logical_position: None,
                    logical_size: None,
                });
            }
            "zxdg_output_manager_v1" => {
                state.describer = Some(registry.bind(name, version.min(3), handle, ()))
            }
            "ext_output_image_capture_source_manager_v1" => {
                state.sources = Some(registry.bind(name, 1, handle, ()));
            }
            "ext_image_copy_capture_manager_v1" => {
                state.copies = Some(registry.bind(name, 1, handle, ()))
            }
            "zwlr_screencopy_manager_v1" => {
                state.screencopy = Some(registry.bind(name, version.min(3), handle, ()));
            }
            "wl_compositor" => {
                state.compositor = Some(registry.bind(name, version.min(4), handle, ()))
            }
            "wl_subcompositor" => state.joiner = Some(registry.bind(name, 1, handle, ())),
            "wp_viewporter" => state.stretcher = Some(registry.bind(name, 1, handle, ())),
            "zwlr_layer_shell_v1" => {
                state.layers = Some(registry.bind(name, version.min(4), handle, ()))
            }
            _ => {}
        }
    }
}

impl Dispatch<WlCallback, ()> for State {
    fn event(
        state: &mut Self,
        _: &WlCallback,
        event: wl_callback::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_callback::Event::Done { .. } = event {
            state.answered += 1;
        }
    }
}

impl Dispatch<WlShm, ()> for State {
    fn event(
        state: &mut Self,
        _: &WlShm,
        event: wl_shm::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_shm::Event::Format {
            format: WEnum::Value(format),
        } = event
        {
            state.formats.push(format);
        }
    }
}

impl Dispatch<WlOutput, usize> for State {
    fn event(
        state: &mut Self,
        _: &WlOutput,
        event: wl_output::Event,
        at: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(output) = state.outputs.get_mut(*at) else {
            return;
        };
        match event {
            wl_output::Event::Geometry {
                x, y, transform, ..
            } => {
                output.position = (x, y);
                output.transform = MonitorTransform::from_wl_value(transform.into());
            }
            wl_output::Event::Mode {
                flags,
                width,
                height,
                ..
            } => {
                let current = matches!(flags, WEnum::Value(flags) if flags.contains(wl_output::Mode::Current));
                if current || output.mode == (0, 0) {
                    output.mode = (width.max(0) as u32, height.max(0) as u32);
                }
            }
            wl_output::Event::Scale { factor } => output.scale = factor,
            wl_output::Event::Name { name } => output.name = name,
            _ => {}
        }
    }
}

impl Dispatch<ZxdgOutputV1, usize> for State {
    fn event(
        state: &mut Self,
        _: &ZxdgOutputV1,
        event: zxdg_output_v1::Event,
        at: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(output) = state.outputs.get_mut(*at) else {
            return;
        };
        match event {
            zxdg_output_v1::Event::LogicalPosition { x, y } => {
                output.logical_position = Some((x, y))
            }
            zxdg_output_v1::Event::LogicalSize { width, height } if width > 0 && height > 0 => {
                output.logical_size = Some((width as u32, height as u32));
            }
            zxdg_output_v1::Event::Name { name } => output.name = name,
            _ => {}
        }
    }
}

delegate_noop!(State: ignore ZxdgOutputManagerV1);
delegate_noop!(State: ignore ExtOutputImageCaptureSourceManagerV1);
delegate_noop!(State: ignore ExtImageCopyCaptureManagerV1);
delegate_noop!(State: ignore ZwlrScreencopyManagerV1);
