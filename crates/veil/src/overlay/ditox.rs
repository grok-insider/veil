//! Pictures from the history that Ditox keeps.

use std::sync::Arc;
use std::time::Duration;

use rune::{Cursor, El, Pixels, ScrollSpec, SurfaceFit, Tx, col, el, row, text};
use veil_core::CaptureFrame;
use veil_platform::ditox_bridge::Ditox;
use veil_platform::programs::Stop;

use super::OverlayState;
use super::cards::{Card, card, close_button, header};
use super::controls::{mini_pill, rule};
use crate::picture::{decode, pixels_within};
use crate::theme::{self, Palette};

/// An image in the history.
#[derive(Clone)]
pub struct DitoxImage {
    pub id: i64,
    pub width: u32,
    pub height: u32,
    pub source_app: Option<String>,
    /// As small as it is shown. Empty when it cannot be.
    pub thumbnail: Pixels,
}

const NOT_THERE: &str = "Ditox is not running, or does not answer";

/// The last `limit` images in the history. Not on the UI thread.
pub fn list_ditox_images(limit: u32) -> Result<Vec<DitoxImage>, String> {
    const LIMIT: Duration = Duration::from_secs(5);
    /// Twice as many pixels as it takes on most screens.
    const LONGEST: u32 = 360;
    let mut ditox = Ditox::connect(LIMIT).ok_or(NOT_THERE)?;
    let mut images = Vec::new();
    for entry in ditox.images(limit)? {
        let bytes = ditox.thumbnail(entry.id).or_else(|_| ditox.image(entry.id));
        let seen = bytes.ok().and_then(|bytes| decode(&bytes).ok());
        let (width, height) = seen
            .as_ref()
            .map_or((0, 0), |seen| (seen.width, seen.height));
        images.push(DitoxImage {
            id: entry.id,
            width: entry.width.unwrap_or(width),
            height: entry.height.unwrap_or(height),
            source_app: entry.source_app,
            thumbnail: seen.map_or_else(Pixels::new, |seen| pixels_within(&seen, LONGEST)),
        });
    }
    Ok(images)
}

/// The whole of that image. Not on the UI thread.
pub fn fetch_ditox_image(id: i64) -> Result<Arc<CaptureFrame>, String> {
    const LIMIT: Duration = Duration::from_secs(15);
    decode(&Ditox::connect(LIMIT).ok_or(NOT_THERE)?.image(id)?)
}

impl OverlayState {
    pub fn open_ditox_picker(&mut self) {
        self.ditox_picker_open = true;
        self.ditox_error = None;
        if !self.ditox_installed && !self.ditox_available {
            return;
        }
        if let Some(list) = self.on_ditox_list.clone() {
            list(self.ditox.ask());
        }
    }

    pub fn close_ditox_picker(&mut self) {
        self.ditox_picker_open = false;
        self.ditox_marked = None;
        self.ditox.give_up();
    }

    pub fn receive_ditox_list(&mut self, asked: &Stop, list: Result<Vec<DitoxImage>, String>) {
        if !self.ditox.answered(asked) {
            return;
        }
        match list {
            Ok(images) => {
                self.ditox_error = None;
                let last = images.len().saturating_sub(1);
                self.ditox_marked = self.ditox_marked.map(|at| at.min(last));
                self.ditox_items = images;
            }
            Err(err) => {
                self.ditox_error = Some(err);
            }
        }
    }

    pub fn pick_ditox_image(&mut self, id: i64) {
        self.ditox_error = None;
        if let Some(pick) = self.on_ditox_pick.clone() {
            pick(id, self.ditox.ask());
        }
    }

    /// The image that the keys are at, while there are some or they are on their way.
    pub(super) fn marked_image(&self) -> Option<usize> {
        let some = self.ditox_error.is_none() && !self.ditox_items.is_empty();
        self.ditox_marked
            .filter(|_| self.ditox_picker_open && (some || self.ditox.is_open()))
    }

    /// Nothing is taken while something else is still on its way.
    pub(super) fn pick_marked_image(&mut self) {
        let marked = self.ditox_marked.filter(|_| !self.ditox.is_open());
        if let Some(image) = marked.and_then(|at| self.ditox_items.get(at)) {
            self.pick_ditox_image(image.id);
        }
    }
}

const WIDTH: f32 = 320.0;

