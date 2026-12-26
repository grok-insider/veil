//! Images floating over everything else, each on an overlay of its own.

use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use rune::{
    AppHandle, Availability, Display, ExclusiveZone, KeyPolicy, OverlayHandle, OverlayInput,
    OverlayLevel, OverlayOptions, OverlayPlacement, OverlaySpec,
};
use veil_core::{CaptureFrame, ImageFormat, MonitorGeometry, Pt, RectF};
use veil_export::encode_image;

use super::actions::Rendered;
use super::again::Again;
use super::{Daemon, Notice, background, display_id, display_target, lock};
use crate::picture::pixels_of;
use crate::pin::{self, PIN_NAMESPACE, PinLinks, PinState};
use crate::settings::SettingsState;
use crate::startup;

/// Every pin overlay made so far. One that was closed is used again.
pub struct PinBoard {
    app: AppHandle<SettingsState>,
    made: Mutex<Vec<Pin>>,
}

#[derive(Clone)]
struct Pin {
    overlay: Arc<OverlayHandle<PinState>>,
    taken: Arc<AtomicBool>,
    /// The display it is on.
    display: Arc<AtomicI64>,
    /// Which one it is of those that were put one beside the other, or [`NONE`].
    step: Arc<AtomicUsize>,
    again: Again,
}

/// For a pin that was given a place of its own.
const NONE: usize = usize::MAX;

/// Where a pin appears.
pub struct Spot {
    pub display: i64,
    /// How large that screen is, in points.
    pub screen: (f32, f32),
    /// `None` for one beside the others.
    pub at: Option<(f32, f32)>,
    /// Pixels of the image to a point on screen.
    pub scale: f32,
}

impl PinBoard {
    pub fn new(app: AppHandle<SettingsState>) -> Self {
        Self {
            app,
            made: Mutex::default(),
        }
    }

    pub fn shown(&self) -> usize {
        let made = lock(&self.made);
        made.iter()
            .filter(|pin| pin.taken.load(Ordering::SeqCst))
            .count()
    }

    /// One to show something with, and where when it goes `beside` the others.
    fn take(&self, beside: bool) -> (Pin, (f32, f32)) {
        let mut made = lock(&self.made);
        let open = made.iter().filter(|pin| pin.taken.load(Ordering::SeqCst));
        let steps: Vec<usize> = open.map(|pin| pin.step.load(Ordering::SeqCst)).collect();
        let step = first_free(&steps);
        let free = made
            .iter()
            .find(|pin| !pin.taken.swap(true, Ordering::SeqCst))
            .cloned();
        let pin = free.unwrap_or_else(|| {
            let pin = Pin {
                overlay: Arc::new_cyclic(|handle| {
                    let handle = handle.clone();
                    self.app
                        .overlay(move || (spec(handle), PinState::default()))
                }),
                taken: Arc::new(AtomicBool::new(true)),
                display: Arc::default(),
                step: Arc::default(),
                again: Again::default(),
            };
            made.push(pin.clone());
            pin
        });
        let kept = if beside { step } else { NONE };
        pin.step.store(kept, Ordering::SeqCst);
        let way = step as f32 * 36.0;
        (pin, (140.0 + way, 120.0 + way))
    }

    /// One that cannot be shown is not used again.
    fn give_up(&self, pin: &Pin) {
        lock(&self.made).retain(|made| !Arc::ptr_eq(&made.taken, &pin.taken));
        pin.overlay.close();
    }

    fn open(&self) -> Vec<Pin> {
        let made = lock(&self.made);
        made.iter()
            .filter(|pin| pin.taken.load(Ordering::SeqCst))
            .cloned()
            .collect()
    }

