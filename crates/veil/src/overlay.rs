//! Fullscreen capture & in-place annotation overlay view + input controller in Rune.
//!
//! Draws:
//! 1. Frozen monitor RGBA pixels (100% untouched inside crop; live 1:1 CPU redaction
//!    applied directly inside `Redact` rects so GPU preview matches export bit-for-bit).
//! 2. Exact 4-quad neutral veil strictly outside `crop` (or window-snap highlight in `Idle`).
//! 3. Vector annotations (`Arrow`, `Rect`, `Freehand`, `Highlighter`, `Step` circles + live draft)
//!    via `rune::canvas(Shape)` using shared `veil-core` geometry, plus inline `Text` / `TextEdit`
//!    and `Step` numbers.
//! 4. 1 px Stormlight border, 8 resize handles, tabular mono `W x H` dimension badge,
//!    pixel-perfect 11x11 magnifying loupe, and contextual two-row floating toolbar.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use rune::tok::{Family, TextStyle};
use rune::{
    Area, Color, Cursor, Cx, El, FillRule, HelpLook, Icon, ImageFilter, Key, KeyEvent, LineCap,
    Path, Phase, Pixels, Shape, Side, SurfaceFit, TextEdit, Tx, WheelEvent, canvas, col, el, icon,
    memo, row, spacer, text, text_input,
};
use veil_core::document::{FillStyle, ImageResize, ShapeKind, TextBg, TransformOp};
use veil_core::geometry::{
    AnnotationHandle, Handle, Pt, RectF, annotation_bounds, annotation_handles, arrow_geometry,
    compute_veil_quads, dash_polyline, double_arrow_geometry, ellipse_polygon, freehand_outline,
    highlighter_outline, place_dimension_badge, place_loupe, place_toolbar,
    rounded_rect_polygon, scale_annotation_to_physical,
};
use veil_core::pixel::{
    apply_image_transform, build_hue_bar_rgba, build_loupe_raw_11x11_into, build_sv_square_rgba,
    hsv_to_rgba8, rgba8_to_hsv,
};
use veil_core::{
    Annotation, AspectPreset, CaptureFrame, Config, Document, ExportScale, FramePreset,
    MonitorGeometry, MultiLayout, PALETTE_6, PhysicalRect, PixelRuler, RecordKind, RedactKind,
    Rgba8, STROKE_PRESETS, SelectionPhase, SelectionSession, SessionAction, Tool,
    WindowCandidate,
};

pub use crate::overlay_panels::ToolbarDrawer;
use crate::overlay_panels;
use crate::theme::{self, Palette};

pub const OVERLAY_NAMESPACE: &str = "veil-overlay";

/// Loupe geometry (11x11 raw pixel grid upscaled nearest-neighbor to 132x132 pt + 44 px footer).
const LOUPE_IMG_PT: f32 = 132.0;
const LOUPE_CELL_PT: f32 = LOUPE_IMG_PT / 11.0;
const LOUPE_PAD: f32 = 6.0;
const LOUPE_W: f32 = LOUPE_IMG_PT + LOUPE_PAD * 2.0;
const LOUPE_H: f32 = LOUPE_IMG_PT + LOUPE_PAD * 2.0 + 44.0;

/// Locally baked pixel patch for a connected component of `Redact` / `SmartErase` annotations so
/// the full monitor texture (`screen_pixels`) stays immutable on the GPU and is never re-uploaded.
pub struct RedactPatch {
    pub index: usize,
    pub rect: RectF,
    pub pixels: Pixels,
}

/// Floating annotation + action toolbar dimensions for edge-flip placement.
const BAR_W: f32 = 820.0;
const BAR_H: f32 = 74.0;
const BAR_DRAWER_EXTRA_H: f32 = 34.0;
const BADGE_W: f32 = 112.0;
const BADGE_H: f32 = 24.0;
const HANDLE_SIZE: f32 = 7.0;

#[derive(Default)]
struct StrokeAreaCache {
    key: (u64, u32, u32),
    entries: Vec<(usize, Area, Color)>,
}

impl StrokeAreaCache {
    fn clear(&mut self) {
        self.key = (u64::MAX, 0, 0);
        self.entries.clear();
        self.entries.shrink_to_fit();
    }

    fn ensure(&mut self, session: &SelectionSession, crop: RectF) {
        let key = (session.annotations_rev, crop.x.to_bits(), crop.y.to_bits());
        if self.key == key {
            return;
        }
        self.entries.clear();
        let local = |p: Pt| [p.x - crop.x, p.y - crop.y];
        for (idx, layer) in session.layers.iter().enumerate() {
            if !layer.visible || layer.opacity <= 0.001 {
                continue;
            }
            let op = layer.opacity.clamp(0.0, 1.0);
            match &layer.annotation {
                Annotation::Freehand {
                    points,
                    color,
                    width,
                    opacity,
                } => {
                    let outline = freehand_outline(points, *width, true);
                    if outline.len() >= 3 {
                        let mapped: Vec<[f32; 2]> = outline.into_iter().map(local).collect();
                        let path = Path::new().polygon(mapped);
                        let area = Area::new(&path, FillRule::NonZero);
                        let mut c = theme::rgba8_to_color(*color);
                        c.a *= (*opacity * op).clamp(0.0, 1.0);
                        self.entries.push((idx, area, c));
                    }
                }
                Annotation::Highlighter {
                    points,
                    color,
                    width,
                    opacity,
                } => {
                    let outline = highlighter_outline(points, *width, true);
                    if outline.len() >= 3 {
                        let mapped: Vec<[f32; 2]> = outline.into_iter().map(local).collect();
                        let path = Path::new().polygon(mapped);
                        let area = Area::new(&path, FillRule::NonZero);
                        let mut c = theme::rgba8_to_color(*color);
                        c.a *= (*opacity * op).clamp(0.0, 1.0);
                        self.entries.push((idx, area, c));
                    }
                }
                _ => {}
            }
        }
        self.key = key;
    }
}

pub type ActionCallback = Arc<dyn Fn(SessionAction) + Send + Sync>;
pub type FocusCallback = Arc<dyn Fn() + Send + Sync>;
pub type SelectionChangeCallback = Arc<dyn Fn(bool) + Send + Sync>;
pub type KeyRedirectCallback = Arc<dyn Fn(&KeyEvent) -> bool + Send + Sync>;
pub type QrScanCallback = Arc<dyn Fn(Arc<CaptureFrame>, PhysicalRect) + Send + Sync>;
pub type OcrInlineCallback = Arc<dyn Fn(Document) + Send + Sync>;
pub type PasteImageCallback = Arc<dyn Fn() -> Option<Arc<CaptureFrame>> + Send + Sync>;
pub type CopyTextCallback = Arc<dyn Fn(String) + Send + Sync>;
pub type DitoxListCallback = Arc<dyn Fn() + Send + Sync>;
pub type DitoxPickCallback = Arc<dyn Fn(i64) + Send + Sync>;
pub type OpenUrlCallback = Arc<dyn Fn(String) + Send + Sync>;

#[derive(Clone, Debug)]
pub struct DitoxThumbRaw {
    pub id: i64,
    pub width: u32,
    pub height: u32,
    pub source_app: Option<String>,
    pub thumb_w: u32,
    pub thumb_h: u32,
    pub thumb_rgba: Vec<u8>,
}

#[derive(Clone)]
pub struct DitoxThumbItem {
    pub id: i64,
    pub width: u32,
    pub height: u32,
    pub source_app: Option<String>,
    pub pixels: Pixels,
}

pub struct OverlayState {
    pub session: Option<SelectionSession>,
    pub screen_pixels: Pixels,
    pub transformed_pixels: Pixels,
    pub transformed_crop_frame: Option<Arc<CaptureFrame>>,
    pub rendered_transform_rev: u64,
    pub redact_patches: Vec<RedactPatch>,
    pub image_layer_pixels: Vec<(u64, Pixels)>,
    stroke_cache: Mutex<StrokeAreaCache>,
    pub loupe_pixels: Pixels,
    loupe_spare: Vec<u8>,
    last_loupe_px: Option<(u32, u32)>,
    rendered_redact_rev: u64,
    rendered_redact_exclude: Option<usize>,
    pub last_region_hint: Option<PhysicalRect>,
    pub text_edit: TextEdit,
    pub resize_w_edit: TextEdit,
    pub resize_h_edit: TextEdit,
    pub layers_panel_open: bool,
    pub active_drawer: ToolbarDrawer,
    pub color_picker_open: bool,
    pub picker_target_clean_frame: bool,
    pub custom_color: Rgba8,
    pub picker_hue: f32,
    pub picker_sat: f32,
    pub picker_val: f32,
    pub picker_sv_pixels: Pixels,
    pub picker_hue_pixels: Pixels,
    pub picker_hex_edit: TextEdit,
    pub ocr_drawer_visible: bool,
    pub ocr_busy: bool,
    pub ocr_text: String,
    pub ocr_text_edit: TextEdit,
    pub ocr_error: Option<String>,
    pub ocr_copied_flash: bool,
    pub ocr_config: veil_core::OcrConfig,
    pub ditox_installed: bool,
    pub ditox_available: bool,
    pub ditox_picker_open: bool,
    pub ditox_loading: bool,
    pub ditox_error: Option<String>,
    pub ditox_items: Vec<DitoxThumbItem>,
    pub veil_opacity: f32,
    pub loupe_enabled: bool,
    pub ocr_enabled: bool,
    pub upload_enabled: bool,
    pub syl_enabled: bool,
    pub dark: Option<bool>,
    pub on_action: Option<ActionCallback>,
    pub on_focus: Option<FocusCallback>,
    pub on_selection_change: Option<SelectionChangeCallback>,
    pub on_key_redirect: Option<KeyRedirectCallback>,
    pub on_qr_scan: Option<QrScanCallback>,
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
            redact_patches: Vec::new(),
            image_layer_pixels: Vec::new(),
            stroke_cache: Mutex::new(StrokeAreaCache::default()),
            loupe_pixels: Pixels::new(),
            loupe_spare: Vec::new(),
            last_loupe_px: None,
            rendered_redact_rev: 0,
            rendered_redact_exclude: None,
            last_region_hint: None,
            text_edit: TextEdit::new(""),
            resize_w_edit: TextEdit::new("0"),
            resize_h_edit: TextEdit::new("0"),
            layers_panel_open: false,
            active_drawer: ToolbarDrawer::None,
            color_picker_open: false,
            picker_target_clean_frame: false,
            custom_color: default_custom,
            picker_hue: 255.0,
            picker_sat: 0.61,
            picker_val: 1.0,
            picker_sv_pixels: Pixels::new(),
            picker_hue_pixels: Pixels::new(),
            picker_hex_edit: TextEdit::new("#8A63FF"),
            ocr_drawer_visible: false,
            ocr_busy: false,
            ocr_text: String::new(),
            ocr_text_edit: TextEdit::new(""),
            ocr_error: None,
            ocr_copied_flash: false,
            ocr_config: veil_core::OcrConfig::default(),
            ditox_installed: false,
            ditox_available: false,
            ditox_picker_open: false,
            ditox_loading: false,
            ditox_error: None,
            ditox_items: Vec::new(),
            veil_opacity: 0.48,
            loupe_enabled: true,
            ocr_enabled: true,
            upload_enabled: false,
            syl_enabled: false,
            dark: None,
            on_action: None,
            on_focus: None,
            on_selection_change: None,
            on_key_redirect: None,
            on_qr_scan: None,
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

impl OverlayState {
    pub fn load_capture(
        &mut self,
        monitor: MonitorGeometry,
        frame: Arc<CaptureFrame>,
        windows: Vec<WindowCandidate>,
        config: &Config,
        on_action: Option<ActionCallback>,
    ) {
        let gpu_rgba = frame.rgba.clone();
        self.load_capture_with_buffer(monitor, frame, gpu_rgba, windows, config, on_action);
    }

    /// Same as [`OverlayState::load_capture`], accepting a pre-cloned RGBA buffer
    /// prepared off the UI thread so the main loop never stalls on a multi-MB copy.
    pub fn load_capture_with_buffer(
        &mut self,
        monitor: MonitorGeometry,
        frame: Arc<CaptureFrame>,
        gpu_rgba: Vec<u8>,
        windows: Vec<WindowCandidate>,
        config: &Config,
        on_action: Option<ActionCallback>,
    ) {
        self.screen_pixels.set(frame.width, frame.height, gpu_rgba);
        self.transformed_pixels = Pixels::new();
        self.transformed_crop_frame = None;
        self.rendered_transform_rev = 0;
        self.veil_opacity = config.appearance.veil_opacity;
        self.loupe_enabled = config.capture.loupe_enabled;
        self.ocr_enabled = config.ocr.enabled;
        self.ocr_config = config.ocr.clone();
        self.upload_enabled = config.upload.enabled;
        self.syl_enabled = config.syl.enabled && veil_platform::syl::is_available();
        self.dark = match config.appearance.theme {
            veil_core::ThemeMode::System => None,
            veil_core::ThemeMode::Dark => Some(true),
            veil_core::ThemeMode::Light => Some(false),
        };
        let mut session = SelectionSession::new(monitor, frame, config);
        session.set_windows(windows);
        self.session = Some(session);
        self.redact_patches.clear();
        self.image_layer_pixels.clear();
        if let Ok(mut cache) = self.stroke_cache.lock() {
            cache.clear();
        }
        self.last_loupe_px = None;
        self.rendered_redact_rev = 0;
        self.rendered_redact_exclude = None;
        self.text_edit = TextEdit::new("");
        self.layers_panel_open = false;
        self.active_drawer = ToolbarDrawer::None;
        self.color_picker_open = false;
        self.ocr_drawer_visible = false;
        self.ocr_busy = false;
        self.ocr_text.clear();
        self.ocr_text_edit = TextEdit::new("");
        self.ocr_error = None;
        self.ocr_copied_flash = false;
        self.ditox_picker_open = false;
        self.ditox_loading = false;
        self.ditox_error = None;
        self.ditox_items.clear();
        self.last_action = None;
        self.on_action = on_action;
        self.sync_resize_edits();
    }

    pub fn clear(&mut self) {
        let had_session = self.session.take().is_some();
        self.redact_patches.clear();
        self.redact_patches.shrink_to_fit();
        self.image_layer_pixels.clear();
        self.transformed_pixels = Pixels::new();
        self.transformed_crop_frame = None;
        self.rendered_transform_rev = 0;
        if let Ok(mut cache) = self.stroke_cache.lock() {
            cache.clear();
        }
        self.last_loupe_px = None;
        self.rendered_redact_rev = 0;
        self.rendered_redact_exclude = None;
        self.last_region_hint = None;
        self.text_edit = TextEdit::new("");
        self.layers_panel_open = false;
        self.active_drawer = ToolbarDrawer::None;
        self.color_picker_open = false;
        self.ocr_drawer_visible = false;
        self.ocr_busy = false;
        self.ocr_error = None;
        self.ditox_installed = false;
        self.ditox_available = false;
        self.ditox_picker_open = false;
        self.ditox_loading = false;
        self.ditox_error = None;
        self.ditox_items.clear();
        self.on_action = None;
        self.on_focus = None;
        self.on_selection_change = None;
        self.on_key_redirect = None;
        self.on_qr_scan = None;
        self.on_ocr_inline = None;
        self.on_paste_image = None;
        self.on_copy_text_keep_open = None;
        self.on_ditox_list = None;
        self.on_ditox_pick = None;
        self.on_open_url = None;
        self.screen_pixels = Pixels::new();
        self.loupe_pixels = Pixels::new();
        self.loupe_spare.clear();
        self.loupe_spare.shrink_to_fit();
        if had_session {
            crate::startup::trim_heap();
        }
    }

    pub fn sync_resize_edits(&mut self) {
        if let Some(session) = &self.session {
            let (w, h) = session.output_pixel_dims();
            self.resize_w_edit = TextEdit::new(w.to_string());
            self.resize_h_edit = TextEdit::new(h.to_string());
        }
    }

    pub fn apply_custom_resize_edits(&mut self) {
        let Ok(w) = self.resize_w_edit.text.trim().parse::<u32>() else {
            return;
        };
        let Ok(h) = self.resize_h_edit.text.trim().parse::<u32>() else {
            return;
        };
        if let Some(session) = &mut self.session {
            session.set_resize_custom(w, h);
        }
        self.sync_resize_edits();
    }

    pub fn sync_transform_preview(&mut self) {
        let Some(session) = &self.session else {
            return;
        };
        if session.transform.is_identity() {
            if self.transformed_crop_frame.is_some() {
                self.transformed_pixels = Pixels::new();
                self.transformed_crop_frame = None;
                self.rendered_transform_rev = session.transform_rev;
            }
            return;
        }
        if self.rendered_transform_rev == session.transform_rev
            && self.transformed_crop_frame.is_some()
        {
            return;
        }
        let src_phys = session
            .source_crop_phys
            .unwrap_or_else(|| PhysicalRect::new(0, 0, session.frame.width, session.frame.height));
        if let Ok(cropped) = veil_export::crop_frame(&session.frame, src_phys) {
            let xformed = apply_image_transform(&cropped, session.transform);
            self.transformed_pixels
                .set(xformed.width, xformed.height, xformed.rgba.clone());
            self.transformed_crop_frame = Some(Arc::new(xformed));
        }
        self.rendered_transform_rev = session.transform_rev;
    }

    pub fn sync_image_layers(&mut self) {
        let Some(session) = &self.session else {
            self.image_layer_pixels.clear();
            return;
        };
        self.image_layer_pixels
            .retain(|(id, _)| session.layers.iter().any(|l| l.id == *id));
        for layer in &session.layers {
            if let Annotation::Image { frame, .. } = &layer.annotation
                && !self.image_layer_pixels.iter().any(|(id, _)| *id == layer.id)
            {
                let pix = Pixels::new();
                pix.set(frame.width, frame.height, frame.rgba.clone());
                self.image_layer_pixels.push((layer.id, pix));
            }
        }
    }

    pub fn open_color_picker(&mut self, clean_frame_target: bool) {
        let initial = if clean_frame_target {
            self.session
                .as_ref()
                .map(|s| s.clean_frame_style.custom_color)
                .unwrap_or(self.custom_color)
        } else {
            self.session
                .as_ref()
                .map(|s| s.active_color)
                .unwrap_or(self.custom_color)
        };
        let (h, s, v) = rgba8_to_hsv(initial);
        self.picker_target_clean_frame = clean_frame_target;
        self.picker_hue = h;
        self.picker_sat = s;
        self.picker_val = v;
        self.picker_hex_edit = TextEdit::new(initial.to_hex());
        let hue_rgba = build_hue_bar_rgba(18, 128);
        self.picker_hue_pixels.set(18, 128, hue_rgba);
        let sv_rgba = build_sv_square_rgba(h, 128);
        self.picker_sv_pixels.set(128, 128, sv_rgba);
        self.color_picker_open = true;
    }

    pub fn set_picker_sv(&mut self, sat: f32, val: f32) {
        self.picker_sat = sat.clamp(0.0, 1.0);
        self.picker_val = val.clamp(0.0, 1.0);
        self.apply_picker_hsv();
    }

    pub fn set_picker_hue(&mut self, hue_deg: f32) {
        self.picker_hue = hue_deg.clamp(0.0, 359.9);
        let sv_rgba = build_sv_square_rgba(self.picker_hue, 128);
        self.picker_sv_pixels.set(128, 128, sv_rgba);
        self.apply_picker_hsv();
    }

    fn apply_picker_hsv(&mut self) {
        let c = hsv_to_rgba8(self.picker_hue, self.picker_sat, self.picker_val);
        self.picker_hex_edit = TextEdit::new(c.to_hex());
        if self.picker_target_clean_frame {
            if let Some(sess) = &mut self.session {
                sess.clean_frame_style.custom_color = c;
                sess.set_clean_frame_preset(FramePreset::Custom);
            }
        } else {
            self.custom_color = c;
            if let Some(sess) = &mut self.session {
                sess.set_color(c);
            }
        }
    }

