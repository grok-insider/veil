//! The frozen screen: choosing a part of it, drawing on it, and all that goes with it.
//!
//! From the back to the front there are:
//! 1. The frozen picture, untouched inside of the regions.
//! 2. The veil, strictly outside of them, or before there is one the window under the pointer.
//! 3. In each region what the exporter has drawn of the finished layers (`preview`), and on top of
//!    it what is still changing, drawn by the GPU (`paint`).
//! 4. The frame around the picture, the outlines and handles (`chrome`), and in front of them the
//!    cards (`cards`), with the toolbar for one, and the magnifier.
//!
//! What can be asked for, and with which keys, is all in `commands`.

mod awaited;
mod cards;
mod chrome;
mod clean_frame;
mod colors;
mod commands;
mod controls;
mod ditox;
mod file;
mod help;
mod images;
mod keys;
mod layers;
mod magnifier;
mod options;
mod paint;
mod preview;
mod reading;
#[cfg(test)]
mod tests;
mod toolbar;
mod transform;
mod view;

use std::sync::{Arc, Mutex, PoisonError};

use rune::{El, KeyEvent, Mods, Pixels, TextEdit};
use veil_core::geometry::Pt;
use veil_core::{
    CaptureConfig, CaptureFrame, Choices, Config, Document, Finished, MonitorGeometry,
    PhysicalRect, Rgba8, SelectionPhase, SelectionSession, SessionAction, Travel, WindowCandidate,
};
use veil_platform::programs::Stop;

use crate::theme::Palette;
use crate::wheel::Wheel;

use self::awaited::Awaited;
use self::cards::Cards;
pub use self::colors::Picked;
pub(crate) use self::commands::us_character;
pub use self::ditox::{DitoxImage, fetch_ditox_image, list_ditox_images};
pub use self::images::PasteFrom;
pub use self::keys::{on_key, on_key_direct, on_key_up_direct};
use self::preview::Preview;
pub use self::reading::{CodeSearch, read_text_in};
pub use self::toolbar::ToolbarDrawer;
pub use self::view::view;

pub const OVERLAY_NAMESPACE: &str = "veil-overlay";

pub type ActionCallback = Arc<dyn Fn(SessionAction) + Send + Sync>;

/// Told that something happened.
pub type Signal = Arc<dyn Fn() + Send + Sync>;

/// Told whether there is a region, and whether something is drawn or typed there.
pub type SelectionChangeCallback = Arc<dyn Fn(bool, bool) + Send + Sync>;

/// Told that a drag begins and that it is over. `true` when something is drawn on another screen.
pub type HoldCallback = Arc<dyn Fn(bool) -> bool + Send + Sync>;

/// Told that the keyboard comes and that it goes.
pub type KeysCallback = Arc<dyn Fn(bool) + Send + Sync>;

/// Told which modifiers are held.
pub type ModifiersCallback = Arc<dyn Fn(Mods) + Send + Sync>;

/// Goes a step back, or forward again, on the screen on which it was done. `false` when there is
/// none.
pub type TravelCallback = Arc<dyn Fn(Travel) -> bool + Send + Sync>;

/// Told a key and whether it went down. `true` when another screen takes it.
pub type KeyRedirectCallback = Arc<dyn Fn(&KeyEvent, bool) -> bool + Send + Sync>;

// What takes a while is asked for with a `Stop`. The answer comes later, with the same one, to
// `receive_codes`, `receive_ocr_result`, `receive_paste`, `receive_ditox_list` and
// `receive_ditox_image`.

pub type FindCodesCallback = Arc<dyn Fn(Document, Stop) + Send + Sync>;

pub type OcrInlineCallback = Arc<dyn Fn(Document, Stop) + Send + Sync>;

pub type PasteImageCallback = Arc<dyn Fn(PasteFrom, Stop) + Send + Sync>;

/// How it went is told to `OverlayState::receive_copied`.
pub type CopyTextCallback = Arc<dyn Fn(String) + Send + Sync>;

pub type DitoxListCallback = Arc<dyn Fn(Stop) + Send + Sync>;

pub type DitoxPickCallback = Arc<dyn Fn(i64, Stop) + Send + Sync>;

pub type OpenUrlCallback = Arc<dyn Fn(String) + Send + Sync>;

/// The pixel in the middle, and how the picture and its layers were when it was looked at.
type Magnified = ((i32, i32), [u64; 3]);