    /// Bring the pins of a display that is not there any more to one of `displays`, and those of one
    /// that has changed back into it.
    pub fn stay_on(&self, displays: &[Display]) {
        let size_of = |display: &Display| {
            let points = |pixels: u32| (f64::from(pixels) / display.scale) as f32;
            (points(display.size.0), points(display.size.1))
        };
        let primary = displays.iter().find(|display| display.primary);
        let Some(new) = primary.or(displays.first()) else {
            return;
        };
        for pin in self.open() {
            let old = pin.display.load(Ordering::SeqCst);
            let same = displays.iter().find(|display| display_id(display) == old);
            if let Some(size) = same.or(primary.filter(|_| old == 0)).map(size_of) {
                pin.overlay.update_if(move |state, tx| {
                    tx.instant();
                    state.stay_in(size)
                });
                continue;
            }
            if old == 0 {
                continue;
            }
            let size = size_of(new);
            pin.display.store(display_id(new), Ordering::SeqCst);
            pin.overlay.set_display(display_target(display_id(new)));
            pin.overlay.update({
                let overlay = pin.overlay.clone();
                move |state, tx| {
                    tx.instant();
                    state.fit_into(size);
                    overlay.show();
                }
            });
        }
    }
}

/// The first step that none of the others is on.
fn first_free(taken: &[usize]) -> usize {
    (0..).find(|step| !taken.contains(step)).unwrap_or(0)
}

/// How large the screen is, in points.
fn size_in_points(screen: &MonitorGeometry) -> (f32, f32) {
    (screen.logical.width as f32, screen.logical.height as f32)
}

impl Pin {
    /// Have its window there.
    fn place(&self, window: RectF) {
        self.overlay.set_placement(Some(OverlayPlacement::Rect {
            x: window.x,
            y: window.y,
            width: window.w,
            height: window.h,
        }));
    }

    /// Where the pointer is, for it to follow.
    fn pointer(&self) -> pin::PinCursorCallback {
        /// Hyprland is asked through a socket, and there are mice that tell of a thousand motions
        /// a second.
        const MOMENT: Duration = Duration::from_millis(4);
        let pin = self.clone();
        Arc::new(move || {
            let id = pin.display.load(Ordering::SeqCst);
            let origin = if cfg!(target_os = "linux") {
                let screens = rune::displays();
                let screen = screens
                    .iter()
                    .find(|screen| display_id(screen) == id)
                    .or_else(|| screens.iter().find(|screen| id == 0 && screen.primary))?;
                screen.position
            } else {
                (0, 0)
            };
            let (moved, requests) = mpsc::sync_channel(1);
            let released = Arc::new(AtomicBool::new(false));
            let end = Arc::clone(&released);
            let overlay = pin.overlay.clone();
            background(move || {
                let mut next = Instant::now();
                while requests.recv().is_ok() {
                    while Instant::now() < next && !end.load(Ordering::Acquire) {
                        match requests.recv_timeout(next.saturating_duration_since(Instant::now()))
                        {
                            Ok(()) => (),
                            Err(mpsc::RecvTimeoutError::Timeout) => break,
                            Err(mpsc::RecvTimeoutError::Disconnected) => return,
                        }
                    }
                    let last = end.load(Ordering::Acquire);
                    let at = veil_platform::pointer(id)
                        .map(|(x, y)| Pt::new(x - origin.0 as f32, y - origin.1 as f32));
                    next = Instant::now() + MOMENT;
                    let token = Arc::clone(&end);
                    overlay.update_if(move |state, tx| {
                        tx.instant();
                        state.cursor_at(&token, at, last)
                    });
                    if last {
                        return;
                    }
                }
            });
            Some(pin::PinCursor { moved, released })
        })
    }

    /// Take it to the screen that the pointer has gone to: it was let go with that at `pointer`, in
    /// points of the screen it is on, and on the spot `hold` of the pin. Not on the UI thread: the
    /// compositor is asked for its screens.
    fn go_after(&self, pointer: Pt, hold: Pt) {
        let from = self.display.load(Ordering::SeqCst);
        let Some((screen, there)) = veil_platform::screen_beside(from, (pointer.x, pointer.y))
        else {
            return;
        };
        let size = size_in_points(&screen);
        let at = (there.0 - hold.x, there.1 - hold.y);
        let pin = self.clone();
        self.overlay.update(move |state, tx| {
            if state.frame.is_none() {
                // It was closed in the meantime.
                return;
            }
            tx.instant();
            pin.display.store(screen.display_id, Ordering::SeqCst);
            pin.overlay.set_display(display_target(screen.display_id));
            state.arrive(size, at);
            pin.overlay.request_keys();
        });
    }

    fn close(&self) {
        self.overlay.hide();
        self.overlay.update(|state, _| state.clear());
        let taken = Arc::clone(&self.taken);
        self.overlay
            .after_hidden(move |_, _| taken.store(false, Ordering::SeqCst));
    }
}