fn thumbnail(item: &DitoxImage, marked: bool, p: Palette) -> El {
    let id = item.id;
    let dims = format!("{}×{}", item.width, item.height);
    let app = item.source_app.as_deref().unwrap_or_default();
    col()
        .key(format!("ditox-item-{id}"))
        .role("button")
        .label(format!("Image of {dims} from {app}"))
        .grow(1.0)
        .flex_basis(0.0)
        .min_w(0.0)
        .radius(theme::RADIUS_CONTROL)
        .fill(p.well)
        .hover(p.raised)
        .border(
            if marked { 2.0 } else { 1.0 },
            if marked { p.stormlight } else { p.border },
        )
        .clip_rounded(theme::RADIUS_CONTROL)
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut OverlayState, tx: &mut Tx| {
            tx.instant();
            s.pick_ditox_image(id);
        })
        .child(
            el().w_full()
                .h(72.0)
                .fill(theme::rgba8_to_color(theme::GROUND))
                .pixels_fit(&item.thumbnail, SurfaceFit::Fit),
        )
        .child(
            row()
                .w_full()
                .h(20.0)
                .px(6.0)
                .gap(4.0)
                .center_y()
                .border_sides([1.0, 0.0, 0.0, 0.0], p.separator)
                .child(text(dims).font(theme::MONO_READOUT).color(p.ink))
                .child(
                    row().grow(1.0).min_w(0.0).justify_end().child(
                        text(app)
                            .font(theme::KEYCAP)
                            .color(p.ink_muted)
                            .truncate()
                            .help_when_truncated(app),
                    ),
                ),
        )
}

fn said(words: &str, p: Palette) -> El {
    let words = text(words).font(theme::LABEL).color(p.ink_muted);
    row().w_full().h(96.0).center().child(words)
}

fn images(state: &OverlayState, height: f32, p: Palette) -> El {
    if !state.ditox_installed && !state.ditox_available {
        let why = "It keeps what was copied, also pictures, to be put on a capture later.";
        return col()
            .w_full()
            .padding(14.0)
            .gap(10.0)
            .items_start()
            .child(
                text("Ditox is not installed")
                    .font(theme::LABEL)
                    .color(p.ink),
            )
            .child(text(why).font(theme::NOTE).color(p.ink_muted).wrap())
            .child(mini_pill(
                "ditox-open-github",
                "Open on GitHub",
                veil_platform::ditox_bridge::DITOX_GITHUB_URL,
                true,
                p,
                |s, _| s.open_external_url(veil_platform::ditox_bridge::DITOX_GITHUB_URL),
            ));
    }
    if let Some(problem) = &state.ditox_error {
        let problem = text(problem.as_str()).font(theme::NOTE).color(p.danger);
        return col().w_full().padding(12.0).child(problem.wrap());
    }
    if state.ditox_items.is_empty() {
        return said(
            if state.ditox.is_open() {
                "Loading…"
            } else {
                "There are no images in it yet"
            },
            p,
        );
    }
    let pairs = state
        .ditox_items
        .chunks(2)
        .enumerate()
        .map(|(row_at, pair)| {
            let none = (pair.len() == 1).then(|| el().grow(1.0).flex_basis(0.0));
            let images = pair.iter().enumerate().map(|(column, item)| {
                let marked = state.ditox_marked == Some(row_at * 2 + column);
                thumbnail(item, marked, p)
            });
            row().w_full().gap(6.0).children(images).children(none)
        });
    col()
        .key("ditox-list")
        .w_full()
        .max_h((height - 200.0).clamp(100.0, 340.0))
        .px(8.0)
        .py(6.0)
        .gap(6.0)
        .scroll(ScrollSpec::default())
        .children(pairs)
}

pub(super) fn ditox_picker(state: &OverlayState, height: f32, p: Palette) -> El {
    let there = state.ditox_installed || state.ditox_available;
    let refresh = there.then(|| {
        mini_pill(
            "ditox-refresh",
            "Refresh",
            "Look again for the last images",
            false,
            p,
            |s, _| s.open_ditox_picker(),
        )
    });
    let what = if state.ditox_marked.is_some() {
        "Arrows and Enter put an image on the capture"
    } else {
        "Press an image to put it on the capture"
    };
    let what = text(what).font(theme::KEYCAP).color(p.ink_muted);
    let name = format!("Ditox ({})", state.ditox_items.len());
    card(Card::History, p)
        .w(WIDTH)
        .child(
            header(Card::History, &theme::ICON_IMAGE, name, p)
                .children(refresh)
                .child(close_button("ditox-close", "Close (Esc)", p, |s| {
                    s.close_ditox_picker();
                })),
        )
        .child(rule(p))
        .child(images(state, height, p))
        .child(rule(p))
        .child(row().w_full().h(26.0).px(10.0).center_y().child(what))
}