    pub fn apply_picker_hex(&mut self) {
        if let Some(c) = Rgba8::from_hex(&self.picker_hex_edit.text) {
            let (h, s, v) = rgba8_to_hsv(c);
            self.picker_hue = h;
            self.picker_sat = s;
            self.picker_val = v;
            let sv_rgba = build_sv_square_rgba(h, 128);
            self.picker_sv_pixels.set(128, 128, sv_rgba);
            self.apply_picker_hsv();
        }
    }

    pub fn insert_image_layer(&mut self, frame: Arc<CaptureFrame>) -> bool {
        if let Some(sess) = &mut self.session
            && sess.paste_image_layer(frame, None)
        {
            self.sync_image_layers();
            self.notify_selection_state();
            self.layers_panel_open = true;
            return true;
        }
        false
    }

    pub fn paste_from_clipboard(&mut self) -> bool {
        let frame_opt = if let Some(cb) = &self.on_paste_image {
            cb()
        } else {
            veil_platform::clipboard::read_image_png()
                .ok()
                .and_then(|bytes| decode_image_bytes(&bytes))
        };
        let Some(frame) = frame_opt else {
            return false;
        };
        self.insert_image_layer(frame)
    }

    pub fn open_external_url(&mut self, url: impl Into<String>) {
        let url = url.into();
        if let Some(cb) = self.on_open_url.clone() {
            cb(url);
        } else {
            std::thread::spawn(move || {
                let _ = veil_platform::open_url(&url);
            });
        }
        self.emit(SessionAction::Cancel);
    }

    pub fn open_ditox_picker(&mut self) {
        self.ditox_picker_open = true;
        self.ditox_error = None;
        if !self.ditox_installed && !self.ditox_available {
            self.ditox_loading = false;
            return;
        }
        if let Some(cb) = self.on_ditox_list.clone() {
            self.ditox_loading = true;
            cb();
        } else {
            self.ditox_loading = true;
            let res = load_ditox_thumbs_sync(20);
            self.receive_ditox_list(res);
        }
    }

    pub fn receive_ditox_list(&mut self, res: Result<Vec<DitoxThumbRaw>, String>) {
        self.ditox_loading = false;
        match res {
            Ok(raws) => {
                self.ditox_error = None;
                self.ditox_items = raws
                    .into_iter()
                    .map(|r| {
                        let px = Pixels::new();
                        if r.thumb_w > 0 && r.thumb_h > 0 && !r.thumb_rgba.is_empty() {
                            px.set(r.thumb_w, r.thumb_h, r.thumb_rgba);
                        }
                        DitoxThumbItem {
                            id: r.id,
                            width: r.width,
                            height: r.height,
                            source_app: r.source_app,
                            pixels: px,
                        }
                    })
                    .collect();
            }
            Err(err) => {
                self.ditox_error = Some(err);
            }
        }
    }

    pub fn pick_ditox_image(&mut self, id: i64) {
        if let Some(cb) = self.on_ditox_pick.clone() {
            self.ditox_loading = true;
            self.ditox_error = None;
            cb(id);
        } else {
            match fetch_ditox_image_sync(id) {
                Ok(frame) => {
                    self.ditox_error = None;
                    let _ = self.insert_image_layer(frame);
                }
                Err(err) => {
                    self.ditox_error = Some(err);
                }
            }
        }
    }

    pub fn handle_drop_files(&mut self, paths: &[PathBuf]) -> bool {
        let mut added = false;
        for (i, path) in paths.iter().enumerate() {
            let Ok(bytes) = std::fs::read(path) else {
                continue;
            };
            let Some(frame) = decode_image_bytes(&bytes) else {
                continue;
            };
            if let Some(sess) = &mut self.session {
                let offset = sess.cursor.map(|p| Pt::new(p.x + (i as f32) * 16.0, p.y + (i as f32) * 16.0));
                if sess.paste_image_layer(frame, offset) {
                    added = true;
                }
            }
        }
        if added {
            self.sync_image_layers();
            self.notify_selection_state();
        }
        added
    }

    pub fn copy_text_keep_open(&mut self, txt: String) {
        self.ocr_copied_flash = true;
        if let Some(cb) = &self.on_copy_text_keep_open {
            cb(txt);
        } else {
            let _ = veil_platform::clipboard::copy_text(&txt);
        }
    }

    pub fn trigger_inline_ocr(&mut self) {
        if self.ocr_busy {
            return;
        }
        self.commit_inline_text();
        let Some(sess) = &self.session else {
            return;
        };
        if sess.crop.is_none() {
            return;
        }
        self.ocr_drawer_visible = true;
        self.ocr_error = None;
        self.ocr_copied_flash = false;
        let doc = sess.build_document();
        if let Some(cb) = self.on_ocr_inline.clone() {
            self.ocr_busy = true;
            cb(doc);
        } else {
            let res = run_inline_ocr_sync(&doc, &self.ocr_config);
            self.receive_ocr_result(res);
        }
    }

    pub fn receive_ocr_result(&mut self, res: Result<String, String>) {
        self.ocr_busy = false;
        match res {
            Ok(txt) => {
                self.ocr_error = None;
                self.ocr_text = txt.clone();
                self.ocr_text_edit = TextEdit::new(&txt);
                self.copy_text_keep_open(txt);
            }
            Err(err) => {
                self.ocr_error = Some(err);
                self.ocr_copied_flash = false;
            }
        }
    }

    /// Scan the active crop for a QR code so a quick-copy `QR` pill appears when present.
    pub fn scan_qr_in_crop(&mut self) {
        let Some(session) = &mut self.session else {
            return;
        };
        let Some(phys) = session.physical_crop() else {
            session.detected_qr = None;
            return;
        };
        if let Some(cb) = &self.on_qr_scan {
            session.detected_qr = None;
            cb(session.frame.clone(), phys);
        } else {
            session.detected_qr = veil_export::detect_qr_in_crop(&session.frame, phys);
        }
    }

    pub fn refresh_loupe(&mut self) {
        if !self.loupe_enabled {
            return;
        }
        let Some(session) = &self.session else {
            return;
        };
        let picking = session.active_tool == Tool::Eyedropper
            && session.phase == SelectionPhase::Selected;
        if !picking
            && !matches!(
                session.phase,
                SelectionPhase::Idle | SelectionPhase::DraggingNew { .. }
            )
        {
            return;
        }
        let Some((px, py, _)) = session.cursor_pixel() else {
            return;
        };
        if self.last_loupe_px == Some((px, py)) {
            return;
        }
        let mut buf = std::mem::take(&mut self.loupe_spare);
        let (lw, lh) = if let Some(xf) = &self.transformed_crop_frame
            && let Some(crop) = session.crop
            && let Some(cur) = session.cursor
            && crop.contains(cur)
        {
            let ix = ((cur.x - crop.x) / crop.w.max(1.0) * xf.width as f32).floor() as i32;
            let iy = ((cur.y - crop.y) / crop.h.max(1.0) * xf.height as f32).floor() as i32;
            build_loupe_raw_11x11_into(xf, ix, iy, &mut buf)
        } else {
            build_loupe_raw_11x11_into(&session.frame, px as i32, py as i32, &mut buf)
        };
        self.loupe_spare = self.loupe_pixels.replace(lw, lh, buf);
        self.last_loupe_px = Some((px, py));
    }

    pub fn sync_redacts(&mut self) {
        self.sync_transform_preview();
        let Some(session) = &self.session else {
            return;
        };
        let exclude = match session.phase {
            SelectionPhase::MovingAnnotation { index, .. }
            | SelectionPhase::ResizingAnnotation { index, .. }
                if matches!(
                    session.layers.get(index).map(|l| &l.annotation),
                    Some(
                        Annotation::Redact {
                            kind: RedactKind::Pixelate { .. } | RedactKind::Blur { .. },
                            ..
                        } | Annotation::SmartErase { .. }
                    )
                ) =>
            {
                Some(index)
            }
            _ => None,
        };
        if self.rendered_redact_rev == session.redact_revision
            && self.rendered_redact_exclude == exclude
        {
            return;
        }
        self.redact_patches.clear();

        let (frame, crop_offset, sx, sy): (&CaptureFrame, Pt, f32, f32) =
            if let (Some(xf), Some(crop)) = (&self.transformed_crop_frame, session.crop)
                && !session.transform.is_identity()
            {
                (
                    xf,
                    Pt::new(crop.x, crop.y),
                    xf.width as f32 / crop.w.max(1.0),
                    xf.height as f32 / crop.h.max(1.0),
                )
            } else {
                let (mx, my) = session.monitor.scale_xy();
                (&session.frame, Pt::new(0.0, 0.0), mx, my)
            };

        let fw = frame.width;
        let fh = frame.height;
        let fwu = fw as usize;

        struct PixelItem {
            ann_idx: usize,
            scaled: Annotation,
            phys_rect: RectF,
            x0: u32,
            y0: u32,
            x1: u32,
            y1: u32,
        }

        let mut items: Vec<PixelItem> = Vec::new();
        for (idx, layer) in session.layers.iter().enumerate() {
            if !layer.visible || layer.opacity <= 0.001 || Some(idx) == exclude {
                continue;
            }
            if !matches!(
                &layer.annotation,
                Annotation::Redact {
                    kind: RedactKind::Pixelate { .. } | RedactKind::Blur { .. },
                    ..
                } | Annotation::SmartErase { .. }
            ) {
                continue;
            }
            let scaled = match &layer.annotation {
                Annotation::Redact { rect, kind } => Annotation::Redact {
                    rect: RectF::new(
                        (rect.x - crop_offset.x) * sx,
                        (rect.y - crop_offset.y) * sy,
                        rect.w * sx,
                        rect.h * sy,
                    ),
                    kind: *kind,
                },
                Annotation::SmartErase { rect } => Annotation::SmartErase {
                    rect: RectF::new(
                        (rect.x - crop_offset.x) * sx,
                        (rect.y - crop_offset.y) * sy,
                        rect.w * sx,
                        rect.h * sy,
                    ),
                },
                _ => scale_annotation_to_physical(&layer.annotation, &session.monitor),
            };
            let phys_rect = match &scaled {
                Annotation::Redact { rect, .. } | Annotation::SmartErase { rect } => *rect,
                _ => continue,
            };
            let x0 = (phys_rect.x.floor().max(0.0) as u32).min(fw);
            let y0 = (phys_rect.y.floor().max(0.0) as u32).min(fh);
            let x1 = (phys_rect.right().ceil().max(0.0) as u32).clamp(x0, fw);
            let y1 = (phys_rect.bottom().ceil().max(0.0) as u32).clamp(y0, fh);
            if x1 <= x0 || y1 <= y0 {
                continue;
            }
            items.push(PixelItem {
                ann_idx: idx,
                scaled,
                phys_rect,
                x0,
                y0,
                x1,
                y1,
            });
        }

        let n = items.len();
        let mut visited = vec![false; n];
        let mut queue = Vec::with_capacity(n);
        let mut members = Vec::with_capacity(n);

        for i in 0..n {
            if visited[i] {
                continue;
            }
            visited[i] = true;
            queue.clear();
            members.clear();
            queue.push(i);
            while let Some(cur) = queue.pop() {
                members.push(cur);
                let a = items[cur].phys_rect;
                for j in 0..n {
                    if !visited[j] {
                        let b = items[j].phys_rect;
                        const MARGIN: f32 = 4.0;
                        if a.x - MARGIN <= b.right()
                            && a.right() + MARGIN >= b.x
                            && a.y - MARGIN <= b.bottom()
                            && a.bottom() + MARGIN >= b.y
                        {
                            visited[j] = true;
                            queue.push(j);
                        }
                    }
                }
            }
            members.sort_unstable();

            let mut ux0 = fw;
            let mut uy0 = fh;
            let mut ux1 = 0u32;
            let mut uy1 = 0u32;
            let mut comp_anns: Vec<Annotation> = Vec::with_capacity(members.len());
            for &mi in &members {
                let it = &items[mi];
                ux0 = ux0.min(it.x0);
                uy0 = uy0.min(it.y0);
                ux1 = ux1.max(it.x1);
                uy1 = uy1.max(it.y1);
                comp_anns.push(it.scaled.clone());
            }
            if ux1 <= ux0 || uy1 <= uy0 {
                continue;
            }

            const PAD: u32 = 3;
            let pad_x0 = ux0.saturating_sub(PAD);
            let pad_y0 = uy0.saturating_sub(PAD);
            let pad_x1 = (ux1 + PAD).min(fw);
            let pad_y1 = (uy1 + PAD).min(fh);
            let sw = pad_x1 - pad_x0;
            let sh = pad_y1 - pad_y0;
            let mut rgba = vec![0u8; (sw as usize) * (sh as usize) * 4];
            for row in 0..sh as usize {
                let src = ((pad_y0 as usize + row) * fwu + pad_x0 as usize) * 4;
                let dst = row * (sw as usize) * 4;
                rgba[dst..dst + (sw as usize) * 4]
                    .copy_from_slice(&frame.rgba[src..src + (sw as usize) * 4]);
            }
            let mut sub = CaptureFrame {
                width: sw,
                height: sh,
                rgba,
            };
            veil_export::apply_pixel_annotations(
                &mut sub,
                &comp_anns,
                pad_x0 as f32,
                pad_y0 as f32,
            );

            let inner_x = (ux0 - pad_x0) as usize;
            let inner_y = (uy0 - pad_y0) as usize;
            let pw = ux1 - ux0;
            let ph = uy1 - uy0;
            let mut cropped = vec![0u8; (pw as usize) * (ph as usize) * 4];
            for row in 0..ph as usize {
                let src = ((inner_y + row) * (sw as usize) + inner_x) * 4;
                let dst = row * (pw as usize) * 4;
                cropped[dst..dst + (pw as usize) * 4]
                    .copy_from_slice(&sub.rgba[src..src + (pw as usize) * 4]);
            }
            let pixels = Pixels::new();
            pixels.set(pw, ph, cropped);
            let patch_index = items[members[0]].ann_idx;
            let logical_rect = RectF::new(
                crop_offset.x + ux0 as f32 / sx,
                crop_offset.y + uy0 as f32 / sy,
                pw as f32 / sx,
                ph as f32 / sy,
            );
            self.redact_patches.push(RedactPatch {
                index: patch_index,
                rect: logical_rect,
                pixels,
            });
        }
        self.rendered_redact_rev = session.redact_revision;
        self.rendered_redact_exclude = exclude;
    }

    pub fn sync_drawer_for_tool(&mut self, tool: Tool) {
        if matches!(
            self.active_drawer,
            ToolbarDrawer::Transform | ToolbarDrawer::CleanFrame
        ) {
            return;
        }
        self.active_drawer = match tool {
            Tool::Select | Tool::SmartErase | Tool::Eraser | Tool::Eyedropper => {
                ToolbarDrawer::None
            }
            _ => ToolbarDrawer::ToolOptions,
        };
    }