impl Daemon {
    /// Pin `image` on the screen in use. `is_own` as for [`Daemon::answer`].
    pub fn pin(self: &Arc<Self>, image: Arc<CaptureFrame>, is_own: bool) {
        let monitors = veil_platform::monitors();
        let monitor = monitors
            .iter()
            .find(|monitor| monitor.focused)
            .or(monitors.first());
        let spot = Spot {
            display: monitor.map_or(0, |monitor| monitor.display_id),
            screen: monitor.map_or((f32::MAX, f32::MAX), size_in_points),
            at: None,
            scale: monitor.map_or(1.0, |monitor| monitor.scale as f32),
        };
        self.pin_at(image, spot, false, is_own);
    }

    /// Pin `image` at a spot of a screen. When it is `only_here`, it is copied if it turns out that
    /// it cannot be shown. Not on the UI thread: a large image takes a while.
    pub fn pin_at(
        self: &Arc<Self>,
        image: Arc<CaptureFrame>,
        spot: Spot,
        only_here: bool,
        is_own: bool,
    ) {
        let (pin, beside) = self.pins.take(spot.at.is_none());
        let pixels = pixels_of(&image);
        let size = pin::first_size(&image, spot.scale.max(1.0), spot.screen);
        let card = pin::card_size(size, 1.0);
        let at = pin::place_on(spot.at.unwrap_or(beside), card, spot.screen);
        let links = self.links(&pin, spot.display, only_here, is_own);
        let dark = self.config.get().appearance.theme.dark();

        pin.display.store(spot.display, Ordering::SeqCst);
        pin.overlay.set_input(OverlayInput::All);
        pin.overlay.set_display(display_target(spot.display));
        pin.place(pin::window_around(at, card));
        pin.overlay.update(move |state, tx| {
            tx.instant();
            state.dark = dark;
            state.load(image, pixels, size, at, links);
            state.screen = spot.screen;
        });
        pin.overlay.show();
        pin.overlay.request_keys();
    }

    fn links(self: &Arc<Self>, pin: &Pin, display: i64, only_here: bool, is_own: bool) -> PinLinks {
        let place: pin::PinPlaceCallback = Arc::new({
            let pin = pin.clone();
            move |window| pin.place(window)
        });
        let dropped: pin::PinDroppedCallback = Arc::new({
            let pin = pin.clone();
            move |pointer, hold| {
                let pin = pin.clone();
                background(move || pin.go_after(pointer, hold));
            }
        });
        let copy: pin::PinCopyCallback = Arc::new({
            let daemon = Arc::clone(self);
            move |image| daemon.copy_pin(image)
        });
        let close: pin::PinCloseCallback = Arc::new({
            let (pin, stay) = (pin.clone(), self.stay());
            move || {
                // Stays until the pin is gone.
                let _ = &stay;
                pin.close();
            }
        });
        let click_through: pin::PinClickThroughCallback = Arc::new({
            let (daemon, pin) = (Arc::clone(self), pin.clone());
            move |ghost| {
                if ghost && !daemon.can_be_reached() {
                    // It would let the pointer through for as long as it is there.
                    pin.overlay.update(|state, tx| {
                        tx.instant();
                        state.set_click_through(false);
                    });
                    daemon.show_notice(Notice::error(
                        "No ghost mode here",
                        "This pin is not the daemon's, and 'veil pin --restore' would not find it",
                    ));
                    return;
                }
                pin.overlay.set_input(if ghost {
                    OverlayInput::None
                } else {
                    OverlayInput::All
                });
                if ghost {
                    daemon.show_notice(Notice::new(
                        "Ghost mode active",
                        "Click-through on · Tray or 'veil pin --restore' unlocks",
                    ));
                }
            }
        });
        let lost: pin::PinLostCallback = Arc::new({
            let (daemon, pin) = (Arc::clone(self), pin.clone());
            move |image| {
                let (daemon, pin) = (Arc::clone(&daemon), pin.clone());
                let image = image.filter(|_| only_here);
                background(move || daemon.show_again(&pin, image, is_own));
            }
        });
        PinLinks {
            place: Some(place),
            copy: Some(copy),
            close: Some(close),
            cursor: veil_platform::pointer(display).map(|_| pin.pointer()),
            dropped: Some(dropped),
            click_through: Some(click_through),
            lost: Some(lost),
        }
    }

