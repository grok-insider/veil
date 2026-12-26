//! The small bar at the top of the screen (`veil-hud`) that tells what goes on and ends it: a
//! recording and how far its file is, a scrolling capture, or a countdown. And what goes around it:
//! the outline of what is being taken (`veil-frame`), and what makes the screen change for the
//! recorder (`veil-pulse`).

use std::sync::Arc;
use std::time::{Duration, Instant};

use rune::{Color, Cursor, Cx, El, Key, KeyEvent, Tx, el, icon, row, text};
use veil_core::{AudioMode, RecordKind, RectF};
use veil_platform::record::Trouble;

use crate::theme::{self, Palette};

pub const HUD_NAMESPACE: &str = "veil-hud";
pub const FRAME_NAMESPACE: &str = "veil-frame";
pub const PULSE_NAMESPACE: &str = "veil-pulse";
pub const HUD_SIZE: (f32, f32) = (360.0, 38.0);
pub const PULSE_SIZE: (f32, f32) = (8.0, 8.0);

/// How often it is brought up to date.
pub const TICK: Duration = Duration::from_millis(200);

pub type HudCallback = Arc<dyn Fn() + Send + Sync>;
/// What to show now. `None` leaves it as it is.
pub type HudTick = Arc<dyn Fn() -> Option<HudMode> + Send + Sync>;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum HudMode {
    #[default]
    Hidden,
    Recording {
        kind: RecordKind,
        audio: AudioMode,
        elapsed_secs: u64,
        trouble: Option<Trouble>,
    },
    /// A recording is over, and this much of its file is done.
    Saving { kind: RecordKind, percent: u32 },
    Scrolling {
        width: u32,
        height: u32,
        frames: usize,
        /// The page has gone too far to know what lies between it and the picture.
        lost: bool,
    },
    /// `what` happens in so many seconds.
    Countdown {
        what: &'static str,
        note: &'static str,
        seconds: u64,
    },
}

/// The seconds left until `moment`, which are 1 during the last one.
pub fn seconds_to(moment: Instant) -> u64 {
    let left = moment.saturating_duration_since(Instant::now());
    left.as_millis().div_ceil(1000) as u64
}

#[derive(Default)]
pub struct HudState {
    pub mode: HudMode,
    pub dark: Option<bool>,
    pub on_stop: Option<HudCallback>,
    pub on_cancel: Option<HudCallback>,
    pub on_tick: Option<HudTick>,
    /// There is nothing to draw it on any more.
    pub on_lost: Option<HudCallback>,
    /// A picture is being taken that it must not be in. It can be pressed all the same.
    pub unseen: bool,
    /// When it went from a recording to its file, with the button that calls it off where the one
    /// that stops it was.
    turned: Option<Instant>,
}

impl HudState {
    pub fn show_recording(&mut self, mode: HudMode, on_stop: HudCallback, on_tick: HudTick) {
        self.mode = mode;
        self.on_stop = Some(on_stop);
        self.on_cancel = None;
        self.on_tick = Some(on_tick);
    }

    pub fn show_scrolling(
        &mut self,
        mode: HudMode,
        on_done: HudCallback,
        on_cancel: HudCallback,
        on_tick: HudTick,
    ) {
        self.mode = mode;
        self.on_stop = Some(on_done);
        self.on_cancel = Some(on_cancel);
        self.on_tick = Some(on_tick);
    }

    /// Show a countdown or how far a file is, which can only be called off.
    pub fn show_until_called_off(
        &mut self,
        mode: HudMode,
        on_cancel: HudCallback,
        on_tick: HudTick,
    ) {
        let was_recording = matches!(self.mode, HudMode::Recording { .. });
        self.turned = was_recording.then(Instant::now);
        self.mode = mode;
        self.on_stop = None;
        self.on_cancel = Some(on_cancel);
        self.on_tick = Some(on_tick);
    }

    pub fn clear(&mut self) {
        self.mode = HudMode::Hidden;
        self.on_stop = None;
        self.on_cancel = None;
        self.on_tick = None;
    }

    fn stop(&mut self) {
        if let Some(on_stop) = self.on_stop.clone() {
            on_stop();
        }
    }

    fn cancel(&mut self) {
        if let Some(on_cancel) = self.on_cancel.clone() {
            on_cancel();
        }
    }

