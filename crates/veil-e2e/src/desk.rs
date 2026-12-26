//! What a person would have in front of them: a desktop with something recognisable on it, a
//! mouse and a keyboard. The picture is a function of the pixel position, so a test can work out
//! what a screenshot must contain.

use std::os::fd::{AsFd, OwnedFd};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use memmap2::MmapMut;
use rustix::fs::{MemfdFlags, ftruncate, memfd_create};
use wayland_client::protocol::{
    wl_buffer::WlBuffer,
    wl_callback::{self, WlCallback},
    wl_compositor::WlCompositor,
    wl_keyboard::{self, KeyState, KeymapFormat, WlKeyboard},
    wl_output::{self, WlOutput},
    wl_pointer::ButtonState,
    wl_registry::{self, WlRegistry},
    wl_seat::WlSeat,
    wl_shm::{self, WlShm},
    wl_shm_pool::WlShmPool,
    wl_surface::WlSurface,
};
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle, WEnum, delegate_noop};
use wayland_protocols::xdg::shell::client::{
    xdg_surface::{self, XdgSurface},
    xdg_toplevel::{self, XdgToplevel},
    xdg_wm_base::{self, XdgWmBase},
};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::{
    zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1,
    zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1,
};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::{Layer, ZwlrLayerShellV1},
    zwlr_layer_surface_v1::{self, Anchor, ZwlrLayerSurfaceV1},
};
use wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1::{self, ZwlrScreencopyFrameV1},
    zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1,
};
use wayland_protocols_wlr::virtual_pointer::v1::client::{
    zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1,
    zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1,
};

/// Colour the desktop shows at `(x, y)` of a `w`x`h` output: a gradient that differs in every
/// corner (so a rotated or mirrored capture is caught) with a few flat cards on it.
pub fn desktop_pixel(output: usize, x: u32, y: u32, w: u32, h: u32) -> [u8; 3] {
    let card =
        |cx: u32, cy: u32, cw: u32, ch: u32| x >= cx && x < cx + cw && y >= cy && y < cy + ch;
    if card(w / 8, h / 6, w / 4, h / 4) {
        return [236, 238, 242];
    }
    if card(w / 2, h / 6, w / 4, h / 2) {
        return [28, 30, 38];
    }
    let r = 60 + (x * 160 / w.max(1)) as u8;
    let g = 60 + (y * 160 / h.max(1)) as u8;
    [r, g, 90 + 60 * (output as u8 % 3)]
}

struct Shm {
    _fd: OwnedFd,
    map: MmapMut,
    buffer: WlBuffer,
}

fn shm_buffer<D>(
    shm: &WlShm,
    qh: &QueueHandle<D>,
    w: u32,
    h: u32,
    stride: u32,
    format: wl_shm::Format,
) -> Shm
where
    D: Dispatch<WlShmPool, ()> + Dispatch<WlBuffer, ()> + 'static,
{
    let size = (stride * h) as usize;
    let fd = memfd_create("veil-e2e", MemfdFlags::CLOEXEC).expect("memfd");
    ftruncate(&fd, size as u64).expect("ftruncate");
    // SAFETY: the memfd was just created with this size and is not shared with another writer.
    #[allow(unsafe_code)]
    let map = unsafe { MmapMut::map_mut(&fd) }.expect("mmap");
    let pool = shm.create_pool(fd.as_fd(), size as i32, qh, ());
    let buffer = pool.create_buffer(0, w as i32, h as i32, stride as i32, format, qh, ());
    pool.destroy();
    Shm {
        _fd: fd,
        map,
        buffer,
    }
}

// ---------------------------------------------------------------------------------------------
// Backdrop
// ---------------------------------------------------------------------------------------------

struct Wall {
    /// Number in the output's name, minus one: sway announces outputs in no useful order.
    index: usize,
    surface: WlSurface,
    layer: ZwlrLayerSurfaceV1,
    shm: Option<Shm>,
    size: (u32, u32),
    tick: u32,
}

#[derive(Default)]
struct Backdrop {
    compositor: Option<WlCompositor>,
    shm: Option<WlShm>,
    layers: Option<ZwlrLayerShellV1>,
    walls: Vec<Wall>,
    animate: Arc<AtomicBool>,
}