    pub fn commit_inline_text(&mut self) {
        if let Some(session) = &mut self.session {
            session.commit_text(&self.text_edit.text);
        }
        self.text_edit = TextEdit::new("");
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

    pub fn notify_selection_state(&self) {
        if let Some(cb) = &self.on_selection_change {
            let has_crop = self.session.as_ref().is_some_and(|s| {
                matches!(
                    s.phase,
                    SelectionPhase::DraggingNew { .. }
                        | SelectionPhase::Selected
                        | SelectionPhase::Adjusting { .. }
                        | SelectionPhase::Drawing { .. }
                        | SelectionPhase::MovingAnnotation { .. }
                        | SelectionPhase::ResizingAnnotation { .. }
                        | SelectionPhase::Erasing { .. }
                ) || s.crop.is_some_and(|c| !c.is_empty())
            });
            cb(has_crop);
        }
    }
}

pub fn decode_image_bytes(bytes: &[u8]) -> Option<Arc<CaptureFrame>> {
    let img = image::load_from_memory(bytes).ok()?;
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    let frame = CaptureFrame::new(w, h, rgba.into_raw()).ok()?;
    let max_dim = w.max(h);
    if max_dim > 1600 {
        let scale = 1600.0 / max_dim as f32;
        let tw = ((w as f32 * scale).round() as u32).max(1);
        let th = ((h as f32 * scale).round() as u32).max(1);
        Some(Arc::new(veil_export::resize_frame_high_quality(&frame, tw, th)))
    } else {
        Some(Arc::new(frame))
    }
}

pub fn run_inline_ocr_sync(doc: &Document, cfg: &veil_core::OcrConfig) -> Result<String, String> {
    let Some(port) = veil_platform::ocr::ocr_from_config(cfg) else {
        return Err(veil_platform::ocr::ocr_unavailable_hint(cfg));
    };
    let rendered = veil_export::render_document(doc).map_err(|e| e.to_string())?;
    let png = veil_export::encode_image(&rendered, veil_core::ImageFormat::Png, 92)
        .map_err(|e| e.to_string())?;
    port.extract_text(&png).map_err(|e| e.to_string())
}

fn decode_thumb_rgba(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let img = image::load_from_memory(bytes).ok()?;
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    (w > 0 && h > 0).then(|| (w, h, rgba.into_raw()))
}

pub fn load_ditox_thumbs_sync(limit: u32) -> Result<Vec<DitoxThumbRaw>, String> {
    let entries = veil_platform::ditox_bridge::list_recent_images(limit)?;
    let mut out = Vec::with_capacity(entries.len());
    for entry in entries {
        let thumb_bytes = veil_platform::ditox_bridge::get_image_thumb(entry.id)
            .or_else(|_| veil_platform::ditox_bridge::get_image_bytes(entry.id));
        let (thumb_w, thumb_h, thumb_rgba) = thumb_bytes
            .ok()
            .and_then(|b| decode_thumb_rgba(&b))
            .unwrap_or_else(|| (1, 1, vec![36, 40, 48, 255]));
        out.push(DitoxThumbRaw {
            id: entry.id,
            width: entry.width.unwrap_or(thumb_w),
            height: entry.height.unwrap_or(thumb_h),
            source_app: entry.source_app,
            thumb_w,
            thumb_h,
            thumb_rgba,
        });
    }
    Ok(out)
}

pub fn fetch_ditox_image_sync(id: i64) -> Result<Arc<CaptureFrame>, String> {
    let bytes = veil_platform::ditox_bridge::get_image_bytes(id)?;
    decode_image_bytes(&bytes).ok_or_else(|| "failed decoding Ditox image".to_string())
}

fn cursor_for(state: &OverlayState) -> Cursor {
    let Some(session) = &state.session else {
        return Cursor::Crosshair;
    };
    if session.editing_text_pos.is_some() {
        return Cursor::Text;
    }
    match session.phase {
        SelectionPhase::Adjusting { handle, .. } => handle_cursor(handle),
        SelectionPhase::MovingAnnotation { .. } => Cursor::Grabbing,
        SelectionPhase::ResizingAnnotation { handle, .. } => annotation_handle_cursor(handle, true),
        SelectionPhase::Drawing { .. } | SelectionPhase::Erasing { .. } => Cursor::Crosshair,
        SelectionPhase::Selected => {
            if session.active_tool == Tool::Text {
                Cursor::Text
            } else if session.active_tool == Tool::Eyedropper {
                Cursor::Crosshair
            } else if session.active_tool == Tool::Eraser {
                if session.hovered_erasable().is_some() {
                    Cursor::Pointer
                } else {
                    Cursor::Crosshair
                }
            } else if session.active_tool != Tool::Select {
                Cursor::Crosshair
            } else if let Some((_, h)) = session.hovered_annotation_handle() {
                annotation_handle_cursor(h, false)
            } else if let Some(h) = session.hovered_handle()
                && h != Handle::Move
            {
                handle_cursor(h)
            } else if session.hovered_annotation().is_some() {
                Cursor::Grab
            } else {
                session
                    .hovered_handle()
                    .map(handle_cursor)
                    .unwrap_or(Cursor::Crosshair)
            }
        }
        SelectionPhase::Idle | SelectionPhase::DraggingNew { .. } => Cursor::Crosshair,
    }
}

fn annotation_handle_cursor(handle: AnnotationHandle, active: bool) -> Cursor {
    match handle {
        AnnotationHandle::ArrowStart | AnnotationHandle::ArrowEnd => {
            if active {
                Cursor::Grabbing
            } else {
                Cursor::Grab
            }
        }
        AnnotationHandle::Box(h) => handle_cursor(h),
    }
}

fn handle_cursor(handle: Handle) -> Cursor {
    match handle {
        Handle::Move => Cursor::Move,
        Handle::East | Handle::West => Cursor::ResizeColumn,
        Handle::North | Handle::South => Cursor::ResizeRow,
        Handle::NorthWest | Handle::NorthEast | Handle::SouthEast | Handle::SouthWest => {
            Cursor::Crosshair
        }
    }
}

pub(crate) fn floating_shadow(mut elem: El, p: Palette) -> El {
    for s in p.floating() {
        elem = elem.box_shadow(s);
    }
    elem
}

fn scale_color_opacity(c: Rgba8, op: f32) -> Color {
    let mut out = theme::rgba8_to_color(c);
    out.a *= op.clamp(0.0, 1.0);
    out
}

fn stroke_segments_shape(
    mut shape: Shape,
    segs: &[(Pt, Pt)],
    crop: RectF,
    width: f32,
    color: Color,
) -> Shape {
    for &(a, b) in segs {
        shape = shape.line(
            [a.x - crop.x, a.y - crop.y],
            [b.x - crop.x, b.y - crop.y],
            width,
            LineCap::Round,
            color,
        );
    }
    shape
}

fn build_vector_shape(
    session: &SelectionSession,
    crop: RectF,
    stroke_cache: &Mutex<StrokeAreaCache>,
) -> Shape {
    let mut shape = Shape::new();
    let mut guard = stroke_cache.lock().ok();
    if let Some(cache) = guard.as_deref_mut() {
        cache.ensure(session, crop);
    }
    let mut cache_cursor = 0usize;
    for (idx, layer) in session.layers.iter().enumerate() {
        if !layer.visible || layer.opacity <= 0.001 {
            continue;
        }
        if matches!(
            layer.annotation,
            Annotation::Freehand { .. } | Annotation::Highlighter { .. }
        ) && let Some(cache) = guard.as_deref()
        {
            while cache_cursor < cache.entries.len() && cache.entries[cache_cursor].0 < idx {
                cache_cursor += 1;
            }
            if let Some((cidx, area, color)) = cache.entries.get(cache_cursor)
                && *cidx == idx
            {
                shape = shape.fill_area(area, *color);
                cache_cursor += 1;
                continue;
            }
        }
        shape = push_annotation_shape(shape, &layer.annotation, crop, true, layer.opacity);
    }
    drop(guard);
    if let Some(draft) = &session.draft {
        shape = push_annotation_shape(shape, draft, crop, false, 1.0);
    }
    if let SelectionPhase::Erasing { trail, .. } = &session.phase
        && trail.len() >= 2
    {
        let outline = freehand_outline(trail, 5.0, false);
        if outline.len() >= 3 {
            let mapped: Vec<[f32; 2]> = outline
                .into_iter()
                .map(|p| [p.x - crop.x, p.y - crop.y])
                .collect();
            let path = Path::new().polygon(mapped);
            let trail_col = Color {
                r: 0.90,
                g: 0.34,
                b: 0.36,
                a: 0.48,
            };
            shape = shape.fill_path(&path, trail_col);
        }
    }
    shape
}

fn push_annotation_shape(
    mut shape: Shape,
    ann: &Annotation,
    crop: RectF,
    is_complete: bool,
    layer_opacity: f32,
) -> Shape {
    let op = layer_opacity.clamp(0.0, 1.0);
    let local = |p: Pt| [p.x - crop.x, p.y - crop.y];
    match ann {
        Annotation::Arrow {
            from,
            to,
            color,
            width,
            double_headed,
            dashed,
        } => {
            let c = scale_color_opacity(*color, op);
            if *double_headed {
                if let Some((s0, s1, ha, hb)) = double_arrow_geometry(*from, *to, *width) {
                    if *dashed {
                        let segs = dash_polyline(
                            &[s0, s1],
                            false,
                            (*width * 2.5).max(8.0),
                            (*width * 1.8).max(6.0),
                        );
                        shape = stroke_segments_shape(shape, &segs, crop, *width, c);
                    } else {
                        shape = shape.line(local(s0), local(s1), *width, LineCap::Round, c);
                    }
                    shape = shape.fill(vec![local(ha[0]), local(ha[1]), local(ha[2])], c);
                    shape = shape.fill(vec![local(hb[0]), local(hb[1]), local(hb[2])], c);
                }
            } else if let Some((shaft_end, head)) = arrow_geometry(*from, *to, *width) {
                if *dashed {
                    let segs = dash_polyline(
                        &[*from, shaft_end],
                        false,
                        (*width * 2.5).max(8.0),
                        (*width * 1.8).max(6.0),
                    );
                    shape = stroke_segments_shape(shape, &segs, crop, *width, c);
                } else {
                    shape = shape.line(local(*from), local(shaft_end), *width, LineCap::Round, c);
                }
                shape = shape.fill(vec![local(head[0]), local(head[1]), local(head[2])], c);
            }
        }
        Annotation::Rect {
            rect,
            color,
            width,
            fill,
            corner_radius,
            dashed,
            shape: shape_kind,
        } => {
            if rect.w >= 1.0 && rect.h >= 1.0 {
                let poly = match shape_kind {
                    ShapeKind::Rect => rounded_rect_polygon(*rect, *corner_radius),
                    ShapeKind::Ellipse => ellipse_polygon(*rect, 48),
                };
                if poly.len() >= 3 {
                    let mapped: Vec<[f32; 2]> = poly.iter().copied().map(local).collect();
                    let c = scale_color_opacity(*color, op);
                    match fill {
                        FillStyle::Outline => {}
                        FillStyle::Tinted => {
                            let fill_c = Color {
                                r: c.r,
                                g: c.g,
                                b: c.b,
                                a: 0.19 * op,
                            };
                            shape = shape.fill(mapped.clone(), fill_c);
                        }
                        FillStyle::Solid => {
                            shape = shape.fill(mapped, c);
                            return shape;
                        }
                    }
                    if *dashed {
                        let segs = dash_polyline(
                            &poly,
                            true,
                            (*width * 2.5).max(8.0),
                            (*width * 1.8).max(6.0),
                        );
                        shape = stroke_segments_shape(shape, &segs, crop, *width, c);
                    } else if *shape_kind == ShapeKind::Rect && *corner_radius <= 0.5 {
                        let mut ring = mapped;
                        ring.push(ring[0]);
                        shape = shape.stroke(ring, *width, c);
                    } else {
                        shape = shape.stroke_with(mapped, true, *width, LineCap::Round, c);
                    }
                }
            }
        }
        Annotation::Redact {
            rect,
            kind: RedactKind::Solid { color },
        } => {
            if rect.w >= 1.0 && rect.h >= 1.0 {
                let p0 = [rect.x - crop.x, rect.y - crop.y];
                let p1 = [rect.right() - crop.x, rect.y - crop.y];
                let p2 = [rect.right() - crop.x, rect.bottom() - crop.y];
                let p3 = [rect.x - crop.x, rect.bottom() - crop.y];
                let opaque = Rgba8::rgb(color.r, color.g, color.b);
                shape = shape.fill(vec![p0, p1, p2, p3], theme::rgba8_to_color(opaque));
            }
        }
        Annotation::Freehand {
            points,
            color,
            width,
            opacity: stroke_op,
        } => {
            let c = scale_color_opacity(*color, stroke_op * op);
            let outline = freehand_outline(points, *width, is_complete);
            if outline.len() >= 3 {
                let mapped: Vec<[f32; 2]> = outline.into_iter().map(local).collect();
                let path = Path::new().polygon(mapped);
                shape = shape.fill_path(&path, c);
            }
        }
        Annotation::Highlighter {
            points,
            color,
            width,
            opacity: stroke_op,
        } => {
            let c = scale_color_opacity(*color, stroke_op * op);
            let outline = highlighter_outline(points, *width, is_complete);
            if outline.len() >= 3 {
                let mapped: Vec<[f32; 2]> = outline.into_iter().map(local).collect();
                let path = Path::new().polygon(mapped);
                shape = shape.fill_path(&path, c);
            }
        }
        Annotation::Step {
            pos,
            color,
            radius,
            ..
        } => {
            let c = scale_color_opacity(*color, op);
            let center = local(*pos);
            let segments = 24;
            let mut pts = Vec::with_capacity(segments);
            for i in 0..segments {
                let theta = (i as f32 / segments as f32) * std::f32::consts::TAU;
                pts.push([
                    center[0] + radius * theta.cos(),
                    center[1] + radius * theta.sin(),
                ]);
            }
            shape = shape.fill(pts, c);
        }
        Annotation::Redact { .. }
        | Annotation::Text { .. }
        | Annotation::Spotlight { .. }
        | Annotation::SmartErase { .. }
        | Annotation::Image { .. } => {}
    }
    shape
}

fn compute_toolbar_key(
    state: &OverlayState,
    session: &SelectionSession,
    anchor: veil_core::geometry::ToolbarAnchor,
    dark: bool,
) -> (u32, u32, u64) {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    dark.hash(&mut h);
    (session.active_tool as u8).hash(&mut h);
    session.active_color.r.hash(&mut h);
    session.active_color.g.hash(&mut h);
    session.active_color.b.hash(&mut h);
    session.active_color.a.hash(&mut h);
    session.stroke_width.to_bits().hash(&mut h);
    session.multi_region_mode.hash(&mut h);
    (session.multi_layout as u8).hash(&mut h);
    session.region_count().hash(&mut h);
    session.undo_stack.is_empty().hash(&mut h);
    session.redo_stack.is_empty().hash(&mut h);
    session.clean_frame.hash(&mut h);
    (session.clean_frame_style.preset as u8).hash(&mut h);
    session.clean_frame_style.padding.hash(&mut h);
    session.clean_frame_style.corner_radius.hash(&mut h);
    session.clean_frame_style.shadow.hash(&mut h);
    session.clean_frame_style.custom_color.r.hash(&mut h);
    session.clean_frame_style.custom_color.g.hash(&mut h);
    session.clean_frame_style.custom_color.b.hash(&mut h);
    session.detected_qr.is_some().hash(&mut h);
    state.ocr_enabled.hash(&mut h);
    state.upload_enabled.hash(&mut h);
    state.syl_enabled.hash(&mut h);
    (session.redact_mode as u8).hash(&mut h);
    session.pixelate_block_px.hash(&mut h);
    session.blur_radius.hash(&mut h);
    session.arrow_double.hash(&mut h);
    session.arrow_dashed.hash(&mut h);
    (session.shape_kind as u8).hash(&mut h);
    (session.rect_fill as u8).hash(&mut h);
    session.rect_corner_radius.to_bits().hash(&mut h);
    session.rect_dashed.hash(&mut h);
    session.stroke_opacity.to_bits().hash(&mut h);
    session.highlighter_opacity.to_bits().hash(&mut h);
    (session.text_bg as u8).hash(&mut h);
    session.text_mono.hash(&mut h);
    session.text_size.to_bits().hash(&mut h);
    session.step_radius.to_bits().hash(&mut h);
    session.step_next_override.hash(&mut h);
    session.spotlight_dim.to_bits().hash(&mut h);
    (session.aspect_preset as u8).hash(&mut h);
    session.transform.quarter_turns.hash(&mut h);
    session.transform.flip_h.hash(&mut h);
    match session.resize {
        ImageResize::Original => 0u8.hash(&mut h),
        ImageResize::ScalePercent(p) => {
            1u8.hash(&mut h);
            p.hash(&mut h);
        }
        ImageResize::Custom { width, height } => {
            2u8.hash(&mut h);
            width.hash(&mut h);
            height.hash(&mut h);
        }
    }
    session.layers.len().hash(&mut h);
    session.selected_annotation.hash(&mut h);
    session.annotations_rev.hash(&mut h);
    state.layers_panel_open.hash(&mut h);
    (state.active_drawer as u8).hash(&mut h);
    state.color_picker_open.hash(&mut h);
    state.custom_color.r.hash(&mut h);
    state.custom_color.g.hash(&mut h);
    state.custom_color.b.hash(&mut h);
    state.ocr_drawer_visible.hash(&mut h);
    state.ditox_installed.hash(&mut h);
    state.ditox_available.hash(&mut h);
    state.ditox_picker_open.hash(&mut h);
    state.resize_w_edit.text.hash(&mut h);
    state.resize_h_edit.text.hash(&mut h);
    if let Some((hex, _)) = &session.picked_color_feedback {
        hex.hash(&mut h);
    }
    (anchor.x.to_bits(), anchor.y.to_bits(), h.finish())
}

pub fn view(state: &OverlayState, cx: &mut Cx<OverlayState>) -> El {
    let dark = state.dark.unwrap_or_else(|| cx.system_dark());
    let p = theme::palette(dark);
    cx.help_look(
        HelpLook::system(dark)
            .fill(p.surface)
            .ink(p.ink)
            .ring(1.0, p.border)
            .radius(theme::RADIUS_CONTROL)
            .padding(8.0, 5.0)
            .font(theme::LABEL)
            .keycaps(p.well, p.ink_muted, theme::KEYCAP, false)
            .side(Side::Top)
            .gap(6.0)
            .delay(0.22)
            .skip_delay(0.35)
            .shadows(p.floating()),
    );

    let Some(session) = &state.session else {
        return el().key("veil-empty").w_full().h_full();
    };

    let (vw, vh) = session.view_size();
    let veil = theme::veil_color(state.veil_opacity);

    let mut root = el()
        .key("veil-root")
        .w_full()
        .h_full()
        .cursor(cursor_for(state))
        .on_drop_files(|s: &mut OverlayState, paths, tx| {
            tx.instant();
            s.handle_drop_files(paths);
        })
        .on_pointer_move_local(|s: &mut OverlayState, ev, tx| {
            s.notify_focus();
            let Some(session) = &mut s.session else {
                return;
            };
            if ev.pressing
                || matches!(
                    session.phase,
                    SelectionPhase::DraggingNew { .. }
                        | SelectionPhase::Adjusting { .. }
                        | SelectionPhase::Drawing { .. }
                        | SelectionPhase::MovingAnnotation { .. }
                        | SelectionPhase::ResizingAnnotation { .. }
                        | SelectionPhase::Erasing { .. }
                )
            {
                return;
            }
            let pt = Pt::new(ev.x, ev.y);
            if session.phase == SelectionPhase::Selected {
                if session.active_tool == Tool::Eyedropper {
                    let prev_px = s.last_loupe_px;
                    session.on_pointer_move(pt);
                    s.refresh_loupe();
                    if s.last_loupe_px != prev_px {
                        tx.instant();
                    } else {
                        tx.live_only();
                    }
                    return;
                }
                let prev_cursor = cursor_for(s);
                let prev_hover = s.session.as_ref().map(|sess| {
                    (
                        sess.hovered_annotation_handle(),
                        sess.hovered_annotation(),
                        sess.hovered_erasable(),
                        sess.hovered_handle(),
                    )
                });
                if let Some(sess) = &mut s.session {
                    sess.on_pointer_move(pt);
                }
                let next_hover = s.session.as_ref().map(|sess| {
                    (
                        sess.hovered_annotation_handle(),
                        sess.hovered_annotation(),
                        sess.hovered_erasable(),
                        sess.hovered_handle(),
                    )
                });
                if cursor_for(s) == prev_cursor && next_hover == prev_hover {
                    tx.live_only();
                } else {
                    tx.instant();
                }
                return;
            }
            let prev_px = s.last_loupe_px;
            let prev_win = session.hovered_window().map(|w| w.rect);
            let ruler_on = session.ruler_active || session.alt_held;
            session.on_pointer_move(pt);
            let next_win = session.hovered_window().map(|w| w.rect);
            let snap_has_visual = session.snap_level > 0 || next_win.is_none();
            s.refresh_loupe();
            if s.last_loupe_px != prev_px
                || next_win != prev_win
                || snap_has_visual
                || ruler_on
            {
                tx.instant();
            } else {
                tx.live_only();
            }
        })
        .on_drag(|s: &mut OverlayState, d, tx| {
            tx.instant();
            let pt = Pt::new(d.x, d.y);
            if d.phase == Phase::Down {
                s.notify_focus();
            }
            if d.phase == Phase::Down
                && s.session
                    .as_ref()
                    .is_some_and(|sess| sess.editing_text_pos.is_some())
            {
                s.commit_inline_text();
            }
            let mut copied_hex: Option<String> = None;
            let mut picked_new_tool: Option<Tool> = None;
            let mut need_resize_sync = false;
            if let Some(session) = &mut s.session {
                let was_eyedropper = session.active_tool == Tool::Eyedropper;
                match d.phase {
                    Phase::Down => {
                        session.on_drag_down(pt);
                        if was_eyedropper
                            && let Some((hex, _)) = &session.picked_color_feedback
                        {
                            copied_hex = Some(hex.clone());
                            picked_new_tool = Some(session.active_tool);
                        }
                        if session.editing_text_pos.is_some() {
                            s.text_edit = TextEdit::new("");
                            s.text_edit.focused = true;
                        }
                    }
                    Phase::Move => session.on_drag_move(pt),
                    Phase::Up => {
                        let was_selecting = matches!(
                            session.phase,
                            SelectionPhase::DraggingNew { .. } | SelectionPhase::Adjusting { .. }
                        );
                        session.on_drag_up(pt, d.cancelled());
                        if was_selecting && !d.cancelled() {
                            s.scan_qr_in_crop();
                            need_resize_sync = true;
                        }
                    }
                }
            }
            if let Some(hex) = copied_hex {
                s.copy_text_keep_open(hex);
            }
            if let Some(t) = picked_new_tool {
                s.sync_drawer_for_tool(t);
            }
            if need_resize_sync {
                s.sync_resize_edits();
            }
            if d.phase == Phase::Down || d.phase == Phase::Up {
                s.notify_selection_state();
                s.sync_redacts();
            }
            s.refresh_loupe();
        })
        .on_wheel(|s: &mut OverlayState, ev: WheelEvent, tx| {
            s.notify_focus();
            let Some(session) = &mut s.session else {
                return false;
            };
            tx.instant();
            if session.crop.is_none() {
                let delta = if ev.dy < 0.0 { 1 } else { -1 };
                session.step_snap_level(delta);
                return true;
            }
            let delta = if ev.dy < 0.0 { 0.5 } else { -0.5 };
            session.adjust_stroke_width(delta);
            true
        })
        .on_double_press_tx(|s: &mut OverlayState, tx| {
            tx.instant();
            s.notify_focus();
            let mut selected_full = false;
            if let Some(session) = &mut s.session {
                if let Some(pt) = session.cursor
                    && let Some(existing) = session.try_begin_edit_text_at(pt)
                {
                    s.text_edit = TextEdit::new(existing);
                    s.text_edit.focused = true;
                } else if session.crop.is_none()
                    || (session.last_crop_from_snap
                        && session.active_tool == Tool::Select
                        && session.layers.is_empty())
                {
                    session.select_fullscreen();
                    selected_full = true;
                }
            }
            if selected_full {
                s.scan_qr_in_crop();
                s.sync_resize_edits();
            }
            s.notify_selection_state();
        })
        .on_secondary_press(|s: &mut OverlayState, _, tx| {
            tx.instant();
            s.notify_focus();
            if s.color_picker_open {
                s.color_picker_open = false;
                return;
            }
            let action = s.session.as_mut().and_then(SelectionSession::on_escape);
            s.sync_transform_preview();
            s.notify_selection_state();
            s.sync_redacts();
            if let Some(act) = action {
                s.emit(act);
            }
        });

    if session.transform.is_identity() {
        root = root.child(
            el().key("frozen-screen")
                .w_full()
                .h_full()
                .pixels_fit(&state.screen_pixels, SurfaceFit::Fill),
        );
    } else {
        root = root.child(
            el().key("frozen-obsidian")
                .w_full()
                .h_full()
                .fill(Color {
                    r: 0.043,
                    g: 0.051,
                    b: 0.067,
                    a: 1.0,
                }),
        );
        if let Some(crop) = session.crop.filter(|c| !c.is_empty()) {
            root = root.child(
                el().key("transformed-screen")
                    .pin(Some(crop.x), Some(crop.y), None, None)
                    .size(crop.w.max(1.0), crop.h.max(1.0))
                    .pixels_fit(&state.transformed_pixels, SurfaceFit::Fill),
            );
        }
    }

    for patch in &state.redact_patches {
        root = root.child(
            el().key(format!("redact-patch-{}", patch.index))
                .pin(Some(patch.rect.x), Some(patch.rect.y), None, None)
                .size(patch.rect.w.max(1.0), patch.rect.h.max(1.0))
                .pixels_fit(&patch.pixels, SurfaceFit::Fill),
        );
    }

    let all_crops = session.all_crops();
    if let Some(crop) = session.crop.filter(|c| !c.is_empty()) {
        let union = session.union_crop().unwrap_or(crop);
        root = add_spotlight_layer(root, union, session);
        if session.transform.is_identity() {
            root = add_veil_cutout_multi(root, &all_crops, vw, vh, veil);
        } else {
            root = add_veil_cutout_multi(root, &[crop], vw, vh, veil);
        }
        root = add_annotation_layer(root, union, state, session, p);
        root = add_crop_chrome(root, crop, union, &all_crops, session, p);
        if matches!(
            session.phase,
            SelectionPhase::Selected
                | SelectionPhase::Drawing { .. }
                | SelectionPhase::MovingAnnotation { .. }
                | SelectionPhase::ResizingAnnotation { .. }
                | SelectionPhase::Erasing { .. }
        ) {
            let extra_w = (if state.ocr_enabled { 58.0 } else { 0.0 })
                + (if state.upload_enabled { 56.0 } else { 0.0 })
                + (if state.syl_enabled { 56.0 } else { 0.0 })
                + (if session.detected_qr.is_some() { 54.0 } else { 0.0 });
            let effective_drawer =
                if state.active_drawer == ToolbarDrawer::ToolOptions
                    && overlay_panels::effective_options_tool(session).is_none()
                {
                    ToolbarDrawer::None
                } else {
                    state.active_drawer
                };
            let bar_w = (BAR_W + extra_w).min((vw - 16.0).max(400.0));
            let bar_h = if effective_drawer != ToolbarDrawer::None {
                BAR_H + BAR_DRAWER_EXTRA_H
            } else {
                BAR_H
            };
            let anchor = place_toolbar(crop, bar_w, bar_h, vw, vh);
            let toolbar_key = compute_toolbar_key(state, session, anchor, dark);
            root = root.child(memo("action-bar", toolbar_key, || {
                floating_toolbar(anchor, state, session, p)
            }));
        }

        if state.layers_panel_open {
            root = root.child(overlay_panels::layers_panel(state, session, vw, vh, p));
        }
        if state.ditox_picker_open {
            root = root.child(overlay_panels::ditox_picker_panel(state, vw, vh, p));
        }
        if state.color_picker_open {
            root = root.child(overlay_panels::color_picker_popover(state, vw, vh, p));
        }
        if state.ocr_drawer_visible {
            root = root.child(overlay_panels::ocr_drawer(state, vw, vh, p));
        }
    } else {
        root = root.child(
            el().key("veil-full")
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .fill(veil),
        );
        // Hover window / visual-box snap highlight (wheel steps hierarchy).
        if let Some((wr, label)) = session.hovered_snap()
            && !wr.is_empty()
        {
            root = root.child(
                el().key("window-snap-box")
                    .pin(Some(wr.x), Some(wr.y), None, None)
                    .size(wr.w, wr.h)
                    .border(1.5, p.stormlight)
                    .border_dash(6.0, 4.0),
            );
            let badge_pos = place_dimension_badge(wr, 240.0, BADGE_H, vw, vh);
            root = root.child(floating_shadow(
                row()
                    .key("window-snap-pill")
                    .pin(Some(badge_pos.x), Some(badge_pos.y), None, None)
                    .h(BADGE_H)
                    .px(8.0)
                    .gap(6.0)
                    .center_y()
                    .radius(theme::RADIUS_CONTROL)
                    .fill(p.surface)
                    .border(1.0, p.stormlight)
                    .child(text(label).font(theme::MONO_READOUT).color(p.ink))
                    .child(keycap("Click", p)),
                p,
            ));
        }
        // Auto 4-way pixel ruler (hold Alt or press U in Idle).
        if let Some(ruler) = session.active_pixel_ruler() {
            root = add_pixel_ruler(root, ruler, &session.monitor, p);
        }
    }

    // Magnifying loupe during Idle or DraggingNew.
    let show_loupe = state.loupe_enabled
        && session.cursor.is_some()
        && ((session.active_tool == Tool::Eyedropper
            && session.phase == SelectionPhase::Selected)
            || matches!(
                session.phase,
                SelectionPhase::Idle | SelectionPhase::DraggingNew { .. }
            ));
    if show_loupe
        && let (Some(cursor), Some((px, py, rgba))) = (session.cursor, session.cursor_pixel())
    {
        let anchor = place_loupe(cursor, LOUPE_W, LOUPE_H, vw, vh);
        root = root.child(loupe_card(
            anchor.x,
            anchor.y,
            px,
            py,
            rgba,
            &state.loupe_pixels,
            p,
        ));
    }

    root
}

fn add_spotlight_layer(mut root: El, crop: RectF, session: &SelectionSession) -> El {
    let mut spots: Vec<RectF> = Vec::new();
    let mut max_dim = 0.0f32;
    for layer in &session.layers {
        if !layer.visible || layer.opacity <= 0.001 {
            continue;
        }
        if let Annotation::Spotlight { rect, dim_opacity } = layer.annotation
            && !rect.is_empty()
        {
            spots.push(RectF::new(rect.x - crop.x, rect.y - crop.y, rect.w, rect.h));
            max_dim = max_dim.max(dim_opacity * layer.opacity);
        }
    }
    if spots.is_empty() {
        return root;
    }
    let dim = Color {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: max_dim.clamp(0.05, 0.95),
    };
    let quads = compute_veil_quads(&spots, crop.w, crop.h);
    for (i, q) in quads.into_iter().enumerate() {
        root = root.child(
            el().key(format!("spotlight-q-{i}"))
                .pin(Some(crop.x + q.x), Some(crop.y + q.y), None, None)
                .size(q.w, q.h)
                .fill(dim),
        );
    }
    root
}

fn add_annotation_layer(
    mut root: El,
    crop: RectF,
    state: &OverlayState,
    session: &SelectionSession,
    p: Palette,
) -> El {
    let has_image_layers = session
        .layers
        .iter()
        .any(|l| l.visible && matches!(l.annotation, Annotation::Image { .. }));

    if !has_image_layers {
        let shape = build_vector_shape(session, crop, &state.stroke_cache);
        if !shape.is_empty() {
            root = root.child(
                canvas(shape)
                    .key("annotations-canvas")
                    .pin(Some(crop.x), Some(crop.y), None, None)
                    .size(crop.w.max(1.0), crop.h.max(1.0))
                    .clip_rounded(0.0),
            );
        }
    } else {
        // True Z-order chunking when pasted/dropped Image layers interleave with vectors/text.
        let mut chunk_shape = Shape::new();
        let mut chunk_id = 0usize;
        let flush_shape = |r: El, sh: &mut Shape, cid: &mut usize| -> El {
            let cur = std::mem::take(sh);
            if cur.is_empty() {
                return r;
            }
            let out = r.child(
                canvas(cur)
                    .key(format!("annotations-canvas-{cid}"))
                    .pin(Some(crop.x), Some(crop.y), None, None)
                    .size(crop.w.max(1.0), crop.h.max(1.0))
                    .clip_rounded(0.0),
            );
            *cid += 1;
            out
        };
        for layer in &session.layers {
            if !layer.visible || layer.opacity <= 0.001 {
                continue;
            }
            if let Annotation::Image {
                rect, opacity, ..
            } = &layer.annotation
                && !rect.is_empty()
            {
                root = flush_shape(root, &mut chunk_shape, &mut chunk_id);
                if let Some((_, pix)) = state
                    .image_layer_pixels
                    .iter()
                    .find(|(id, _)| *id == layer.id)
                {
                    let eff_op = (*opacity * layer.opacity).clamp(0.0, 1.0);
                    root = root.child(
                        el().key(format!("layer-img-{}", layer.id))
                            .pin(Some(rect.x), Some(rect.y), None, None)
                            .size(rect.w.max(1.0), rect.h.max(1.0))
                            .opacity(eff_op)
                            .pixels_fit(pix, SurfaceFit::Fill),
                    );
                }
            } else {
                chunk_shape = push_annotation_shape(
                    chunk_shape,
                    &layer.annotation,
                    crop,
                    true,
                    layer.opacity,
                );
            }
        }
        if let Some(draft) = &session.draft {
            chunk_shape = push_annotation_shape(chunk_shape, draft, crop, false, 1.0);
        }
        if let SelectionPhase::Erasing { trail, .. } = &session.phase
            && trail.len() >= 2
        {
            let outline = freehand_outline(trail, 5.0, false);
            if outline.len() >= 3 {
                let mapped: Vec<[f32; 2]> = outline
                    .into_iter()
                    .map(|pt| [pt.x - crop.x, pt.y - crop.y])
                    .collect();
                let path = Path::new().polygon(mapped);
                chunk_shape = chunk_shape.fill_path(
                    &path,
                    Color {
                        r: 0.90,
                        g: 0.34,
                        b: 0.36,
                        a: 0.48,
                    },
                );
            }
        }
        root = flush_shape(root, &mut chunk_shape, &mut chunk_id);
    }

    if let Some(
        Annotation::Redact { rect, .. }
        | Annotation::Spotlight { rect, .. }
        | Annotation::SmartErase { rect },
    ) = &session.draft
        && !rect.is_empty()
    {
        root = root.child(
            el().key("redact-draft")
                .pin(Some(rect.x), Some(rect.y), None, None)
                .size(rect.w.max(1.0), rect.h.max(1.0))
                .fill(Color {
                    r: 0.08,
                    g: 0.08,
                    b: 0.1,
                    a: 0.42,
                })
                .border(1.0, p.stormlight)
                .border_dash(4.0, 3.0),
        );
    }

    let active_px_idx = match session.phase {
        SelectionPhase::MovingAnnotation { index, .. }
        | SelectionPhase::ResizingAnnotation { index, .. } => Some(index),
        _ => None,
    };
    if let Some(index) = active_px_idx
        && let Some(
            Annotation::Redact {
                rect,
                kind: RedactKind::Pixelate { .. } | RedactKind::Blur { .. },
            }
            | Annotation::SmartErase { rect },
        ) = session.layers.get(index).map(|l| &l.annotation)
        && !rect.is_empty()
    {
        root = root.child(
            el().key("redact-moving-preview")
                .pin(Some(rect.x), Some(rect.y), None, None)
                .size(rect.w.max(1.0), rect.h.max(1.0))
                .fill(Color {
                    r: 0.08,
                    g: 0.08,
                    b: 0.1,
                    a: 0.42,
                })
                .border(1.5, p.stormlight)
                .border_dash(4.0, 3.0),
        );
    }

    let mut overlay_texts = el()
        .key("annotations-text-layer")
        .pin(Some(crop.x), Some(crop.y), None, None)
        .size(crop.w.max(1.0), crop.h.max(1.0))
        .clip_rounded(0.0);
    let mut has_overlay_texts = false;
    for (idx, layer) in session.layers.iter().enumerate() {
        if !layer.visible || layer.opacity <= 0.001 || session.editing_text_index == Some(idx) {
            continue;
        }
        let op = layer.opacity.clamp(0.0, 1.0);
        match &layer.annotation {
            Annotation::Step {
                pos,
                number,
                color,
                radius,
            } => {
                has_overlay_texts = true;
                let d = *radius * 2.0;
                let style = TextStyle::new((*radius * 1.05).clamp(11.0, 24.0), 600.0).lh(d);
                let mut fg = theme::contrasting_ink(*color);
                fg.a *= op;
                let badge = row()
                    .key(format!("step-num-{idx}"))
                    .pin(
                        Some(pos.x - crop.x - *radius),
                        Some(pos.y - crop.y - *radius),
                        None,
                        None,
                    )
                    .size(d, d)
                    .center()
                    .child(text(number.to_string()).font(style).color(fg));
                overlay_texts = overlay_texts.child(badge);
            }
            Annotation::Text {
                pos,
                text: content,
                color,
                size,
                bg,
                mono,
            } => {
                has_overlay_texts = true;
                let mut style = TextStyle::new(*size, 600.0).lh((*size * 1.25).round());
                if *mono {
                    style = style.family(Family::Mono);
                }
                let padded = *bg != TextBg::None;
                let ink = match bg {
                    TextBg::None | TextBg::DarkPill => scale_color_opacity(*color, op),
                    TextBg::TintedPill => {
                        let mut c = theme::contrasting_ink(*color);
                        c.a *= op;
                        c
                    }
                };
                let mut label = el()
                    .key(format!("ann-text-{idx}"))
                    .pin(
                        Some(pos.x - crop.x - if padded { 8.0 } else { 0.0 }),
                        Some(pos.y - crop.y - if padded { 5.0 } else { 0.0 }),
                        None,
                        None,
                    )
                    .px(if padded { 8.0 } else { 0.0 })
                    .py(if padded { 5.0 } else { 0.0 })
                    .radius(theme::RADIUS_CONTROL)
                    .child(text(content).font(style).color(ink));
                match bg {
                    TextBg::None => {}
                    TextBg::DarkPill => {
                        label = label.fill(Color {
                            r: 0.055,
                            g: 0.055,
                            b: 0.063,
                            a: 0.82 * op,
                        });
                    }
                    TextBg::TintedPill => {
                        label = label.fill(scale_color_opacity(*color, op));
                    }
                }
                overlay_texts = overlay_texts.child(label);
            }
            _ => {}
        }
    }
    if has_overlay_texts {
        root = root.child(overlay_texts);
    }

    root = add_component_outlines(root, session, p);

    if let Some(pos) = session.editing_text_pos {
        let (size, edit_color, mono) = session
            .editing_text_index
            .and_then(|idx| session.layers.get(idx))
            .and_then(|l| match l.annotation {
                Annotation::Text {
                    size, color, mono, ..
                } => Some((size, color, mono)),
                _ => None,
            })
            .unwrap_or((session.text_size, session.active_color, session.text_mono));
        let mut style = TextStyle::new(size, 600.0).lh((size * 1.25).round());
        if mono {
            style = style.family(Family::Mono);
        }
        root = root.child(
            el().key("inline-text-box")
                .pin(Some(pos.x - 8.0), Some(pos.y - 5.0), None, None)
                .min_w(120.0)
                .px(8.0)
                .py(5.0)
                .radius(theme::RADIUS_CONTROL)
                .fill(Color {
                    r: 0.055,
                    g: 0.055,
                    b: 0.063,
                    a: 0.88,
                })
                .border(1.5, p.stormlight)
                .child(
                    text_input(&state.text_edit, style)
                        .key("inline-text-input")
                        .label("Annotation text")
                        .color(theme::rgba8_to_color(edit_color))
                        .on_edit(|s: &mut OverlayState| &mut s.text_edit)
                        .on_submit(|s: &mut OverlayState, tx| {
                            tx.instant();
                            s.commit_inline_text();
                        }),
                ),
        );
    }

    root
}

/// Unified Select-mode hover, selection, and drag preview outlines for every annotation kind
/// (Arrow, Rectangle, Pen, Highlight, Text, Step, Pixelate/Blur, Spotlight, SmartErase).
fn add_component_outlines(mut root: El, session: &SelectionSession, p: Palette) -> El {
    let (vw, vh) = session.view_size();
    let moving_idx = match session.phase {
        SelectionPhase::MovingAnnotation { index, .. } => Some(index),
        _ => None,
    };
    let resizing = match session.phase {
        SelectionPhase::ResizingAnnotation { index, handle, .. } => Some((index, handle)),
        _ => None,
    };
    let hover_handle = session.hovered_annotation_handle();
    let hover_idx = if session.active_tool == Tool::Select
        && session.phase == SelectionPhase::Selected
    {
        session.hovered_annotation()
    } else {
        None
    };
    let active_idx = moving_idx
        .or_else(|| resizing.map(|(i, _)| i))
        .or(session.selected_annotation);

    let place_tag = |b: RectF| -> (f32, f32) {
        let tx = b.x.clamp(8.0, (vw - 130.0).max(8.0));
        let ty = if b.y >= 26.0 {
            b.y - 22.0
        } else {
            (b.bottom() + 4.0).min((vh - 24.0).max(8.0))
        };
        (tx, ty)
    };

    // 1. Selected / actively moving / resizing component: solid Stormlight frame + interactive handles.
    if let Some(idx) = active_idx
        && session.editing_text_index != Some(idx)
        && let Some(ann) = session.layers.get(idx).map(|l| &l.annotation)
    {
        let is_arrow = matches!(ann, Annotation::Arrow { .. });
        let raw = annotation_bounds(ann);
        let pad = if is_arrow { 4.0 } else { 0.0 };
        let b = RectF::new(raw.x - pad, raw.y - pad, raw.w + pad * 2.0, raw.h + pad * 2.0);
        let is_moving = moving_idx == Some(idx);
        let is_resizing = resizing.is_some_and(|(i, _)| i == idx);
        let mut frame = el()
            .key("ann-selected-outline")
            .pin(Some(b.x), Some(b.y), None, None)
            .size(b.w.max(1.0), b.h.max(1.0))
            .radius(2.0);
        if is_arrow {
            frame = frame
                .border(1.0, p.stormlight.alpha(0.55))
                .border_dash(4.0, 3.0);
        } else {
            frame = frame.border(1.5, p.stormlight);
        }
        if is_moving {
            frame = frame.fill(Color {
                r: p.stormlight.r,
                g: p.stormlight.g,
                b: p.stormlight.b,
                a: 0.08,
            });
        }
        root = root.child(frame);

        let handles = annotation_handles(ann);
        let active_h = resizing
            .filter(|(i, _)| *i == idx)
            .map(|(_, h)| h)
            .or_else(|| hover_handle.filter(|(i, _)| *i == idx).map(|(_, h)| h));
        for (hi, (h, pos)) in handles.into_iter().enumerate() {
            let is_endpoint = matches!(
                h,
                AnnotationHandle::ArrowStart | AnnotationHandle::ArrowEnd
            );
            let sz = if is_endpoint { 8.0 } else { 6.5 };
            let half = sz * 0.5;
            let lit = active_h == Some(h);
            root = root.child(
                el().key(format!("ann-sel-corner-{hi}"))
                    .pin(Some(pos.x - half), Some(pos.y - half), None, None)
                    .size(sz, sz)
                    .radius(if is_endpoint { sz * 0.5 } else { 1.5 })
                    .fill(if lit { p.stormlight } else { p.surface })
                    .border(1.2, p.stormlight),
            );
        }

        if is_moving || is_resizing || hover_idx == Some(idx) {
            let (tx, ty) = place_tag(b);
            let tag_text = if is_moving {
                format!("Moving {}", ann.kind_label())
            } else if is_resizing {
                if is_arrow {
                    "Aiming Arrow".to_string()
                } else {
                    format!("Resizing {}", ann.kind_label())
                }
            } else if matches!(ann, Annotation::Text { .. }) {
                "Text · Drag / Dbl-click".to_string()
            } else {
                format!("{} · Move / Resize", ann.kind_label())
            };
            root = root.child(floating_shadow(
                row()
                    .key("ann-selected-tag")
                    .pin(Some(tx), Some(ty), None, None)
                    .h(18.0)
                    .px(6.0)
                    .center()
                    .radius(theme::RADIUS_KEYCAP)
                    .fill(p.surface)
                    .border(1.0, p.stormlight)
                    .child(text(tag_text).font(theme::KEYCAP).color(p.stormlight)),
                p,
            ));
        }
    }

    // 2. Hovered (unselected) component in Select mode: dashed Stormlight preview + kind pill.
    if let Some(idx) = hover_idx
        && Some(idx) != active_idx
        && let Some(ann) = session.layers.get(idx).map(|l| &l.annotation)
    {
        let raw = annotation_bounds(ann);
        let pad = 4.0;
        let b = RectF::new(raw.x - pad, raw.y - pad, raw.w + pad * 2.0, raw.h + pad * 2.0);
        root = root.child(
            el().key("ann-hover-outline")
                .pin(Some(b.x), Some(b.y), None, None)
                .size(b.w.max(1.0), b.h.max(1.0))
                .radius(2.0)
                .fill(Color {
                    r: p.stormlight.r,
                    g: p.stormlight.g,
                    b: p.stormlight.b,
                    a: 0.08,
                })
                .border(1.5, p.stormlight)
                .border_dash(5.0, 3.0),
        );
        let (tx, ty) = place_tag(b);
        root = root.child(floating_shadow(
            row()
                .key("ann-hover-tag")
                .pin(Some(tx), Some(ty), None, None)
                .h(18.0)
                .px(6.0)
                .center()
                .radius(theme::RADIUS_KEYCAP)
                .fill(p.surface)
                .border(1.0, p.stormlight)
                .child(
                    text(format!("{} · Move", ann.kind_label()))
                        .font(theme::KEYCAP)
                        .color(p.stormlight),
                ),
            p,
        ));
    }

    // 3. Canvas Eraser mode: Garnet red hover / swipe-to-erase live previews.
    let garnet = theme::rgba8_to_color(PALETTE_6[0]);
    if let SelectionPhase::Erasing { pending, .. } = &session.phase {
        for (pos, &idx) in pending.iter().enumerate() {
            let Some(ann) = session.layers.get(idx).map(|l| &l.annotation) else {
                continue;
            };
            let raw = annotation_bounds(ann);
            let pad = 4.0;
            let b = RectF::new(raw.x - pad, raw.y - pad, raw.w + pad * 2.0, raw.h + pad * 2.0);
            root = root.child(
                el().key(format!("ann-erase-pending-{idx}"))
                    .pin(Some(b.x), Some(b.y), None, None)
                    .size(b.w.max(1.0), b.h.max(1.0))
                    .radius(2.0)
                    .fill(Color {
                        r: garnet.r,
                        g: garnet.g,
                        b: garnet.b,
                        a: 0.16,
                    })
                    .border(1.5, garnet),
            );
            if pos + 1 == pending.len() {
                let (tx, ty) = place_tag(b);
                let tag = if pending.len() > 1 {
                    format!("Erase {} items", pending.len())
                } else {
                    format!("Erase {}", ann.kind_label())
                };
                root = root.child(floating_shadow(
                    row()
                        .key("ann-erase-tag")
                        .pin(Some(tx), Some(ty), None, None)
                        .h(18.0)
                        .px(6.0)
                        .center()
                        .radius(theme::RADIUS_KEYCAP)
                        .fill(p.surface)
                        .border(1.0, garnet)
                        .child(text(tag).font(theme::KEYCAP).color(garnet)),
                    p,
                ));
            }
        }
    } else if session.active_tool == Tool::Eraser
        && session.phase == SelectionPhase::Selected
        && let Some(idx) = session.hovered_erasable()
        && let Some(ann) = session.layers.get(idx).map(|l| &l.annotation)
    {
        let raw = annotation_bounds(ann);
        let pad = 4.0;
        let b = RectF::new(raw.x - pad, raw.y - pad, raw.w + pad * 2.0, raw.h + pad * 2.0);
        root = root.child(
            el().key("ann-erase-hover")
                .pin(Some(b.x), Some(b.y), None, None)
                .size(b.w.max(1.0), b.h.max(1.0))
                .radius(2.0)
                .fill(Color {
                    r: garnet.r,
                    g: garnet.g,
                    b: garnet.b,
                    a: 0.10,
                })
                .border(1.5, garnet)
                .border_dash(5.0, 3.0),
        );
        let (tx, ty) = place_tag(b);
        root = root.child(floating_shadow(
            row()
                .key("ann-erase-tag")
                .pin(Some(tx), Some(ty), None, None)
                .h(18.0)
                .px(6.0)
                .center()
                .radius(theme::RADIUS_KEYCAP)
                .fill(p.surface)
                .border(1.0, garnet)
                .child(
                    text(format!("{} · Erase", ann.kind_label()))
                        .font(theme::KEYCAP)
                        .color(garnet),
                ),
            p,
        ));
    }

    root
}

fn add_veil_cutout_multi(
    mut root: El,
    regions: &[RectF],
    vw: f32,
    vh: f32,
    veil: Color,
) -> El {
    let quads = compute_veil_quads(regions, vw, vh);
    for (i, q) in quads.into_iter().enumerate() {
        root = root.child(
            el().key(format!("veil-q-{i}"))
                .pin(Some(q.x), Some(q.y), None, None)
                .size(q.w, q.h)
                .fill(veil),
        );
    }
    root
}

fn add_pixel_ruler(
    mut root: El,
    ruler: PixelRuler,
    monitor: &MonitorGeometry,
    p: Palette,
) -> El {
    let (sx, sy) = monitor.scale_xy();
    let ox = ruler.origin_x as f32 / sx;
    let oy = ruler.origin_y as f32 / sy;
    let x0 = ruler.origin_x.saturating_sub(ruler.left) as f32 / sx;
    let x1 = (ruler.origin_x + ruler.right) as f32 / sx;
    let y0 = ruler.origin_y.saturating_sub(ruler.up) as f32 / sy;
    let y1 = (ruler.origin_y + ruler.down) as f32 / sy;

    if x1 > x0 {
        root = root.child(
            el().key("ruler-h")
                .pin(Some(x0), Some(oy), None, None)
                .size((x1 - x0).max(1.0), 1.5)
                .fill(p.stormlight),
        );
    }
    if y1 > y0 {
        root = root.child(
            el().key("ruler-v")
                .pin(Some(ox), Some(y0), None, None)
                .size(1.5, (y1 - y0).max(1.0))
                .fill(p.stormlight),
        );
    }
    let readout = format!("↔ {}px · ↕ {}px", ruler.span_x(), ruler.span_y());
    let (vw, vh) = monitor.logical_size();
    let px = (ox + 14.0).min((vw - 150.0).max(8.0));
    let py = (oy - 32.0).clamp(8.0, (vh - 30.0).max(8.0));
    root = root.child(floating_shadow(
        row()
            .key("ruler-badge")
            .pin(Some(px), Some(py), None, None)
            .h(22.0)
            .px(8.0)
            .center()
            .radius(theme::RADIUS_CONTROL)
            .fill(p.surface)
            .border(1.0, p.stormlight)
            .child(text(readout).font(theme::MONO_READOUT).color(p.stormlight)),
        p,
    ));
    root
}

fn add_crop_chrome(
    mut root: El,
    crop: RectF,
    union: RectF,
    all_crops: &[RectF],
    session: &SelectionSession,
    p: Palette,
) -> El {
    // Secondary regions (multi-region mode) get subtle frames + numbered pills.
    let multi = all_crops.len() > 1;
    if multi && session.multi_layout == MultiLayout::Spatial {
        // Visualize the exact Spatial bounding box (from top-leftmost corner to bottom-rightmost
        // corner, showing the transparent empty gaps that will be preserved in the output PNG).
        root = root.child(
            el().key("multi-union-box")
                .pin(Some(union.x), Some(union.y), None, None)
                .size(union.w.max(1.0), union.h.max(1.0))
                .border(1.0, p.ink_muted)
                .border_dash(4.0, 5.0),
        );
    }
    for (idx, &r) in session.extra_crops.iter().enumerate() {
        if r.is_empty() {
            continue;
        }
        root = root.child(
            el().key(format!("extra-crop-{idx}"))
                .pin(Some(r.x), Some(r.y), None, None)
                .size(r.w.max(1.0), r.h.max(1.0))
                .border(1.0, p.stormlight)
                .border_dash(5.0, 3.0),
        );
        root = root.child(
            row()
                .key(format!("extra-badge-{idx}"))
                .pin(Some(r.x + 4.0), Some(r.y + 4.0), None, None)
                .size(18.0, 18.0)
                .center()
                .radius(theme::RADIUS_KEYCAP)
                .fill(p.surface)
                .border(1.0, p.stormlight)
                .child(
                    text(format!("{}", idx + 1))
                        .font(theme::KEYCAP)
                        .color(p.stormlight),
                ),
        );
    }

    // Optional Clean Frame outer halo preview indicator when toggled (`K`).
    let (vw, vh) = session.view_size();
    if session.clean_frame {
        let style = session.clean_frame_style;
        let pad = (style.padding as f32).min(24.0);
        let x0 = (crop.x - pad).max(0.0);
        let y0 = (crop.y - pad).max(0.0);
        let x1 = (crop.right() + pad).min(vw);
        let y1 = (crop.bottom() + pad).min(vh);
        if style.preset == FramePreset::None {
            root = root.child(
                el().key("clean-frame-preview")
                    .pin(Some(x0), Some(y0), None, None)
                    .size((x1 - x0).max(1.0), (y1 - y0).max(1.0))
                    .radius((style.corner_radius as f32).max(2.0))
                    .border(1.0, p.stormlight)
                    .border_dash(4.0, 4.0),
            );
        } else {
            let (tl, br) = match style.preset {
                FramePreset::Custom => {
                    let c = style.custom_color;
                    (
                        [c.r, c.g, c.b],
                        [
                            c.r.saturating_sub(14),
                            c.g.saturating_sub(14),
                            c.b.saturating_sub(14),
                        ],
                    )
                }
                other => other.swatch_rgb(),
            };
            let c0 = theme::rgba8_to_color(Rgba8::rgb(tl[0], tl[1], tl[2]));
            let c1 = theme::rgba8_to_color(Rgba8::rgb(br[0], br[1], br[2]));
            let strips = compute_veil_quads(
                &[RectF::new(crop.x - x0, crop.y - y0, crop.w, crop.h)],
                (x1 - x0).max(1.0),
                (y1 - y0).max(1.0),
            );
            for (i, q) in strips.into_iter().enumerate() {
                root = root.child(
                    el().key(format!("clean-frame-strip-{i}"))
                        .pin(Some(x0 + q.x), Some(y0 + q.y), None, None)
                        .size(q.w, q.h)
                        .linear_gradient(135.0, [(0.0, c0), (1.0, c1)]),
                );
            }
            root = root.child(
                el().key("clean-frame-preview")
                    .pin(Some(x0), Some(y0), None, None)
                    .size((x1 - x0).max(1.0), (y1 - y0).max(1.0))
                    .radius((style.corner_radius as f32).min(12.0))
                    .border(1.0, p.stormlight.alpha(0.65)),
            );
        }
    }

    // Determine whether Select mode is currently targeting the crop region (vs a component).
    let active_region_handle = if session.active_tool == Tool::Select {
        match session.phase {
            SelectionPhase::Adjusting { handle, .. } => Some(handle),
            SelectionPhase::Selected if session.hovered_annotation().is_none() => {
                session.hovered_handle()
            }
            _ => None,
        }
    } else {
        None
    };

    // Crisp 1 px Stormlight selection frame on the active crop (1.5 px when targeting region).
    let crop_border_w = if active_region_handle.is_some() { 1.5 } else { 1.0 };
    root = root.child(
        el().key("crop-frame")
            .pin(Some(crop.x), Some(crop.y), None, None)
            .size(crop.w.max(1.0), crop.h.max(1.0))
            .border(crop_border_w, p.stormlight),
    );
    if multi {
        let active_num = session.extra_crops.len() + 1;
        root = root.child(
            row()
                .key("active-region-badge")
                .pin(Some(crop.x + 4.0), Some(crop.y + 4.0), None, None)
                .size(18.0, 18.0)
                .center()
                .radius(theme::RADIUS_KEYCAP)
                .fill(p.stormlight)
                .child(
                    text(format!("{active_num}"))
                        .font(theme::KEYCAP)
                        .color(p.on_stormlight),
                ),
        );
    }

    // 8 architectural handles when in Select mode.
    if session.active_tool == Tool::Select
        && matches!(
            session.phase,
            SelectionPhase::Selected | SelectionPhase::Adjusting { .. }
        )
    {
        let half = HANDLE_SIZE * 0.5;
        for (i, handle) in Handle::PERIMETER.iter().enumerate() {
            let c = handle.center(crop);
            let lit = active_region_handle == Some(*handle);
            root = root.child(
                el().key(format!("handle-{i}"))
                    .pin(Some(c.x - half), Some(c.y - half), None, None)
                    .size(HANDLE_SIZE, HANDLE_SIZE)
                    .radius(1.5)
                    .fill(if lit { p.stormlight } else { p.surface })
                    .border(1.0, p.stormlight),
            );
        }
    }

    // Tabular mono physical `W x H` dimension badge (+ multi/aspect/scale/clean-frame/region hints).
    let (out_w, out_h) = if multi && session.multi_layout == MultiLayout::Spatial {
        let phys = session.monitor.logical_to_physical(union);
        (phys.width.max(1), phys.height.max(1))
    } else {
        session.output_pixel_dims()
    };
    let badge_pos = place_dimension_badge(crop, BADGE_W + 96.0, BADGE_H, vw, vh);
    let mut label = format!("{out_w} × {out_h}");
    if multi {
        label.push_str(&format!(
            " · {} regions ({})",
            all_crops.len(),
            session.multi_layout.label()
        ));
    }
    if session.aspect_preset != AspectPreset::Free {
        label.push_str(&format!(" · {}", session.aspect_preset.label()));
    }
    if session.resize != ImageResize::Original {
        label.push_str(&format!(" · {}", session.resize.label()));
    } else if session.export_scale != ExportScale::Native {
        label.push_str(&format!(" · {}", session.export_scale.label()));
    }
    if session.clean_frame {
        label.push_str(" · FRAME");
    }
    if let Some((hex, _)) = &session.picked_color_feedback
        && session.active_tool == Tool::Eyedropper
    {
        label.push_str(&format!(" · Picked {hex}"));
    }
    if let Some(h) = active_region_handle {
        if h == Handle::Move {
            label.push_str(" · Region");
        } else {
            label.push_str(" · Resize");
        }
    }
    root = root.child(floating_shadow(
        row()
            .key("dim-badge")
            .pin(Some(badge_pos.x), Some(badge_pos.y), None, None)
            .h(BADGE_H)
            .px(8.0)
            .center()
            .radius(theme::RADIUS_CONTROL)
            .fill(p.surface)
            .border(1.0, p.border)
            .child(text(label).font(theme::MONO_READOUT).color(p.ink)),
        p,
    ));

    root
}

fn keycap(label: &'static str, p: Palette) -> El {
    row()
        .h(16.0)
        .px(4.0)
        .center()
        .radius(theme::RADIUS_KEYCAP)
        .fill(p.well)
        .border(1.0, p.border)
        .child(text(label).font(theme::KEYCAP).color(p.ink_muted))
}

fn tool_icon(tool: Tool) -> &'static Icon {
    match tool {
        Tool::Select => &theme::ICON_SELECT,
        Tool::Arrow => &theme::ICON_ARROW,
        Tool::Rect => &theme::ICON_RECT,
        Tool::Freehand => &theme::ICON_PEN,
        Tool::Highlighter => &theme::ICON_HIGHLIGHT,
        Tool::Redact => &theme::ICON_REDACT,
        Tool::Text => &theme::ICON_TEXT,
        Tool::Step => &theme::ICON_STEP,
        Tool::Spotlight => &theme::ICON_SPOTLIGHT,
        Tool::SmartErase => &theme::ICON_HEAL,
        Tool::Eyedropper => &theme::ICON_EYEDROPPER,
        Tool::Eraser => &theme::ICON_ERASE,
    }
}

fn tool_button(tool: Tool, active: bool, p: Palette) -> El {
    let fill = if active { p.active } else { p.surface };
    let border = if active { p.stormlight } else { p.surface };
    let fg = if active { p.stormlight } else { p.ink };
    row()
        .key(format!("tool-{}", tool.label()))
        .role("button")
        .label(tool.label())
        .help(tool.tooltip())
        .help_keys([tool.key_hint()])
        .h(28.0)
        .px(5.0)
        .gap(3.0)
        .center()
        .radius(theme::RADIUS_CONTROL)
        .fill(fill)
        .hover(p.raised)
        .border(1.0, border)
        .cursor(Cursor::Pointer)
        .on_press_tx(move |s: &mut OverlayState, tx| {
            tx.instant();
            s.commit_inline_text();
            if let Some(session) = &mut s.session {
                session.select_tool(tool);
            }
            s.sync_drawer_for_tool(tool);
        })
        .child(icon(tool_icon(tool), 14.0).color(fg))
        .child(text(tool.key_hint()).font(theme::KEYCAP).color(p.ink_muted))
}

#[allow(clippy::too_many_arguments)]
fn small_icon_btn(
    key: &'static str,
    label: &'static str,
    help: &'static str,
    help_keys: &[&'static str],
    ic: &'static Icon,
    active: bool,
    disabled: bool,
    p: Palette,
    on_press: impl Fn(&mut OverlayState, &mut Tx) + 'static,
) -> El {
    let fill = if active { p.active } else { p.surface };
    let border = if active { p.stormlight } else { p.surface };
    let fg = if disabled {
        p.separator
    } else if active {
        p.stormlight
    } else {
        p.ink
    };
    let mut btn = row()
        .key(key)
        .role("button")
        .label(label)
        .help(help)
        .size(28.0, 28.0)
        .center()
        .radius(theme::RADIUS_CONTROL)
        .fill(fill)
        .hover(if disabled { p.surface } else { p.raised })
        .border(1.0, border)
        .cursor(if disabled {
            Cursor::Default
        } else {
            Cursor::Pointer
        })
        .on_press_tx(on_press)
        .child(icon(ic, 14.0).color(fg));
    if !help_keys.is_empty() {
        btn = btn.help_keys(help_keys.iter().copied());
    }
    btn
}

#[allow(clippy::too_many_arguments)]
fn action_button(
    key: &'static str,
    ic: &'static Icon,
    label: &'static str,
    hint: &'static str,
    help: &'static str,
    help_keys: &[&'static str],
    primary: bool,
    p: Palette,
    on_press: impl Fn(&mut OverlayState, &mut Tx) + 'static,
) -> El {
    let bg = if primary { p.stormlight } else { p.surface };
    let hover = if primary { p.stormlight } else { p.raised };
    let fg = if primary { p.on_stormlight } else { p.ink };
    let mut btn = row()
        .key(key)
        .role("button")
        .label(label)
        .help(help)
        .h(26.0)
        .px(7.0)
        .gap(5.0)
        .center()
        .radius(theme::RADIUS_CONTROL)
        .fill(bg)
        .hover(hover)
        .cursor(Cursor::Pointer)
        .on_press_tx(on_press)
        .child(icon(ic, 13.0).color(fg))
        .child(text(label).font(theme::LABEL).color(fg));
    if !help_keys.is_empty() {
        btn = btn.help_keys(help_keys.iter().copied());
    }

    if primary {
        btn = btn.child(
            row()
                .h(16.0)
                .px(4.0)
                .center()
                .radius(theme::RADIUS_KEYCAP)
                .fill(Color {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.18,
                })
                .child(text(hint).font(theme::KEYCAP).color(fg)),
        );
    } else {
        btn = btn.child(keycap(hint, p));
    }
    btn
}

fn floating_toolbar(
    anchor: veil_core::geometry::ToolbarAnchor,
    state: &OverlayState,
    session: &SelectionSession,
    p: Palette,
) -> El {
    let mut tools_row = row()
        .key("toolbar-tools")
        .w_full()
        .h(32.0)
        .px(6.0)
        .gap(2.0)
        .center_y()
        .child(tool_button(
            Tool::Select,
            session.active_tool == Tool::Select,
            p,
        ));
    for tool in Tool::ALL_DRAW {
        tools_row = tools_row.child(tool_button(tool, session.active_tool == tool, p));
    }

    tools_row = tools_row
        .child(el().w(1.0).h(18.0).fill(p.separator))
        .child(small_icon_btn(
            "btn-multi",
            "Multi-region",
            "Add multiple capture regions (or Shift+drag)",
            &["M"],
            &theme::ICON_MULTI,
            session.multi_region_mode || session.region_count() > 1,
            false,
            p,
            |s, tx| {
                tx.instant();
                if let Some(sess) = &mut s.session {
                    sess.toggle_multi_region();
                }
            },
        ));

    if session.region_count() > 1 {
        let layout_label = session.multi_layout.label();
        tools_row = tools_row.child(
            row()
                .key("btn-multi-layout")
                .role("button")
                .label("Multi-region layout")
                .help("Cycle Spatial / Row / Column layout")
                .help_keys(["Tab"])
                .h(22.0)
                .px(5.0)
                .gap(4.0)
                .center()
                .radius(theme::RADIUS_CONTROL)
                .fill(p.well)
                .border(1.0, p.stormlight)
                .cursor(Cursor::Pointer)
                .on_press_tx(|s: &mut OverlayState, tx| {
                    tx.instant();
                    if let Some(sess) = &mut s.session {
                        sess.cycle_multi_layout();
                    }
                })
                .child(text(layout_label).font(theme::MONO_READOUT).color(p.stormlight))
                .child(keycap("Tab", p)),
        );
    }

    let layer_count = session.layers.len();
    tools_row = tools_row
        .child(small_icon_btn(
            "btn-undo",
            "Undo",
            "Undo last annotation",
            &["Ctrl", "Z"],
            &theme::ICON_UNDO,
            false,
            session.undo_stack.is_empty(),
            p,
            |s, tx| {
                tx.instant();
                if let Some(sess) = &mut s.session {
                    sess.undo();
                }
                s.sync_transform_preview();
                s.sync_image_layers();
                s.sync_redacts();
                s.sync_resize_edits();
            },
        ))
        .child(small_icon_btn(
            "btn-redo",
            "Redo",
            "Redo annotation",
            &["Ctrl", "Y"],
            &theme::ICON_REDO,
            false,
            session.redo_stack.is_empty(),
            p,
            |s, tx| {
                tx.instant();
                if let Some(sess) = &mut s.session {
                    sess.redo();
                }
                s.sync_transform_preview();
                s.sync_image_layers();
                s.sync_redacts();
                s.sync_resize_edits();
            },
        ))
        .child(
            row()
                .key("btn-layers")
                .role("button")
                .label("Layers")
                .help("Toggle ordered Layers panel")
                .help_keys(["Alt", "L"])
                .h(28.0)
                .px(6.0)
                .gap(4.0)
                .center()
                .radius(theme::RADIUS_CONTROL)
                .fill(if state.layers_panel_open {
                    p.active
                } else {
                    p.surface
                })
                .hover(p.raised)
                .border(
                    1.0,
                    if state.layers_panel_open {
                        p.stormlight
                    } else {
                        p.surface
                    },
                )
                .cursor(Cursor::Pointer)
                .on_press_tx(|s: &mut OverlayState, tx| {
                    tx.instant();
                    s.layers_panel_open = !s.layers_panel_open;
                })
                .child(icon(&theme::ICON_LAYERS, 14.0).color(if state.layers_panel_open {
                    p.stormlight
                } else {
                    p.ink
                }))
                .child(
                    text(format!("{layer_count}"))
                        .font(theme::KEYCAP)
                        .color(if state.layers_panel_open {
                            p.stormlight
                        } else {
                            p.ink_muted
                        }),
                ),
        )
        .child(small_icon_btn(
            "btn-scroll",
            "Scrolling Capture",
            "Capture long scrollable content inside region",
            &[],
            &theme::ICON_SCROLL,
            false,
            false,
            p,
            |s, tx| {
                tx.instant();
                if let Some(action) = s.session.as_ref().map(SelectionSession::confirm_scrolling) {
                    s.emit(action);
                }
            },
        ))
        .child(small_icon_btn(
            "btn-rec-video",
            "Record Video",
            "Record selected region as MP4 video",
            &["Ctrl", "R"],
            &theme::ICON_VIDEO,
            false,
            false,
            p,
            |s, tx| {
                tx.instant();
                if let Some(action) = s
                    .session
                    .as_ref()
                    .map(|sess| sess.confirm_record(RecordKind::Video))
                {
                    s.emit(action);
                }
            },
        ))
        .child(
            row()
                .key("btn-rec-gif")
                .role("button")
                .label("Record GIF")
                .help("Record selected region as animated GIF")
                .help_keys(["Ctrl", "G"])
                .h(22.0)
                .px(5.0)
                .center()
                .radius(theme::RADIUS_CONTROL)
                .fill(p.well)
                .hover(p.raised)
                .border(1.0, p.border)
                .cursor(Cursor::Pointer)
                .on_press_tx(|s: &mut OverlayState, tx| {
                    tx.instant();
                    if let Some(action) = s
                        .session
                        .as_ref()
                        .map(|sess| sess.confirm_record(RecordKind::Gif))
                    {
                        s.emit(action);
                    }
                })
                .child(text("GIF").font(theme::KEYCAP).color(p.ink)),
        );

    let mut style_row = row()
        .key("toolbar-actions")
        .w_full()
        .h(34.0)
        .px(6.0)
        .gap(4.0)
        .center_y();

    const COLOR_NAMES: [&str; 6] = [
        "Garnet Red",
        "Amber",
        "Yellow",
        "Verdigris Green",
        "Stormlight Blue",
        "Ink White",
    ];
    for (i, swatch) in PALETTE_6.iter().copied().enumerate() {
        let active = session.active_color == swatch;
        let name = COLOR_NAMES.get(i).copied().unwrap_or("Color");
        style_row = style_row.child(
            el().key(format!("color-{i}"))
                .role("button")
                .label(name)
                .help(format!("Color: {name}"))
                .size(16.0, 16.0)
                .radius(3.0)
                .fill(theme::rgba8_to_color(swatch))
                .border(
                    if active { 2.0 } else { 1.0 },
                    if active { p.stormlight } else { p.border },
                )
                .cursor(Cursor::Pointer)
                .on_press_tx(move |s: &mut OverlayState, tx| {
                    tx.instant();
                    if let Some(sess) = &mut s.session {
                        sess.set_color(swatch);
                    }
                }),
        );
    }

    let custom_active = !PALETTE_6.contains(&session.active_color);
    let custom_swatch = if custom_active {
        session.active_color
    } else {
        state.custom_color
    };
    style_row = style_row.child(
        row()
            .key("color-custom")
            .role("button")
            .label("Custom Color")
            .help("Open custom HSV & Hex color picker")
            .size(18.0, 16.0)
            .center()
            .radius(3.0)
            .fill(theme::rgba8_to_color(custom_swatch))
            .border(
                if custom_active || state.color_picker_open {
                    2.0
                } else {
                    1.0
                },
                if custom_active || state.color_picker_open {
                    p.stormlight
                } else {
                    p.border
                },
            )
            .cursor(Cursor::Pointer)
            .on_press_tx(|s: &mut OverlayState, tx| {
                tx.instant();
                if s.color_picker_open && !s.picker_target_clean_frame {
                    s.color_picker_open = false;
                } else {
                    s.open_color_picker(false);
                }
            })
            .child(
                text("+")
                    .font(theme::KEYCAP)
                    .color(theme::contrasting_ink(custom_swatch)),
            ),
    );

    style_row = style_row.child(el().w(1.0).h(16.0).fill(p.separator));
    const STROKE_TIPS: [&str; 3] = [
        "Small stroke (or scroll wheel)",
        "Medium stroke (or scroll wheel)",
        "Large stroke (or scroll wheel)",
    ];
    for (idx, (&preset, label)) in STROKE_PRESETS.iter().zip(["S", "M", "L"]).enumerate() {
        let active = (session.stroke_width - preset).abs() < 0.8;
        let tip = STROKE_TIPS.get(idx).copied().unwrap_or("Stroke width");
        style_row = style_row.child(
            row()
                .key(format!("stroke-{idx}"))
                .role("button")
                .label(format!("Stroke {label}"))
                .help(tip)
                .size(20.0, 20.0)
                .center()
                .radius(theme::RADIUS_CONTROL)
                .fill(if active { p.active } else { p.well })
                .border(1.0, if active { p.stormlight } else { p.border })
                .cursor(Cursor::Pointer)
                .on_press_tx(move |s: &mut OverlayState, tx| {
                    tx.instant();
                    if let Some(sess) = &mut s.session {
                        sess.set_stroke_width(preset);
                    }
                })
                .child(
                    text(label)
                        .font(theme::KEYCAP)
                        .color(if active { p.stormlight } else { p.ink_muted }),
                ),
        );
    }

    let xform_active = state.active_drawer == ToolbarDrawer::Transform
        || !session.transform.is_identity()
        || session.resize != ImageResize::Original;
    let frame_active =
        state.active_drawer == ToolbarDrawer::CleanFrame || session.clean_frame;

    style_row = style_row
        .child(el().w(1.0).h(16.0).fill(p.separator))
        .child(small_icon_btn(
            "btn-transform",
            "Photo Transform & Resize",
            "Rotate ([ / ]), flip, lock aspect, or resize output",
            &["]", "["],
            &theme::ICON_RESIZE,
            xform_active,
            false,
            p,
            |s, tx| {
                tx.instant();
                s.sync_resize_edits();
                s.active_drawer = if s.active_drawer == ToolbarDrawer::Transform {
                    ToolbarDrawer::None
                } else {
                    ToolbarDrawer::Transform
                };
            },
        ))
        .child(small_icon_btn(
            "btn-clean-frame",
            "Clean Frame",
            "Wrap screenshot in gradient/custom card with shadow",
            &["K"],
            &theme::ICON_FRAME,
            frame_active,
            false,
            p,
            |s, tx| {
                tx.instant();
                if s.active_drawer == ToolbarDrawer::CleanFrame {
                    s.active_drawer = ToolbarDrawer::None;
                } else {
                    s.active_drawer = ToolbarDrawer::CleanFrame;
                    if let Some(sess) = &mut s.session
                        && !sess.clean_frame
                    {
                        sess.toggle_clean_frame();
                    }
                }
            },
        ))
        .child(spacer());

    if session.detected_qr.is_some() {
        style_row = style_row.child(action_button(
            "btn-qr",
            &theme::ICON_QR,
            "QR",
            "Q",
            "Copy decoded QR code text",
            &["Q"],
            false,
            p,
            |s, tx| {
                tx.instant();
                if let Some(action) = s.session.as_ref().and_then(SelectionSession::confirm_qr) {
                    s.emit(action);
                }
            },
        ));
    }

    style_row = style_row
        .child(action_button(
            "btn-copy",
            &theme::ICON_COPY,
            "Copy",
            "Enter",
            "Copy screenshot to clipboard",
            &["Enter"],
            true,
            p,
            |s, tx| {
                tx.instant();
                s.commit_inline_text();
                if let Some(action) = s.session.as_ref().map(SelectionSession::confirm_copy) {
                    s.emit(action);
                }
            },
        ))
        .child(action_button(
            "btn-save",
            &theme::ICON_SAVE,
            "Save",
            "^S",
            "Save screenshot to file",
            &["Ctrl", "S"],
            false,
            p,
            |s, tx| {
                tx.instant();
                s.commit_inline_text();
                if let Some(action) = s.session.as_ref().map(SelectionSession::confirm_save) {
                    s.emit(action);
                }
            },
        ))
        .child(action_button(
            "btn-pin",
            &theme::ICON_PIN,
            "Pin",
            "^P",
            "Pin as floating always-on-top window",
            &["Ctrl", "P"],
            false,
            p,
            |s, tx| {
                tx.instant();
                s.commit_inline_text();
                if let Some(action) = s.session.as_ref().map(SelectionSession::confirm_pin) {
                    s.emit(action);
                }
            },
        ));

    if state.syl_enabled {
        style_row = style_row.child(action_button(
            "btn-syl",
            &theme::ICON_SYL,
            "Syl",
            "^I",
            "Send screenshot to Syl AI",
            &["Ctrl", "I"],
            false,
            p,
            |s, tx| {
                tx.instant();
                s.commit_inline_text();
                if let Some(action) = s.session.as_ref().map(SelectionSession::confirm_ask_syl) {
                    s.emit(action);
                }
            },
        ));
    }

    if state.ocr_enabled {
        style_row = style_row.child(action_button(
            "btn-ocr",
            &theme::ICON_OCR,
            "OCR",
            "^O",
            "Extract text offline & open OCR drawer",
            &["Ctrl", "O"],
            state.ocr_drawer_visible,
            p,
            |s, tx| {
                tx.instant();
                s.trigger_inline_ocr();
            },
        ));
    }

    if state.upload_enabled {
        style_row = style_row.child(action_button(
            "btn-upload",
            &theme::ICON_UPLOAD,
            "Up",
            "^U",
            "Upload screenshot and copy URL",
            &["Ctrl", "U"],
            false,
            p,
            |s, tx| {
                tx.instant();
                s.commit_inline_text();
                if let Some(action) = s.session.as_ref().map(SelectionSession::confirm_upload) {
                    s.emit(action);
                }
            },
        ));
    }

    style_row = style_row.child(
        row()
            .key("btn-cancel")
            .role("button")
            .label("Cancel")
            .help("Cancel capture")
            .help_keys(["Esc"])
            .size(26.0, 26.0)
            .center()
            .radius(theme::RADIUS_CONTROL)
            .fill(p.surface)
            .hover(p.raised)
            .cursor(Cursor::Pointer)
            .on_press_tx(|s: &mut OverlayState, tx| {
                tx.instant();
                s.emit(SessionAction::Cancel);
            })
            .child(icon(&theme::ICON_CLOSE, 13.0).color(p.ink_muted)),
    );

    let mut card = col()
        .key("action-bar")
        .pin(Some(anchor.x), Some(anchor.y), None, None)
        .py(3.0)
        .gap(2.0)
        .radius(theme::RADIUS_BAR)
        .fill(p.surface)
        .border(1.0, p.border)
        .child(tools_row)
        .child(el().w_full().h(1.0).fill(p.separator))
        .child(style_row);

    if let Some(drawer_row) = overlay_panels::contextual_drawer_row(state, session, p) {
        card = card
            .child(el().w_full().h(1.0).fill(p.separator))
            .child(drawer_row);
    }

    floating_shadow(card, p)
}

fn loupe_card(
    x: f32,
    y: f32,
    px: u32,
    py: u32,
    rgba: veil_core::Rgba8,
    pixels: &Pixels,
    p: Palette,
) -> El {
    let hex = rgba.to_hex();
    let coords = format!("X:{px} Y:{py}");
    floating_shadow(
        col()
            .key("loupe")
            .pin(Some(x), Some(y), None, None)
            .w(LOUPE_W)
            .padding(LOUPE_PAD)
            .gap(6.0)
            .radius(theme::RADIUS_BAR)
            .fill(p.surface)
            .border(1.0, p.border)
            .child(
                el().key("loupe-grid")
                    .size(LOUPE_IMG_PT, LOUPE_IMG_PT)
                    .radius(theme::RADIUS_KEYCAP)
                    .border(1.0, p.border)
                    .pixels_fit(pixels, SurfaceFit::Fill)
                    .image_filter(ImageFilter::Nearest)
                    .child(
                        el().key("loupe-reticle")
                            .pin(
                                Some(LOUPE_CELL_PT * 5.0),
                                Some(LOUPE_CELL_PT * 5.0),
                                None,
                                None,
                            )
                            .size(LOUPE_CELL_PT, LOUPE_CELL_PT)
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

pub fn on_key(state: &mut OverlayState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if let Some(redirect) = state.on_key_redirect.clone()
        && redirect(ev)
    {
        return true;
    }
    on_key_direct(state, ev, tx)
}

/// Handle a keyboard event directly on `state` (used both normally and when another monitor's
/// overlay redirects a key event to the active/selected monitor).
pub fn on_key_direct(state: &mut OverlayState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(session) = &mut state.session else {
        return false;
    };
    session.shift_held = ev.mods.shift;
    session.alt_held = ev.mods.alt;
    tx.instant();

    if state.color_picker_open && ev.key == Key::Escape {
        state.color_picker_open = false;
        return true;
    }
    if state.ditox_picker_open && ev.key == Key::Escape {
        state.ditox_picker_open = false;
        return true;
    }
    if state.ocr_drawer_visible && ev.key == Key::Escape {
        state.ocr_drawer_visible = false;
        return true;
    }

    // While inline text input is active: Esc cancels cleanly, Enter commits, and export commands
    // (`Ctrl+C/S/P/O/U/I`) commit the typed text before executing so nothing is ever lost.
    if session.editing_text_pos.is_some() {
        match &ev.key {
            Key::Escape => {
                session.editing_text_pos = None;
                session.editing_text_index = None;
                state.text_edit = TextEdit::new("");
                return true;
            }
            Key::Enter if !ev.mods.shift => {
                state.commit_inline_text();
                return true;
            }
            Key::Command('c' | 's' | 'p' | 'o' | 'u' | 'i') => {
                state.commit_inline_text();
            }
            _ => return false,
        }
    }
    let step = if ev.mods.shift { 10.0 } else { 1.0 };
    match &ev.key {
        Key::Escape => {
            let action = {
                let Some(sess) = &mut state.session else {
                    return false;
                };
                let act = sess.on_escape();
                let t = sess.active_tool;
                state.sync_drawer_for_tool(t);
                act
            };
            state.sync_transform_preview();
            state.sync_image_layers();
            state.notify_selection_state();
            state.sync_redacts();
            state.sync_resize_edits();
            if let Some(act) = action {
                state.emit(act);
            }
            true
        }
        Key::Enter => {
            if let Some(sess) = &state.session {
                let action = sess.confirm_copy();
                state.emit(action);
            }
            true
        }
        Key::Command('c') if ev.mods.shift => {
            if state.ocr_enabled {
                state.trigger_inline_ocr();
                true
            } else {
                false
            }
        }
        Key::Command('c') => {
            if let Some(sess) = &state.session {
                let action = sess.confirm_copy();
                state.emit(action);
            }
            true
        }
        Key::Command('v' | 'V') if ev.mods.shift => {
            if state
                .session
                .as_ref()
                .is_some_and(|s| s.crop.is_some())
            {
                if state.ditox_picker_open {
                    state.ditox_picker_open = false;
                } else {
                    state.open_ditox_picker();
                }
                true
            } else {
                false
            }
        }
        Key::Command('v' | 'V') => state.paste_from_clipboard(),
        Key::Command('s') => {
            if let Some(sess) = &state.session {
                let action = sess.confirm_save();
                state.emit(action);
            }
            true
        }
        Key::Command('p') => {
            if let Some(sess) = &state.session {
                let action = sess.confirm_pin();
                state.emit(action);
            }
            true
        }
        Key::Command('o') if state.ocr_enabled => {
            state.trigger_inline_ocr();
            true
        }
        Key::Command('u') if state.upload_enabled => {
            if let Some(sess) = &state.session {
                let action = sess.confirm_upload();
                state.emit(action);
            }
            true
        }
        Key::Command('i') if state.syl_enabled => {
            if let Some(sess) = &state.session {
                let action = sess.confirm_ask_syl();
                state.emit(action);
            }
            true
        }
        Key::Command('z') if ev.mods.shift => {
            let changed = state.session.as_mut().is_some_and(SelectionSession::redo);
            state.sync_transform_preview();
            state.sync_image_layers();
            state.sync_redacts();
            state.sync_resize_edits();
            changed
        }
        Key::Command('z') => {
            let changed = state.session.as_mut().is_some_and(SelectionSession::undo);
            state.sync_transform_preview();
            state.sync_image_layers();
            state.sync_redacts();
            state.sync_resize_edits();
            changed
        }
        Key::Command('y') => {
            let changed = state.session.as_mut().is_some_and(SelectionSession::redo);
            state.sync_transform_preview();
            state.sync_image_layers();
            state.sync_redacts();
            state.sync_resize_edits();
            changed
        }
        Key::Command('d') => {
            let duplicated = state
                .session
                .as_mut()
                .is_some_and(SelectionSession::duplicate_selected_annotation);
            if duplicated {
                state.sync_image_layers();
                state.sync_redacts();
            }
            duplicated
        }
        Key::Command('r') => {
            if let Some(sess) = &state.session {
                let action = sess.confirm_record(RecordKind::Video);
                state.emit(action);
            }
            true
        }
        Key::Command('g') => {
            if let Some(sess) = &state.session {
                let action = sess.confirm_record(RecordKind::Gif);
                state.emit(action);
            }
            true
        }
        Key::Tab => {
            let Some(sess) = &mut state.session else {
                return false;
            };
            if sess.toggle_selected_style() {
                state.sync_redacts();
                true
            } else if sess.active_tool == Tool::Redact {
                sess.toggle_redact_mode();
                true
            } else if sess.active_tool == Tool::Rect {
                sess.toggle_rect_filled();
                true
            } else if sess.active_tool == Tool::Text {
                sess.toggle_text_bg();
                true
            } else if sess.region_count() > 1 {
                sess.cycle_multi_layout();
                true
            } else {
                false
            }
        }
        Key::Delete | Key::Backspace => {
            let removed = state
                .session
                .as_mut()
                .is_some_and(SelectionSession::delete_selected_annotation);
            state.sync_image_layers();
            state.sync_redacts();
            removed
        }
        Key::Left => {
            let moved = state
                .session
                .as_mut()
                .is_some_and(|sess| sess.nudge(-step, 0.0));
            state.sync_redacts();
            moved
        }
        Key::Right => {
            let moved = state
                .session
                .as_mut()
                .is_some_and(|sess| sess.nudge(step, 0.0));
            state.sync_redacts();
            moved
        }
        Key::Up => {
            let moved = state
                .session
                .as_mut()
                .is_some_and(|sess| sess.nudge(0.0, -step));
            state.sync_redacts();
            moved
        }
        Key::Down => {
            let moved = state
                .session
                .as_mut()
                .is_some_and(|sess| sess.nudge(0.0, step));
            state.sync_redacts();
            moved
        }
        Key::Text(ch) if (ev.mods.cmd || ev.mods.ctrl) && !ev.mods.alt => match ch.as_str() {
            "]" => {
                let changed = state
                    .session
                    .as_mut()
                    .is_some_and(SelectionSession::bring_selected_forward);
                state.sync_redacts();
                changed
            }
            "[" => {
                let changed = state
                    .session
                    .as_mut()
                    .is_some_and(SelectionSession::send_selected_backward);
                state.sync_redacts();
                changed
            }
            _ => false,
        },
        Key::Text(ch) if ev.mods.alt && !ev.mods.cmd && !ev.mods.ctrl => match ch.as_str() {
            "l" | "L" => {
                state.layers_panel_open = !state.layers_panel_open;
                true
            }
            "d" | "D" if state.session.as_ref().is_some_and(|s| s.crop.is_some()) => {
                if state.ditox_picker_open {
                    state.ditox_picker_open = false;
                } else {
                    state.open_ditox_picker();
                }
                true
            }
            "0" => {
                let changed = if let Some(sess) = &mut state.session {
                    let c = sess.reset_transforms();
                    sess.set_resize_percent(100);
                    c
                } else {
                    false
                };
                state.sync_transform_preview();
                state.sync_redacts();
                state.sync_resize_edits();
                changed
            }
            _ => false,
        },
        Key::Text(ch)
            if ev.mods.shift
                && !ev.mods.cmd
                && !ev.mods.ctrl
                && !ev.mods.alt
                && matches!(ch.as_str(), "h" | "H" | "v" | "V")
                && state
                    .session
                    .as_ref()
                    .is_some_and(|s| s.crop.is_some()) =>
        {
            let op = if ch.eq_ignore_ascii_case("h") {
                TransformOp::FlipH
            } else {
                TransformOp::FlipV
            };
            let ok = state
                .session
                .as_mut()
                .is_some_and(|s| s.apply_transform(op));
            if ok {
                state.sync_transform_preview();
                state.sync_redacts();
            }
            ok
        }
        Key::Text(ch) if !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt => {
            match ch.as_str() {
                " " => {
                    if let Some(sess) = &mut state.session {
                        sess.toggle_window_snap();
                    }
                    true
                }
                "]" => {
                    let ok = state
                        .session
                        .as_mut()
                        .is_some_and(|s| s.apply_transform(TransformOp::RotateCw));
                    if ok {
                        state.sync_transform_preview();
                        state.sync_redacts();
                        state.sync_resize_edits();
                    }
                    ok
                }
                "[" => {
                    let ok = state
                        .session
                        .as_mut()
                        .is_some_and(|s| s.apply_transform(TransformOp::RotateCcw));
                    if ok {
                        state.sync_transform_preview();
                        state.sync_redacts();
                        state.sync_resize_edits();
                    }
                    ok
                }
                "f" | "F" => {
                    if let Some(sess) = &mut state.session {
                        sess.select_fullscreen();
                    }
                    state.scan_qr_in_crop();
                    state.sync_resize_edits();
                    state.notify_selection_state();
                    true
                }
                "m" | "M" => {
                    if let Some(sess) = &mut state.session {
                        sess.toggle_multi_region();
                    }
                    true
                }
                "g" | "G" => {
                    if let Some(sess) = &mut state.session {
                        sess.cycle_aspect_preset();
                    }
                    state.sync_resize_edits();
                    true
                }
                "x" | "X" => {
                    if let Some(sess) = &mut state.session {
                        sess.cycle_export_scale();
                    }
                    state.sync_resize_edits();
                    true
                }
                "u" | "U" => {
                    if let Some(sess) = &mut state.session {
                        sess.toggle_ruler();
                    }
                    true
                }
                "l" | "L" => {
                    if let Some(rect) = state.last_region_hint {
                        if let Some(sess) = &mut state.session {
                            sess.select_physical_region(rect);
                        }
                        state.scan_qr_in_crop();
                        state.sync_resize_edits();
                        state.notify_selection_state();
                        true
                    } else {
                        false
                    }
                }
                "q" | "Q" => {
                    if let Some(action) = state.session.as_ref().and_then(SelectionSession::confirm_qr) {
                        state.emit(action);
                        true
                    } else {
                        false
                    }
                }
                "c" | "C" => {
                    if let Some(action) = state
                        .session
                        .as_ref()
                        .and_then(SelectionSession::pick_hex_under_cursor)
                    {
                        state.emit(action);
                        true
                    } else {
                        false
                    }
                }
                "v" | "V" => {
                    if let Some(sess) = &mut state.session {
                        sess.select_tool(Tool::Select);
                    }
                    state.sync_drawer_for_tool(Tool::Select);
                    true
                }
                "1" | "a" | "A" => {
                    if let Some(sess) = &mut state.session {
                        sess.select_tool(Tool::Arrow);
                    }
                    state.sync_drawer_for_tool(Tool::Arrow);
                    true
                }
                "2" | "r" | "R" => {
                    if let Some(sess) = &mut state.session {
                        sess.select_tool(Tool::Rect);
                    }
                    state.sync_drawer_for_tool(Tool::Rect);
                    true
                }
                "3" | "d" | "D" => {
                    if let Some(sess) = &mut state.session {
                        sess.select_tool(Tool::Freehand);
                    }
                    state.sync_drawer_for_tool(Tool::Freehand);
                    true
                }
                "4" | "h" | "H" => {
                    if let Some(sess) = &mut state.session {
                        sess.select_tool(Tool::Highlighter);
                    }
                    state.sync_drawer_for_tool(Tool::Highlighter);
                    true
                }
                "5" | "b" | "B" => {
                    if let Some(sess) = &mut state.session {
                        sess.select_tool(Tool::Redact);
                    }
                    state.sync_drawer_for_tool(Tool::Redact);
                    true
                }
                "6" | "t" | "T" => {
                    if let Some(sess) = &mut state.session {
                        sess.select_tool(Tool::Text);
                    }
                    state.sync_drawer_for_tool(Tool::Text);
                    true
                }
                "7" | "n" | "N" => {
                    if let Some(sess) = &mut state.session {
                        sess.select_tool(Tool::Step);
                    }
                    state.sync_drawer_for_tool(Tool::Step);
                    true
                }
                "8" | "s" | "S" => {
                    if let Some(sess) = &mut state.session {
                        sess.select_tool(Tool::Spotlight);
                    }
                    state.sync_drawer_for_tool(Tool::Spotlight);
                    true
                }
                "9" | "w" | "W" => {
                    if let Some(sess) = &mut state.session {
                        sess.select_tool(Tool::SmartErase);
                    }
                    state.sync_drawer_for_tool(Tool::SmartErase);
                    true
                }
                "i" | "I" => {
                    if let Some(sess) = &mut state.session {
                        sess.select_tool(Tool::Eyedropper);
                    }
                    state.sync_drawer_for_tool(Tool::Eyedropper);
                    state.refresh_loupe();
                    true
                }
                "0" | "e" | "E" => {
                    if let Some(sess) = &mut state.session {
                        sess.select_tool(Tool::Eraser);
                    }
                    state.sync_drawer_for_tool(Tool::Eraser);
                    true
                }
                "k" | "K" => {
                    if let Some(sess) = &mut state.session {
                        sess.toggle_clean_frame();
                    }
                    true
                }
                _ => false,
            }
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use rune::{Env, Mods, Runtime};
    use veil_core::{LogicalRect, MonitorTransform, PhysicalRect};

    use super::*;
    use crate::fixture;

    fn make_runtime() -> Runtime<OverlayState> {
        let mut state = OverlayState::default();
        let frame = Arc::new(fixture::synthetic_desktop(1280, 720));
        let monitor = MonitorGeometry {
            display_id: 1,
            name: "DP-1".into(),
            logical: LogicalRect {
                x: 0,
                y: 0,
                width: 1280,
                height: 720,
            },
            physical_width: 1280,
            physical_height: 720,
            scale: 1.0,
            transform: MonitorTransform::Normal,
            focused: true,
        };
        state.load_capture(monitor, frame, fixture::mock_windows(), &Config::default(), None);
        let mut rt = Runtime::new(
            state,
            view,
            (1280.0, 720.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        rt.on_key = Some(on_key);
        rt.frame(0.0);
        rt
    }

    #[test]
    fn headless_full_annotation_workflow_undo_redo_and_copy() {
        let mut rt = make_runtime();
        assert!(rt.find("veil-full").is_some());

        // Drag region (120, 100) -> (720, 500)
        rt.pointer_move(120.0, 100.0);
        rt.frame(0.0);
        assert!(rt.find("loupe").is_some());

        rt.pointer_down(120.0, 100.0);
        rt.pointer_move(720.0, 500.0);
        rt.pointer_up(720.0, 500.0);
        rt.frame(0.0);
        assert!(rt.find("action-bar").is_some());

        // Key `1` -> Arrow drag
        rt.key(KeyEvent {
            key: Key::Text("1".into()),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        rt.pointer_down(200.0, 200.0);
        rt.pointer_move(380.0, 260.0);
        rt.pointer_up(380.0, 260.0);
        rt.frame(0.0);
        assert_eq!(rt.state.session.as_ref().unwrap().layers.len(), 1);

        // Key `5` -> Redact drag + Tab toggles Blur
        rt.key(KeyEvent {
            key: Key::Text("5".into()),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        rt.pointer_down(240.0, 300.0);
        rt.pointer_move(400.0, 360.0);
        rt.pointer_up(400.0, 360.0);
        rt.frame(0.0);
        assert_eq!(rt.state.session.as_ref().unwrap().layers.len(), 2);
        assert!(rt.state.rendered_redact_rev >= 1);

        // Key `7` -> Step 1
        rt.key(KeyEvent {
            key: Key::Text("7".into()),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        rt.pointer_down(480.0, 220.0);
        rt.pointer_up(480.0, 220.0);
        rt.frame(0.0);
        assert_eq!(rt.state.session.as_ref().unwrap().layers.len(), 3);

        // Ctrl+Z undoes Step, Ctrl+Shift+Z redoes it
        rt.key(KeyEvent {
            key: Key::Command('z'),
            mods: Mods {
                cmd: true,
                ctrl: true,
                ..Mods::default()
            },
        });
        rt.frame(0.0);
        assert_eq!(rt.state.session.as_ref().unwrap().layers.len(), 2);
        rt.key(KeyEvent {
            key: Key::Command('z'),
            mods: Mods {
                cmd: true,
                ctrl: true,
                shift: true,
                ..Mods::default()
            },
        });
        rt.frame(0.0);
        assert_eq!(rt.state.session.as_ref().unwrap().layers.len(), 3);

        // Toggle Clean Frame (`K`) & confirm Copy (`Enter`)
        rt.key(KeyEvent {
            key: Key::Text("k".into()),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.0);
        let Some(SessionAction::CopyPng(doc)) = &rt.state.last_action else {
            panic!("expected CopyPng document");
        };
        assert_eq!(doc.crop, PhysicalRect::new(120, 100, 600, 400));
        assert_eq!(doc.layers.len(), 3);
        assert!(doc.clean_frame);
    }

    #[test]
    fn headless_two_step_escape_and_pin_shortcut() {
        let mut rt = make_runtime();
        rt.key(KeyEvent {
            key: Key::Text("f".into()),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        rt.key(KeyEvent {
            key: Key::Command('p'),
            mods: Mods {
                cmd: true,
                ctrl: true,
                ..Mods::default()
            },
        });
        rt.frame(0.0);
        assert!(matches!(rt.state.last_action, Some(SessionAction::Pin(_))));

        // 1st Esc clears selection; 2nd Esc closes
        rt.state.last_action = None;
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert!(rt.state.last_action.is_none());
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert!(matches!(rt.state.last_action, Some(SessionAction::Cancel)));
    }

    #[test]
    fn multi_monitor_selection_redirects_keys_to_selected_display() {
        // Simulate Display 2 starting with focus, user dragging a selection on Display 1,
        // and Enter arriving at Display 2's overlay: key must redirect to Display 1 so
        // Display 1's selected region (not Display 2's fullscreen) is exported.
        let mut rt_dp1 = make_runtime();
        let mut rt_dp2 = make_runtime();
        let redirected = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let redirected_flag = redirected.clone();
        let sel_active = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let sel_flag = sel_active.clone();

        rt_dp1.state.on_selection_change = Some(Arc::new(move |has| {
            sel_flag.store(has, std::sync::atomic::Ordering::SeqCst);
        }));
        let sel_check = sel_active.clone();
        rt_dp2.state.on_key_redirect = Some(Arc::new(move |_ev| {
            if sel_check.load(std::sync::atomic::Ordering::SeqCst) {
                redirected_flag.store(true, std::sync::atomic::Ordering::SeqCst);
                true
            } else {
                false
            }
        }));

        // User drags region (80, 60) -> (480, 360) on Display 1.
        rt_dp1.pointer_down(80.0, 60.0);
        rt_dp1.pointer_move(480.0, 360.0);
        rt_dp1.pointer_up(480.0, 360.0);
        rt_dp1.frame(0.0);
        assert!(sel_active.load(std::sync::atomic::Ordering::SeqCst));

        // Enter arrives at Display 2 (which originally held focus): must redirect, never export DP-2!
        let enter = KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        };
        rt_dp2.key(enter.clone());
        rt_dp2.frame(0.0);
        assert!(redirected.load(std::sync::atomic::Ordering::SeqCst));
        assert!(
            rt_dp2.state.last_action.is_none(),
            "unselected Display 2 must not export its own frame"
        );

        // Redirected Enter delivered directly to Display 1 exports Display 1's exact crop.
        rt_dp1.key(enter);
        rt_dp1.frame(0.0);
        let Some(SessionAction::CopyPng(doc)) = &rt_dp1.state.last_action else {
            panic!("expected Display 1 CopyPng document");
        };
        assert_eq!(doc.crop, PhysicalRect::new(80, 60, 400, 300));
    }

    #[test]
    fn selected_hover_skips_commits_and_redact_uses_local_patch() {
        let mut rt = make_runtime();
        // Select a region.
        rt.pointer_down(120.0, 100.0);
        rt.pointer_move(720.0, 500.0);
        rt.pointer_up(720.0, 500.0);
        rt.frame(0.0);
        assert!(rt.find("action-bar").is_some());

        // Hovering inside the selected region (without crossing handles) must use `live_only`
        // and produce 0 extra commits.
        let live_before = rt.live_only_events();
        rt.pointer_move(300.0, 260.0);
        rt.frame(0.0);
        rt.pointer_move(320.0, 270.0);
        rt.frame(0.0);
        assert!(
            rt.live_only_events() > live_before,
            "expected no-op hover in Selected mode to skip commits via live_only"
        );

        // Adding a Redact annotation bakes a tight local patch without re-uploading screen_pixels.
        rt.key(KeyEvent {
            key: Key::Text("5".into()),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        rt.pointer_down(200.0, 200.0);
        rt.pointer_move(360.0, 280.0);
        rt.pointer_up(360.0, 280.0);
        rt.frame(0.0);
        assert_eq!(rt.state.redact_patches.len(), 1);
        assert!(rt.find("redact-patch-0").is_some());
    }

    #[test]
    fn select_mode_shows_component_hover_and_selection_outlines_and_toolbar_buttons() {
        let mut rt = make_runtime();
        // Select a region.
        rt.pointer_down(100.0, 80.0);
        rt.pointer_move(760.0, 520.0);
        rt.pointer_up(760.0, 520.0);
        rt.frame(0.0);

        // Draw an Arrow (`1`) from (220, 200) -> (380, 200).
        rt.key(KeyEvent {
            key: Key::Text("1".into()),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        rt.pointer_down(220.0, 200.0);
        rt.pointer_move(380.0, 200.0);
        rt.pointer_up(380.0, 200.0);
        rt.frame(0.0);

        // Switch to Select mode (`V`).
        rt.key(KeyEvent {
            key: Key::Text("v".into()),
            mods: Mods::default(),
        });
        rt.frame(0.0);

        // Hover directly over the arrow -> dashed hover outline + tag appear.
        rt.pointer_move(300.0, 200.0);
        rt.frame(0.0);
        assert!(
            rt.find("ann-hover-outline").is_some(),
            "hovering component in Select mode must render hover outline"
        );
        assert!(rt.find("ann-hover-tag").is_some());

        // Move off the arrow into empty crop area -> hover outline clears.
        rt.pointer_move(520.0, 380.0);
        rt.frame(0.0);
        assert!(rt.find("ann-hover-outline").is_none());

        // Click and drag the arrow -> solid selection outline + 4 corner anchors appear.
        rt.pointer_down(300.0, 200.0);
        rt.pointer_move(340.0, 230.0);
        rt.frame(0.0);
        assert!(rt.find("ann-selected-outline").is_some());
        assert!(rt.find("ann-sel-corner-0").is_some());
        assert!(rt.find("ann-selected-tag").is_some());
        rt.pointer_up(340.0, 230.0);
        rt.frame(0.0);
        assert!(rt.find("ann-selected-outline").is_some());

        // All tools + key actions present in the floating toolbar and zero live_only warnings.
        assert!(rt.find("tool-Select").is_some());
        assert!(rt.find("tool-Pen").is_some());
        assert!(rt.find("tool-Highlight").is_some());
        assert!(rt.find("tool-Heal").is_some());
        assert!(rt.find("tool-Eraser").is_some());
        assert!(rt.find("btn-copy").is_some());
        assert!(rt.live_only_warnings().is_empty());
    }

    #[test]
    fn overlapping_smart_erase_composites_and_canvas_eraser_swipes_atomically() {
        let mut rt = make_runtime();
        // Select a region.
        rt.pointer_down(80.0, 60.0);
        rt.pointer_move(820.0, 540.0);
        rt.pointer_up(820.0, 540.0);
        rt.frame(0.0);

        // 1. Draw two overlapping SmartErase (`9`) rects -> merged into ONE composited GPU patch.
        rt.key(KeyEvent {
            key: Key::Text("9".into()),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        rt.pointer_down(180.0, 180.0);
        rt.pointer_move(320.0, 260.0);
        rt.pointer_up(320.0, 260.0);
        rt.frame(0.0);
        assert_eq!(rt.state.redact_patches.len(), 1);

        rt.pointer_down(260.0, 210.0);
        rt.pointer_move(400.0, 290.0);
        rt.pointer_up(400.0, 290.0);
        rt.frame(0.0);
        assert_eq!(
            rt.state.redact_patches.len(),
            1,
            "overlapping SmartErase annotations must composite into one unified patch"
        );

        // 2. Draw an Arrow (`1`) and a Rect (`2`) on the canvas.
        rt.key(KeyEvent {
            key: Key::Text("1".into()),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        rt.pointer_down(480.0, 180.0);
        rt.pointer_move(600.0, 180.0);
        rt.pointer_up(600.0, 180.0);
        rt.frame(0.0);

        rt.key(KeyEvent {
            key: Key::Text("2".into()),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        rt.pointer_down(500.0, 260.0);
        rt.pointer_move(620.0, 340.0);
        rt.pointer_up(620.0, 340.0);
        rt.frame(0.0);
        assert_eq!(rt.state.session.as_ref().unwrap().layers.len(), 4);

        // 3. Switch to Canvas Eraser (`E`), hover Arrow -> red hover outline appears.
        rt.key(KeyEvent {
            key: Key::Text("e".into()),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        rt.pointer_move(540.0, 180.0);
        rt.frame(0.0);
        assert!(rt.find("ann-erase-hover").is_some());
        assert!(rt.find("ann-erase-tag").is_some());

        // 4. Swipe across BOTH the Arrow (y=180) and the Rect border (y=260).
        rt.pointer_down(540.0, 180.0);
        rt.pointer_move(540.0, 260.0);
        rt.frame(0.0);
        // Live preview shows both pending deletions before release, layers still intact.
        assert!(rt.find("ann-erase-pending-2").is_some());
        assert!(rt.find("ann-erase-pending-3").is_some());
        assert_eq!(rt.state.session.as_ref().unwrap().layers.len(), 4);

        // Release -> both erased atomically.
        rt.pointer_up(540.0, 260.0);
        rt.frame(0.0);
        assert_eq!(rt.state.session.as_ref().unwrap().layers.len(), 2);

        // Single Ctrl+Z restores BOTH erased components at once!
        rt.key(KeyEvent {
            key: Key::Command('z'),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert_eq!(rt.state.session.as_ref().unwrap().layers.len(), 4);
        assert!(rt.live_only_warnings().is_empty());
    }

    #[test]
    fn select_mode_resizes_annotations_reedits_text_duplicates_and_nudges() {
        let mut rt = make_runtime();
        // Select a region.
        rt.pointer_down(80.0, 60.0);
        rt.pointer_move(820.0, 540.0);
        rt.pointer_up(820.0, 540.0);
        rt.frame(0.0);

        // 1. Draw a Rect (200, 160) -> (320, 240).
        rt.key(KeyEvent {
            key: Key::Text("2".into()),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        rt.pointer_down(200.0, 160.0);
        rt.pointer_move(320.0, 240.0);
        rt.pointer_up(320.0, 240.0);
        rt.frame(0.0);

        // 2. Switch to Select (`V`), click the Rect border to select it.
        rt.key(KeyEvent {
            key: Key::Text("v".into()),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        rt.pointer_down(200.0, 200.0);
        rt.pointer_up(200.0, 200.0);
        rt.frame(0.0);
        assert_eq!(rt.state.session.as_ref().unwrap().selected_annotation, Some(0));

        // Drag bottom-right handle (320, 240) -> (420, 300) to resize the existing Rect!
        rt.pointer_down(320.0, 240.0);
        rt.pointer_move(420.0, 300.0);
        rt.pointer_up(420.0, 300.0);
        rt.frame(0.0);
        match &rt.state.session.as_ref().unwrap().layers[0].annotation {
            Annotation::Rect { rect, .. } => {
                assert!((rect.w - 220.0).abs() < 1.5 && (rect.h - 140.0).abs() < 1.5, "{rect:?}");
            }
            other => panic!("expected resized Rect, got {other:?}"),
        }

        // Tab toggles filled style on the selected Rect (`Outline` -> `Tinted`).
        rt.key(KeyEvent {
            key: Key::Tab,
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert!(matches!(
            rt.state.session.as_ref().unwrap().layers[0].annotation,
            Annotation::Rect {
                fill: FillStyle::Tinted,
                ..
            }
        ));

        // Arrow key nudges the selected Rect (not the crop!).
        let crop_before = rt.state.session.as_ref().unwrap().crop;
        rt.key(KeyEvent {
            key: Key::Right,
            mods: Mods {
                shift: true,
                ..Mods::default()
            },
        });
        rt.frame(0.0);
        assert_eq!(rt.state.session.as_ref().unwrap().crop, crop_before);
        match &rt.state.session.as_ref().unwrap().layers[0].annotation {
            Annotation::Rect { rect, .. } => assert!((rect.x - 210.0).abs() < 1.0),
            _ => unreachable!(),
        }

        // Ctrl+D duplicates the selected Rect.
        rt.key(KeyEvent {
            key: Key::Command('d'),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert_eq!(rt.state.session.as_ref().unwrap().layers.len(), 2);

        // 3. Place Text ("Before"), commit by switching tool (must NOT lose text!), then re-edit in-place.
        rt.key(KeyEvent {
            key: Key::Text("6".into()),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        rt.pointer_down(500.0, 200.0);
        rt.pointer_up(500.0, 200.0);
        rt.frame(0.0);
        rt.state.text_edit = TextEdit::new("Before");
        // Clicking Select tool button commits inline text before switching.
        rt.state.commit_inline_text();
        rt.state.session.as_mut().unwrap().select_tool(Tool::Select);
        rt.frame(0.0);
        assert_eq!(rt.state.session.as_ref().unwrap().layers.len(), 3);

        // Re-edit existing Text via `try_begin_edit_text_at` (invoked by double-click).
        let existing = rt
            .state
            .session
            .as_mut()
            .unwrap()
            .try_begin_edit_text_at(Pt::new(515.0, 210.0))
            .expect("double-click hit on existing text");
        assert_eq!(existing, "Before");
        rt.state.text_edit = TextEdit::new("After");
        rt.state.commit_inline_text();
        rt.frame(0.0);
        assert_eq!(rt.state.session.as_ref().unwrap().layers.len(), 3);
        assert!(matches!(
            &rt.state.session.as_ref().unwrap().layers[2].annotation,
            Annotation::Text { text, .. } if text == "After"
        ));

        // 4. Esc during active Drawing reverts cleanly without adding a stale annotation.
        rt.key(KeyEvent {
            key: Key::Text("1".into()),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        rt.pointer_down(200.0, 350.0);
        rt.pointer_move(360.0, 350.0);
        rt.frame(0.0);
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert_eq!(rt.state.session.as_ref().unwrap().phase, SelectionPhase::Selected);
        assert_eq!(rt.state.session.as_ref().unwrap().layers.len(), 3);
        assert!(rt.live_only_warnings().is_empty());
    }

    #[test]
    fn bench_stroke_area_cache_accelerates_vector_rebuild() {
        let mut rt = make_runtime();
        let session = rt.state.session.as_mut().unwrap();
        let crop = RectF::new(40.0, 40.0, 1100.0, 620.0);
        session.crop = Some(crop);
        session.phase = SelectionPhase::Selected;

        // Populate 20 rich 80-point Freehand & Highlighter strokes.
        for s in 0..20usize {
            let y0 = 70.0 + (s as f32) * 26.0;
            let pts: Vec<Pt> = (0..80)
                .map(|i| {
                    let x = 80.0 + (i as f32) * 11.0;
                    let y = y0 + ((i as f32) * 0.25 + s as f32).sin() * 9.0;
                    Pt::new(x, y)
                })
                .collect();
            if s % 2 == 0 {
                session.push_annotation(Annotation::Freehand {
                    points: pts,
                    color: PALETTE_6[s % PALETTE_6.len()],
                    width: 3.5,
                    opacity: 1.0,
                });
            } else {
                session.push_annotation(Annotation::Highlighter {
                    points: pts,
                    color: PALETTE_6[2],
                    width: 16.0,
                    opacity: 0.34,
                });
            }
        }
        let session = rt.state.session.as_ref().unwrap();
        let cache = Mutex::new(StrokeAreaCache::default());
        // Warm cache once (1st frame).
        let _ = build_vector_shape(session, crop, &cache);

        const FRAMES: usize = 60;
        let t_uncached = std::time::Instant::now();
        for _ in 0..FRAMES {
            let mut sh = Shape::new();
            for layer in &session.layers {
                sh = push_annotation_shape(sh, &layer.annotation, crop, true, layer.opacity);
            }
            std::hint::black_box(sh);
        }
        let uncached_us = t_uncached.elapsed().as_micros();

        let t_cached = std::time::Instant::now();
        for _ in 0..FRAMES {
            let sh = build_vector_shape(session, crop, &cache);
            std::hint::black_box(sh);
        }
        let cached_us = t_cached.elapsed().as_micros();

        eprintln!(
            "bench_stroke_area_cache ({FRAMES} frames, 20x80pt strokes): uncached={:.2} ms ({:.3} ms/f) vs cached={:.2} ms ({:.3} ms/f), speedup={:.1}x",
            uncached_us as f64 / 1000.0,
            uncached_us as f64 / 1000.0 / FRAMES as f64,
            cached_us as f64 / 1000.0,
            cached_us as f64 / 1000.0 / FRAMES as f64,
            uncached_us as f64 / (cached_us.max(1) as f64),
        );
        assert!(
            cached_us * 5 < uncached_us,
            "expected StrokeAreaCache to be >5x faster: uncached={uncached_us}us cached={cached_us}us"
        );
    }

    #[test]
    fn single_click_full_display_and_double_click_window_select_entire_monitor() {
        // 1. Empty monitor (no windows): single click immediately selects full DP-1.
        let mut state = OverlayState::default();
        let frame = Arc::new(CaptureFrame::new(1280, 720, vec![28u8; 1280 * 720 * 4]).unwrap());
        let monitor = MonitorGeometry {
            display_id: 1,
            name: "DP-1".into(),
            logical: LogicalRect {
                x: 0,
                y: 0,
                width: 1280,
                height: 720,
            },
            physical_width: 1280,
            physical_height: 720,
            scale: 1.0,
            transform: MonitorTransform::Normal,
            focused: true,
        };
        state.load_capture(monitor, frame, Vec::new(), &Config::default(), None);
        let mut rt = Runtime::new(
            state,
            view,
            (1280.0, 720.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        rt.on_key = Some(on_key);
        rt.frame(0.0);

        rt.pointer_move(640.0, 360.0);
        rt.frame(0.0);
        assert!(rt.find("window-snap-pill").is_some());

        rt.pointer_down(640.0, 360.0);
        rt.pointer_up(640.0, 360.0);
        rt.frame(0.0);
        let sess = rt.state.session.as_ref().unwrap();
        assert_eq!(sess.phase, SelectionPhase::Selected);
        assert_eq!(sess.crop, Some(RectF::new(0.0, 0.0, 1280.0, 720.0)));
        assert!(rt.find("action-bar").is_some());

        // 2. Over a smaller window: single click snaps to window; rapid 2nd click (double-click)
        //    promotes to the entire monitor.
        let mut rt_win = make_runtime();
        rt_win.pointer_move(200.0, 200.0);
        rt_win.frame(0.0);
        rt_win.pointer_down(200.0, 200.0);
        rt_win.pointer_up(200.0, 200.0);
        rt_win.frame(0.02);
        let crop_after_first = rt_win.state.session.as_ref().unwrap().crop.unwrap();
        assert!(
            crop_after_first.w < 1280.0,
            "first click should snap to hovered window, got {crop_after_first:?}"
        );

        rt_win.pointer_down(200.0, 200.0);
        rt_win.pointer_up(200.0, 200.0);
        rt_win.frame(0.04);
        assert_eq!(
            rt_win.state.session.as_ref().unwrap().crop,
            Some(RectF::new(0.0, 0.0, 1280.0, 720.0)),
            "double-click over a snapped window must select the full monitor"
        );
    }

    #[test]
    fn layers_tool_options_transform_eyedropper_custom_picker_and_ocr_drawer() {
        let mut rt = make_runtime();
        let pasted = Arc::new(CaptureFrame::new(40, 30, vec![200u8; 40 * 30 * 4]).unwrap());
        let pasted_clone = pasted.clone();
        let copied_texts = Arc::new(Mutex::new(Vec::<String>::new()));
        let copied_ref = copied_texts.clone();

        rt.state.ocr_enabled = true;
        rt.state.on_paste_image = Some(Arc::new(move || Some(pasted_clone.clone())));
        rt.state.on_copy_text_keep_open = Some(Arc::new(move |txt| {
            copied_ref.lock().unwrap().push(txt);
        }));
        rt.state.on_ocr_inline = Some(Arc::new(|_doc| {}));

        // Select a region (100, 100) -> (700, 500).
        rt.pointer_down(100.0, 100.0);
        rt.pointer_move(700.0, 500.0);
        rt.pointer_up(700.0, 500.0);
        rt.frame(0.0);

        // Open Tool Options by switching to Shape (`2`), then open Layers (`Alt+L`), paste image (`Ctrl+V`).
        rt.key(KeyEvent {
            key: Key::Text("2".into()),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert!(rt.find("drawer-tool-options").is_some());

        rt.key(KeyEvent {
            key: Key::Text("l".into()),
            mods: Mods {
                alt: true,
                ..Mods::default()
            },
        });
        rt.frame(0.0);
        assert!(rt.find("layers-panel").is_some());

        rt.key(KeyEvent {
            key: Key::Command('v'),
            mods: Mods {
                cmd: true,
                ctrl: true,
                ..Mods::default()
            },
        });
        rt.frame(0.0);
        assert_eq!(rt.state.session.as_ref().unwrap().layers.len(), 1);
        assert!(rt.find("layer-row-0").is_some());
        assert!(rt.find("layer-img-1").is_some());

        // Rotate clockwise (`]`) -> transformed preview renders & layers stay intact.
        rt.key(KeyEvent {
            key: Key::Text("]".into()),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert!(rt.find("transformed-screen").is_some());
        assert_eq!(
            rt.state.session.as_ref().unwrap().transformed_crop_dims(),
            (400, 600)
        );

        // Eyedropper (`I`) picks color, copies hex WITHOUT closing, and restores prev draw tool.
        rt.key(KeyEvent {
            key: Key::Text("i".into()),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        rt.pointer_down(640.0, 360.0);
        rt.pointer_up(640.0, 360.0);
        rt.frame(0.0);
        assert!(rt.state.last_action.is_none());
        assert!(!copied_texts.lock().unwrap().is_empty());

        // Custom color picker opens & closes cleanly via the `+` swatch and close button.
        let (cx, cy) = rt.find("color-custom").unwrap();
        rt.pointer_down(cx, cy);
        rt.pointer_up(cx, cy);
        rt.frame(0.0);
        assert!(rt.find("color-picker-popover").is_some());
        let (px, py) = rt.find("picker-close").unwrap();
        rt.pointer_down(px, py);
        rt.pointer_up(px, py);
        rt.frame(0.0);
        assert!(!rt.state.color_picker_open);

        // Inline OCR (`Ctrl+Shift+C`) opens drawer and displays delivered text cleanly.
        rt.key(KeyEvent {
            key: Key::Command('c'),
            mods: Mods {
                cmd: true,
                ctrl: true,
                shift: true,
                ..Mods::default()
            },
        });
        rt.frame(0.0);
        assert!(rt.find("ocr-drawer").is_some());
        assert!(rt.state.ocr_busy);
        rt.update(|s, _| s.receive_ocr_result(Ok("Line 1\nLine 2".into())));
        rt.frame(0.0);
        assert!(!rt.state.ocr_busy);
        assert_eq!(rt.state.ocr_text_edit.text, "Line 1\nLine 2");
        rt.update(|s, _| {
            s.ocr_text_edit = TextEdit::new("Edited draft");
            s.trigger_inline_ocr();
        });
        rt.frame(0.0);
        assert!(rt.state.ocr_busy);
        rt.update(|s, _| s.receive_ocr_result(Err("Synthetic OCR failure".into())));
        rt.frame(0.0);
        assert_eq!(rt.state.ocr_text_edit.text, "Edited draft");
        assert!(rt.find("ocr-text-input").is_some());
        assert!(rt.live_only_warnings().is_empty());
    }

    #[test]
    fn ditox_picker_lists_thumbs_and_inserts_picked_image_as_layer() {
        let mut rt = make_runtime();
        let list_called = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let list_flag = list_called.clone();
        let picked_id = Arc::new(std::sync::atomic::AtomicI64::new(0));
        let picked_ref = picked_id.clone();

        rt.state.ditox_installed = true;
        rt.state.ditox_available = true;
        rt.state.on_ditox_list = Some(Arc::new(move || {
            list_flag.store(true, std::sync::atomic::Ordering::SeqCst);
        }));
        rt.state.on_ditox_pick = Some(Arc::new(move |id| {
            picked_ref.store(id, std::sync::atomic::Ordering::SeqCst);
        }));

        // Select a crop first.
        rt.pointer_down(100.0, 100.0);
        rt.pointer_move(700.0, 500.0);
        rt.pointer_up(700.0, 500.0);
        rt.frame(0.0);

        // Open Ditox history picker via Ctrl+Shift+V.
        rt.key(KeyEvent {
            key: Key::Command('v'),
            mods: Mods {
                cmd: true,
                ctrl: true,
                shift: true,
                ..Mods::default()
            },
        });
        rt.frame(0.0);
        assert!(list_called.load(std::sync::atomic::Ordering::SeqCst));
        assert!(rt.state.ditox_picker_open);
        assert!(rt.find("ditox-picker").is_some());

        // Deliver synthetic thumbnail and click it.
        rt.state.receive_ditox_list(Ok(vec![DitoxThumbRaw {
            id: 77,
            width: 320,
            height: 200,
            source_app: Some("firefox".into()),
            thumb_w: 16,
            thumb_h: 10,
            thumb_rgba: vec![180u8; 16 * 10 * 4],
        }]));
        rt.key(KeyEvent {
            key: Key::Text("v".into()),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        let (ix, iy) = rt.find("ditox-item-77").unwrap();
        rt.pointer_down(ix, iy);
        rt.pointer_up(ix, iy);
        rt.frame(0.0);
        assert_eq!(picked_id.load(std::sync::atomic::Ordering::SeqCst), 77);

        let full = Arc::new(CaptureFrame::new(64, 40, vec![220u8; 64 * 40 * 4]).unwrap());
        assert!(rt.state.insert_image_layer(full));
        rt.key(KeyEvent {
            key: Key::Text("v".into()),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert_eq!(rt.state.session.as_ref().unwrap().layers.len(), 1);
        assert!(rt.find("layer-img-1").is_some());
        assert!(rt.live_only_warnings().is_empty());
    }

    #[test]
    fn missing_ditox_opens_github_url_and_cancels_overlay() {
        let mut rt = make_runtime();
        let opened = Arc::new(Mutex::new(Vec::<String>::new()));
        let opened_ref = opened.clone();
        rt.state.ditox_installed = false;
        rt.state.ditox_available = false;
        rt.state.on_open_url = Some(Arc::new(move |url| {
            opened_ref.lock().unwrap().push(url);
        }));

        // Select a crop and open Layers (`Alt+L`).
        rt.pointer_down(100.0, 100.0);
        rt.pointer_move(700.0, 500.0);
        rt.pointer_up(700.0, 500.0);
        rt.frame(0.0);
        rt.key(KeyEvent {
            key: Key::Text("l".into()),
            mods: Mods {
                alt: true,
                ..Mods::default()
            },
        });
        rt.frame(0.0);

        let (bx, by) = rt.find("layers-ditox-btn").unwrap();
        rt.pointer_down(bx, by);
        rt.pointer_up(bx, by);
        rt.frame(0.0);

        assert_eq!(
            *opened.lock().unwrap(),
            vec![veil_platform::ditox_bridge::DITOX_GITHUB_URL.to_string()]
        );
        assert!(matches!(rt.state.last_action, Some(SessionAction::Cancel)));
    }
}