/// What is on its way to the clipboard while the capture stays open.
#[derive(Default)]
enum Copying {
    /// Something that is told elsewhere, or not at all.
    #[default]
    Quietly,
    /// The text that was read, as its card shows it.
    ReadText,
    /// Something to be told of like this once it is there.
    Telling(String),
}

pub struct OverlayState {
    pub session: Option<SelectionSession>,
    pub screen_pixels: Pixels,
    pub transformed_pixels: Pixels,
    pub transformed_crop_frame: Option<Arc<CaptureFrame>>,
    pub rendered_transform_rev: u64,
    preview: Mutex<Preview>,
    pub loupe_pixels: Pixels,
    loupe_spare: Vec<u8>,
    /// What is in `loupe_pixels`.
    magnified: Option<Magnified>,
    pub last_region_hint: Option<PhysicalRect>,
    /// What was last looked through for codes.
    looked_through: Option<Finished>,
    codes: Awaited,
    pub text_edit: TextEdit,
    pub resize_w_edit: TextEdit,
    pub resize_h_edit: TextEdit,
    /// The size that is in the two fields as long as nobody types something else.
    resize_shown: (u32, u32),
    pub layers_panel_open: bool,
    pub active_drawer: ToolbarDrawer,
    pub color_picker_open: bool,
    pub picked: Picked,
    pub custom_color: Rgba8,
    pub picker_hue: f32,
    pub picker_sat: f32,
    pub picker_val: f32,
    pub picker_sv_pixels: Pixels,
    pub picker_hue_pixels: Pixels,
    pub picker_hex_edit: TextEdit,
    /// What was typed there is no colour.
    picker_hex_wrong: bool,
    /// The colour in use when the picker last showed it or changed it.
    picker_seen: Rgba8,
    /// The custom colour before the drag in the picker.
    custom_before: Rgba8,
    pub ocr_drawer_visible: bool,
    pub ocr: Awaited,
    pub ocr_text_edit: TextEdit,
    /// The end of a text that is too long for the field.
    pub ocr_rest: String,
    pub ocr_error: Option<String>,
    /// What to know about the text that was read.
    pub ocr_warning: Option<String>,
    /// It is in the clipboard as it is shown.
    pub ocr_copied_flash: bool,
    copying: Copying,
    pub ditox_installed: bool,
    pub ditox_available: bool,
    pub ditox_picker_open: bool,
    pub ditox: Awaited,
    pub ditox_error: Option<String>,
    pub ditox_items: Vec<DitoxImage>,
    /// The image that the keys are at, once the history was opened with them.
    ditox_marked: Option<usize>,
    pub pasting: Awaited,
    /// Where the pictures go that are being read, unless that is the middle of the region.
    paste_at: Option<Pt>,
    /// What went wrong, until the next key.
    pub trouble: Option<String>,
    /// What was done, until the next key.
    said: Option<String>,
    pub veil_opacity: f32,
    pub loupe_enabled: bool,
    /// How many pixels it shows across.
    loupe_across: u32,
    /// Whether it is shown, when somebody wants it otherwise than it would be by itself.
    magnifier: Option<bool>,
    /// Whether the card with all the keys is open.
    pub keys_open: bool,
    cards: Cards,
    wheel: Wheel,
    /// Whether the keyboard is with this screen.
    has_keys: bool,
    pub ocr_enabled: bool,
    pub upload_enabled: bool,
    pub dark: Option<bool>,
    pub on_action: Option<ActionCallback>,
    pub on_focus: Option<Signal>,
    /// The keyboard has come to it, or gone.
    pub on_keys: Option<KeysCallback>,
    /// It has the keyboard, and so it knows what is held.
    pub on_modifiers: Option<ModifiersCallback>,
    /// A colour is to be copied, and the pointer is not here.
    pub on_far_color: Option<Signal>,
    /// There is no way to show it any more.
    pub on_lost: Option<Signal>,
    /// The exporter has drawn something, to be taken with `receive_drawn`. It is told on another
    /// thread. When nobody hears it, everything is drawn while the view is made.
    pub on_drawn: Option<Signal>,
    pub on_selection_change: Option<SelectionChangeCallback>,
    pub on_hold: Option<HoldCallback>,
    pub on_travel: Option<TravelCallback>,
    pub on_key_redirect: Option<KeyRedirectCallback>,
    pub on_find_codes: Option<FindCodesCallback>,
    pub on_ocr_inline: Option<OcrInlineCallback>,
    pub on_paste_image: Option<PasteImageCallback>,
    pub on_copy_text_keep_open: Option<CopyTextCallback>,
    pub on_ditox_list: Option<DitoxListCallback>,
    pub on_ditox_pick: Option<DitoxPickCallback>,
    pub on_open_url: Option<OpenUrlCallback>,
    /// Last action emitted (observed by headless `Runtime` tests).
    pub last_action: Option<SessionAction>,
}