/// Size of the square in the top-left corner that changes on every frame while animating.
pub const TICKER: u32 = 32;

impl Wall {
    fn paint(&mut self, shm: &WlShm, qh: &QueueHandle<Backdrop>) {
        let (w, h) = self.size;
        let mut buf = shm_buffer(shm, qh, w, h, w * 4, wl_shm::Format::Xrgb8888);
        for y in 0..h {
            for x in 0..w {
                let [r, g, b] = desktop_pixel(self.index, x, y, w, h);
                let at = ((y * w + x) * 4) as usize;
                buf.map[at..at + 4].copy_from_slice(&[b, g, r, 255]);
            }
        }
        self.surface.attach(Some(&buf.buffer), 0, 0);
        self.surface.damage_buffer(0, 0, w as i32, h as i32);
        self.surface.commit();
        self.shm = Some(buf);
    }

    fn animate(&mut self, qh: &QueueHandle<Backdrop>) {
        let Some(shm) = &mut self.shm else { return };
        self.tick = self.tick.wrapping_add(1);
        let shade = if self.tick.is_multiple_of(2) { 255 } else { 0 };
        for y in 0..TICKER {
            let at = (y * self.size.0 * 4) as usize;
            shm.map[at..at + (TICKER * 4) as usize].fill(shade);
        }
        self.surface.attach(Some(&shm.buffer), 0, 0);
        self.surface
            .damage_buffer(0, 0, TICKER as i32, TICKER as i32);
        self.surface.frame(qh, self.index);
        self.surface.commit();
    }
}

impl Backdrop {
    fn add_wall(&mut self, output: &WlOutput, index: usize, qh: &QueueHandle<Self>) {
        let (Some(compositor), Some(layers)) = (&self.compositor, &self.layers) else {
            return;
        };
        let surface = compositor.create_surface(qh, ());
        let layer = layers.get_layer_surface(
            &surface,
            Some(output),
            Layer::Background,
            "e2e-backdrop".into(),
            qh,
            index,
        );
        layer.set_anchor(Anchor::all());
        layer.set_exclusive_zone(-1);
        surface.commit();
        self.walls.push(Wall {
            index,
            surface,
            layer,
            shm: None,
            size: (0, 0),
            tick: 0,
        });
    }
}

impl Dispatch<WlRegistry, ()> for Backdrop {
    fn event(
        state: &mut Self,
        reg: &WlRegistry,
        ev: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = ev
        else {
            return;
        };
        match interface.as_str() {
            "wl_compositor" => state.compositor = Some(reg.bind(name, version.min(4), qh, ())),
            "wl_shm" => state.shm = Some(reg.bind(name, 1, qh, ())),
            "zwlr_layer_shell_v1" => state.layers = Some(reg.bind(name, version.min(4), qh, ())),
            "wl_output" => {
                let _: WlOutput = reg.bind(name, version.min(4), qh, ());
            }
            _ => {}
        }
    }
}

impl Dispatch<WlOutput, ()> for Backdrop {
    fn event(
        state: &mut Self,
        output: &WlOutput,
        ev: wl_output::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Name { name } = ev
            && let Some(number) = name
                .rsplit('-')
                .next()
                .and_then(|n| n.parse::<usize>().ok())
        {
            state.add_wall(output, number.saturating_sub(1), qh);
        }
    }
}

