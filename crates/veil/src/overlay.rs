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

use std::sync::{Arc, Mutex};

use rune::tok::TextStyle;
use rune::{
    Area, Color, Cursor, Cx, El, FillRule, HelpLook, Icon, ImageFilter, Key, KeyEvent, LineCap,
    Path, Phase, Pixels, Shape, Side, SurfaceFit, TextEdit, Tx, WheelEvent, canvas, col, el, icon,
    memo, row, spacer, text, text_input,
};
use veil_core::geometry::{
    AnnotationHandle, Handle, Pt, RectF, annotation_bounds, annotation_handles, arrow_geometry,
    compute_veil_quads, freehand_outline, highlighter_outline, place_dimension_badge, place_loupe,
    place_toolbar, scale_annotation_to_physical,
};
use veil_core::pixel::build_loupe_raw_11x11_into;
use veil_core::{
    Annotation, AspectPreset, CaptureFrame, Config, ExportScale, MonitorGeometry, MultiLayout,
    PALETTE_6, PhysicalRect, PixelRuler, RecordKind, RedactMode, STROKE_PRESETS, SelectionPhase,
    SelectionSession, SessionAction, Tool, WindowCandidate,
};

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

/// Two-row contextual annotation + action toolbar dimensions for edge-flip placement.
const BAR_W: f32 = 676.0;
const BAR_H: f32 = 76.0;
const BADGE_W: f32 = 112.0;
const BADGE_H: f32 = 24.0;
const HANDLE_SIZE: f32 = 7.0;