impl Default for OverlayState {
    fn default() -> Self {
        let default_custom = Rgba8::rgb(138, 99, 255);
        Self {
            session: None,
            screen_pixels: Pixels::new(),
            transformed_pixels: Pixels::new(),
            transformed_crop_frame: None,
            rendered_transform_rev: 0,
            preview: Mutex::default(),
            loupe_pixels: Pixels::new(),
            loupe_spare: Vec::new(),
            magnified: None,
            last_region_hint: None,
            looked_through: None,
            codes: Awaited::default(),
            text_edit: TextEdit::new(""),
            resize_w_edit: TextEdit::new("0"),
            resize_h_edit: TextEdit::new("0"),
            resize_shown: (0, 0),
            layers_panel_open: false,
            active_drawer: ToolbarDrawer::None,
            color_picker_open: false,
            picked: Picked::default(),
            custom_color: default_custom,
            picker_hue: 255.0,
            picker_sat: 0.61,
            picker_val: 1.0,
            picker_sv_pixels: Pixels::new(),
            picker_hue_pixels: Pixels::new(),
            picker_hex_edit: TextEdit::new("#8A63FF"),
            picker_hex_wrong: false,
            picker_seen: default_custom,
            custom_before: default_custom,
            ocr_drawer_visible: false,
            ocr: Awaited::default(),
            ocr_text_edit: TextEdit::new(""),
            ocr_rest: String::new(),
            ocr_error: None,
            ocr_warning: None,
            ocr_copied_flash: false,
            copying: Copying::default(),
            ditox_installed: false,
            ditox_available: false,
            ditox_picker_open: false,
            ditox: Awaited::default(),
            ditox_error: None,
            ditox_items: Vec::new(),
            ditox_marked: None,
            pasting: Awaited::default(),
            paste_at: None,
            trouble: None,
            said: None,
            veil_opacity: 0.48,
            loupe_enabled: true,
            loupe_across: magnifier::loupe_across(CaptureConfig::default().magnifier_zoom),
            magnifier: None,
            keys_open: false,
            cards: Cards::default(),
            wheel: Wheel::default(),
            has_keys: false,
            ocr_enabled: true,
            upload_enabled: false,
            dark: None,
            on_action: None,
            on_focus: None,
            on_keys: None,
            on_modifiers: None,
            on_far_color: None,
            on_lost: None,
            on_drawn: None,
            on_selection_change: None,
            on_hold: None,
            on_travel: None,
            on_key_redirect: None,
            on_find_codes: None,
            on_ocr_inline: None,
            on_paste_image: None,
            on_copy_text_keep_open: None,
            on_ditox_list: None,
            on_ditox_pick: None,
            on_open_url: None,
            last_action: None,
        }
    }
}

fn lifted(el: El, p: Palette) -> El {
    p.close_by().into_iter().fold(el, El::box_shadow)
}

/// What was chosen on one screen and goes along to the next one.
pub struct Carried {
    choices: Choices,
    magnifier: Option<bool>,
    custom_color: Rgba8,
    keys_open: bool,
    pasting: Awaited,
}

impl OverlayState {
    /// Show `frame`, which is `pixels` on screen, for something to be chosen on it.
    pub fn load_capture(
        &mut self,
        monitor: MonitorGeometry,
        frame: Arc<CaptureFrame>,
        pixels: Pixels,
        windows: Vec<WindowCandidate>,
        config: &Config,
        on_action: Option<ActionCallback>,
    ) {
        self.screen_pixels = pixels;
        self.transformed_pixels = Pixels::new();
        self.transformed_crop_frame = None;
        self.rendered_transform_rev = 0;
        self.veil_opacity = config.appearance.veil_opacity;
        self.loupe_enabled = config.capture.loupe_enabled;
        self.loupe_across = magnifier::loupe_across(config.capture.magnifier_zoom);
        self.ocr_enabled = config.ocr.enabled;
        self.upload_enabled = config.upload.enabled;
        self.dark = config.appearance.theme.dark();
        let mut session = SelectionSession::new(monitor, frame, config);
        session.set_windows(windows);
        self.session = Some(session);
        self.preview = Mutex::default();
        self.magnified = None;
        self.close_all();
        self.last_action = None;
        self.on_action = on_action;
        self.show_size();
    }

