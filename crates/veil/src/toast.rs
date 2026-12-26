//! The notice in a corner of the screen: what became of a capture, and what can be done with it.

use std::sync::Arc;
use std::time::{Duration, Instant};

use rune::{Cursor, Cx, El, Icon, Pixels, SurfaceFit, Tx, col, el, icon, row, text};

use crate::theme::{self, Palette};

pub const TOAST_NAMESPACE: &str = "veil-toast";
/// Its usual size. A long reason makes it higher.
pub const TOAST_SIZE: (f32, f32) = (356.0, 72.0);
pub const TOAST_MOST_HEIGHT: f32 = 176.0;
/// The longest side of the small picture, in pixels: 52 points on a screen of scale 2.
pub const THUMB_SIDE: u32 = 104;

pub type Press = Arc<dyn Fn() + Send + Sync>;

pub struct ToastButton {
    pub label: &'static str,
    pub icon: &'static Icon,
    pub press: Press,
}

/// What there is to show.
#[derive(Default)]
pub struct Toast {
    pub title: String,
    pub detail: String,
    pub is_error: bool,
    pub thumb: Option<Pixels>,
    pub button: Option<ToastButton>,
    pub dark: Option<bool>,
    /// How long it stays. For good when there is nothing here.
    pub stays: Option<Duration>,
    pub on_hide: Option<Press>,
}

#[derive(Default)]
pub struct ToastState {
    toast: Toast,
    /// The pointer is on it: someone is reading it, or about to press something.
    is_held: bool,
    leaves_at: Option<Instant>,
}

impl ToastState {
    pub fn show(&mut self, toast: Toast) {
        self.toast = toast;
        self.count_down();
    }

    fn count_down(&mut self) {
        let stays = self.toast.stays.filter(|_| !self.is_held);
        self.leaves_at = stays.map(|stays| Instant::now() + stays);
    }

    /// Let go of what its button was for, which may be a large capture.
    pub fn clear(&mut self) {
        *self = Self::default();
        crate::startup::trim_heap();
    }

    fn hide(&self) {
        if let Some(hide) = self.toast.on_hide.clone() {
            hide();
        }
    }
}

pub fn poll(state: &mut ToastState, _t: f64, tx: &mut Tx) -> bool {
    let Some(leaves_at) = state.leaves_at else {
        return false;
    };
    let left = leaves_at.saturating_duration_since(Instant::now());
    if !left.is_zero() {
        tx.wake_after(left);
        return false;
    }
    state.leaves_at = None;
    state.hide();
    true
}

pub fn view(state: &ToastState, cx: &mut Cx<ToastState>) -> El {
    let toast = &state.toast;
    let dark = toast.dark.unwrap_or_else(|| cx.system_dark());
    let p = theme::palette(dark);

    let mark = match &toast.thumb {
        Some(thumb) => el()
            .key("toast-thumb")
            .size(52.0, 52.0)
            .radius(theme::RADIUS_CONTROL)
            .fill(p.well)
            .border(1.0, p.border)
            .pixels_fit(thumb, SurfaceFit::Fit),
        None => el().size(6.0, 6.0).radius(1.0).fill(if toast.is_error {
            p.danger
        } else {
            p.stormlight
        }),
    };
    let detail = text(&toast.detail)
        .key("toast-detail")
        .font(theme::NOTE)
        .color(p.ink_muted);
    let detail = if toast.is_error {
        detail.wrap_anywhere().max_lines(6)
    } else {
        // The end of a name says what it is.
        detail.truncate_middle()
    };
    let words = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(2.0)
        .child(
            text(&toast.title)
                .key("toast-title")
                .font(theme::LABEL)
                .color(if toast.is_error { p.danger } else { p.ink })
                .truncate(),
        )
        .children((!toast.detail.is_empty()).then_some(detail));
    let button = toast.button.as_ref().map(|button| offer(button, p));

    let mut card = row()
        .key("toast-card")
        .role("status")
        .w_full()
        .min_h(TOAST_SIZE.1)
        .px(10.0)
        .py(8.0)
        .gap(10.0)
        .center_y()
        .radius(theme::RADIUS_BAR)
        .fill(p.surface)
        .border(1.0, p.border)
        .on_hover_change(|state: &mut ToastState, is_over, tx| {
            state.is_held = is_over;
            state.count_down();
            tx.wake_after(Duration::ZERO);
        })
        .child(mark);
    for shadow in p.floating() {
        card = card.box_shadow(shadow);
    }
    // A reason needs all the width there is.
    card = if toast.is_error {
        card.child(words.children(button.map(|button| row().pt(6.0).child(button))))
    } else {
        card.child(words).children(button)
    };
    card.child(
        row()
            .key("toast-close")
            .role("button")
            .label("Dismiss")
            .size(24.0, 24.0)
            .center()
            .radius(theme::RADIUS_CONTROL)
            .hover(p.raised)
            .cursor(Cursor::Pointer)
            .on_press(|state: &mut ToastState, tx: &mut Tx| {
                tx.instant();
                state.hide();
            })
            .child(icon(&theme::ICON_CLOSE, 13.0).color(p.ink_muted)),
    )
}