/// Pre-triangulated GPU [`rune::Area`] cache for committed `Freehand` / `Highlighter` strokes.
/// Eliminates per-frame `freehand_outline` + Bézier tessellation + `triangulate_compound` on
/// already-committed strokes so drawing/moving stays O(1) even with dozens of strokes on canvas.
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
        for (idx, ann) in session.annotations.iter().enumerate() {
            match ann {
                Annotation::Freehand {
                    points,
                    color,
                    width,
                } => {
                    let outline = freehand_outline(points, *width, true);
                    if outline.len() >= 3 {
                        let mapped: Vec<[f32; 2]> = outline.into_iter().map(local).collect();
                        let path = Path::new().polygon(mapped);
                        let area = Area::new(&path, FillRule::NonZero);
                        self.entries.push((idx, area, theme::rgba8_to_color(*color)));
                    }
                }
                Annotation::Highlighter {
                    points,
                    color,
                    width,
                } => {
                    let outline = highlighter_outline(points, *width, true);
                    if outline.len() >= 3 {
                        let mapped: Vec<[f32; 2]> = outline.into_iter().map(local).collect();
                        let path = Path::new().polygon(mapped);
                        let area = Area::new(&path, FillRule::NonZero);
                        let base = theme::rgba8_to_color(*color);
                        let c = Color {
                            r: base.r,
                            g: base.g,
                            b: base.b,
                            a: 0.34,
                        };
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
/// Optional multi-monitor key router: returns `true` if another monitor owns focus/selection
/// and handled the key event instead of this overlay.
pub type KeyRedirectCallback = Arc<dyn Fn(&KeyEvent) -> bool + Send + Sync>;
/// Optional background QR scanner hook so `Phase::Up` never stalls the UI thread.
pub type QrScanCallback = Arc<dyn Fn(Arc<CaptureFrame>, PhysicalRect) + Send + Sync>;

pub struct OverlayState {
    pub session: Option<SelectionSession>,
    pub screen_pixels: Pixels,
    pub redact_patches: Vec<RedactPatch>,
    stroke_cache: Mutex<StrokeAreaCache>,
    pub loupe_pixels: Pixels,
    loupe_spare: Vec<u8>,
    last_loupe_px: Option<(u32, u32)>,
    rendered_redact_rev: u64,
    rendered_redact_exclude: Option<usize>,
    pub last_region_hint: Option<PhysicalRect>,
    pub text_edit: TextEdit,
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
    /// Last action emitted (observed by headless `Runtime` tests).
    pub last_action: Option<SessionAction>,
}

impl Default for OverlayState {
    fn default() -> Self {
        Self {
            session: None,
            screen_pixels: Pixels::new(),
            redact_patches: Vec::new(),
            stroke_cache: Mutex::new(StrokeAreaCache::default()),
            loupe_pixels: Pixels::new(),
            loupe_spare: Vec::new(),
            last_loupe_px: None,
            rendered_redact_rev: 0,
            rendered_redact_exclude: None,
            last_region_hint: None,
            text_edit: TextEdit::new(""),
            veil_opacity: 0.48,
            loupe_enabled: true,
            ocr_enabled: false,
            upload_enabled: false,
            syl_enabled: false,
            dark: None,
            on_action: None,
            on_focus: None,
            on_selection_change: None,
            on_key_redirect: None,
            on_qr_scan: None,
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
        self.veil_opacity = config.appearance.veil_opacity;
        self.loupe_enabled = config.capture.loupe_enabled;
        self.ocr_enabled = config.ocr.enabled;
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
        if let Ok(mut cache) = self.stroke_cache.lock() {
            cache.clear();
        }
        self.last_loupe_px = None;
        self.rendered_redact_rev = 0;
        self.rendered_redact_exclude = None;
        self.text_edit = TextEdit::new("");
        self.last_action = None;
        self.on_action = on_action;
    }

    pub fn clear(&mut self) {
        let had_session = self.session.take().is_some();
        self.redact_patches.clear();
        self.redact_patches.shrink_to_fit();
        if let Ok(mut cache) = self.stroke_cache.lock() {
            cache.clear();
        }
        self.last_loupe_px = None;
        self.rendered_redact_rev = 0;
        self.rendered_redact_exclude = None;
        self.last_region_hint = None;
        self.text_edit = TextEdit::new("");
        self.on_action = None;
        self.on_focus = None;
        self.on_selection_change = None;
        self.on_key_redirect = None;
        self.on_qr_scan = None;
        self.screen_pixels = Pixels::new();
        self.loupe_pixels = Pixels::new();
        self.loupe_spare.clear();
        self.loupe_spare.shrink_to_fit();
        if had_session {
            crate::startup::trim_heap();
        }
    }

    /// Scan the active crop for a QR code so a quick-copy `QR` pill appears when present.
    /// Uses the background `on_qr_scan` worker when wired (daemon) so `Phase::Up` never stalls
    /// the UI thread, falling back to synchronous scanning in headless tests.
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
        // Skip loupe updates completely when the loupe is not visible.
        if !matches!(
            session.phase,
            SelectionPhase::Idle | SelectionPhase::DraggingNew { .. }
        ) {
            return;
        }
        let Some((px, py, _)) = session.cursor_pixel() else {
            return;
        };
        if self.last_loupe_px == Some((px, py)) {
            return;
        }
        let mut buf = std::mem::take(&mut self.loupe_spare);
        let (lw, lh) = build_loupe_raw_11x11_into(&session.frame, px as i32, py as i32, &mut buf);
        self.loupe_spare = self.loupe_pixels.replace(lw, lh, buf);
        self.last_loupe_px = Some((px, py));
    }

    /// Synchronize local `redact_patches` for committed `Redact` and `SmartErase` annotations
    /// grouped by connected overlapping components and composited through the exact same
    /// [`veil_export::apply_pixel_annotations`] pipeline used by final CPU export (1:1 GPU/CPU
    /// parity). The full-screen `screen_pixels` texture stays immutable on the GPU and is never
    /// re-uploaded; `Spotlight` dimming is rendered directly as GPU quads in `add_spotlight_layer`.
    pub fn sync_redacts(&mut self) {
        let Some(session) = &self.session else {
            return;
        };
        let exclude = match session.phase {
            SelectionPhase::MovingAnnotation { index, .. }
            | SelectionPhase::ResizingAnnotation { index, .. }
                if matches!(
                    session.annotations.get(index),
                    Some(Annotation::Redact { .. } | Annotation::SmartErase { .. })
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

        let frame = &session.frame;
        let fw = frame.width;
        let fh = frame.height;
        let fwu = fw as usize;
        let (sx, sy) = session.monitor.scale_xy();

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
        for (idx, ann) in session.annotations.iter().enumerate() {
            if Some(idx) == exclude {
                continue;
            }
            if !matches!(ann, Annotation::Redact { .. } | Annotation::SmartErase { .. }) {
                continue;
            }
            let scaled = scale_annotation_to_physical(ann, &session.monitor);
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

        // Partition into connected components (touching within 4 px, matching the 3 px boundary
        // shell of `apply_smart_erase_union`) so overlapping Redact/SmartErase layers compose
        // sequentially and never read stale original pixels underneath earlier erasures.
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
            // Restore original z-order inside this connected component.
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

            // Include 3 px exterior padding so `apply_smart_erase_union`'s median boundary filter
            // sees the exact same exterior pixels as full-frame CPU export.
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
                ux0 as f32 / sx,
                uy0 as f32 / sy,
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

fn floating_shadow(mut elem: El, p: Palette) -> El {
    for s in p.floating() {
        elem = elem.box_shadow(s);
    }
    elem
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
    for (idx, ann) in session.annotations.iter().enumerate() {
        if matches!(ann, Annotation::Freehand { .. } | Annotation::Highlighter { .. })
            && let Some(cache) = guard.as_deref()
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
        shape = push_annotation_shape(shape, ann, crop, true);
    }
    drop(guard);
    if let Some(draft) = &session.draft {
        shape = push_annotation_shape(shape, draft, crop, false);
    }
    // Sleek Excalidraw-style swipe trail while dragging with the canvas Eraser tool.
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
) -> Shape {
    let local = |p: Pt| [p.x - crop.x, p.y - crop.y];
    match ann {
        Annotation::Arrow {
            from,
            to,
            color,
            width,
        } => {
            let c = theme::rgba8_to_color(*color);
            if let Some((shaft_end, head)) = arrow_geometry(*from, *to, *width) {
                shape = shape.line(local(*from), local(shaft_end), *width, LineCap::Round, c);
                shape = shape.fill(
                    vec![local(head[0]), local(head[1]), local(head[2])],
                    c,
                );
            }
        }
        Annotation::Rect {
            rect,
            color,
            width,
            filled,
        } => {
            if rect.w >= 1.0 && rect.h >= 1.0 {
                let p0 = [rect.x - crop.x, rect.y - crop.y];
                let p1 = [rect.right() - crop.x, rect.y - crop.y];
                let p2 = [rect.right() - crop.x, rect.bottom() - crop.y];
                let p3 = [rect.x - crop.x, rect.bottom() - crop.y];
                let c = theme::rgba8_to_color(*color);
                if *filled {
                    let fill_c = Color {
                        r: c.r,
                        g: c.g,
                        b: c.b,
                        a: 0.19,
                    };
                    shape = shape.fill(vec![p0, p1, p2, p3], fill_c);
                }
                shape = shape.stroke(vec![p0, p1, p2, p3, p0], *width, c);
            }
        }
        Annotation::Freehand {
            points,
            color,
            width,
        } => {
            let c = theme::rgba8_to_color(*color);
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
        } => {
            let base = theme::rgba8_to_color(*color);
            let c = Color {
                r: base.r,
                g: base.g,
                b: base.b,
                a: 0.34,
            };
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
            // Regular 24-gon approximating a crisp anti-aliased circle.
            let c = theme::rgba8_to_color(*color);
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
        | Annotation::SmartErase { .. } => {}
    }
    shape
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
        .on_pointer_move_local(|s: &mut OverlayState, ev, tx| {
            s.notify_focus();
            let Some(session) = &mut s.session else {
                return;
            };
            // While a drag is active or button is pressed, `on_drag` handles the exact same
            // motion event in this frame; return without setting `tx.live_only()` so we never
            // suppress `on_drag`'s commit in the same action batch.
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
            // Idle: only commit when visual state (cursor pixel, snap target, or ruler) changes.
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
            // If user starts clicking elsewhere while editing inline text, commit text first.
            if d.phase == Phase::Down
                && s.session
                    .as_ref()
                    .is_some_and(|sess| sess.editing_text_pos.is_some())
            {
                s.commit_inline_text();
            }
            if let Some(session) = &mut s.session {
                match d.phase {
                    Phase::Down => {
                        session.on_drag_down(pt);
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
                        }
                    }
                }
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
                // Idle hierarchy wheel: step between window -> visual boxes -> display.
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
                        && session.annotations.is_empty())
                {
                    session.select_fullscreen();
                    selected_full = true;
                }
            }
            if selected_full {
                s.scan_qr_in_crop();
            }
            s.notify_selection_state();
        })
        .on_secondary_press(|s: &mut OverlayState, _, tx| {
            tx.instant();
            s.notify_focus();
            let action = s.session.as_mut().and_then(SelectionSession::on_escape);
            s.notify_selection_state();
            s.sync_redacts();
            if let Some(act) = action {
                s.emit(act);
            }
        })
        .child(
            el().key("frozen-screen")
                .w_full()
                .h_full()
                .pixels_fit(&state.screen_pixels, SurfaceFit::Fill),
        );

    // Local baked Redact / SmartErase component patches (`screen_pixels` stays immutable on GPU;
    // any currently dragged pixel annotation is excluded inside `sync_redacts` so overlapping
    // peers remain visible while dragging).
    for patch in &state.redact_patches {
        root = root.child(
            el().key(format!("redact-patch-{}", patch.index))
                .pin(Some(patch.rect.x), Some(patch.rect.y), None, None)
                .size(patch.rect.w.max(1.0), patch.rect.h.max(1.0))
                .pixels_fit(&patch.pixels, SurfaceFit::Fill),
        );
    }

    // Veil layer: exact Y-band exterior quads around 1..N selected regions.
    let all_crops = session.all_crops();
    if let Some(crop) = session.crop.filter(|c| !c.is_empty()) {
        let union = session.union_crop().unwrap_or(crop);
        root = add_spotlight_layer(root, union, session);
        root = add_veil_cutout_multi(root, &all_crops, vw, vh, veil);
        root = add_annotation_layer(root, union, session, &state.stroke_cache, &state.text_edit, p);
        root = add_crop_chrome(root, crop, union, &all_crops, session, p);
        if matches!(
            session.phase,
            SelectionPhase::Selected
                | SelectionPhase::Drawing { .. }
                | SelectionPhase::MovingAnnotation { .. }
                | SelectionPhase::ResizingAnnotation { .. }
                | SelectionPhase::Erasing { .. }
        ) {
            let extra_w = (if state.ocr_enabled { 66.0 } else { 0.0 })
                + (if state.upload_enabled { 66.0 } else { 0.0 })
                + (if state.syl_enabled { 66.0 } else { 0.0 })
                + (if session.detected_qr.is_some() { 58.0 } else { 0.0 });
            let anchor = place_toolbar(crop, BAR_W + extra_w, BAR_H, vw, vh);
            let flags: u16 = u16::from(session.multi_region_mode)
                | (u16::from(session.undo_stack.is_empty()) << 1)
                | (u16::from(session.redo_stack.is_empty()) << 2)
                | (u16::from(session.clean_frame) << 3)
                | (u16::from(session.detected_qr.is_some()) << 4)
                | (u16::from(state.ocr_enabled) << 5)
                | (u16::from(state.upload_enabled) << 6)
                | (u16::from(state.syl_enabled) << 7)
                | (u16::from(dark) << 8)
                | (u16::from(session.redact_mode == RedactMode::Blur) << 9);
            let color_u32 = u32::from_le_bytes([
                session.active_color.r,
                session.active_color.g,
                session.active_color.b,
                session.active_color.a,
            ]);
            let toolbar_key = (
                anchor.x.to_bits(),
                anchor.y.to_bits(),
                session.active_tool as u8,
                color_u32,
                session.stroke_width.to_bits(),
                session.multi_layout as u8,
                session.region_count(),
                flags,
            );
            root = root.child(memo("action-bar", toolbar_key, || {
                floating_toolbar(
                    anchor,
                    session,
                    state.ocr_enabled,
                    state.upload_enabled,
                    state.syl_enabled,
                    p,
                )
            }));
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
        && matches!(
            session.phase,
            SelectionPhase::Idle | SelectionPhase::DraggingNew { .. }
        );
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

/// Pure-GPU Spotlight dimming inside `crop`: dims every pixel outside the spotlight rectangles
/// with the exact same `108/255` dimming factor as `veil_export::apply_spotlights` without
/// touching or re-uploading `screen_pixels`.
fn add_spotlight_layer(mut root: El, crop: RectF, session: &SelectionSession) -> El {
    let mut spots: Vec<RectF> = Vec::new();
    for ann in &session.annotations {
        if let Annotation::Spotlight { rect } = ann
            && !rect.is_empty()
        {
            spots.push(RectF::new(rect.x - crop.x, rect.y - crop.y, rect.w, rect.h));
        }
    }
    if spots.is_empty() {
        return root;
    }
    let dim = Color {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 147.0 / 255.0,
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
    session: &SelectionSession,
    stroke_cache: &Mutex<StrokeAreaCache>,
    text_edit: &TextEdit,
    p: Palette,
) -> El {
    let shape = build_vector_shape(session, crop, stroke_cache);
    if !shape.is_empty() {
        root = root.child(
            canvas(shape)
                .key("annotations-canvas")
                .pin(Some(crop.x), Some(crop.y), None, None)
                .size(crop.w.max(1.0), crop.h.max(1.0))
                .clip_rounded(0.0),
        );
    }

    // Live draft dashed box while dragging Redact, Spotlight, or SmartErase.
    if let Some(
        Annotation::Redact { rect, .. }
        | Annotation::Spotlight { rect }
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

    // Live lightweight dashed preview while moving or resizing a Redact / SmartErase annotation
    // so dragging runs at full refresh rate and re-bakes its local patch once on release.
    let active_px_idx = match session.phase {
        SelectionPhase::MovingAnnotation { index, .. }
        | SelectionPhase::ResizingAnnotation { index, .. } => Some(index),
        _ => None,
    };
    if let Some(index) = active_px_idx
        && let Some(Annotation::Redact { rect, .. } | Annotation::SmartErase { rect }) =
            session.annotations.get(index)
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

    // Step numbers & Text annotations pinned inside a crop-clipped container so elements
    // dragged past the crop edge clip visually 1:1 with the exported PNG.
    let mut overlay_texts = el()
        .key("annotations-text-layer")
        .pin(Some(crop.x), Some(crop.y), None, None)
        .size(crop.w.max(1.0), crop.h.max(1.0))
        .clip_rounded(0.0);
    let mut has_overlay_texts = false;
    for (idx, ann) in session.annotations.iter().enumerate() {
        if session.editing_text_index == Some(idx) {
            continue;
        }
        match ann {
            Annotation::Step {
                pos,
                number,
                color,
                radius,
            } => {
                has_overlay_texts = true;
                let d = *radius * 2.0;
                let style = TextStyle::new((*radius * 1.05).clamp(11.0, 24.0), 600.0).lh(d);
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
                    .child(
                        text(number.to_string())
                            .font(style)
                            .color(theme::contrasting_ink(*color)),
                    );
                overlay_texts = overlay_texts.child(badge);
            }
            Annotation::Text {
                pos,
                text: content,
                color,
                size,
                bg,
            } => {
                has_overlay_texts = true;
                let style = TextStyle::new(*size, 600.0).lh((*size * 1.25).round());
                let mut label = el()
                    .key(format!("ann-text-{idx}"))
                    .pin(
                        Some(pos.x - crop.x - if *bg { 8.0 } else { 0.0 }),
                        Some(pos.y - crop.y - if *bg { 5.0 } else { 0.0 }),
                        None,
                        None,
                    )
                    .px(if *bg { 8.0 } else { 0.0 })
                    .py(if *bg { 5.0 } else { 0.0 })
                    .radius(theme::RADIUS_CONTROL)
                    .child(
                        text(content)
                            .font(style)
                            .color(theme::rgba8_to_color(*color)),
                    );
                if *bg {
                    label = label.fill(Color {
                        r: 0.055,
                        g: 0.055,
                        b: 0.063,
                        a: 0.82,
                    });
                }
                overlay_texts = overlay_texts.child(label);
            }
            _ => {}
        }
    }
    if has_overlay_texts {
        root = root.child(overlay_texts);
    }

    // Unified Select-mode hover / selection / resize / drag preview outlines for all component types.
    root = add_component_outlines(root, session, p);

    // Inline TextEdit directly on the canvas (new placement or double-click in-place edit).
    if let Some(pos) = session.editing_text_pos {
        let (size, edit_color) = session
            .editing_text_index
            .and_then(|idx| session.annotations.get(idx))
            .and_then(|ann| match ann {
                Annotation::Text { size, color, .. } => Some((*size, *color)),
                _ => None,
            })
            .unwrap_or_else(|| {
                (
                    (session.stroke_width * 3.8 + 6.0).clamp(14.0, 40.0),
                    session.active_color,
                )
            });
        let style = TextStyle::new(size, 600.0).lh((size * 1.25).round());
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
                    text_input(text_edit, style)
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
        && let Some(ann) = session.annotations.get(idx)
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
        && let Some(ann) = session.annotations.get(idx)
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
            let Some(ann) = session.annotations.get(idx) else {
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
        && let Some(ann) = session.annotations.get(idx)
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
    if session.clean_frame {
        let pad = (session.clean_frame_padding as f32).min(24.0);
        root = root.child(
            el().key("clean-frame-preview")
                .pin(Some((crop.x - pad).max(0.0)), Some((crop.y - pad).max(0.0)), None, None)
                .size(crop.w + pad * 2.0, crop.h + pad * 2.0)
                .radius(8.0)
                .border(1.0, p.stormlight)
                .border_dash(4.0, 4.0),
        );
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
    let display_rect = if multi && session.multi_layout == MultiLayout::Spatial {
        union
    } else {
        crop
    };
    let phys = session.monitor.logical_to_physical(display_rect);
    let (vw, vh) = session.view_size();
    let badge_pos = place_dimension_badge(crop, BADGE_W + 64.0, BADGE_H, vw, vh);
    let mut label = format!("{} × {}", phys.width.max(1), phys.height.max(1));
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
    if session.export_scale != ExportScale::Native {
        label.push_str(&format!(" · {}", session.export_scale.label()));
    }
    if session.clean_frame {
        label.push_str(" · FRAME");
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
        .px(6.0)
        .gap(4.0)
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

#[allow(clippy::too_many_arguments)]
fn floating_toolbar(
    anchor: veil_core::geometry::ToolbarAnchor,
    session: &SelectionSession,
    ocr_enabled: bool,
    upload_enabled: bool,
    syl_enabled: bool,
    p: Palette,
) -> El {
    // Row 1: Select + 9 tools + Redact/Multi pills + Undo/Redo + Multi + Clean Frame + Scroll + Record
    let mut tools_row = row()
        .key("toolbar-tools")
        .w_full()
        .h(32.0)
        .px(6.0)
        .gap(3.0)
        .center_y()
        .child(tool_button(
            Tool::Select,
            session.active_tool == Tool::Select,
            p,
        ));
    for tool in Tool::ALL_DRAW {
        tools_row = tools_row.child(tool_button(tool, session.active_tool == tool, p));
    }

    if session.active_tool == Tool::Redact {
        let mode_label = match session.redact_mode {
            RedactMode::Pixelate => "Pix",
            RedactMode::Blur => "Blur",
        };
        tools_row = tools_row.child(
            row()
                .key("btn-redact-mode")
                .role("button")
                .label("Redact mode")
                .help("Toggle Pixelate / Gaussian Blur redaction")
                .help_keys(["Tab"])
                .h(22.0)
                .px(6.0)
                .gap(4.0)
                .center()
                .radius(theme::RADIUS_CONTROL)
                .fill(p.well)
                .border(1.0, p.stormlight)
                .cursor(Cursor::Pointer)
                .on_press_tx(|s: &mut OverlayState, tx| {
                    tx.instant();
                    if let Some(sess) = &mut s.session {
                        sess.toggle_redact_mode();
                    }
                })
                .child(text(mode_label).font(theme::MONO_READOUT).color(p.stormlight))
                .child(keycap("Tab", p)),
        );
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
                .px(6.0)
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
                s.sync_redacts();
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
                s.sync_redacts();
            },
        ))
        .child(small_icon_btn(
            "btn-clean-frame",
            "Clean Frame",
            "Wrap screenshot in padded card with shadow",
            &["K"],
            &theme::ICON_FRAME,
            session.clean_frame,
            false,
            p,
            |s, tx| {
                tx.instant();
                if let Some(sess) = &mut s.session {
                    sess.toggle_clean_frame();
                }
            },
        ))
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
                .px(6.0)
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

    // Row 2: 6-color palette + S/M/L stroke presets + QR/Syl/OCR/Upload + Copy/Save/Pin/Cancel
    let mut style_row = row()
        .key("toolbar-actions")
        .w_full()
        .h(34.0)
        .px(6.0)
        .gap(5.0)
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

    style_row = style_row.child(spacer());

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

    if syl_enabled {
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

    if ocr_enabled {
        style_row = style_row.child(action_button(
            "btn-ocr",
            &theme::ICON_OCR,
            "OCR",
            "^O",
            "Extract text from screenshot via OCR",
            &["Ctrl", "O"],
            false,
            p,
            |s, tx| {
                tx.instant();
                s.commit_inline_text();
                if let Some(action) = s.session.as_ref().map(SelectionSession::confirm_ocr) {
                    s.emit(action);
                }
            },
        ));
    }

    if upload_enabled {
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

    floating_shadow(
        col()
            .key("action-bar")
            .pin(Some(anchor.x), Some(anchor.y), None, None)
            .py(3.0)
            .gap(2.0)
            .radius(theme::RADIUS_BAR)
            .fill(p.surface)
            .border(1.0, p.border)
            .child(tools_row)
            .child(el().w_full().h(1.0).fill(p.separator))
            .child(style_row),
        p,
    )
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
    let Some(session) = &mut state.session else {
        return false;
    };

    let step = if ev.mods.shift { 10.0 } else { 1.0 };
    match &ev.key {
        Key::Escape => {
            let action = session.on_escape();
            state.notify_selection_state();
            state.sync_redacts();
            if let Some(act) = action {
                state.emit(act);
            }
            true
        }
        Key::Enter => {
            let action = session.confirm_copy();
            state.emit(action);
            true
        }
        Key::Command('c') => {
            let action = session.confirm_copy();
            state.emit(action);
            true
        }
        Key::Command('s') => {
            let action = session.confirm_save();
            state.emit(action);
            true
        }
        Key::Command('p') => {
            let action = session.confirm_pin();
            state.emit(action);
            true
        }
        Key::Command('o') if state.ocr_enabled => {
            let action = session.confirm_ocr();
            state.emit(action);
            true
        }
        Key::Command('u') if state.upload_enabled => {
            let action = session.confirm_upload();
            state.emit(action);
            true
        }
        Key::Command('i') if state.syl_enabled => {
            let action = session.confirm_ask_syl();
            state.emit(action);
            true
        }
        Key::Command('z') if ev.mods.shift => {
            let changed = session.redo();
            state.sync_redacts();
            changed
        }
        Key::Command('z') => {
            let changed = session.undo();
            state.sync_redacts();
            changed
        }
        Key::Command('y') => {
            let changed = session.redo();
            state.sync_redacts();
            changed
        }
        Key::Command('d') => {
            let duplicated = session.duplicate_selected_annotation();
            if duplicated {
                state.sync_redacts();
            }
            duplicated
        }
        Key::Command('r') => {
            let action = session.confirm_record(RecordKind::Video);
            state.emit(action);
            true
        }
        Key::Command('g') => {
            let action = session.confirm_record(RecordKind::Gif);
            state.emit(action);
            true
        }
        Key::Tab => {
            if session.toggle_selected_style() {
                state.sync_redacts();
                true
            } else if session.active_tool == Tool::Redact {
                session.toggle_redact_mode();
                true
            } else if session.active_tool == Tool::Rect {
                session.toggle_rect_filled();
                true
            } else if session.active_tool == Tool::Text {
                session.toggle_text_bg();
                true
            } else if session.region_count() > 1 {
                session.cycle_multi_layout();
                true
            } else {
                false
            }
        }
        Key::Delete | Key::Backspace => {
            let removed = session.delete_selected_annotation();
            state.sync_redacts();
            removed
        }
        Key::Left => {
            let moved = session.nudge(-step, 0.0);
            state.sync_redacts();
            moved
        }
        Key::Right => {
            let moved = session.nudge(step, 0.0);
            state.sync_redacts();
            moved
        }
        Key::Up => {
            let moved = session.nudge(0.0, -step);
            state.sync_redacts();
            moved
        }
        Key::Down => {
            let moved = session.nudge(0.0, step);
            state.sync_redacts();
            moved
        }
        Key::Text(ch) if !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt => match ch.as_str() {
            " " => {
                session.toggle_window_snap();
                true
            }
            "f" | "F" => {
                session.select_fullscreen();
                state.scan_qr_in_crop();
                state.notify_selection_state();
                true
            }
            "m" | "M" => {
                session.toggle_multi_region();
                true
            }
            "g" | "G" => {
                session.cycle_aspect_preset();
                true
            }
            "x" | "X" => {
                session.cycle_export_scale();
                true
            }
            "u" | "U" => {
                session.toggle_ruler();
                true
            }
            "l" | "L" => {
                if let Some(rect) = state.last_region_hint {
                    session.select_physical_region(rect);
                    state.scan_qr_in_crop();
                    state.notify_selection_state();
                    true
                } else {
                    false
                }
            }
            "q" | "Q" => {
                if let Some(action) = session.confirm_qr() {
                    state.emit(action);
                    true
                } else {
                    false
                }
            }
            "c" | "C" => {
                if let Some(action) = session.pick_hex_under_cursor() {
                    state.emit(action);
                    true
                } else {
                    false
                }
            }
            "v" | "V" => {
                session.select_tool(Tool::Select);
                true
            }
            "1" | "a" | "A" => {
                session.select_tool(Tool::Arrow);
                true
            }
            "2" | "r" | "R" => {
                session.select_tool(Tool::Rect);
                true
            }
            "3" | "d" | "D" => {
                session.select_tool(Tool::Freehand);
                true
            }
            "4" | "h" | "H" => {
                session.select_tool(Tool::Highlighter);
                true
            }
            "5" | "b" | "B" => {
                session.select_tool(Tool::Redact);
                true
            }
            "6" | "t" | "T" => {
                session.select_tool(Tool::Text);
                true
            }
            "7" | "n" | "N" => {
                session.select_tool(Tool::Step);
                true
            }
            "8" | "s" | "S" => {
                session.select_tool(Tool::Spotlight);
                true
            }
            "9" | "w" | "W" => {
                session.select_tool(Tool::SmartErase);
                true
            }
            "0" | "e" | "E" => {
                session.select_tool(Tool::Eraser);
                true
            }
            "k" | "K" => {
                session.toggle_clean_frame();
                true
            }
            _ => false,
        },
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
        assert_eq!(rt.state.session.as_ref().unwrap().annotations.len(), 1);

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
        assert_eq!(rt.state.session.as_ref().unwrap().annotations.len(), 2);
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
        assert_eq!(rt.state.session.as_ref().unwrap().annotations.len(), 3);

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
        assert_eq!(rt.state.session.as_ref().unwrap().annotations.len(), 2);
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
        assert_eq!(rt.state.session.as_ref().unwrap().annotations.len(), 3);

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
        assert_eq!(doc.annotations.len(), 3);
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
        assert_eq!(rt.state.session.as_ref().unwrap().annotations.len(), 4);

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
        // Live preview shows both pending deletions before release, annotations still intact.
        assert!(rt.find("ann-erase-pending-2").is_some());
        assert!(rt.find("ann-erase-pending-3").is_some());
        assert_eq!(rt.state.session.as_ref().unwrap().annotations.len(), 4);

        // Release -> both erased atomically.
        rt.pointer_up(540.0, 260.0);
        rt.frame(0.0);
        assert_eq!(rt.state.session.as_ref().unwrap().annotations.len(), 2);

        // Single Ctrl+Z restores BOTH erased components at once!
        rt.key(KeyEvent {
            key: Key::Command('z'),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert_eq!(rt.state.session.as_ref().unwrap().annotations.len(), 4);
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
        match &rt.state.session.as_ref().unwrap().annotations[0] {
            Annotation::Rect { rect, .. } => {
                assert!((rect.w - 220.0).abs() < 1.5 && (rect.h - 140.0).abs() < 1.5, "{rect:?}");
            }
            other => panic!("expected resized Rect, got {other:?}"),
        }

        // Tab toggles filled on the selected Rect.
        rt.key(KeyEvent {
            key: Key::Tab,
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert!(matches!(
            rt.state.session.as_ref().unwrap().annotations[0],
            Annotation::Rect { filled: true, .. }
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
        match &rt.state.session.as_ref().unwrap().annotations[0] {
            Annotation::Rect { rect, .. } => assert!((rect.x - 210.0).abs() < 1.0),
            _ => unreachable!(),
        }

        // Ctrl+D duplicates the selected Rect.
        rt.key(KeyEvent {
            key: Key::Command('d'),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert_eq!(rt.state.session.as_ref().unwrap().annotations.len(), 2);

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
        assert_eq!(rt.state.session.as_ref().unwrap().annotations.len(), 3);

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
        assert_eq!(rt.state.session.as_ref().unwrap().annotations.len(), 3);
        assert!(matches!(
            &rt.state.session.as_ref().unwrap().annotations[2],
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
        assert_eq!(rt.state.session.as_ref().unwrap().annotations.len(), 3);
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
                });
            } else {
                session.push_annotation(Annotation::Highlighter {
                    points: pts,
                    color: PALETTE_6[2],
                    width: 16.0,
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
            for ann in &session.annotations {
                sh = push_annotation_shape(sh, ann, crop, true);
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
}