    /// Whoever pressed Stop twice did not mean the button that came after it.
    fn cancel_saving(&mut self, tx: &mut Tx) {
        let twice = Duration::from_secs_f64(tx.double_click_interval());
        if self.turned.is_none_or(|turned| turned.elapsed() > twice) {
            self.cancel();
        }
    }
}

pub fn poll(state: &mut HudState, _dt: f64, tx: &mut Tx) -> bool {
    if state.mode == HudMode::Hidden {
        return false;
    }
    let mut changed = false;
    if let Some(tick) = &state.on_tick
        && let Some(updated) = tick()
        && updated != state.mode
    {
        state.mode = updated;
        changed = true;
    }
    if state.mode != HudMode::Hidden {
        tx.wake_after(TICK);
    }
    changed
}

pub fn on_key(state: &mut HudState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    // The key that stopped a recording calls off the saving when it is pressed again, and may still
    // be held.
    if tx.key_repeat() {
        return false;
    }
    tx.instant();
    match &ev.key {
        Key::Enter if state.on_stop.is_some() => state.stop(),
        Key::Escape if state.on_cancel.is_some() => state.cancel(),
        Key::Escape if state.on_stop.is_some() => state.stop(),
        _ => return false,
    }
    true
}

pub fn view(state: &HudState, cx: &mut Cx<HudState>) -> El {
    let bar = bar(state, cx);
    if state.unseen {
        return bar.layer_opacity(0.0);
    }
    bar
}

fn bar(state: &HudState, cx: &mut Cx<HudState>) -> El {
    let dark = state.dark.unwrap_or_else(|| cx.system_dark());
    let p = theme::palette(dark);
    let label = |words: &str, color| text(words).font(theme::LABEL).color(color);
    let readout = |words: String, color| text(words).font(theme::MONO_READOUT).color(color);
    match &state.mode {
        HudMode::Hidden => el().key("hud-empty").size(1.0, 1.0),
        HudMode::Recording {
            kind,
            audio,
            elapsed_secs,
            trouble,
        } => {
            let what = match (trouble, kind) {
                (Some(Trouble::NoSound(_) | Trouble::SoundEnded(_)), _) => "No sound".into(),
                (Some(Trouble::Behind(_)), _) => "Falling behind".into(),
                (Some(Trouble::EndedEarly(_)), _) => "Ended".into(),
                (None, RecordKind::Gif) => kind.label().to_string(),
                (None, RecordKind::Video) => format!("{} · {}", kind.label(), audio.label()),
            };
            let what_color = if trouble.is_some() {
                p.danger
            } else {
                p.ink_muted
            };
            pill("hud-rec", &p, p.danger)
                .child(readout(clock(*elapsed_secs), p.ink))
                .child(readout(what, what_color).grow(1.0))
                .child(
                    button("hud-stop", "Stop recording", p.danger, HudState::stop)
                        .gap(5.0)
                        .child(icon(&theme::ICON_STOP, 11.0).color(p.surface))
                        .child(label("Stop", p.surface)),
                )
        }
        HudMode::Saving { kind, percent } => {
            let what = match kind {
                RecordKind::Video => "Saving the video",
                RecordKind::Gif => "Making the GIF",
            };
            pill("hud-saving", &p, p.stormlight)
                .child(label(what, p.ink_muted))
                .child(readout(format!("{percent}%"), p.ink).grow(1.0))
                .child(cancel("hud-saving-cancel", &p).on_press(HudState::cancel_saving))
        }
        HudMode::Scrolling {
            width,
            height,
            frames,
            lost,
        } => {
            let size = format!("{width} × {height} · {frames}f");
            let pill = if *lost {
                pill("hud-scroll", &p, p.danger)
                    .child(label("Too far · scroll back a little", p.danger).grow(1.0))
            } else {
                pill("hud-scroll", &p, p.stormlight)
                    .child(label("Scroll", p.stormlight))
                    .child(readout(size, p.ink).grow(1.0))
            };
            pill.child(
                button("hud-scroll-done", "Done", p.stormlight, HudState::stop)
                    .child(label("Done", p.on_stormlight)),
            )
            .child(
                button("hud-scroll-cancel", "Cancel", p.well, HudState::cancel)
                    .size(24.0, 24.0)
                    .px(0.0)
                    .hover(p.raised)
                    .child(icon(&theme::ICON_CLOSE, 12.0).color(p.ink_muted)),
            )
        }
        HudMode::Countdown {
            what,
            note,
            seconds,
        } => pill("hud-countdown", &p, p.stormlight)
            .child(label(what, p.ink_muted))
            .child(readout(format!("{seconds} s"), p.ink))
            .child(label(note, p.ink_muted).grow(1.0))
            .child(cancel("hud-countdown-cancel", &p)),
    }
}