    pub fn clear(&mut self) {
        let had_session = self.session.take().is_some();
        self.preview = Mutex::default();
        self.transformed_pixels = Pixels::new();
        self.transformed_crop_frame = None;
        self.rendered_transform_rev = 0;
        self.magnified = None;
        self.last_region_hint = None;
        self.close_all();
        self.last_action = None;
        self.has_keys = false;
        self.ditox_installed = false;
        self.ditox_available = false;
        self.on_action = None;
        self.on_focus = None;
        self.on_keys = None;
        self.on_modifiers = None;
        self.on_far_color = None;
        self.on_lost = None;
        self.on_drawn = None;
        self.on_selection_change = None;
        self.on_hold = None;
        self.on_travel = None;
        self.on_key_redirect = None;
        self.on_find_codes = None;
        self.on_ocr_inline = None;
        self.on_paste_image = None;
        self.on_copy_text_keep_open = None;
        self.on_ditox_list = None;
        self.on_ditox_pick = None;
        self.on_open_url = None;
        self.screen_pixels = Pixels::new();
        self.picked = Picked::default();
        self.picker_sv_pixels = Pixels::new();
        self.picker_hue_pixels = Pixels::new();
        self.loupe_pixels = Pixels::new();
        self.loupe_spare.clear();
        self.loupe_spare.shrink_to_fit();
        if had_session {
            crate::startup::trim_heap();
        }
    }

    /// Open a page in the browser. It is behind the capture, which goes away unless something is
    /// drawn on it.
    pub fn open_external_url(&mut self, url: impl Into<String>) {
        self.take_typed();
        let url = url.into();
        if let Some(cb) = self.on_open_url.clone() {
            cb(url);
        } else {
            std::thread::spawn(move || {
                let _ = veil_platform::open_url(&url);
            });
        }
        if self
            .session
            .as_ref()
            .is_none_or(|session| session.layers.is_empty())
        {
            self.emit(SessionAction::Cancel);
        }
    }

    /// Close every card, forget what was typed and what other programs told, and wait for none of
    /// them.
    fn close_all(&mut self) {
        self.text_edit = TextEdit::new("");
        self.layers_panel_open = false;
        self.active_drawer = ToolbarDrawer::None;
        self.color_picker_open = false;
        self.keys_open = false;
        self.magnifier = None;
        self.cards = Cards::default();
        self.wheel = Wheel::default();
        self.close_ocr_drawer();
        self.ocr_text_edit = TextEdit::new("");
        self.ocr_rest = String::new();
        self.ocr_error = None;
        self.ocr_warning = None;
        self.ocr_copied_flash = false;
        self.close_ditox_picker();
        self.ditox_error = None;
        self.ditox_items.clear();
        self.copying = Copying::Quietly;
        self.looked_through = None;
        self.codes.give_up();
        self.pasting.give_up();
        self.hush();
    }

    /// Take away what was told. Returns whether there was anything.
    fn hush(&mut self) -> bool {
        self.said.take().is_some() | self.trouble.take().is_some()
    }

    fn copy_text_keep_open(&mut self, text: String, copying: Copying) {
        self.ocr_copied_flash = false;
        self.copying = copying;
        if let Some(copy) = &self.on_copy_text_keep_open {
            copy(text);
        }
    }

    /// Copy a colour and tell which one it was, and nothing else.
    pub fn copy_this_color(&mut self, color: Rgba8) {
        let hex = color.to_hex();
        let mut copying = Copying::Telling(format!("Copied {hex}"));
        if let Some(session) = &mut self.session {
            session.picked_color_feedback = Some((hex.clone(), color));
            if session.has_region() {
                // It is told beside that.
                copying = Copying::Quietly;
            }
        }
        self.copy_text_keep_open(hex, copying);
    }

    pub fn receive_copied(&mut self, how: Result<(), String>) {
        self.hush();
        match (how, &self.copying) {
            (Err(reason), _) => {
                self.trouble = Some(format!("Could not copy the text: {reason}"));
            }
            (Ok(()), Copying::Quietly) => {}
            (Ok(()), Copying::ReadText) => self.ocr_copied_flash = true,
            (Ok(()), Copying::Telling(what)) => self.said = Some(what.clone()),
        }
    }

    pub fn commit_inline_text(&mut self) {
        self.end_typing(|session, typed| {
            session.commit_text(typed);
        });
    }