    /// `pin` cannot be seen any more. When it cannot be shown again either, `image` is copied: it
    /// is nowhere else.
    fn show_again(&self, pin: &Pin, image: Option<Arc<CaptureFrame>>, is_own: bool) {
        let show = || pin.overlay.show();
        let is_open = || pin.taken.load(Ordering::SeqCst);
        if pin.again.show(&pin.overlay, show, is_open) {
            return;
        }
        let _work = self.work();
        let why = pin.overlay.failure();
        let why = why.unwrap_or_else(|| "the compositor took it away".into());
        self.pins.give_up(pin);
        let kept = image.map(|image| {
            let _turn = self.clipboard.turn();
            Rendered::of(image, &self.config.get(), &self.clipboard).copy_or_save()
        });
        let told = match kept {
            None => why,
            Some(kept) => match kept.problem {
                None => format!("{why}. The picture is in the clipboard"),
                Some(also) => format!("{why}; {also}"),
            },
        };
        self.alarm(is_own, "Could not pin", &told);
    }

    fn copy_pin(self: &Arc<Self>, image: Arc<CaptureFrame>) {
        self.work_on(move |daemon| {
            let copied = {
                let _turn = daemon.clipboard.turn();
                encode_image(&image, ImageFormat::Png, 92)
                    .map_err(|err| err.to_string())
                    .and_then(|png| daemon.clipboard.copy_image(&image, &png))
            };
            match copied {
                Ok(()) => {
                    let size = format!("{} × {}", image.width, image.height);
                    let notice = Notice::new("Copied pinned image", size).image(Some(image));
                    daemon.show_notice(notice);
                }
                Err(err) => daemon.warn(false, "Copy failed", &err),
            }
        });
    }

    pub fn close_pins(&self) {
        for pin in self.pins.open() {
            pin.close();
        }
        startup::trim_heap();
    }

    /// Let the pointer reach the pins that let it through.
    pub fn restore_pins(&self) {
        for pin in self.pins.open() {
            pin.overlay.set_input(OverlayInput::All);
            pin.overlay.update(|state, tx| {
                if state.click_through {
                    tx.instant();
                    state.set_click_through(false);
                }
            });
        }
    }
}

fn spec(handle: std::sync::Weak<OverlayHandle<PinState>>) -> OverlaySpec<PinState> {
    use rune::WindowPointerKind::{Down, Move, Up};
    let options = OverlayOptions {
        placement: Some(OverlayPlacement::Rect {
            x: 120.0,
            y: 120.0,
            width: 320.0,
            height: 200.0,
        }),
        level: OverlayLevel::AboveStatus,
        keys: KeyPolicy::OnDemand,
        input: OverlayInput::All,
        ..Default::default()
    };
    let spec = OverlaySpec::new(PIN_NAMESPACE, (320.0, 200.0), pin::view)
        .options(options)
        // Its place is a place on the whole screen, whatever a panel keeps for itself.
        .exclusive_zone(ExclusiveZone::Ignore)
        .on_key(pin::on_key)
        .on_availability(|state, availability, _| {
            if availability == Availability::Unavailable {
                state.lost();
            }
        })
        .release_gpu_when_hidden();
    if !cfg!(target_os = "linux") || std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_none() {
        return spec;
    }
    let mut missed = false;
    spec.on_window_pointer(move |event| {
        let kind = event.kind();
        if matches!(kind, Down) {
            missed = event.node_id().is_none() && !event.is_handled();
        }
        if !missed || !matches!(kind, Down | Move | Up) {
            return;
        }
        missed = !matches!(kind, Up);
        let [x, y] = event.pos();
        if let Some(overlay) = handle.upgrade() {
            overlay.update_if(move |state, tx| {
                tx.instant();
                state.missed_press(kind, Pt::new(x, y))
            });
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pin_takes_the_first_place_that_is_free() {
        for (taken, free) in [
            (&[][..], 0),
            (&[0, 1], 2),
            (&[1], 0),
            (&[2, 0, NONE], 1),
            (&[NONE, NONE], 0),
        ] {
            assert_eq!(first_free(taken), free, "{taken:?}");
        }
    }
}