/// The bar, with a dot that tells what kind of thing goes on.
fn pill(key: &'static str, p: &Palette, accent: Color) -> El {
    let pill = row()
        .key(key)
        .w_full()
        .h_full()
        .px(12.0)
        .gap(8.0)
        .center_y()
        .radius(theme::RADIUS_BAR)
        .fill(p.surface)
        .border(1.0, accent)
        .child(el().size(8.0, 8.0).radius(4.0).fill(accent));
    p.floating().into_iter().fold(pill, El::box_shadow)
}

fn button(key: &'static str, label: &'static str, fill: Color, press: fn(&mut HudState)) -> El {
    row()
        .key(key)
        .role("button")
        .label(label)
        .h(24.0)
        .px(9.0)
        .center()
        .radius(theme::RADIUS_CONTROL)
        .fill(fill)
        .cursor(Cursor::Pointer)
        .on_press(press)
}

fn cancel(key: &'static str, p: &Palette) -> El {
    button(key, "Cancel", p.well, HudState::cancel)
        .hover(p.raised)
        .child(text("Cancel").font(theme::LABEL).color(p.ink))
}

/// `1:02:03`, or `02:03` during the first hour.
fn clock(seconds: u64) -> String {
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

/// What the outline is for, which its colour tells.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FrameKind {
    #[default]
    Recording,
    Scrolling,
}

/// The outline of what is being recorded or stitched. The pointer goes through it.
#[derive(Default)]
pub struct FrameState {
    pub rect: Option<RectF>,
    pub kind: FrameKind,
    pub dark: Option<bool>,
    /// There is nothing to draw it on any more.
    pub on_lost: Option<HudCallback>,
    /// A picture is being taken that it must not be in.
    pub unseen: bool,
}

impl FrameState {
    pub fn show(&mut self, rect: RectF, kind: FrameKind) {
        self.rect = Some(rect);
        self.kind = kind;
    }

    pub fn clear(&mut self) {
        self.rect = None;
    }
}