    /// Take the field for a text away. What becomes of what was typed in it is for `how`.
    fn end_typing(&mut self, how: impl FnOnce(&mut SelectionSession, &str)) {
        let typed = std::mem::replace(&mut self.text_edit, TextEdit::new(""));
        let session = self.session.as_mut();
        if let Some(session) = session.filter(|session| session.editing.is_some()) {
            how(session, &typed.text);
            self.notify_selection_state();
        }
    }

    /// Take what was typed on the capture or for its size and not yet confirmed.
    pub fn take_typed(&mut self) {
        self.commit_inline_text();
        self.apply_custom_resize_edits();
    }

    /// Take what was typed, and ask the session for what a button stands for. `false` when there is
    /// nothing to do it with.
    pub fn confirm(
        &mut self,
        what: impl FnOnce(&mut SelectionSession) -> Option<SessionAction>,
    ) -> bool {
        self.take_typed();
        let action = self.session.as_mut().and_then(what);
        action.is_some_and(|action| {
            self.emit(action);
            true
        })
    }

    /// Take what was typed, do something in the session and follow it. Returns whether anything
    /// changed.
    pub fn change(&mut self, what: impl FnOnce(&mut SelectionSession) -> bool) -> bool {
        self.take_typed();
        let changed = self.session.as_mut().is_some_and(what);
        self.follow_session();
        changed
    }

    /// Go a step back, or forward again, on whatever screen it was done. A drag that is going on is
    /// given up instead.
    pub fn travel(&mut self, way: Travel) -> bool {
        let on_all = self.on_travel.clone();
        self.change(|session| match on_all {
            Some(travel) => session.cancel_drag() || travel(way),
            None => session.travel(way),
        })
    }

    /// Another screen has the region now, and the pointer. Undo brings back what was here.
    pub fn give_way(&mut self) -> bool {
        self.keys_open = false;
        let had = self.change(SelectionSession::give_way);
        if let Some(session) = &mut self.session {
            session.cursor = None;
        }
        had
    }

    /// The pointer goes to another screen. What was chosen here goes along.
    pub fn leave(&mut self) -> Option<Carried> {
        self.hold_modifiers(Mods::NONE);
        let choices = self.session.as_ref()?.choices();
        Some(Carried {
            choices,
            magnifier: self.magnifier,
            custom_color: self.custom_color,
            keys_open: std::mem::take(&mut self.keys_open),
            pasting: std::mem::take(&mut self.pasting),
        })
    }

    /// The pointer has come from another screen, with what was chosen there.
    pub fn arrive(&mut self, carried: Carried) {
        let Some(session) = &mut self.session else {
            return;
        };
        session.take_over(carried.choices);
        self.magnifier = carried.magnifier;
        self.custom_color = carried.custom_color;
        self.keys_open = carried.keys_open;
        if carried.pasting.is_open() {
            // Where they were dropped is a place on the other screen.
            self.paste_at = None;
            self.pasting = carried.pasting;
        }
        self.sync_resize_edits();
        self.refresh_loupe();
    }

    /// Bring everything that is made from the session up to date with it.
    pub fn follow_session(&mut self) {
        self.sync_transform_preview();
        self.sync_resize_edits();
        self.follow_color();
        let region = self
            .session
            .as_ref()
            .and_then(SelectionSession::physical_crop);
        if region.is_none() {
            // They were about it, and would only be in the way of Escape.
            self.color_picker_open = false;
            self.close_ditox_picker();
            self.close_ocr_drawer();
        }
        self.look_for_codes();
        self.refresh_loupe();
        self.notify_selection_state();
    }

    /// The exporter has drawn something. The view takes it; how large the texts turned out to be is
    /// for the session.
    pub fn receive_drawn(&mut self) {
        let preview = self
            .preview
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(session) = &mut self.session {
            preview.measure(session);
        }
        preview.take();
        self.refresh_loupe();
    }

    pub fn emit(&mut self, action: SessionAction) {
        self.last_action = Some(action.clone());
        if let Some(cb) = self.on_action.clone() {
            cb(action);
        }
    }

    pub fn notify_focus(&self) {
        if let Some(cb) = &self.on_focus {
            cb();
        }
    }

    /// Tell the other screens what there is on this one. What was there before counts while another
    /// region is being made.
    fn notify_selection_state(&self) {
        if let (Some(tell), Some(session)) = (&self.on_selection_change, &self.session)
            && session.phase != SelectionPhase::DraggingNew
        {
            let is_worked_on = !session.layers.is_empty() || session.editing.is_some();
            tell(session.has_region(), is_worked_on);
        }
    }
}