impl Dispatch<ZwlrLayerSurfaceV1, usize> for Backdrop {
    fn event(
        state: &mut Self,
        layer: &ZwlrLayerSurfaceV1,
        ev: zwlr_layer_surface_v1::Event,
        &index: &usize,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match ev {
            zwlr_layer_surface_v1::Event::Configure {
                serial,
                width,
                height,
            } => {
                layer.ack_configure(serial);
                let (Some(shm), Some(wall)) = (
                    state.shm.clone(),
                    state.walls.iter_mut().rfind(|w| w.index == index),
                ) else {
                    return;
                };
                if wall.size != (width, height) && width > 0 && height > 0 {
                    wall.size = (width, height);
                    wall.paint(&shm, qh);
                    if state.animate.load(Ordering::Relaxed) {
                        wall.animate(qh);
                    }
                }
            }
            zwlr_layer_surface_v1::Event::Closed => {
                if let Some(at) = state.walls.iter().position(|w| w.layer == *layer) {
                    let wall = state.walls.remove(at);
                    wall.layer.destroy();
                    wall.surface.destroy();
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<WlCallback, usize> for Backdrop {
    fn event(
        state: &mut Self,
        _: &WlCallback,
        _: wl_callback::Event,
        &index: &usize,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if state.animate.load(Ordering::Relaxed)
            && let Some(wall) = state.walls.iter_mut().rfind(|w| w.index == index)
        {
            wall.animate(qh);
        }
    }
}

delegate_noop!(Backdrop: WlCompositor);
delegate_noop!(Backdrop: ZwlrLayerShellV1);
delegate_noop!(Backdrop: WlShmPool);
delegate_noop!(Backdrop: ignore WlShm);
delegate_noop!(Backdrop: ignore WlSurface);
delegate_noop!(Backdrop: ignore WlBuffer);

/// Paint every output, present and future. `animate` keeps a corner square changing so a freeze
/// can be told from a live desktop.
pub fn hang_wallpaper(animate: bool) {
    let conn = Connection::connect_to_env().expect("nested compositor");
    let mut queue = conn.new_event_queue();
    let qh = queue.handle();
    let _registry = conn.display().get_registry(&qh, ());
    let mut state = Backdrop {
        animate: Arc::new(AtomicBool::new(animate)),
        ..Default::default()
    };
    // Globals first, then the outputs' names, then the surfaces' sizes, then their pictures.
    for _ in 0..4 {
        queue
            .roundtrip(&mut state)
            .expect("nested compositor is alive");
    }
    std::thread::spawn(move || while queue.blocking_dispatch(&mut state).is_ok() {});
}

// ---------------------------------------------------------------------------------------------
// A window
// ---------------------------------------------------------------------------------------------

/// Colour of the window at `(x, y)`: flat, with a corner that tells which way is up.
pub fn window_pixel(x: u32, y: u32) -> [u8; 3] {
    if x < 40 && y < 20 {
        [250, 200, 40]
    } else {
        [30, 110, 90]
    }
}

/// An ordinary window of some program, open until dropped.
pub struct Window {
    open: Arc<AtomicBool>,
    typed: Arc<Mutex<Vec<u32>>>,
    /// The row of its content that is to be at the top, and the one that is.
    top: Arc<[AtomicU32; 2]>,
    program: Option<std::thread::JoinHandle<()>>,
}

/// The colour of a window at a point of it.
type Pixels = fn(u32, u32) -> [u8; 3];

struct Program {
    /// Every key that was pressed in it.
    typed: Arc<Mutex<Vec<u32>>>,
    compositor: Option<WlCompositor>,
    seat: Option<WlSeat>,
    shm: Option<WlShm>,
    base: Option<XdgWmBase>,
    layers: Option<ZwlrLayerShellV1>,
    outputs: Vec<(WlOutput, String)>,
    surface: Option<WlSurface>,
    picture: Option<Shm>,
    size: (u32, u32),
    /// The row of `pixels` that is at the top.
    top: u32,
    pixels: Pixels,
}

impl Window {
    /// Open it as the program called `name`, with `size`, and wait until it has drawn itself.
    pub fn open(name: &str, size: (u32, u32)) -> Self {
        Self::showing(name, size, window_pixel)
    }

    /// The same with something else in it.
    pub fn showing(name: &str, size: (u32, u32), pixels: Pixels) -> Self {
        let (queue, mut state) = Program::start(size, pixels);
        let qh = queue.handle();
        let surface = state
            .compositor
            .as_ref()
            .expect("compositor")
            .create_surface(&qh, ());
        let shell = state
            .base
            .as_ref()
            .expect("xdg-shell")
            .get_xdg_surface(&surface, &qh, ());
        let toplevel = shell.get_toplevel(&qh, ());
        toplevel.set_app_id(name.into());
        toplevel.set_title("A window".into());
        surface.commit();
        state.surface = Some(surface);
        state.seat.as_ref().expect("seat").get_keyboard(&qh, ());
        Self::stay(queue, state)
    }

    /// A panel of the desktop along the top of `screen`, which keeps that place to itself.
    pub fn panel(screen: &str, height: u32) -> Self {
        let (mut queue, mut state) = Program::start((0, height), window_pixel);
        queue
            .roundtrip(&mut state)
            .expect("the names of the screens");
        let qh = queue.handle();
        let mut outputs = state.outputs.iter();
        let output = outputs.find(|(_, name)| name == screen).expect("a screen");
        let surface = state
            .compositor
            .as_ref()
            .expect("compositor")
            .create_surface(&qh, ());
        let panel = state
            .layers
            .as_ref()
            .expect("layer shell")
            .get_layer_surface(
                &surface,
                Some(&output.0),
                Layer::Top,
                "e2e-panel".into(),
                &qh,
                (),
            );
        panel.set_anchor(Anchor::Top | Anchor::Left | Anchor::Right);
        panel.set_size(0, height);
        panel.set_exclusive_zone(height as i32);
        surface.commit();
        state.surface = Some(surface);
        Self::stay(queue, state)
    }

    /// Keep what `state` shows on screen until it is dropped.
    fn stay(mut queue: EventQueue<Program>, mut state: Program) -> Self {
        let qh = queue.handle();
        // Its size, its picture, and the compositor's say on where it goes.
        for _ in 0..4 {
            queue
                .roundtrip(&mut state)
                .expect("nested compositor is alive");
        }
        let open = Arc::new(AtomicBool::new(true));
        let typed = Arc::clone(&state.typed);
        let top = Arc::new([AtomicU32::new(0), AtomicU32::new(0)]);
        let program = std::thread::spawn({
            let (open, top) = (Arc::clone(&open), Arc::clone(&top));
            move || {
                while open.load(Ordering::Relaxed) && queue.roundtrip(&mut state).is_ok() {
                    let wanted = top[0].load(Ordering::Relaxed);
                    if wanted != state.top {
                        state.top = wanted;
                        state.draw(&qh);
                    }
                    top[1].store(state.top, Ordering::Relaxed);
                    pause(30);
                }
            }
        });
        Self {
            open,
            typed,
            top,
            program: Some(program),
        }
    }

    /// Show what is from row `top` of its content on, and wait until it is on screen.
    pub fn scroll_to(&self, top: u32) {
        self.top[0].store(top, Ordering::Relaxed);
        let give_up = Instant::now() + Duration::from_secs(4);
        while self.top[1].load(Ordering::Relaxed) != top && Instant::now() < give_up {
            pause(5);
        }
        pause(60);
    }

    /// The keys that were pressed in it.
    pub fn typed(&self) -> Vec<u32> {
        pause(100);
        self.typed.lock().expect("it goes on").clone()
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        self.open.store(false, Ordering::Relaxed);
        if let Some(program) = self.program.take() {
            let _ = program.join();
        }
    }
}

impl Dispatch<WlRegistry, ()> for Program {
    fn event(
        state: &mut Self,
        reg: &WlRegistry,
        ev: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = ev
        else {
            return;
        };
        match interface.as_str() {
            "wl_compositor" => state.compositor = Some(reg.bind(name, version.min(4), qh, ())),
            "wl_seat" => state.seat = Some(reg.bind(name, version.min(5), qh, ())),
            "wl_shm" => state.shm = Some(reg.bind(name, 1, qh, ())),
            "xdg_wm_base" => state.base = Some(reg.bind(name, 1, qh, ())),
            "zwlr_layer_shell_v1" => state.layers = Some(reg.bind(name, version.min(4), qh, ())),
            "wl_output" => {
                let output = reg.bind(name, version.min(4), qh, state.outputs.len());
                state.outputs.push((output, String::new()));
            }
            _ => {}
        }
    }
}

impl Dispatch<WlOutput, usize> for Program {
    fn event(
        state: &mut Self,
        _: &WlOutput,
        ev: wl_output::Event,
        &index: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Name { name } = ev {
            state.outputs[index].1 = name;
        }
    }
}

impl Dispatch<ZwlrLayerSurfaceV1, ()> for Program {
    fn event(
        state: &mut Self,
        panel: &ZwlrLayerSurfaceV1,
        ev: zwlr_layer_surface_v1::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let zwlr_layer_surface_v1::Event::Configure {
            serial,
            width,
            height,
        } = ev
        {
            panel.ack_configure(serial);
            state.size = (width, height);
            state.draw(qh);
        }
    }
}

impl Dispatch<WlKeyboard, ()> for Program {
    fn event(
        state: &mut Self,
        _: &WlKeyboard,
        ev: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_keyboard::Event::Key {
            key,
            state: WEnum::Value(KeyState::Pressed),
            ..
        } = ev
        {
            state.typed.lock().expect("it goes on").push(key);
        }
    }
}

impl Dispatch<XdgWmBase, ()> for Program {
    fn event(
        _: &mut Self,
        base: &XdgWmBase,
        ev: xdg_wm_base::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = ev {
            base.pong(serial);
        }
    }
}

impl Dispatch<XdgToplevel, ()> for Program {
    fn event(
        state: &mut Self,
        _: &XdgToplevel,
        ev: xdg_toplevel::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_toplevel::Event::Configure { width, height, .. } = ev
            && width > 0
            && height > 0
        {
            state.size = (width as u32, height as u32);
        }
    }
}

impl Dispatch<XdgSurface, ()> for Program {
    fn event(
        state: &mut Self,
        shell: &XdgSurface,
        ev: xdg_surface::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = ev {
            shell.ack_configure(serial);
            state.draw(qh);
        }
    }
}

impl Program {
    /// With everything there is to show something with, and nothing on screen yet.
    fn start(size: (u32, u32), pixels: Pixels) -> (EventQueue<Self>, Self) {
        let conn = Connection::connect_to_env().expect("nested compositor");
        let mut queue = conn.new_event_queue();
        let _registry = conn.display().get_registry(&queue.handle(), ());
        let mut state = Self {
            typed: Arc::default(),
            compositor: None,
            seat: None,
            shm: None,
            base: None,
            layers: None,
            outputs: Vec::new(),
            surface: None,
            picture: None,
            size,
            top: 0,
            pixels,
        };
        queue.roundtrip(&mut state).expect("registry");
        (queue, state)
    }

    fn draw(&mut self, qh: &QueueHandle<Self>) {
        let (Some(shm), Some(surface)) = (&self.shm, &self.surface) else {
            return;
        };
        let (w, h) = self.size;
        let mut picture = shm_buffer(shm, qh, w, h, w * 4, wl_shm::Format::Xrgb8888);
        for (at, pixel) in picture.map.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let [r, g, b] = (self.pixels)(at as u32 % w, self.top + at as u32 / w);
            *pixel = [b, g, r, 255];
        }
        surface.attach(Some(&picture.buffer), 0, 0);
        surface.damage_buffer(0, 0, w as i32, h as i32);
        surface.commit();
        self.picture = Some(picture);
    }
}

delegate_noop!(Program: WlCompositor);
delegate_noop!(Program: ZwlrLayerShellV1);
delegate_noop!(Program: WlShmPool);
delegate_noop!(Program: ignore WlSeat);
delegate_noop!(Program: ignore WlShm);
delegate_noop!(Program: ignore WlSurface);
delegate_noop!(Program: ignore WlBuffer);

// ---------------------------------------------------------------------------------------------
// Mouse, keyboard and eyes
// ---------------------------------------------------------------------------------------------

/// What the keys of a keyboard with these layouts type, as in `us,ru`.
fn keymap(layouts: &str) -> String {
    let symbols: String = layouts
        .split(',')
        .zip(1..)
        .map(|(layout, group)| format!("+{layout}:{group}"))
        .collect();
    format!(
        "xkb_keymap {{\n\
         xkb_keycodes {{ include \"evdev+aliases(qwerty)\" }};\n\
         xkb_types {{ include \"complete\" }};\n\
         xkb_compatibility {{ include \"complete\" }};\n\
         xkb_symbols {{ include \"pc{symbols}+inet(evdev)\" }};\n\
         }};\n\0"
    )
}

pub const SHIFT: u32 = 1;
pub const CTRL: u32 = 4;
pub const ALT: u32 = 8;
pub const NUM_LOCK: u32 = 16;

/// Linux key codes for the keys the scenarios press.
pub mod key {
    pub const ESC: u32 = 1;
    pub const ONE: u32 = 2;
    pub const TWO: u32 = 3;
    pub const TAB: u32 = 15;
    pub const R: u32 = 19;
    pub const T: u32 = 20;
    pub const Y: u32 = 21;
    pub const U: u32 = 22;
    pub const I: u32 = 23;
    pub const O: u32 = 24;
    pub const P: u32 = 25;
    pub const RIGHT_BRACKET: u32 = 27;
    pub const ENTER: u32 = 28;
    pub const S: u32 = 31;
    pub const L: u32 = 38;
    pub const Z: u32 = 44;
    pub const C: u32 = 46;
    pub const V: u32 = 47;
    pub const B: u32 = 48;
    pub const LEFT_ALT: u32 = 56;
    pub const SPACE: u32 = 57;
    pub const F1: u32 = 59;
    pub const KEYPAD_1: u32 = 79;
    pub const UP: u32 = 103;
    pub const RIGHT: u32 = 106;
    pub const DOWN: u32 = 108;
}

const LEFT_BUTTON: u32 = 0x110;
const RIGHT_BUTTON: u32 = 0x111;

#[derive(Default)]
struct Devices {
    seat: Option<WlSeat>,
    pointers: Option<ZwlrVirtualPointerManagerV1>,
    keyboards: Option<ZwpVirtualKeyboardManagerV1>,
    screencopy: Option<ZwlrScreencopyManagerV1>,
    shm: Option<WlShm>,
    outputs: Vec<(WlOutput, String)>,
    probe: Option<Probe>,
}

#[derive(Default)]
struct Probe {
    format: Option<(wl_shm::Format, u32, u32, u32)>,
    shm: Option<Shm>,
    done: Option<bool>,
}

impl Dispatch<WlRegistry, ()> for Devices {
    fn event(
        state: &mut Self,
        reg: &WlRegistry,
        ev: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = ev
        else {
            return;
        };
        match interface.as_str() {
            "wl_seat" => state.seat = Some(reg.bind(name, version.min(5), qh, ())),
            "wl_shm" => state.shm = Some(reg.bind(name, 1, qh, ())),
            "wl_output" => {
                let index = state.outputs.len();
                state
                    .outputs
                    .push((reg.bind(name, version.min(4), qh, index), String::new()));
            }
            "zwlr_virtual_pointer_manager_v1" => {
                state.pointers = Some(reg.bind(name, version.min(2), qh, ()))
            }
            "zwp_virtual_keyboard_manager_v1" => state.keyboards = Some(reg.bind(name, 1, qh, ())),
            "zwlr_screencopy_manager_v1" => {
                state.screencopy = Some(reg.bind(name, version.min(3), qh, ()))
            }
            _ => {}
        }
    }
}

impl Dispatch<WlOutput, usize> for Devices {
    fn event(
        state: &mut Self,
        _: &WlOutput,
        ev: wl_output::Event,
        &index: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Name { name } = ev {
            state.outputs[index].1 = name;
        }
    }
}

impl Dispatch<ZwlrScreencopyFrameV1, ()> for Devices {
    fn event(
        state: &mut Self,
        frame: &ZwlrScreencopyFrameV1,
        ev: zwlr_screencopy_frame_v1::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        let Some(probe) = &mut state.probe else {
            return;
        };
        match ev {
            zwlr_screencopy_frame_v1::Event::Buffer {
                format: WEnum::Value(format),
                width,
                height,
                stride,
            } => {
                probe.format.get_or_insert((format, width, height, stride));
            }
            zwlr_screencopy_frame_v1::Event::BufferDone => {
                if let (Some((format, w, h, stride)), Some(shm)) = (probe.format, &state.shm) {
                    let buf = shm_buffer(shm, qh, w, h, stride, format);
                    frame.copy(&buf.buffer);
                    probe.shm = Some(buf);
                }
            }
            zwlr_screencopy_frame_v1::Event::Ready { .. } => probe.done = Some(true),
            zwlr_screencopy_frame_v1::Event::Failed => probe.done = Some(false),
            _ => {}
        }
    }
}

delegate_noop!(Devices: ZwlrVirtualPointerManagerV1);
delegate_noop!(Devices: ZwlrVirtualPointerV1);
delegate_noop!(Devices: ZwpVirtualKeyboardManagerV1);
delegate_noop!(Devices: ZwpVirtualKeyboardV1);
delegate_noop!(Devices: ZwlrScreencopyManagerV1);
delegate_noop!(Devices: WlShmPool);
delegate_noop!(Devices: ignore WlShm);
delegate_noop!(Devices: ignore WlBuffer);
delegate_noop!(Devices: ignore WlSeat);

/// The person at the desk. Devices stay plugged in for the whole run: a keyboard that appears
/// together with its first key press loses that key in every client.
pub struct Person {
    queue: EventQueue<Devices>,
    state: Devices,
    pointer: ZwlrVirtualPointerV1,
    keyboard: ZwpVirtualKeyboardV1,
    /// Which of its layouts is in use, and the modifiers that are locked.
    layout: u32,
    locked: u32,
    started: Instant,
    at: (f64, f64),
    extent: (u32, u32),
}

impl Person {
    /// `extent` is the size of the whole output layout in logical pixels.
    pub fn sit_down(extent: (u32, u32)) -> Self {
        let conn = Connection::connect_to_env().expect("nested compositor");
        let mut queue = conn.new_event_queue();
        let qh = queue.handle();
        let _registry = conn.display().get_registry(&qh, ());
        let mut state = Devices::default();
        queue.roundtrip(&mut state).expect("registry");
        queue.roundtrip(&mut state).expect("outputs");
        let seat = state.seat.clone().expect("seat");
        let pointer = state
            .pointers
            .as_ref()
            .expect("virtual pointer")
            .create_virtual_pointer(Some(&seat), &qh, ());
        let keyboard = state
            .keyboards
            .as_ref()
            .expect("virtual keyboard")
            .create_virtual_keyboard(&seat, &qh, ());

        let mut me = Self {
            queue,
            state,
            pointer,
            keyboard,
            layout: 0,
            locked: 0,
            started: Instant::now(),
            at: (0.0, 0.0),
            extent,
        };
        me.take_keyboard("us", 0, 0);
        me.move_to(8.0, 8.0);
        me
    }

    /// Have a keyboard with these layouts, of which the one at `layout` is in use, and with these
    /// modifiers locked.
    pub fn take_keyboard(&mut self, layouts: &str, layout: u32, locked: u32) {
        let keymap = keymap(layouts);
        let fd = memfd_create("keymap", MemfdFlags::CLOEXEC).expect("memfd");
        rustix::io::write(&fd, keymap.as_bytes()).expect("write keymap");
        self.keyboard
            .keymap(KeymapFormat::XkbV1.into(), fd.as_fd(), keymap.len() as u32);
        (self.layout, self.locked) = (layout, locked);
        if (layout, locked) != (0, 0) {
            self.hold(0);
        }
        self.sync();
    }

    /// Hold these modifiers and no others.
    fn hold(&self, mods: u32) {
        self.keyboard.modifiers(mods, 0, self.locked, self.layout);
    }

    fn now(&self) -> u32 {
        self.started.elapsed().as_millis() as u32
    }

    fn sync(&mut self) {
        self.queue
            .roundtrip(&mut self.state)
            .expect("nested compositor is alive");
    }

    pub fn move_to(&mut self, x: f64, y: f64) {
        let (w, h) = self.extent;
        // Extents of 1/16 px keep the position exact.
        self.pointer.motion_absolute(
            self.now(),
            (x * 16.0) as u32,
            (y * 16.0) as u32,
            w * 16,
            h * 16,
        );
        self.pointer.frame();
        self.at = (x, y);
        self.sync();
    }

    fn button(&mut self, code: u32, state: ButtonState) {
        self.pointer.button(self.now(), code, state);
        self.pointer.frame();
        self.sync();
    }

    pub fn press(&mut self) {
        self.button(LEFT_BUTTON, ButtonState::Pressed);
    }

    pub fn release(&mut self) {
        self.button(LEFT_BUTTON, ButtonState::Released);
    }

    pub fn click(&mut self) {
        self.press();
        pause(20);
        self.release();
    }

    pub fn right_click(&mut self) {
        self.button(RIGHT_BUTTON, ButtonState::Pressed);
        pause(20);
        self.button(RIGHT_BUTTON, ButtonState::Released);
    }

    /// Glide to `(x, y)` in small steps, as a hand does.
    pub fn glide_to(&mut self, x: f64, y: f64, steps: u32) {
        let (x0, y0) = self.at;
        for i in 1..=steps {
            let t = f64::from(i) / f64::from(steps);
            self.move_to(x0 + (x - x0) * t, y0 + (y - y0) * t);
            pause(4);
        }
    }

    /// Move the pointer about the first screen like a 1000 Hz mouse, one report per millisecond.
    /// Returns how long it took.
    pub fn sweep(&mut self, reports: u32) -> Duration {
        let started = Instant::now();
        for i in 0..reports {
            let next = started + Duration::from_millis(u64::from(i));
            std::thread::sleep(next.saturating_duration_since(Instant::now()));
            self.move_to(f64::from(400 + (i * 3) % 1500), f64::from(300 + i % 700));
        }
        started.elapsed()
    }

    pub fn drag(&mut self, from: (f64, f64), to: (f64, f64)) {
        self.move_to(from.0, from.1);
        pause(30);
        self.press();
        self.glide_to(to.0, to.1, 12);
        pause(20);
        self.release();
    }

    pub fn tap(&mut self, code: u32) {
        self.chord(0, code);
    }

    pub fn chord(&mut self, mods: u32, code: u32) {
        self.hold(mods);
        self.key_down(code);
        pause(15);
        self.key_up(code);
        self.hold(0);
        self.sync();
    }

    /// Keep Alt held, or let it go.
    pub fn hold_alt(&mut self, held: bool) {
        self.keyboard
            .key(self.now(), key::LEFT_ALT, u32::from(held));
        self.hold(if held { ALT } else { 0 });
        self.sync();
    }

    pub fn key_down(&mut self, code: u32) {
        self.keyboard.key(self.now(), code, 1);
        self.sync();
    }

    pub fn key_up(&mut self, code: u32) {
        self.keyboard.key(self.now(), code, 0);
        self.sync();
    }

    /// Colour on screen at output-local `(x, y)`, or `None` when the output cannot be read.
    pub fn look_at(&mut self, output: &str, x: i32, y: i32) -> Option<[u8; 3]> {
        let img = self.photo(output, Some((x, y, 1, 1)))?;
        let [r, g, b, _] = img.get_pixel_checked(0, 0)?.0;
        Some([r, g, b])
    }

    /// Picture of an output (or a logical `(x, y, w, h)` area of it), taken without Veil's own
    /// capture code so the two can be compared.
    pub fn photo(
        &mut self,
        output: &str,
        area: Option<(i32, i32, i32, i32)>,
    ) -> Option<image::RgbaImage> {
        let mgr = self.state.screencopy.clone()?;
        let out = self
            .state
            .outputs
            .iter()
            .find(|(_, n)| n == output)?
            .0
            .clone();
        let qh = self.queue.handle();
        self.state.probe = Some(Probe::default());
        let frame = match area {
            Some((x, y, w, h)) => mgr.capture_output_region(0, &out, x, y, w, h, &qh, ()),
            None => mgr.capture_output(0, &out, &qh, ()),
        };
        while self.state.probe.as_ref().is_some_and(|p| p.done.is_none()) {
            self.queue.blocking_dispatch(&mut self.state).ok()?;
        }
        frame.destroy();
        let probe = self.state.probe.take()?;
        let shm = probe.shm.filter(|_| probe.done == Some(true))?;
        let (format, w, h, stride) = probe.format?;
        // Bytes of a pixel, and whether blue comes first. An NVIDIA card gives three.
        let (size, swap) = match format {
            wl_shm::Format::Xrgb8888 | wl_shm::Format::Argb8888 => (4, true),
            wl_shm::Format::Xbgr8888 | wl_shm::Format::Abgr8888 => (4, false),
            wl_shm::Format::Rgb888 => (3, true),
            wl_shm::Format::Bgr888 => (3, false),
            _ => return None,
        };
        let img = image::RgbaImage::from_fn(w, h, |x, y| {
            let at = (y * stride + x * size) as usize;
            let p = &shm.map[at..at + 3];
            image::Rgba(if swap {
                [p[2], p[1], p[0], 255]
            } else {
                [p[0], p[1], p[2], 255]
            })
        });
        shm.buffer.destroy();
        Some(img)
    }
}

pub fn pause(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}