pub fn frame_view(state: &FrameState, cx: &mut Cx<FrameState>) -> El {
    let seen = state.rect.filter(|r| !r.is_empty() && !state.unseen);
    let Some(r) = seen else {
        return el().key("frame-empty").w_full().h_full();
    };
    let dark = state.dark.unwrap_or_else(|| cx.system_dark());
    let p = theme::palette(dark);
    let accent = match state.kind {
        FrameKind::Recording => p.danger,
        FrameKind::Scrolling => p.stormlight,
    };

    // Everything is around `r` and nothing on it, so that it is not recorded either. What falls
    // off the screen is simply not seen.
    const LINE: f32 = 2.0;
    const CORNER: f32 = 2.5;
    let arm = 12.0f32.min(r.w * 0.25).min(r.h * 0.25);
    let (left, top) = (r.x - LINE, r.y - LINE);
    let (right, bottom) = (r.right() + LINE, r.bottom() + LINE);
    let marks = [
        ("top", left, top, right - left, LINE),
        ("bottom", left, r.bottom(), right - left, LINE),
        ("left", left, r.y, LINE, r.h),
        ("right", r.right(), r.y, LINE, r.h),
        // Brackets at the corners, for it to stand out on any wallpaper.
        (
            "top-left-across",
            left - CORNER,
            top - CORNER,
            arm + CORNER,
            CORNER,
        ),
        (
            "top-left-down",
            left - CORNER,
            top - CORNER,
            CORNER,
            arm + CORNER,
        ),
        (
            "top-right-across",
            right - arm,
            top - CORNER,
            arm + CORNER,
            CORNER,
        ),
        ("top-right-down", right, top - CORNER, CORNER, arm + CORNER),
        (
            "bottom-left-across",
            left - CORNER,
            bottom,
            arm + CORNER,
            CORNER,
        ),
        (
            "bottom-left-up",
            left - CORNER,
            bottom - arm,
            CORNER,
            arm + CORNER,
        ),
        (
            "bottom-right-across",
            right - arm,
            bottom,
            arm + CORNER,
            CORNER,
        ),
        ("bottom-right-up", right, bottom - arm, CORNER, arm + CORNER),
    ];
    let root = el().key("frame-root").w_full().h_full();
    marks
        .into_iter()
        .fold(root, |root, (name, x, y, width, height)| {
            root.child(
                el().key(name)
                    .pin(Some(x), Some(y), None, None)
                    .size(width, height)
                    .fill(accent),
            )
        })
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use rune::{Env, Mods, PhysicalInput, PhysicalKeyCode, Runtime};

    use super::*;

    /// How often something was asked for.
    #[derive(Clone, Default)]
    struct Times(Arc<AtomicU32>);

    impl Times {
        fn callback(&self) -> HudCallback {
            let times = Arc::clone(&self.0);
            Arc::new(move || {
                times.fetch_add(1, Ordering::Relaxed);
            })
        }

        fn take(&self) -> u32 {
            self.0.swap(0, Ordering::Relaxed)
        }
    }

    fn shown(state: HudState) -> Runtime<HudState> {
        let env = Env {
            system_dark: true,
            scale: 1.0,
        };
        let mut rt = Runtime::new(state, view, HUD_SIZE, env);
        rt.on_key = Some(on_key);
        rt.poll = Some(poll);
        rt.frame(0.0);
        rt
    }

    fn press(rt: &mut Runtime<HudState>, key: &str) {
        let (x, y) = rt.find(key).unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
    }

    fn strike(rt: &mut Runtime<HudState>, key: Key) {
        rt.key(KeyEvent {
            key,
            mods: Mods::default(),
        });
        rt.frame(0.0);
    }

    fn recording(elapsed_secs: u64, trouble: Option<Trouble>) -> HudMode {
        HudMode::Recording {
            kind: RecordKind::Video,
            audio: AudioMode::System,
            elapsed_secs,
            trouble,
        }
    }

    #[test]
    fn a_recording_is_stopped_from_the_bar_and_the_keyboard() {
        let stopped = Times::default();
        let mut state = HudState::default();
        let tick: HudTick = Arc::new(|| {
            let gone = Trouble::NoSound("no sound server is running".into());
            Some(recording(61, Some(gone)))
        });
        state.show_recording(recording(60, None), stopped.callback(), tick);
        let mut rt = shown(state);
        press(&mut rt, "hud-stop");
        strike(&mut rt, Key::Enter);
        strike(&mut rt, Key::Escape);
        assert_eq!(stopped.take(), 3);
        // What goes wrong meanwhile is told.
        assert!(matches!(
            &rt.state.mode,
            HudMode::Recording {
                elapsed_secs: 61,
                trouble: Some(Trouble::NoSound(_)),
                ..
            }
        ));
    }

    #[test]
    fn a_file_in_the_making_can_only_be_called_off() {
        let called_off = Times::default();
        let mut state = HudState::default();
        let saving = |percent| HudMode::Saving {
            kind: RecordKind::Gif,
            percent,
        };
        let tick: HudTick = Arc::new(move || Some(saving(70)));
        state.show_until_called_off(saving(10), called_off.callback(), tick);
        let mut rt = shown(state);
        assert!(rt.find("hud-stop").is_none());
        strike(&mut rt, Key::Enter);
        assert_eq!(called_off.take(), 0);
        press(&mut rt, "hud-saving-cancel");
        strike(&mut rt, Key::Escape);
        assert_eq!(called_off.take(), 2);
        assert_eq!(rt.state.mode, saving(70));
    }

    #[test]
    fn whoever_stops_it_with_two_clicks_does_not_throw_it_away() {
        let (stopped, called_off) = (Times::default(), Times::default());
        let mut state = HudState::default();
        state.show_recording(recording(3, None), stopped.callback(), Arc::new(|| None));
        let mut rt = shown(state);
        let stop = rt.find("hud-stop").unwrap();
        press(&mut rt, "hud-stop");
        let saving = HudMode::Saving {
            kind: RecordKind::Gif,
            percent: 0,
        };
        let called = called_off.callback();
        rt.state
            .show_until_called_off(saving, called, Arc::new(|| None));
        rt.frame(0.0);
        rt.pointer_down(stop.0, stop.1);
        rt.pointer_up(stop.0, stop.1);
        rt.frame(0.0);
        press(&mut rt, "hud-saving-cancel");
        assert_eq!((stopped.take(), called_off.take()), (1, 0));

        rt.state.turned = Instant::now().checked_sub(Duration::from_secs(2));
        press(&mut rt, "hud-saving-cancel");
        assert_eq!(called_off.take(), 1);
    }

    #[test]
    fn it_can_be_pressed_while_nobody_sees_it() {
        let stopped = Times::default();
        let mut state = HudState::default();
        state.show_recording(recording(3, None), stopped.callback(), Arc::new(|| None));
        let mut rt = shown(state);
        let opacity = |rt: &Runtime<HudState>| {
            let elements = rt.elements();
            let is_bar = |key: Option<&str>| key == Some("hud-rec");
            let bar = elements.iter().find(|it| is_bar(it.key.as_deref()));
            bar.unwrap().layer_opacity
        };
        assert_eq!(opacity(&rt), 1.0);
        rt.update(|state, _| state.unseen = true);
        rt.frame(0.0);
        assert_eq!(opacity(&rt), 0.0);
        press(&mut rt, "hud-stop");
        assert_eq!(stopped.take(), 1);

        // It stays so for whatever comes next.
        rt.state.clear();
        assert!(rt.state.unseen);
    }

    #[test]
    fn a_key_that_is_still_held_does_nothing_else() {
        let (stopped, called_off) = (Times::default(), Times::default());
        let escape = |rt: &mut Runtime<HudState>, repeat| {
            let mods = Mods::default();
            let input = PhysicalInput::Key {
                key: PhysicalKeyCode::Escape,
                mods,
                pressed: true,
                repeat,
                text: None,
                consumed_mods: mods,
            };
            let key = Key::Escape;
            rt.physical_key_input(input, KeyEvent { key, mods }, None);
            rt.frame(0.0);
        };
        let mut state = HudState::default();
        state.show_recording(recording(3, None), stopped.callback(), Arc::new(|| None));
        let mut rt = shown(state);
        escape(&mut rt, false);
        let saving = HudMode::Saving {
            kind: RecordKind::Video,
            percent: 0,
        };
        let called = called_off.callback();
        rt.state
            .show_until_called_off(saving, called, Arc::new(|| None));
        escape(&mut rt, true);
        assert_eq!((stopped.take(), called_off.take()), (1, 0));
        escape(&mut rt, false);
        assert_eq!((stopped.take(), called_off.take()), (0, 1));
    }

    #[test]
    fn a_scrolling_capture_is_kept_or_thrown_away() {
        let (done, called_off) = (Times::default(), Times::default());
        let mut state = HudState::default();
        let tick: HudTick = Arc::new(|| None);
        let mode = HudMode::Scrolling {
            width: 640,
            height: 480,
            frames: 1,
            lost: false,
        };
        state.show_scrolling(mode, done.callback(), called_off.callback(), tick);
        let mut rt = shown(state);
        press(&mut rt, "hud-scroll-done");
        strike(&mut rt, Key::Enter);
        assert_eq!((done.take(), called_off.take()), (2, 0));
        press(&mut rt, "hud-scroll-cancel");
        strike(&mut rt, Key::Escape);
        assert_eq!((done.take(), called_off.take()), (0, 2));
    }

    #[test]
    fn nothing_is_asked_for_once_it_is_over() {
        let mut state = HudState::default();
        let ticks = Times::default();
        let tick: HudTick = Arc::new({
            let count = ticks.callback();
            move || {
                count();
                None
            }
        });
        state.show_recording(recording(0, None), Times::default().callback(), tick);
        state.clear();
        let mut rt = shown(state);
        strike(&mut rt, Key::Enter);
        assert_eq!(ticks.take(), 0);
        assert!(rt.find("hud-rec").is_none());
        assert!(rt.next_wake().is_none());
    }

    #[test]
    fn long_recordings_show_the_hours() {
        assert_eq!(clock(0), "00:00");
        assert_eq!(clock(3599), "59:59");
        assert_eq!(clock(3723), "1:02:03");
        assert_eq!(clock(360_000), "100:00:00");
    }
}