fn offer(button: &ToastButton, p: Palette) -> El {
    row()
        .key("toast-button")
        .role("button")
        .label(button.label)
        .h(26.0)
        .px(8.0)
        .gap(4.0)
        .center()
        .radius(theme::RADIUS_CONTROL)
        .fill(p.well)
        .hover(p.raised)
        .border(1.0, p.border)
        .cursor(Cursor::Pointer)
        .on_press(|state: &mut ToastState, tx: &mut Tx| {
            tx.instant();
            // What the button does may have something to tell, and that comes after this.
            state.hide();
            if let Some(button) = &state.toast.button {
                (button.press)();
            }
        })
        .child(icon(button.icon, 12.0).color(p.ink))
        .child(text(button.label).font(theme::LABEL).color(p.ink))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use rune::{Env, Runtime};

    use super::*;

    fn counted(count: &Arc<AtomicU32>) -> Press {
        let count = Arc::clone(count);
        Arc::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
        })
    }

    fn runtime(toast: Toast) -> Runtime<ToastState> {
        let mut state = ToastState::default();
        state.show(toast);
        let size = (TOAST_SIZE.0, TOAST_MOST_HEIGHT);
        let mut runtime = theme::runtime(state, view, size, Env::default());
        runtime.frame(0.0);
        runtime
    }

    #[test]
    fn no_text_moves_the_buttons_out_of_it() {
        let long = "a_very_long_name_without_any_place_to_break_it".repeat(8);
        let reason = "No space left on the device. ".repeat(20);
        for (is_error, text) in [
            (false, &long),
            (false, &reason),
            (true, &long),
            (true, &reason),
        ] {
            let count = Arc::new(AtomicU32::new(0));
            let mut rt = runtime(Toast {
                title: text.clone(),
                detail: text.clone(),
                is_error,
                thumb: Some(Pixels::new()),
                button: Some(ToastButton {
                    label: "Copy link",
                    icon: &theme::ICON_COPY,
                    press: counted(&count),
                }),
                on_hide: Some(counted(&count)),
                ..Toast::default()
            });
            for element in rt.elements() {
                let [x, y, width, height] = element.rect;
                assert!(
                    x >= 0.0
                        && x + width <= TOAST_SIZE.0
                        && y >= 0.0
                        && y + height <= TOAST_MOST_HEIGHT,
                    "{:?} is at {:?}",
                    element.key,
                    element.rect
                );
            }
            let press = |rt: &mut Runtime<ToastState>, key| {
                let (x, y) = rt.find(key).unwrap();
                rt.pointer_move(x, y);
                rt.pointer_down(x, y);
                rt.pointer_up(x, y);
                rt.frame(0.0);
            };
            press(&mut rt, "toast-button");
            assert_eq!(
                count.load(Ordering::SeqCst),
                2,
                "it does its work and leaves"
            );
            press(&mut rt, "toast-close");
            assert_eq!(count.load(Ordering::SeqCst), 3);
        }
    }

    #[test]
    fn it_leaves_after_its_time_unless_someone_is_reading_it() {
        let count = Arc::new(AtomicU32::new(0));
        let mut rt = runtime(Toast {
            title: "Copied".into(),
            stays: Some(Duration::ZERO),
            on_hide: Some(counted(&count)),
            ..Toast::default()
        });
        let hides = |rt: &mut Runtime<ToastState>| {
            rt.frame(0.0);
            for _ in 0..2 {
                rt.update(|state, tx| {
                    poll(state, 0.0, tx);
                });
            }
            count.load(Ordering::SeqCst)
        };
        rt.pointer_move(100.0, 30.0);
        assert_eq!(hides(&mut rt), 0);
        rt.pointer_leave();
        assert_eq!(hides(&mut rt), 1);
    }
}
