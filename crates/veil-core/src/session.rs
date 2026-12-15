//! Pure interaction state machine for the capture & in-place annotation overlay.
//! Drives window snap, region selection, 8-handle resize/move, all 11 annotation
//! tools, layered composition (visibility, lock, opacity, Z-order), image
//! rotation/flip/resize, undo/redo, hex picking, Clean Frame presets, and
//! 2-step Escape without touching Rune.

use std::sync::Arc;

use crate::config::{AudioMode, Config, ExportScale, FramePreset, ImageFormat, RedactMode};
use crate::document::{
    Annotation, AspectPreset, CleanFrameStyle, Command, Document, FillStyle, ImageResize,
    ImageTransform, Layer, MultiLayout, PALETTE_6, RecordKind, RedactKind, ShapeKind, TextBg,
    Tool, TransformOp,
};
use crate::geometry::{
    AnnotationHandle, Handle, LogicalRect, MonitorGeometry, PhysicalRect, Pt, RectF,
    WindowCandidate, apply_handle_drag, constrain_angle_45, constrain_aspect, constrain_square,
    hit_test_annotation, hit_test_annotation_handle, hit_test_crop, map_annotation_rect_to_physical,
    resize_annotation, scale_annotation_to_physical, transform_annotation_in_rect,
    translate_annotation,
};
use crate::pixel::{
    CaptureFrame, PixelRuler, Rgba8, detect_visual_boxes, measure_pixel_ruler,
};

/// Minimum drag size in logical points before a drag counts as a region.
pub const MIN_CROP_PT: f32 = 4.0;
/// Hit radius in logical points around resize handles.
pub const HANDLE_HIT_RADIUS: f32 = 9.0;
/// Hit tolerance for selecting an existing annotation with `V`.
pub const ANNOTATION_HIT_TOLERANCE: f32 = 10.0;

#[derive(Clone, Debug, PartialEq)]
pub enum SelectionPhase {
    /// No region selected yet; hovering with crosshair, window snap, and 11x11 loupe.
    Idle,
    /// Dragging out a new rectangular selection from `anchor`.
    /// `snap_candidate` records the exact hover-snap rectangle shown on `on_drag_down`
    /// so a single click (`< MIN_CROP_PT`) always selects the highlighted target 1:1.
    DraggingNew {
        anchor: Pt,
        snap_candidate: Option<RectF>,
    },
    /// A region is selected; handles, annotations, and floating toolbar are visible.
    Selected,
    /// Resizing or moving the crop rectangle from `origin`.
    Adjusting {
        handle: Handle,
        origin: RectF,
        start: Pt,
    },
    /// Drawing a new annotation (Arrow, Rect, Freehand, Highlighter, Redact, Spotlight, SmartErase).
    Drawing { anchor: Pt },
    /// Moving an existing selected annotation via `Select` tool.
    MovingAnnotation {
        index: usize,
        original: Layer,
        start: Pt,
    },
    /// Resizing or re-pointing an existing selected annotation via its interactive handles.
    ResizingAnnotation {
        index: usize,
        handle: AnnotationHandle,
        original: Layer,
        start: Pt,
    },
    /// Swiping across layers with `Tool::Eraser`; `pending` holds indices marked for
    /// atomic deletion on release (`Esc` or cancelled drag discards without deleting).
    Erasing {
        trail: Vec<Pt>,
        pending: Vec<usize>,
    },
}

/// Exact monitor + position metadata for spawning a floating pin right over its captured region.
#[derive(Clone, Debug)]
pub struct PinTarget {
    pub doc: Document,
    pub monitor_display_id: i64,
    pub logical_pos: (f32, f32),
    pub scale: f32,
}

/// Terminal or side-effect action emitted by the pure session state machine.
#[derive(Clone, Debug)]
pub enum SessionAction {
    /// Export annotated document to PNG and copy to clipboard, then close overlay.
    CopyPng(Document),
    /// Export annotated document to disk (`save_dir` or CLI `--output`), then close overlay.
    SavePng(Document),
    /// Open one floating pin overlay at its captured monitor & position.
    Pin(PinTarget),
    /// Open multiple independent floating pins (one per selected region).
    PinMultiple(Vec<PinTarget>),
    /// Run OCR on the rendered annotated crop and copy text to clipboard.
    Ocr(Document),
    /// Upload rendered annotated crop to configured endpoint and copy URL.
    Upload(Document),
    /// Copy decoded QR code text found inside the selection.
    CopyQr(String),
    /// Send rendered capture to Syl (`syl ask` / overlay).
    AskSyl(Document),
    /// Start live MP4 video or animated GIF recording of the selected region.
    StartRecording {
        rect: PhysicalRect,
        logical_rect: RectF,
        monitor_name: String,
        monitor_display_id: i64,
        monitor_logical: LogicalRect,
        monitor_scale: f32,
        kind: RecordKind,
        audio: AudioMode,
    },
    /// Start live vertical scrolling screenshot capture on the selected region.
    StartScrolling {
        rect: PhysicalRect,
        logical_rect: RectF,
        monitor_name: String,
        monitor_display_id: i64,
    },
    /// Copy `#RRGGBB` under cursor to clipboard, then close overlay.
    CopyHex(String),
    /// Cancel and close overlay without exporting.
    Cancel,
}

/// Cached snap hierarchy candidates for a physical cursor coordinate.
#[derive(Clone, Debug)]
struct SnapCache {
    px: (u32, u32),
    with_visual_boxes: bool,
    candidates: Vec<(RectF, String)>,
}

/// Pure per-monitor capture & annotation session state.
/// Layers live in monitor-local logical points during editing and are mapped cleanly
/// to physical output pixels when exporting a `Document`.
#[derive(Clone, Debug)]
pub struct SelectionSession {
    pub monitor: MonitorGeometry,
    pub frame: Arc<CaptureFrame>,
    pub phase: SelectionPhase,
    /// Active crop region (receives resize handles).
    pub crop: Option<RectF>,
    /// Additional selected regions when multi-region selection is active.
    pub extra_crops: Vec<RectF>,
    /// When `true`, dragging outside the current crop adds a new region instead of replacing.
    pub multi_region_mode: bool,
    /// Layout mode when exporting multiple regions.
    pub multi_layout: MultiLayout,
    /// Optional aspect ratio lock (`Free`, `1:1`, `4:3`, `16:9`, `9:16`).
    pub aspect_preset: AspectPreset,
    /// Optional export resolution scaling (`Native`, `@1x`, `50%`).
    pub export_scale: ExportScale,
    /// Recording audio source preference (for quick Record Video button).
    pub record_audio: AudioMode,
    pub cursor: Option<Pt>,
    pub windows: Vec<WindowCandidate>,
    pub window_snap_enabled: bool,
    /// Hierarchy level controlled by scroll wheel in `Idle` (0 = finest visual box / window).
    pub snap_level: usize,
    /// `true` when the active `crop` was produced by a single-click hover snap and has not yet
    /// been manually moved/resized/annotated.
    pub last_crop_from_snap: bool,
    /// When `true` (or while `alt_held` in `Idle`), displays the 4-way auto pixel ruler.
    pub ruler_active: bool,
    pub alt_held: bool,
    /// Decoded QR payload detected in the current crop (populated lazily by UI/worker).
    pub detected_qr: Option<String>,
    pub active_tool: Tool,
    pub prev_draw_tool: Tool,
    pub active_color: Rgba8,
    pub stroke_width: f32,
    // Per-tool options
    pub arrow_double: bool,
    pub arrow_dashed: bool,
    pub shape_kind: ShapeKind,
    pub rect_fill: FillStyle,
    pub rect_corner_radius: f32,
    pub rect_dashed: bool,
    pub stroke_opacity: f32,
    pub highlighter_opacity: f32,
    pub redact_mode: RedactMode,
    pub pixelate_block_px: u32,
    pub blur_radius: u32,
    pub solid_redact_color: Rgba8,
    pub text_bg: TextBg,
    pub text_mono: bool,
    pub text_size: f32,
    pub step_radius: f32,
    pub step_next_override: Option<u32>,
    pub spotlight_dim: f32,
    // Frame, export, and transform/resize state
    pub clean_frame: bool,
    pub clean_frame_padding: u32,
    pub clean_frame_style: CleanFrameStyle,
    pub export_format: ImageFormat,
    pub jpeg_quality: u8,
    pub transform: ImageTransform,
    pub source_crop_phys: Option<PhysicalRect>,
    pub transform_rev: u64,
    pub resize: ImageResize,
    pub resize_lock_aspect: bool,
    pub escape_always_cancels: bool,
    pub shift_held: bool,
    /// Non-destructive Eyedropper feedback (`("#RRGGBB", Rgba8)`).
    pub picked_color_feedback: Option<(String, Rgba8)>,
    /// Ordered layer stack (bottom -> top Z-order) in monitor-local logical points.
    pub layers: Vec<Layer>,
    pub next_layer_id: u64,
    pub undo_stack: Vec<Command>,
    pub redo_stack: Vec<Command>,
    /// Currently dragged (uncommitted) annotation preview.
    pub draft: Option<Annotation>,
    /// Currently selected layer index when in `Tool::Select`.
    pub selected_annotation: Option<usize>,
    /// Active inline text placement point (while user types into Rune `TextEdit`).
    pub editing_text_pos: Option<Pt>,
    /// When `Some(idx)`, the active inline `TextEdit` is re-editing an existing `Annotation::Text`.
    pub editing_text_index: Option<usize>,
    /// Incremented whenever pixel-modifying layers (`Redact`, `Spotlight`, `SmartErase`) change.
    pub redact_revision: u64,
    /// Incremented whenever `layers` mutates (drives pre-triangulated GPU `Area` cache).
    pub annotations_rev: u64,
    cached_snap: Option<SnapCache>,
}

impl SelectionSession {
    pub fn new(monitor: MonitorGeometry, frame: Arc<CaptureFrame>, config: &Config) -> Self {
        let active_color =
            Rgba8::from_hex(&config.appearance.default_color).unwrap_or(PALETTE_6[0]);
        let custom_frame_col =
            Rgba8::from_hex(&config.appearance.clean_frame_custom_color).unwrap_or(Rgba8::rgb(24, 27, 34));
        let clean_frame_style = CleanFrameStyle {
            preset: config.appearance.clean_frame_preset,
            custom_color: custom_frame_col,
            padding: config.appearance.clean_frame_padding,
            corner_radius: config.appearance.clean_frame_radius,
            shadow: config.appearance.clean_frame_shadow,
        };
        Self {
            monitor,
            frame,
            phase: SelectionPhase::Idle,
            crop: None,
            extra_crops: Vec::new(),
            multi_region_mode: false,
            multi_layout: MultiLayout::Spatial,
            aspect_preset: AspectPreset::Free,
            export_scale: config.general.export_scale,
            record_audio: config.record.audio,
            cursor: None,
            windows: Vec::new(),
            window_snap_enabled: config.capture.window_snap,
            snap_level: 0,
            last_crop_from_snap: false,
            ruler_active: false,
            alt_held: false,
            detected_qr: None,
            active_tool: Tool::Select,
            prev_draw_tool: Tool::Select,
            active_color,
            stroke_width: config.appearance.default_stroke_width,
            arrow_double: false,
            arrow_dashed: false,
            shape_kind: ShapeKind::Rect,
            rect_fill: FillStyle::Outline,
            rect_corner_radius: 0.0,
            rect_dashed: false,
            stroke_opacity: 1.0,
            highlighter_opacity: 0.34,
            redact_mode: config.appearance.redact_mode,
            pixelate_block_px: config.appearance.pixelate_block_px,
            blur_radius: config.appearance.blur_radius,
            solid_redact_color: Rgba8::rgb(10, 10, 12),
            text_bg: TextBg::DarkPill,
            text_mono: false,
            text_size: 18.0,
            step_radius: 14.0,
            step_next_override: None,
            spotlight_dim: 0.58,
            clean_frame: config.appearance.clean_frame,
            clean_frame_padding: config.appearance.clean_frame_padding,
            clean_frame_style,
            export_format: config.general.format,
            jpeg_quality: config.general.jpeg_quality,
            transform: ImageTransform::IDENTITY,
            source_crop_phys: None,
            transform_rev: 0,
            resize: ImageResize::Original,
            resize_lock_aspect: true,
            escape_always_cancels: config.general.escape_always_cancels,
            shift_held: false,
            picked_color_feedback: None,
            layers: Vec::new(),
            next_layer_id: 1,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            draft: None,
            selected_annotation: None,
            editing_text_pos: None,
            editing_text_index: None,
            redact_revision: 0,
            annotations_rev: 0,
            cached_snap: None,
        }
    }

    pub fn set_windows(&mut self, windows: Vec<WindowCandidate>) {
        self.windows = windows;
        self.cached_snap = None;
    }

    pub fn view_size(&self) -> (f32, f32) {
        self.monitor.logical_size()
    }

    /// All non-empty selected regions in order (`extra_crops` followed by active `crop`).
    pub fn all_crops(&self) -> Vec<RectF> {
        let mut out = Vec::with_capacity(self.extra_crops.len() + 1);
        for &r in &self.extra_crops {
            if !r.is_empty() {
                out.push(r);
            }
        }
        if let Some(c) = self.crop.filter(|r| !r.is_empty()) {
            out.push(c);
        }
        out
    }

    pub fn region_count(&self) -> usize {
        self.extra_crops.len() + usize::from(self.crop.is_some_and(|r| !r.is_empty()))
    }

    /// Bounding box enclosing all selected regions (used for Spatial multi-region export & live annotations).
    pub fn union_crop(&self) -> Option<RectF> {
        let crops = self.all_crops();
        if crops.is_empty() {
            return None;
        }
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for r in crops {
            min_x = min_x.min(r.x);
            min_y = min_y.min(r.y);
            max_x = max_x.max(r.right());
            max_y = max_y.max(r.bottom());
        }
        let w = (max_x - min_x).max(0.0);
        let h = (max_y - min_y).max(0.0);
        (w > 0.0 && h > 0.0).then_some(RectF::new(min_x, min_y, w, h))
    }

    pub fn physical_crop(&self) -> Option<PhysicalRect> {
        if let Some(src) = self.source_crop_phys {
            return (!src.is_empty()).then_some(src);
        }
        let rect = self.crop?;
        let phys = self.monitor.logical_to_physical(rect);
        (!phys.is_empty()).then_some(phys)
    }

    /// Effective physical pixel dimensions after transform + resize/export_scale.
    pub fn output_pixel_dims(&self) -> (u32, u32) {
        let phys = self.physical_crop().unwrap_or_else(|| {
            PhysicalRect::new(0, 0, self.frame.width, self.frame.height)
        });
        let (tw, th) = self.transform.transformed_dims(phys.width, phys.height);
        self.resize.resolve_dimensions(
            tw,
            th,
            self.export_scale,
            self.monitor.scale.max(1.0) as f32,
        )
    }

    /// Post-transform (before resize) physical dimensions of the active crop.
    pub fn transformed_crop_dims(&self) -> (u32, u32) {
        let phys = self.physical_crop().unwrap_or_else(|| {
            PhysicalRect::new(0, 0, self.frame.width, self.frame.height)
        });
        self.transform.transformed_dims(phys.width, phys.height)
    }

    /// Snap hierarchy at the current cursor in `Idle`:
    /// level 0 = exact compositor window (when under cursor), then verified straight-border
    /// visual UI panels inside that window (smallest -> largest), then full display.
    pub fn snap_candidates_at(&self, pt: Pt) -> Vec<(RectF, String)> {
        self.snap_candidates_at_mode(pt, true)
    }

    fn snap_candidates_at_mode(&self, pt: Pt, include_visual_boxes: bool) -> Vec<(RectF, String)> {
        let (vw, vh) = self.view_size();
        let mut out: Vec<(RectF, String)> = Vec::new();
        let (px, py) = self.monitor.logical_point_to_physical(pt);
        let (sx, sy) = self.monitor.scale_xy();

        let hovered_win = self.windows.iter().find(|w| w.rect.contains(pt));
        let search_bounds = if let Some(win) = hovered_win {
            let wr = win.rect.clamped(vw, vh);
            if !wr.is_empty() {
                let label = if win.title.is_empty() {
                    win.class.clone()
                } else {
                    let short: String = win.title.chars().take(34).collect();
                    format!("{} · {}", win.class, short)
                };
                out.push((wr, label));
                Some(self.monitor.logical_to_physical(wr))
            } else {
                None
            }
        } else {
            None
        };

        if include_visual_boxes {
            let visual = detect_visual_boxes(&self.frame, px, py, search_bounds);
            for vb in visual {
                let logical = RectF::new(vb.x / sx, vb.y / sy, vb.w / sx, vb.h / sy).clamped(vw, vh);
                let dup = out.iter().any(|(r, _)| {
                    (r.x - logical.x).abs() < 10.0
                        && (r.y - logical.y).abs() < 10.0
                        && (r.w - logical.w).abs() < 14.0
                        && (r.h - logical.h).abs() < 14.0
                });
                if !dup && logical.w >= 40.0 && logical.h >= 24.0 {
                    let label = format!("Panel {} × {}", vb.w.round() as u32, vb.h.round() as u32);
                    out.push((logical, label));
                }
            }
        }
        let full = RectF::new(0.0, 0.0, vw, vh);
        if !out
            .iter()
            .any(|(r, _)| (r.w - vw).abs() < 8.0 && (r.h - vh).abs() < 8.0)
        {
            out.push((full, format!("Display {}", self.monitor.name)));
        }
        out
    }

    /// Active hover snap rectangle + label respecting `snap_level` (controlled by scroll wheel in `Idle`).
    pub fn hovered_snap(&self) -> Option<(RectF, String)> {
        if !self.window_snap_enabled || self.phase != SelectionPhase::Idle {
            return None;
        }
        let pt = self.cursor?;
        let (px, py) = self.monitor.logical_point_to_physical(pt);
        let want_visual = self.snap_level > 0 || self.windows.iter().all(|w| !w.rect.contains(pt));
        let computed;
        let candidates: &[(RectF, String)] = match &self.cached_snap {
            Some(c)
                if (!want_visual || c.with_visual_boxes)
                    && c.px.0.abs_diff(px) <= 6
                    && c.px.1.abs_diff(py) <= 6 =>
            {
                &c.candidates
            }
            _ => {
                computed = self.snap_candidates_at_mode(pt, want_visual);
                &computed
            }
        };
        if candidates.is_empty() {
            return None;
        }
        let idx = self.snap_level.min(candidates.len() - 1);
        let (rect, mut label) = candidates[idx].clone();
        if candidates.len() > 1 {
            label.push_str(&format!(" · {}/{}", idx + 1, candidates.len()));
        }
        Some((rect, label))
    }

    /// Cycle snap hierarchy level via scroll wheel in `Idle`.
    pub fn step_snap_level(&mut self, delta: i32) {
        if let Some(pt) = self.cursor {
            self.refresh_snap_cache_with(pt, true);
            let len = self
                .cached_snap
                .as_ref()
                .map(|c| c.candidates.len())
                .unwrap_or(0);
            if len == 0 {
                self.snap_level = 0;
                return;
            }
            let cur = self.snap_level.min(len - 1) as i32;
            self.snap_level = (cur + delta).rem_euclid(len as i32) as usize;
        }
    }

    fn refresh_snap_cache(&mut self, pt: Pt) {
        if !self.window_snap_enabled || self.phase != SelectionPhase::Idle {
            return;
        }
        let want_visual = self.snap_level > 0 || self.windows.iter().all(|w| !w.rect.contains(pt));
        self.refresh_snap_cache_with(pt, want_visual);
    }

    fn refresh_snap_cache_with(&mut self, pt: Pt, include_visual_boxes: bool) {
        if !self.window_snap_enabled || self.phase != SelectionPhase::Idle {
            return;
        }
        let (px, py) = self.monitor.logical_point_to_physical(pt);
        let fresh = self.cached_snap.as_ref().is_some_and(|c| {
            (!include_visual_boxes || c.with_visual_boxes)
                && c.px.0.abs_diff(px) <= 6
                && c.px.1.abs_diff(py) <= 6
        });
        if !fresh {
            let candidates = self.snap_candidates_at_mode(pt, include_visual_boxes);
            self.cached_snap = Some(SnapCache {
                px: (px, py),
                with_visual_boxes: include_visual_boxes,
                candidates,
            });
        }
    }

    /// Top-most window under the cursor when in `Idle` mode and `window_snap_enabled`.
    pub fn hovered_window(&self) -> Option<&WindowCandidate> {
        if !self.window_snap_enabled || self.phase != SelectionPhase::Idle {
            return None;
        }
        let pt = self.cursor?;
        self.windows.iter().find(|w| w.rect.contains(pt))
    }

    /// Active 4-way pixel ruler measurement under cursor when `ruler_active || alt_held` in `Idle`.
    pub fn active_pixel_ruler(&self) -> Option<PixelRuler> {
        if self.phase != SelectionPhase::Idle || !(self.ruler_active || self.alt_held) {
            return None;
        }
        let (px, py, _) = self.cursor_pixel()?;
        Some(measure_pixel_ruler(&self.frame, px, py, 18))
    }

    /// Physical pixel coordinate and color directly under the cursor (accounting for active transform).
    pub fn cursor_pixel(&self) -> Option<(u32, u32, Rgba8)> {
        let pt = self.cursor?;
        if let (Some(crop), Some(phys)) = (self.crop, self.source_crop_phys)
            && !self.transform.is_identity()
            && crop.contains(pt)
        {
            let u = ((pt.x - crop.x) / crop.w.max(1.0)).clamp(0.0, 0.9999);
            let v = ((pt.y - crop.y) / crop.h.max(1.0)).clamp(0.0, 0.9999);
            let (tw, th) = self.transform.transformed_dims(phys.width, phys.height);
            let tx = (u * tw as f32).floor() as u32;
            let ty = (v * th as f32).floor() as u32;
            let (ox, oy) = map_transformed_pixel_to_source(tx, ty, phys.width, phys.height, self.transform);
            let sx = (phys.x + ox).min(self.frame.width.saturating_sub(1));
            let sy = (phys.y + oy).min(self.frame.height.saturating_sub(1));
            return Some((sx, sy, self.frame.sample(sx, sy)));
        }
        let (px, py) = self.monitor.logical_point_to_physical(pt);
        Some((px, py, self.frame.sample(px, py)))
    }

    pub fn toggle_multi_region(&mut self) {
        self.multi_region_mode = !self.multi_region_mode;
    }

    pub fn cycle_multi_layout(&mut self) {
        self.multi_layout = self.multi_layout.next();
    }

    pub fn cycle_aspect_preset(&mut self) {
        let next = self.aspect_preset.next();
        self.set_aspect_preset(next);
    }

    pub fn set_aspect_preset(&mut self, preset: AspectPreset) {
        self.aspect_preset = preset;
        if let Some(ratio) = preset.ratio()
            && self.source_crop_phys.is_none()
            && let Some(crop) = self.crop
            && !crop.is_empty()
        {
            let (vw, vh) = self.view_size();
            let cx = crop.x + crop.w * 0.5;
            let cy = crop.y + crop.h * 0.5;
            let mut nw = crop.w;
            let mut nh = (nw / ratio).max(16.0);
            if nh > vh {
                nh = vh;
                nw = (nh * ratio).min(vw);
            }
            if nw > vw {
                nw = vw;
                nh = (nw / ratio).min(vh);
            }
            let nx = (cx - nw * 0.5).clamp(0.0, (vw - nw).max(0.0));
            let ny = (cy - nh * 0.5).clamp(0.0, (vh - nh).max(0.0));
            self.crop = Some(RectF::new(nx, ny, nw, nh));
            self.last_crop_from_snap = false;
        }
    }

    pub fn cycle_export_scale(&mut self) {
        self.export_scale = self.export_scale.next();
    }

    pub fn cycle_export_format(&mut self) {
        self.export_format = match self.export_format {
            ImageFormat::Png => ImageFormat::Webp,
            ImageFormat::Webp => ImageFormat::Jpeg,
            ImageFormat::Jpeg => ImageFormat::Png,
        };
    }

    pub fn set_export_format(&mut self, fmt: ImageFormat) {
        self.export_format = fmt;
    }

    pub fn set_jpeg_quality(&mut self, q: u8) {
        self.jpeg_quality = q.clamp(1, 100);
    }

    pub fn cycle_record_audio(&mut self) {
        self.record_audio = self.record_audio.next();
    }

    pub fn toggle_ruler(&mut self) {
        self.ruler_active = !self.ruler_active;
    }

    /// Apply a previously captured physical rectangle (`L` / `--last`).
    pub fn select_physical_region(&mut self, phys: PhysicalRect) {
        let (vw, vh) = self.view_size();
        let logical = self.monitor.physical_to_logical(phys).clamped(vw, vh);
        if !logical.is_empty() {
            self.crop = Some(logical);
            self.extra_crops.clear();
            self.source_crop_phys = None;
            self.transform = ImageTransform::IDENTITY;
            self.last_crop_from_snap = false;
            self.phase = SelectionPhase::Selected;
        }
    }

    /// Interactive handle currently hovered on the selected layer (`Tool::Select`, `Selected`).
    pub fn hovered_annotation_handle(&self) -> Option<(usize, AnnotationHandle)> {
        if self.active_tool != Tool::Select || self.phase != SelectionPhase::Selected {
            return None;
        }
        let idx = self.selected_annotation?;
        let layer = self.layers.get(idx)?;
        if !layer.visible || layer.locked {
            return None;
        }
        let pt = self.cursor?;
        hit_test_annotation_handle(&layer.annotation, pt, HANDLE_HIT_RADIUS).map(|h| (idx, h))
    }

    /// Top-most visible, unlocked layer under the cursor when in `Tool::Select` and `Selected`.
    pub fn hovered_annotation(&self) -> Option<usize> {
        if self.active_tool != Tool::Select || self.phase != SelectionPhase::Selected {
            return None;
        }
        let pt = self.cursor?;
        if self.hovered_annotation_handle().is_some() {
            return self.selected_annotation;
        }
        if let Some(crop) = self.crop
            && self.source_crop_phys.is_none()
            && matches!(hit_test_crop(crop, pt, HANDLE_HIT_RADIUS), Some(h) if h != Handle::Move)
        {
            return None;
        }
        self.layers
            .iter()
            .enumerate()
            .rev()
            .find(|(_, l)| {
                l.visible && !l.locked && hit_test_annotation(&l.annotation, pt, ANNOTATION_HIT_TOLERANCE)
            })
            .map(|(i, _)| i)
    }

    /// Top-most visible, unlocked layer under the cursor when in `Tool::Eraser` and `Selected`.
    pub fn hovered_erasable(&self) -> Option<usize> {
        if self.active_tool != Tool::Eraser || self.phase != SelectionPhase::Selected {
            return None;
        }
        let pt = self.cursor?;
        self.layers
            .iter()
            .enumerate()
            .rev()
            .find(|(_, l)| {
                l.visible && !l.locked && hit_test_annotation(&l.annotation, pt, ANNOTATION_HIT_TOLERANCE)
            })
            .map(|(i, _)| i)
    }

    /// Current hovered crop handle (only when in `Tool::Select` and `Selected`).
    pub fn hovered_handle(&self) -> Option<Handle> {
        if self.active_tool != Tool::Select || self.phase != SelectionPhase::Selected {
            return None;
        }
        let pt = self.cursor?;
        let crop = self.crop?;
        let h = hit_test_crop(crop, pt, HANDLE_HIT_RADIUS)?;
        if self.source_crop_phys.is_some() && h != Handle::Move {
            return None;
        }
        Some(h)
    }

    pub fn next_step_number(&self) -> u32 {
        if let Some(n) = self.step_next_override {
            return n;
        }
        self.layers
            .iter()
            .filter_map(|l| match l.annotation {
                Annotation::Step { number, .. } => Some(number),
                _ => None,
            })
            .max()
            .unwrap_or(0)
            + 1
    }

    pub fn reset_step_counter(&mut self) {
        self.step_next_override = Some(1);
    }

    pub fn select_tool(&mut self, tool: Tool) {
        if self.active_tool != Tool::Eyedropper {
            self.prev_draw_tool = self.active_tool;
        }
        self.active_tool = tool;
        self.draft = None;
        if matches!(self.phase, SelectionPhase::Erasing { .. }) {
            self.phase = if self.crop.is_some() {
                SelectionPhase::Selected
            } else {
                SelectionPhase::Idle
            };
        }
        if tool != Tool::Select && tool != Tool::Eyedropper {
            self.selected_annotation = None;
        }
        if tool != Tool::Text {
            self.editing_text_pos = None;
            self.editing_text_index = None;
        }
    }

    fn update_selected_layer(&mut self, mutator: impl FnOnce(&mut Layer) -> (bool, bool)) -> bool {
        let Some(idx) = self.selected_annotation else {
            return false;
        };
        let Some(existing) = self.layers.get(idx).cloned() else {
            return false;
        };
        if existing.locked {
            return false;
        }
        let mut updated = existing.clone();
        let (changed, touched_px) = mutator(&mut updated);
        if changed && updated != existing {
            self.layers[idx] = updated.clone();
            self.undo_stack.push(Command::Replace {
                index: idx,
                old: existing,
                new: updated,
            });
            self.redo_stack.clear();
            self.annotations_rev += 1;
            if touched_px {
                self.redact_revision += 1;
            }
            return true;
        }
        false
    }

    pub fn set_color(&mut self, color: Rgba8) {
        self.active_color = color;
        if self.redact_mode == RedactMode::Solid {
            self.solid_redact_color = color;
        }
        self.update_selected_layer(|l| {
            let changed = l.annotation.set_color(color);
            (changed, false)
        });
    }

    pub fn set_stroke_width(&mut self, width: f32) {
        let w = width.clamp(1.5, 24.0);
        self.stroke_width = w;
        self.update_selected_layer(|l| {
            let changed = match &mut l.annotation {
                Annotation::Arrow { width: aw, .. }
                | Annotation::Rect { width: aw, .. }
                | Annotation::Freehand { width: aw, .. } => {
                    *aw = w;
                    true
                }
                Annotation::Highlighter { width: hw, .. } => {
                    *hw = (w * 4.2).clamp(12.0, 40.0);
                    true
                }
                Annotation::Text { size, .. } => {
                    *size = (w * 3.8 + 6.0).clamp(11.0, 72.0);
                    true
                }
                Annotation::Step { radius, .. } => {
                    *radius = (w * 2.2 + 8.0).clamp(10.0, 40.0);
                    true
                }
                _ => false,
            };
            (changed, false)
        });
    }

    pub fn adjust_stroke_width(&mut self, delta: f32) {
        if let Some(idx) = self.selected_annotation
            && let Some(existing) = self.layers.get(idx).cloned()
            && !existing.locked
        {
            let mut updated = existing.clone();
            let changed = match &mut updated.annotation {
                Annotation::Arrow { width, .. }
                | Annotation::Rect { width, .. }
                | Annotation::Freehand { width, .. } => {
                    *width = (*width + delta).clamp(1.5, 24.0);
                    true
                }
                Annotation::Highlighter { width, .. } => {
                    *width = (*width + delta * 3.0).clamp(10.0, 48.0);
                    true
                }
                Annotation::Text { size, .. } => {
                    *size = (*size + delta * 3.0).clamp(11.0, 72.0);
                    true
                }
                Annotation::Step { radius, .. } => {
                    *radius = (*radius + delta * 2.0).clamp(10.0, 40.0);
                    true
                }
                _ => false,
            };
            if changed && updated != existing {
                self.layers[idx] = updated.clone();
                if let Some(Command::Replace { index, new, .. }) = self.undo_stack.last_mut()
                    && *index == idx
                {
                    *new = updated;
                } else {
                    self.undo_stack.push(Command::Replace {
                        index: idx,
                        old: existing,
                        new: updated,
                    });
                }
                self.redo_stack.clear();
                self.annotations_rev += 1;
                return;
            }
        }
        self.stroke_width = (self.stroke_width + delta).clamp(1.5, 24.0);
    }

    // --- Per-tool option setters (apply to both defaults and selected layer) ---

    pub fn set_arrow_double(&mut self, double_headed: bool) {
        self.arrow_double = double_headed;
        self.update_selected_layer(|l| {
            if let Annotation::Arrow {
                double_headed: dh, ..
            } = &mut l.annotation
            {
                *dh = double_headed;
                return (true, false);
            }
            (false, false)
        });
    }

    pub fn set_arrow_dashed(&mut self, dashed: bool) {
        self.arrow_dashed = dashed;
        self.update_selected_layer(|l| {
            if let Annotation::Arrow { dashed: d, .. } = &mut l.annotation {
                *d = dashed;
                return (true, false);
            }
            (false, false)
        });
    }

    pub fn set_shape_kind(&mut self, kind: ShapeKind) {
        self.shape_kind = kind;
        self.update_selected_layer(|l| {
            if let Annotation::Rect { shape, .. } = &mut l.annotation {
                *shape = kind;
                return (true, false);
            }
            (false, false)
        });
    }

    pub fn set_rect_fill(&mut self, fill_style: FillStyle) {
        self.rect_fill = fill_style;
        self.update_selected_layer(|l| {
            if let Annotation::Rect { fill, .. } = &mut l.annotation {
                *fill = fill_style;
                return (true, false);
            }
            (false, false)
        });
    }

    pub fn set_rect_corner_radius(&mut self, r: f32) {
        let r = r.clamp(0.0, 32.0);
        self.rect_corner_radius = r;
        self.update_selected_layer(|l| {
            if let Annotation::Rect { corner_radius, .. } = &mut l.annotation {
                *corner_radius = r;
                return (true, false);
            }
            (false, false)
        });
    }

    pub fn set_rect_dashed(&mut self, dashed: bool) {
        self.rect_dashed = dashed;
        self.update_selected_layer(|l| {
            if let Annotation::Rect { dashed: d, .. } = &mut l.annotation {
                *d = dashed;
                return (true, false);
            }
            (false, false)
        });
    }

    pub fn set_stroke_opacity(&mut self, op: f32) {
        let op = op.clamp(0.1, 1.0);
        if self.active_tool == Tool::Highlighter {
            self.highlighter_opacity = op;
        } else {
            self.stroke_opacity = op;
        }
        self.update_selected_layer(|l| match &mut l.annotation {
            Annotation::Freehand { opacity, .. } | Annotation::Highlighter { opacity, .. } => {
                *opacity = op;
                (true, false)
            }
            _ => (false, false),
        });
    }

    pub fn set_redact_mode(&mut self, mode: RedactMode) {
        self.redact_mode = mode;
        let new_kind = self.current_redact_kind();
        self.update_selected_layer(|l| {
            if let Annotation::Redact { kind, .. } = &mut l.annotation {
                let touched_px =
                    !matches!(kind, RedactKind::Solid { .. }) || !matches!(new_kind, RedactKind::Solid { .. });
                *kind = new_kind;
                return (true, touched_px);
            }
            (false, false)
        });
    }

    pub fn adjust_redact_strength(&mut self, delta: i32) {
        match self.redact_mode {
            RedactMode::Pixelate => {
                self.pixelate_block_px =
                    (self.pixelate_block_px as i32 + delta).clamp(4, 48) as u32;
            }
            RedactMode::Blur => {
                self.blur_radius = (self.blur_radius as i32 + delta).clamp(2, 36) as u32;
            }
            RedactMode::Solid => {}
        }
        let next = self.current_redact_kind();
        self.update_selected_layer(|l| {
            if let Annotation::Redact { kind, .. } = &mut l.annotation {
                *kind = next;
                return (true, true);
            }
            (false, false)
        });
    }

    pub fn set_text_bg(&mut self, bg_mode: TextBg) {
        self.text_bg = bg_mode;
        self.update_selected_layer(|l| {
            if let Annotation::Text { bg, .. } = &mut l.annotation {
                *bg = bg_mode;
                return (true, false);
            }
            (false, false)
        });
    }

    pub fn set_text_mono(&mut self, mono_flag: bool) {
        self.text_mono = mono_flag;
        self.update_selected_layer(|l| {
            if let Annotation::Text { mono, .. } = &mut l.annotation {
                *mono = mono_flag;
                return (true, false);
            }
            (false, false)
        });
    }

    pub fn set_text_size(&mut self, sz: f32) {
        let sz = sz.clamp(11.0, 72.0);
        self.text_size = sz;
        self.update_selected_layer(|l| {
            if let Annotation::Text { size, .. } = &mut l.annotation {
                *size = sz;
                return (true, false);
            }
            (false, false)
        });
    }

    pub fn set_step_radius(&mut self, rad: f32) {
        let rad = rad.clamp(10.0, 36.0);
        self.step_radius = rad;
        self.update_selected_layer(|l| {
            if let Annotation::Step { radius, .. } = &mut l.annotation {
                *radius = rad;
                return (true, false);
            }
            (false, false)
        });
    }

    pub fn set_spotlight_dim(&mut self, dim: f32) {
        let dim = dim.clamp(0.2, 0.88);
        self.spotlight_dim = dim;
        self.update_selected_layer(|l| {
            if let Annotation::Spotlight { dim_opacity, .. } = &mut l.annotation {
                *dim_opacity = dim;
                return (true, true);
            }
            (false, false)
        });
    }

    pub fn set_clean_frame_preset(&mut self, preset: FramePreset) {
        self.clean_frame_style.preset = preset;
        self.clean_frame = true;
    }

    pub fn set_clean_frame_padding(&mut self, pad: u32) {
        let p = pad.clamp(8, 128);
        self.clean_frame_padding = p;
        self.clean_frame_style.padding = p;
        self.clean_frame = true;
    }

    pub fn set_clean_frame_radius(&mut self, r: u32) {
        self.clean_frame_style.corner_radius = r.clamp(0, 32);
        self.clean_frame = true;
    }

    pub fn toggle_clean_frame_shadow(&mut self) {
        self.clean_frame_style.shadow = !self.clean_frame_style.shadow;
        self.clean_frame = true;
    }

    pub fn set_resize_percent(&mut self, pct: u16) {
        self.resize = ImageResize::ScalePercent(pct).clamped();
    }

    pub fn set_resize_custom(&mut self, width: u32, height: u32) {
        self.resize = ImageResize::Custom { width, height }.clamped();
    }

    /// Toggle style (`Tab`) on the currently selected layer (`Rect` fill, `Text` pill,
    /// `Redact` Pixelate/Blur/Solid). Returns `true` if a selected layer was toggled.
    pub fn toggle_selected_style(&mut self) -> bool {
        let Some(idx) = self.selected_annotation else {
            return false;
        };
        let Some(existing) = self.layers.get(idx).cloned() else {
            return false;
        };
        if existing.locked {
            return false;
        }
        let mut updated = existing.clone();
        let mut touched_px = false;
        let changed = match &mut updated.annotation {
            Annotation::Rect { fill, .. } => {
                *fill = fill.next();
                true
            }
            Annotation::Text { bg, .. } => {
                *bg = bg.next();
                true
            }
            Annotation::Redact { kind, .. } => {
                *kind = match kind {
                    RedactKind::Pixelate { .. } => RedactKind::Blur {
                        radius: self.blur_radius,
                    },
                    RedactKind::Blur { .. } => RedactKind::Solid {
                        color: self.solid_redact_color,
                    },
                    RedactKind::Solid { .. } => RedactKind::Pixelate {
                        block_px: self.pixelate_block_px,
                    },
                };
                touched_px = true;
                true
            }
            _ => false,
        };
        if changed && updated != existing {
            self.layers[idx] = updated.clone();
            self.undo_stack.push(Command::Replace {
                index: idx,
                old: existing,
                new: updated,
            });
            self.redo_stack.clear();
            self.annotations_rev += 1;
            if touched_px {
                self.redact_revision += 1;
            }
            return true;
        }
        false
    }

    /// Duplicate the currently selected layer (`Ctrl+D`) with a slight offset (+16, +16),
    /// auto-incrementing `Step` numbers, and select the new copy.
    pub fn duplicate_selected_annotation(&mut self) -> bool {
        let Some(idx) = self.selected_annotation else {
            return false;
        };
        let Some(layer) = self.layers.get(idx).cloned() else {
            return false;
        };
        let mut copy = layer.annotation;
        translate_annotation(&mut copy, 16.0, 16.0);
        if let Annotation::Step { number, .. } = &mut copy {
            *number = self.next_step_number();
        }
        let new_idx = self.push_layer_with_opacity(copy, layer.opacity);
        self.selected_annotation = Some(new_idx);
        true
    }

    /// Re-open inline editing for an existing `Annotation::Text` at `pt` (e.g. on double-click).
    /// Returns the existing text string so the UI can pre-fill `TextEdit`.
    pub fn try_begin_edit_text_at(&mut self, pt: Pt) -> Option<String> {
        if self.crop.is_none() || !matches!(self.active_tool, Tool::Select | Tool::Text) {
            return None;
        }
        let idx = self
            .layers
            .iter()
            .enumerate()
            .rev()
            .find(|(_, l)| {
                l.visible
                    && !l.locked
                    && matches!(l.annotation, Annotation::Text { .. })
                    && hit_test_annotation(&l.annotation, pt, ANNOTATION_HIT_TOLERANCE)
            })
            .map(|(i, _)| i)?;
        let Annotation::Text { pos, text, .. } = &self.layers.get(idx)?.annotation else {
            return None;
        };
        let existing = text.clone();
        self.editing_text_pos = Some(*pos);
        self.editing_text_index = Some(idx);
        self.selected_annotation = Some(idx);
        self.phase = SelectionPhase::Selected;
        Some(existing)
    }

    pub fn toggle_redact_mode(&mut self) {
        let next = self.redact_mode.toggled();
        self.set_redact_mode(next);
    }

    pub fn toggle_rect_filled(&mut self) {
        let next = self.rect_fill.next();
        self.set_rect_fill(next);
    }

    pub fn toggle_text_bg(&mut self) {
        let next = self.text_bg.next();
        self.set_text_bg(next);
    }

    pub fn toggle_clean_frame(&mut self) {
        self.clean_frame = !self.clean_frame;
    }

    pub fn toggle_window_snap(&mut self) {
        self.window_snap_enabled = !self.window_snap_enabled;
        self.cached_snap = None;
    }

    fn push_layer_with_opacity(&mut self, ann: Annotation, opacity: f32) -> usize {
        let affects_px = ann.affects_pixels();
        let id = self.next_layer_id;
        self.next_layer_id += 1;
        let mut layer = Layer::new(id, ann);
        layer.opacity = opacity.clamp(0.05, 1.0);
        self.layers.push(layer.clone());
        self.undo_stack.push(Command::Push(layer));
        self.redo_stack.clear();
        self.last_crop_from_snap = false;
        self.annotations_rev += 1;
        if affects_px {
            self.redact_revision += 1;
        }
        self.layers.len() - 1
    }

    pub fn push_annotation(&mut self, ann: Annotation) {
        self.push_layer_with_opacity(ann, 1.0);
    }

    /// Paste or drop an image onto the canvas as a movable, resizable layer.
    pub fn paste_image_layer(&mut self, frame: Arc<CaptureFrame>, at: Option<Pt>) -> bool {
        if frame.width == 0 || frame.height == 0 {
            return false;
        }
        if self.crop.is_none() {
            self.select_fullscreen();
        }
        let Some(crop) = self.crop else {
            return false;
        };
        let (sx, sy) = self.monitor.scale_xy();
        let mut lw = frame.width as f32 / sx;
        let mut lh = frame.height as f32 / sy;
        let max_w = (crop.w * 0.65).max(48.0);
        let max_h = (crop.h * 0.65).max(48.0);
        if lw > max_w || lh > max_h {
            let k = (max_w / lw).min(max_h / lh);
            lw *= k;
            lh *= k;
        }
        lw = lw.max(24.0);
        lh = lh.max(24.0);
        let center = at.unwrap_or_else(|| Pt::new(crop.x + crop.w * 0.5, crop.y + crop.h * 0.5));
        let x = (center.x - lw * 0.5).clamp(crop.x, (crop.right() - lw).max(crop.x));
        let y = (center.y - lh * 0.5).clamp(crop.y, (crop.bottom() - lh).max(crop.y));
        let idx = self.push_layer_with_opacity(
            Annotation::Image {
                rect: RectF::new(x, y, lw, lh),
                frame,
                opacity: 1.0,
            },
            1.0,
        );
        self.active_tool = Tool::Select;
        self.selected_annotation = Some(idx);
        self.phase = SelectionPhase::Selected;
        true
    }

    // --- Layer management (Z-order, visibility, lock, opacity) ---

    pub fn reorder_layer(&mut self, from: usize, to: usize) -> bool {
        if from >= self.layers.len() || to >= self.layers.len() || from == to {
            return false;
        }
        let item = self.layers.remove(from);
        let affects_px = item.annotation.affects_pixels();
        self.layers.insert(to, item);
        self.undo_stack.push(Command::Reorder { from, to });
        self.redo_stack.clear();
        if let Some(sel) = self.selected_annotation {
            if sel == from {
                self.selected_annotation = Some(to);
            } else if from < to && sel > from && sel <= to {
                self.selected_annotation = Some(sel - 1);
            } else if to < from && sel >= to && sel < from {
                self.selected_annotation = Some(sel + 1);
            }
        }
        self.annotations_rev += 1;
        if affects_px {
            self.redact_revision += 1;
        }
        true
    }

    pub fn bring_selected_forward(&mut self) -> bool {
        let Some(idx) = self.selected_annotation else {
            return false;
        };
        if idx + 1 >= self.layers.len() {
            return false;
        }
        self.reorder_layer(idx, idx + 1)
    }

    pub fn send_selected_backward(&mut self) -> bool {
        let Some(idx) = self.selected_annotation else {
            return false;
        };
        if idx == 0 {
            return false;
        }
        self.reorder_layer(idx, idx - 1)
    }

    pub fn bring_selected_to_front(&mut self) -> bool {
        let Some(idx) = self.selected_annotation else {
            return false;
        };
        let last = self.layers.len().saturating_sub(1);
        self.reorder_layer(idx, last)
    }

    pub fn send_selected_to_back(&mut self) -> bool {
        let Some(idx) = self.selected_annotation else {
            return false;
        };
        self.reorder_layer(idx, 0)
    }

    pub fn toggle_layer_visible(&mut self, index: usize) -> bool {
        let Some(existing) = self.layers.get(index).cloned() else {
            return false;
        };
        let mut updated = existing.clone();
        updated.visible = !updated.visible;
        let affects_px = updated.annotation.affects_pixels();
        self.layers[index] = updated.clone();
        self.undo_stack.push(Command::Replace {
            index,
            old: existing,
            new: updated,
        });
        self.redo_stack.clear();
        if self.selected_annotation == Some(index) && !self.layers[index].visible {
            self.selected_annotation = None;
        }
        self.annotations_rev += 1;
        if affects_px {
            self.redact_revision += 1;
        }
        true
    }

    pub fn toggle_layer_locked(&mut self, index: usize) -> bool {
        let Some(existing) = self.layers.get(index).cloned() else {
            return false;
        };
        let mut updated = existing.clone();
        updated.locked = !updated.locked;
        self.layers[index] = updated.clone();
        self.undo_stack.push(Command::Replace {
            index,
            old: existing,
            new: updated,
        });
        self.redo_stack.clear();
        true
    }

    pub fn set_layer_opacity(&mut self, index: usize, opacity: f32) -> bool {
        let Some(existing) = self.layers.get(index).cloned() else {
            return false;
        };
        let clamped = opacity.clamp(0.1, 1.0);
        if (existing.opacity - clamped).abs() < 1e-3 {
            return false;
        }
        let mut updated = existing.clone();
        updated.opacity = clamped;
        let affects_px = updated.annotation.affects_pixels();
        self.layers[index] = updated.clone();
        self.undo_stack.push(Command::Replace {
            index,
            old: existing,
            new: updated,
        });
        self.redo_stack.clear();
        self.annotations_rev += 1;
        if affects_px {
            self.redact_revision += 1;
        }
        true
    }

    /// Apply a discrete D4 transform (`RotateCw`, `RotateCcw`, `FlipH`, `FlipV`) to the
    /// cropped image and keep every layer aligned 1:1.
    pub fn apply_transform(&mut self, op: TransformOp) -> bool {
        if self.crop.is_none() {
            self.select_fullscreen();
        }
        let Some(old_crop) = self.crop else {
            return false;
        };
        if old_crop.is_empty() {
            return false;
        }
        let old_source_crop = self.source_crop_phys;
        let base_phys = old_source_crop.unwrap_or_else(|| self.monitor.logical_to_physical(old_crop));
        if base_phys.is_empty() {
            return false;
        }
        let new_transform = self.transform.compose(op);
        let new_source_crop = if new_transform.is_identity() && old_source_crop.is_some() {
            None
        } else {
            Some(base_phys)
        };

        let (vw, vh) = self.view_size();
        let new_crop = if new_source_crop.is_none() {
            self.monitor.physical_to_logical(base_phys).clamped(vw, vh)
        } else {
            let (phys_w, phys_h) = new_transform.transformed_dims(base_phys.width, base_phys.height);
            let (sx, sy) = self.monitor.scale_xy();
            let mut nw = (phys_w as f32 / sx).max(16.0);
            let mut nh = (phys_h as f32 / sy).max(16.0);
            let max_w = (vw - 24.0).max(64.0);
            let max_h = (vh - 124.0).max(64.0);
            if nw > max_w || nh > max_h {
                let k = (max_w / nw).min(max_h / nh);
                nw *= k;
                nh *= k;
            }
            let cx = old_crop.x + old_crop.w * 0.5;
            let cy = old_crop.y + old_crop.h * 0.5;
            let nx = (cx - nw * 0.5).clamp(0.0, (vw - nw).max(0.0));
            let ny = (cy - nh * 0.5).clamp(0.0, (vh - nh).max(0.0));
            RectF::new(nx, ny, nw, nh)
        };

        for layer in &mut self.layers {
            transform_annotation_in_rect(&mut layer.annotation, op, old_crop, new_crop);
        }
        self.transform = new_transform;
        self.source_crop_phys = new_source_crop;
        self.crop = Some(new_crop);
        self.extra_crops.clear();
        self.last_crop_from_snap = false;
        self.undo_stack.push(Command::Transform {
            op,
            old_crop,
            new_crop,
            old_source_crop,
            new_source_crop,
        });
        self.redo_stack.clear();
        self.transform_rev += 1;
        self.annotations_rev += 1;
        self.redact_revision += 1;
        true
    }

    pub fn reset_transforms(&mut self) -> bool {
        let mut changed = false;
        if self.resize != ImageResize::Original {
            self.resize = ImageResize::Original;
            changed = true;
        }
        if !self.transform.is_identity() {
            let k = self.transform.quarter_turns % 4;
            for _ in 0..k {
                self.apply_transform(TransformOp::RotateCcw);
            }
            if self.transform.flip_h {
                self.apply_transform(TransformOp::FlipH);
            }
            changed = true;
        }
        changed
    }

    pub fn delete_selected_annotation(&mut self) -> bool {
        if let Some(idx) = self.selected_annotation.take() {
            if idx >= self.layers.len() || self.layers[idx].locked {
                return false;
            }
            let removed = self.layers.remove(idx);
            let affects_px = removed.annotation.affects_pixels();
            self.undo_stack.push(Command::Remove {
                index: idx,
                layer: removed,
            });
            self.redo_stack.clear();
            self.annotations_rev += 1;
            if affects_px {
                self.redact_revision += 1;
            }
            return true;
        }
        if !self.extra_crops.is_empty() && self.crop.is_some() {
            self.crop = self.extra_crops.pop();
            self.last_crop_from_snap = false;
            if self.crop.is_none() {
                self.phase = SelectionPhase::Idle;
            }
            return true;
        }
        false
    }

    pub fn undo(&mut self) -> bool {
        let Some(cmd) = self.undo_stack.pop() else {
            return false;
        };
        let touched_px = match &cmd {
            Command::Push(layer) => {
                self.layers.pop();
                layer.annotation.affects_pixels()
            }
            Command::Remove { index, layer } => {
                let idx = (*index).min(self.layers.len());
                self.layers.insert(idx, layer.clone());
                layer.annotation.affects_pixels()
            }
            Command::RemoveBatch(items) => {
                let mut px = false;
                for (index, layer) in items {
                    let idx = (*index).min(self.layers.len());
                    self.layers.insert(idx, layer.clone());
                    px |= layer.annotation.affects_pixels();
                }
                px
            }
            Command::Replace { index, old, new } => {
                if let Some(slot) = self.layers.get_mut(*index) {
                    *slot = old.clone();
                }
                old.annotation.affects_pixels() || new.annotation.affects_pixels()
            }
            Command::Reorder { from, to } => {
                let mut px = false;
                if *to < self.layers.len() && *from < self.layers.len() {
                    let item = self.layers.remove(*to);
                    px = item.annotation.affects_pixels();
                    self.layers.insert(*from, item);
                }
                px
            }
            Command::Transform {
                op,
                old_crop,
                new_crop,
                old_source_crop,
                ..
            } => {
                for layer in &mut self.layers {
                    transform_annotation_in_rect(
                        &mut layer.annotation,
                        op.inverse(),
                        *new_crop,
                        *old_crop,
                    );
                }
                self.transform = self.transform.compose(op.inverse());
                self.crop = Some(*old_crop);
                self.source_crop_phys = *old_source_crop;
                self.transform_rev += 1;
                true
            }
        };
        self.selected_annotation = None;
        self.redo_stack.push(cmd);
        self.annotations_rev += 1;
        if touched_px {
            self.redact_revision += 1;
        }
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(cmd) = self.redo_stack.pop() else {
            return false;
        };
        let touched_px = match &cmd {
            Command::Push(layer) => {
                self.layers.push(layer.clone());
                layer.annotation.affects_pixels()
            }
            Command::Remove { index, layer } => {
                if *index < self.layers.len() {
                    self.layers.remove(*index);
                }
                layer.annotation.affects_pixels()
            }
            Command::RemoveBatch(items) => {
                let mut px = false;
                for (index, layer) in items.iter().rev() {
                    if *index < self.layers.len() {
                        self.layers.remove(*index);
                    }
                    px |= layer.annotation.affects_pixels();
                }
                px
            }
            Command::Replace { index, old, new } => {
                if let Some(slot) = self.layers.get_mut(*index) {
                    *slot = new.clone();
                }
                old.annotation.affects_pixels() || new.annotation.affects_pixels()
            }
            Command::Reorder { from, to } => {
                let mut px = false;
                if *from < self.layers.len() && *to < self.layers.len() {
                    let item = self.layers.remove(*from);
                    px = item.annotation.affects_pixels();
                    self.layers.insert(*to, item);
                }
                px
            }
            Command::Transform {
                op,
                old_crop,
                new_crop,
                new_source_crop,
                ..
            } => {
                for layer in &mut self.layers {
                    transform_annotation_in_rect(&mut layer.annotation, *op, *old_crop, *new_crop);
                }
                self.transform = self.transform.compose(*op);
                self.crop = Some(*new_crop);
                self.source_crop_phys = *new_source_crop;
                self.transform_rev += 1;
                true
            }
        };
        self.selected_annotation = None;
        self.undo_stack.push(cmd);
        self.annotations_rev += 1;
        if touched_px {
            self.redact_revision += 1;
        }
        true
    }

    /// Commit inline text currently being edited (either new placement or re-editing an existing
    /// `Annotation::Text` when `editing_text_index` is `Some`).
    pub fn commit_text(&mut self, content: &str) -> bool {
        let Some(pos) = self.editing_text_pos.take() else {
            self.editing_text_index = None;
            return false;
        };
        let trimmed = content.trim();
        if let Some(idx) = self.editing_text_index.take() {
            let Some(existing) = self.layers.get(idx).cloned() else {
                return false;
            };
            if trimmed.is_empty() {
                let removed = self.layers.remove(idx);
                self.undo_stack.push(Command::Remove {
                    index: idx,
                    layer: removed,
                });
                self.redo_stack.clear();
                self.selected_annotation = None;
                self.annotations_rev += 1;
                return true;
            }
            let mut updated = existing.clone();
            if let Annotation::Text { text, .. } = &mut updated.annotation {
                *text = trimmed.to_string();
            }
            if updated != existing {
                self.layers[idx] = updated.clone();
                self.undo_stack.push(Command::Replace {
                    index: idx,
                    old: existing,
                    new: updated,
                });
                self.redo_stack.clear();
                self.annotations_rev += 1;
            }
            return true;
        }
        if trimmed.is_empty() {
            return false;
        }
        let size = self.text_size.clamp(11.0, 72.0);
        self.push_annotation(Annotation::Text {
            pos,
            text: trimmed.to_string(),
            color: self.active_color,
            size,
            bg: self.text_bg,
            mono: self.text_mono,
        });
        true
    }

    pub fn on_pointer_move(&mut self, pt: Pt) {
        let (vw, vh) = self.view_size();
        let next_pt = Pt::new(pt.x.clamp(0.0, vw), pt.y.clamp(0.0, vh));
        if self.phase == SelectionPhase::Idle && self.snap_level > 0 {
            let prev_win = self
                .cursor
                .and_then(|old| self.windows.iter().position(|w| w.rect.contains(old)));
            let next_win = self.windows.iter().position(|w| w.rect.contains(next_pt));
            if prev_win != next_win {
                self.snap_level = 0;
            }
        }
        self.cursor = Some(next_pt);
        if self.phase == SelectionPhase::Idle && self.window_snap_enabled {
            self.refresh_snap_cache(next_pt);
        }
    }

    fn current_redact_kind(&self) -> RedactKind {
        match self.redact_mode {
            RedactMode::Pixelate => RedactKind::Pixelate {
                block_px: self.pixelate_block_px,
            },
            RedactMode::Blur => RedactKind::Blur {
                radius: self.blur_radius,
            },
            RedactMode::Solid => RedactKind::Solid {
                color: self.solid_redact_color,
            },
        }
    }

    pub fn on_drag_down(&mut self, pt: Pt) {
        self.on_pointer_move(pt);
        let pt = self.cursor.unwrap_or(pt);

        if let Some(crop) = self.crop {
            // Eyedropper samples color under cursor, sets active color, and returns to previous tool.
            if self.active_tool == Tool::Eyedropper {
                if let Some((_, _, rgba)) = self.cursor_pixel() {
                    let hex = rgba.to_hex();
                    self.set_color(rgba);
                    self.picked_color_feedback = Some((hex, rgba));
                    let back = if self.prev_draw_tool == Tool::Eyedropper {
                        Tool::Select
                    } else {
                        self.prev_draw_tool
                    };
                    self.active_tool = back;
                }
                return;
            }
            // Canvas element eraser: click or swipe across unlocked visible layers to delete atomically.
            if self.active_tool == Tool::Eraser {
                let mut pending = Vec::new();
                if let Some(idx) = self
                    .layers
                    .iter()
                    .enumerate()
                    .rev()
                    .find(|(_, l)| {
                        l.visible
                            && !l.locked
                            && hit_test_annotation(&l.annotation, pt, ANNOTATION_HIT_TOLERANCE)
                    })
                    .map(|(i, _)| i)
                {
                    pending.push(idx);
                }
                self.phase = SelectionPhase::Erasing {
                    trail: vec![pt],
                    pending,
                };
                return;
            }
            // If an annotation tool is active and click starts inside any selected region:
            if self.active_tool != Tool::Select {
                let inside_any = crop.contains(pt) || self.extra_crops.iter().any(|r| r.contains(pt));
                if !inside_any {
                    return;
                }
                match self.active_tool {
                    Tool::Step => {
                        let num = self.next_step_number();
                        self.step_next_override = Some(num + 1);
                        let radius = self.step_radius.clamp(10.0, 36.0);
                        self.push_annotation(Annotation::Step {
                            pos: pt,
                            number: num,
                            color: self.active_color,
                            radius,
                        });
                        return;
                    }
                    Tool::Text => {
                        self.editing_text_pos = Some(pt);
                        return;
                    }
                    Tool::Arrow => {
                        self.phase = SelectionPhase::Drawing { anchor: pt };
                        self.draft = Some(Annotation::Arrow {
                            from: pt,
                            to: pt,
                            color: self.active_color,
                            width: self.stroke_width,
                            double_headed: self.arrow_double,
                            dashed: self.arrow_dashed,
                        });
                        return;
                    }
                    Tool::Rect => {
                        self.phase = SelectionPhase::Drawing { anchor: pt };
                        self.draft = Some(Annotation::Rect {
                            rect: RectF::new(pt.x, pt.y, 0.0, 0.0),
                            color: self.active_color,
                            width: self.stroke_width,
                            fill: self.rect_fill,
                            corner_radius: self.rect_corner_radius,
                            dashed: self.rect_dashed,
                            shape: self.shape_kind,
                        });
                        return;
                    }
                    Tool::Freehand => {
                        self.phase = SelectionPhase::Drawing { anchor: pt };
                        self.draft = Some(Annotation::Freehand {
                            points: vec![pt],
                            color: self.active_color,
                            width: self.stroke_width,
                            opacity: self.stroke_opacity,
                        });
                        return;
                    }
                    Tool::Highlighter => {
                        self.phase = SelectionPhase::Drawing { anchor: pt };
                        self.draft = Some(Annotation::Highlighter {
                            points: vec![pt],
                            color: self.active_color,
                            width: (self.stroke_width * 4.2).clamp(12.0, 40.0),
                            opacity: self.highlighter_opacity,
                        });
                        return;
                    }
                    Tool::Redact => {
                        self.phase = SelectionPhase::Drawing { anchor: pt };
                        self.draft = Some(Annotation::Redact {
                            rect: RectF::new(pt.x, pt.y, 0.0, 0.0),
                            kind: self.current_redact_kind(),
                        });
                        return;
                    }
                    Tool::Spotlight => {
                        self.phase = SelectionPhase::Drawing { anchor: pt };
                        self.draft = Some(Annotation::Spotlight {
                            rect: RectF::new(pt.x, pt.y, 0.0, 0.0),
                            dim_opacity: self.spotlight_dim,
                        });
                        return;
                    }
                    Tool::SmartErase => {
                        self.phase = SelectionPhase::Drawing { anchor: pt };
                        self.draft = Some(Annotation::SmartErase {
                            rect: RectF::new(pt.x, pt.y, 0.0, 0.0),
                        });
                        return;
                    }
                    Tool::Select | Tool::Eraser | Tool::Eyedropper => unreachable!(),
                }
            }

            // Tool::Select priority:
            // 1. Selected layer's interactive resize / endpoint handles.
            if let Some(idx) = self.selected_annotation
                && let Some(layer) = self.layers.get(idx)
                && layer.visible
                && !layer.locked
                && let Some(handle) =
                    hit_test_annotation_handle(&layer.annotation, pt, HANDLE_HIT_RADIUS)
            {
                let original = layer.clone();
                self.phase = SelectionPhase::ResizingAnnotation {
                    index: idx,
                    handle,
                    original,
                    start: pt,
                };
                return;
            }

            // 2. Crop perimeter resize handles (when not transformed).
            let crop_handle = hit_test_crop(crop, pt, HANDLE_HIT_RADIUS);
            if self.source_crop_phys.is_none()
                && let Some(handle) = crop_handle
                && handle != Handle::Move
            {
                self.selected_annotation = None;
                self.phase = SelectionPhase::Adjusting {
                    handle,
                    origin: crop,
                    start: pt,
                };
                return;
            }

            // 3. Existing visible unlocked layer body (top-most first) -> select & move.
            if let Some(idx) = self
                .layers
                .iter()
                .enumerate()
                .rev()
                .find(|(_, l)| {
                    l.visible
                        && !l.locked
                        && hit_test_annotation(&l.annotation, pt, ANNOTATION_HIT_TOLERANCE)
                })
                .map(|(i, _)| i)
            {
                let original = self.layers[idx].clone();
                self.selected_annotation = Some(idx);
                self.phase = SelectionPhase::MovingAnnotation {
                    index: idx,
                    original,
                    start: pt,
                };
                return;
            }
            self.selected_annotation = None;

            // 4. Crop interior -> move crop region.
            if crop_handle.is_some() {
                self.phase = SelectionPhase::Adjusting {
                    handle: Handle::Move,
                    origin: crop,
                    start: pt,
                };
                return;
            }

            // Clicking an extra region swaps it into the active `crop` slot.
            if self.source_crop_phys.is_none()
                && let Some(extra_idx) = self.extra_crops.iter().rposition(|r| r.contains(pt))
            {
                let clicked = self.extra_crops.remove(extra_idx);
                if !crop.is_empty() {
                    self.extra_crops.push(crop);
                }
                self.crop = Some(clicked);
                self.phase = SelectionPhase::Adjusting {
                    handle: Handle::Move,
                    origin: clicked,
                    start: pt,
                };
                return;
            }

            if self.source_crop_phys.is_some() {
                return;
            }

            // Multi-region additive drag: Shift+drag outside OR `multi_region_mode` keeps the previous crop!
            if (self.shift_held || self.multi_region_mode) && !crop.is_empty() {
                self.extra_crops.push(crop);
            } else {
                self.extra_crops.clear();
            }
        }

        let snap_candidate = if !self.window_snap_enabled {
            None
        } else if self.phase == SelectionPhase::Idle {
            self.hovered_snap().map(|(rect, _)| rect)
        } else {
            let (vw, vh) = self.view_size();
            self.windows
                .iter()
                .find(|w| w.rect.contains(pt))
                .map(|w| w.rect.clamped(vw, vh))
                .filter(|r| !r.is_empty() && ((r.w - vw).abs() >= 4.0 || (r.h - vh).abs() >= 4.0))
        };

        self.selected_annotation = None;
        self.detected_qr = None;
        self.phase = SelectionPhase::DraggingNew {
            anchor: pt,
            snap_candidate,
        };
        self.crop = Some(RectF::new(pt.x, pt.y, 0.0, 0.0));
    }

    pub fn on_drag_move(&mut self, pt: Pt) {
        self.on_pointer_move(pt);
        let pt = self.cursor.unwrap_or(pt);
        let (vw, vh) = self.view_size();
        match &self.phase {
            SelectionPhase::DraggingNew { anchor, .. } => {
                let anchor = *anchor;
                let r = if self.aspect_preset != AspectPreset::Free {
                    constrain_aspect(anchor, pt, self.aspect_preset)
                } else {
                    RectF::from_points(anchor, pt)
                };
                self.crop = Some(r.clamped(vw, vh));
            }
            SelectionPhase::Adjusting {
                handle,
                origin,
                start,
            } => {
                let dx = pt.x - start.x;
                let dy = pt.y - start.y;
                let next_crop = apply_handle_drag(*origin, *handle, dx, dy, vw, vh);
                if *handle == Handle::Move && self.source_crop_phys.is_some()
                    && let Some(prev_crop) = self.crop
                {
                    let inc_dx = next_crop.x - prev_crop.x;
                    let inc_dy = next_crop.y - prev_crop.y;
                    for layer in &mut self.layers {
                        translate_annotation(&mut layer.annotation, inc_dx, inc_dy);
                    }
                    self.annotations_rev += 1;
                }
                self.crop = Some(next_crop);
            }
            SelectionPhase::Drawing { anchor } => {
                let anchor = *anchor;
                let clamped = if self.extra_crops.is_empty() {
                    if let Some(crop) = self.crop {
                        Pt::new(
                            pt.x.clamp(crop.x, crop.right()),
                            pt.y.clamp(crop.y, crop.bottom()),
                        )
                    } else {
                        pt
                    }
                } else {
                    pt
                };
                if let Some(draft) = &mut self.draft {
                    match draft {
                        Annotation::Arrow { from, to, .. } => {
                            *to = if self.shift_held {
                                constrain_angle_45(*from, clamped)
                            } else {
                                clamped
                            };
                        }
                        Annotation::Rect { rect, .. } => {
                            *rect = if self.shift_held {
                                constrain_square(anchor, clamped)
                            } else {
                                RectF::from_points(anchor, clamped)
                            };
                        }
                        Annotation::Redact { rect, .. }
                        | Annotation::Spotlight { rect, .. }
                        | Annotation::SmartErase { rect } => {
                            *rect = RectF::from_points(anchor, clamped);
                        }
                        Annotation::Freehand { points, .. }
                        | Annotation::Highlighter { points, .. } => {
                            if self.shift_held {
                                let snapped = constrain_angle_45(anchor, clamped);
                                points.clear();
                                points.push(anchor);
                                points.push(snapped);
                            } else if points.last().is_none_or(|last| last.dist(clamped) >= 1.5) {
                                points.push(clamped);
                            }
                        }
                        Annotation::Text { .. } | Annotation::Step { .. } | Annotation::Image { .. } => {}
                    }
                }
            }
            SelectionPhase::MovingAnnotation {
                index,
                original,
                start,
            } => {
                let idx = *index;
                let dx = pt.x - start.x;
                let dy = pt.y - start.y;
                if let Some(slot) = self.layers.get_mut(idx) {
                    let mut moved = original.clone();
                    translate_annotation(&mut moved.annotation, dx, dy);
                    *slot = moved;
                    self.annotations_rev += 1;
                }
            }
            SelectionPhase::ResizingAnnotation {
                index,
                handle,
                original,
                start,
            } => {
                let idx = *index;
                let h = *handle;
                let orig = original.clone();
                let st = *start;
                if let Some(slot) = self.layers.get_mut(idx) {
                    slot.annotation =
                        resize_annotation(&orig.annotation, h, st, pt, self.shift_held, vw, vh);
                    self.annotations_rev += 1;
                }
            }
            SelectionPhase::Erasing { .. } => {
                let prev = match &self.phase {
                    SelectionPhase::Erasing { trail, .. } => trail.last().copied().unwrap_or(pt),
                    _ => pt,
                };
                let dist = prev.dist(pt);
                let steps = (dist / 6.0).ceil().clamp(1.0, 32.0) as usize;
                let mut hits = Vec::new();
                for s in 1..=steps {
                    let u = s as f32 / steps as f32;
                    let sample = Pt::new(prev.x + (pt.x - prev.x) * u, prev.y + (pt.y - prev.y) * u);
                    if let Some(idx) = self
                        .layers
                        .iter()
                        .enumerate()
                        .rev()
                        .find(|(_, l)| {
                            l.visible
                                && !l.locked
                                && hit_test_annotation(&l.annotation, sample, ANNOTATION_HIT_TOLERANCE)
                        })
                        .map(|(i, _)| i)
                    {
                        hits.push(idx);
                    }
                }
                if let SelectionPhase::Erasing { trail, pending } = &mut self.phase {
                    if dist >= 1.5 {
                        trail.push(pt);
                        const MAX_TRAIL: usize = 28;
                        if trail.len() > MAX_TRAIL {
                            let drain = trail.len() - MAX_TRAIL;
                            trail.drain(0..drain);
                        }
                    }
                    for idx in hits {
                        if !pending.contains(&idx) {
                            pending.push(idx);
                        }
                    }
                }
            }
            SelectionPhase::Idle | SelectionPhase::Selected => {}
        }
    }

    pub fn on_drag_up(&mut self, pt: Pt, cancelled: bool) {
        self.on_pointer_move(pt);
        let pt = self.cursor.unwrap_or(pt);
        if cancelled {
            match self.phase.clone() {
                SelectionPhase::Adjusting { origin, .. } => {
                    if self.source_crop_phys.is_some()
                        && let Some(cur) = self.crop
                    {
                        let dx = origin.x - cur.x;
                        let dy = origin.y - cur.y;
                        for layer in &mut self.layers {
                            translate_annotation(&mut layer.annotation, dx, dy);
                        }
                        self.annotations_rev += 1;
                    }
                    self.crop = Some(origin);
                    self.phase = SelectionPhase::Selected;
                }
                SelectionPhase::Drawing { .. } => {
                    self.draft = None;
                    self.phase = SelectionPhase::Selected;
                }
                SelectionPhase::MovingAnnotation {
                    index, original, ..
                }
                | SelectionPhase::ResizingAnnotation {
                    index, original, ..
                } => {
                    if let Some(slot) = self.layers.get_mut(index) {
                        let affects_px = original.annotation.affects_pixels();
                        *slot = original;
                        self.annotations_rev += 1;
                        if affects_px {
                            self.redact_revision += 1;
                        }
                    }
                    self.phase = SelectionPhase::Selected;
                }
                SelectionPhase::Erasing { .. } => {
                    self.phase = SelectionPhase::Selected;
                }
                _ => {
                    self.crop = self.extra_crops.pop();
                    self.phase = if self.crop.is_some() {
                        SelectionPhase::Selected
                    } else {
                        SelectionPhase::Idle
                    };
                }
            }
            return;
        }

        match self.phase.clone() {
            SelectionPhase::DraggingNew { snap_candidate, .. } => {
                if let Some(crop) = self.crop {
                    if crop.w < MIN_CROP_PT || crop.h < MIN_CROP_PT {
                        if let Some(rect) = snap_candidate {
                            self.crop = Some(rect);
                            self.phase = SelectionPhase::Selected;
                            self.last_crop_from_snap = true;
                        } else if let Some(prev) = self.extra_crops.pop() {
                            self.crop = Some(prev);
                            self.phase = SelectionPhase::Selected;
                            self.last_crop_from_snap = false;
                        } else {
                            self.crop = None;
                            self.phase = SelectionPhase::Idle;
                            self.last_crop_from_snap = false;
                        }
                    } else {
                        self.phase = SelectionPhase::Selected;
                        self.last_crop_from_snap = false;
                    }
                } else {
                    self.phase = SelectionPhase::Idle;
                    self.last_crop_from_snap = false;
                }
            }
            SelectionPhase::Adjusting { start, .. } => {
                if pt.dist(start) >= MIN_CROP_PT {
                    self.last_crop_from_snap = false;
                }
                self.phase = if self.crop.is_some() {
                    SelectionPhase::Selected
                } else {
                    SelectionPhase::Idle
                };
            }
            SelectionPhase::Drawing { .. } => {
                self.phase = SelectionPhase::Selected;
                if let Some(draft) = self.draft.take() {
                    let valid = match &draft {
                        Annotation::Arrow { from, to, .. } => from.dist(*to) >= 4.0,
                        Annotation::Rect { rect, .. }
                        | Annotation::Redact { rect, .. }
                        | Annotation::Spotlight { rect, .. }
                        | Annotation::SmartErase { rect }
                        | Annotation::Image { rect, .. } => rect.w >= 4.0 && rect.h >= 4.0,
                        Annotation::Freehand { points, .. }
                        | Annotation::Highlighter { points, .. } => !points.is_empty(),
                        Annotation::Text { text, .. } => !text.is_empty(),
                        Annotation::Step { .. } => true,
                    };
                    if valid {
                        self.push_annotation(draft);
                    }
                }
            }
            SelectionPhase::MovingAnnotation {
                index,
                original,
                start,
            }
            | SelectionPhase::ResizingAnnotation {
                index,
                original,
                start,
                ..
            } => {
                self.phase = SelectionPhase::Selected;
                if pt.dist(start) >= 1.0
                    && let Some(current) = self.layers.get(index).cloned()
                    && current != original
                {
                    let affects_px =
                        current.annotation.affects_pixels() || original.annotation.affects_pixels();
                    self.undo_stack.push(Command::Replace {
                        index,
                        old: original,
                        new: current,
                    });
                    self.redo_stack.clear();
                    self.annotations_rev += 1;
                    if affects_px {
                        self.redact_revision += 1;
                    }
                }
            }
            SelectionPhase::Erasing { mut pending, .. } => {
                self.phase = SelectionPhase::Selected;
                pending.sort_unstable();
                pending.dedup();
                if !pending.is_empty() {
                    let mut removed: Vec<(usize, Layer)> = Vec::with_capacity(pending.len());
                    let mut touched_px = false;
                    for &idx in pending.iter().rev() {
                        if idx < self.layers.len() {
                            let layer = self.layers.remove(idx);
                            touched_px |= layer.annotation.affects_pixels();
                            removed.push((idx, layer));
                        }
                    }
                    removed.reverse();
                    if !removed.is_empty() {
                        if removed.len() == 1 {
                            let (index, layer) = removed.pop().unwrap();
                            self.undo_stack.push(Command::Remove { index, layer });
                        } else {
                            self.undo_stack.push(Command::RemoveBatch(removed));
                        }
                        self.redo_stack.clear();
                        self.selected_annotation = None;
                        self.annotations_rev += 1;
                        if touched_px {
                            self.redact_revision += 1;
                        }
                    }
                }
            }
            SelectionPhase::Idle | SelectionPhase::Selected => {}
        }
    }

    /// Select the entire monitor (`F` or double click).
    pub fn select_fullscreen(&mut self) {
        let (vw, vh) = self.view_size();
        self.extra_crops.clear();
        self.source_crop_phys = None;
        self.transform = ImageTransform::IDENTITY;
        self.crop = Some(RectF::new(0.0, 0.0, vw, vh));
        self.last_crop_from_snap = false;
        self.phase = SelectionPhase::Selected;
    }

    /// Nudge selected layer (if one is selected) or crop region by `(dx, dy)` logical points
    /// (arrows = 1, Shift+arrows = 10).
    pub fn nudge(&mut self, dx: f32, dy: f32) -> bool {
        if let Some(idx) = self.selected_annotation
            && let Some(existing) = self.layers.get(idx).cloned()
            && !existing.locked
        {
            let mut updated = existing.clone();
            translate_annotation(&mut updated.annotation, dx, dy);
            let affects_px = updated.annotation.affects_pixels();
            self.layers[idx] = updated.clone();
            if let Some(Command::Replace { index, new, .. }) = self.undo_stack.last_mut()
                && *index == idx
            {
                *new = updated;
            } else {
                self.undo_stack.push(Command::Replace {
                    index: idx,
                    old: existing,
                    new: updated,
                });
            }
            self.redo_stack.clear();
            self.annotations_rev += 1;
            if affects_px {
                self.redact_revision += 1;
            }
            return true;
        }
        let Some(crop) = self.crop else {
            return false;
        };
        let (vw, vh) = self.view_size();
        let next = crop.translated_clamped(dx, dy, vw, vh);
        if self.source_crop_phys.is_some() {
            let inc_dx = next.x - crop.x;
            let inc_dy = next.y - crop.y;
            for layer in &mut self.layers {
                translate_annotation(&mut layer.annotation, inc_dx, inc_dy);
            }
            self.annotations_rev += 1;
        }
        self.crop = Some(next);
        self.last_crop_from_snap = false;
        true
    }

    fn export_layers_physical(&self, doc_crop: PhysicalRect) -> Vec<Layer> {
        if let (Some(log_crop), Some(src_phys)) = (self.crop, self.source_crop_phys) {
            let (tw, th) = self.transform.transformed_dims(src_phys.width, src_phys.height);
            self.layers
                .iter()
                .map(|l| Layer {
                    id: l.id,
                    visible: l.visible,
                    locked: l.locked,
                    opacity: l.opacity,
                    annotation: map_annotation_rect_to_physical(
                        &l.annotation,
                        log_crop,
                        doc_crop.x,
                        doc_crop.y,
                        tw,
                        th,
                    ),
                })
                .collect()
        } else {
            self.layers
                .iter()
                .map(|l| Layer {
                    id: l.id,
                    visible: l.visible,
                    locked: l.locked,
                    opacity: l.opacity,
                    annotation: scale_annotation_to_physical(&l.annotation, &self.monitor),
                })
                .collect()
        }
    }

    /// Build a complete physical-coordinate `Document` ready for 1:1 CPU export.
    pub fn build_document(&self) -> Document {
        let phys_crop = self.physical_crop().unwrap_or_else(|| {
            PhysicalRect::new(0, 0, self.frame.width, self.frame.height)
        });
        let mut doc = Document::new(self.frame.clone(), phys_crop);
        if self.source_crop_phys.is_none() {
            doc.extra_crops = self
                .extra_crops
                .iter()
                .map(|r| self.monitor.logical_to_physical(*r))
                .filter(|r| !r.is_empty())
                .collect();
        }
        doc.multi_layout = self.multi_layout;
        doc.transform = self.transform;
        doc.resize = self.resize;
        doc.clean_frame = self.clean_frame;
        doc.clean_frame_padding = self.clean_frame_style.padding;
        doc.clean_frame_style = self.clean_frame_style;
        doc.export_scale = self.export_scale;
        doc.source_scale = self.monitor.scale.max(1.0) as f32;
        doc.export_format = Some(self.export_format);
        doc.jpeg_quality = Some(self.jpeg_quality);
        doc.layers = self.export_layers_physical(doc.crop);
        doc.next_layer_id = self.next_layer_id;
        doc
    }

    /// `C` key: copy `#RRGGBB` under cursor and close.
    pub fn pick_hex_under_cursor(&self) -> Option<SessionAction> {
        let (_, _, rgba) = self.cursor_pixel()?;
        Some(SessionAction::CopyHex(rgba.to_hex()))
    }

    pub fn confirm_copy(&self) -> SessionAction {
        SessionAction::CopyPng(self.build_document())
    }

    pub fn confirm_save(&self) -> SessionAction {
        SessionAction::SavePng(self.build_document())
    }

    pub fn confirm_pin(&self) -> SessionAction {
        let scale = self.monitor.scale.max(1.0) as f32;
        let all = self.all_crops();
        if all.len() > 1 && self.source_crop_phys.is_none() {
            let dummy = PhysicalRect::new(0, 0, self.frame.width, self.frame.height);
            let scaled_layers = self.export_layers_physical(dummy);
            let targets = all
                .into_iter()
                .filter_map(|r| {
                    let phys = self.monitor.logical_to_physical(r);
                    if phys.is_empty() {
                        return None;
                    }
                    let mut doc = Document::new(self.frame.clone(), phys);
                    doc.clean_frame = self.clean_frame;
                    doc.clean_frame_padding = self.clean_frame_style.padding;
                    doc.clean_frame_style = self.clean_frame_style;
                    doc.export_scale = self.export_scale;
                    doc.resize = self.resize;
                    doc.source_scale = scale;
                    doc.layers = scaled_layers.clone();
                    Some(PinTarget {
                        doc,
                        monitor_display_id: self.monitor.display_id,
                        logical_pos: (r.x, r.y),
                        scale,
                    })
                })
                .collect();
            return SessionAction::PinMultiple(targets);
        }
        let pos = self.crop.map(|r| (r.x, r.y)).unwrap_or((140.0, 120.0));
        SessionAction::Pin(PinTarget {
            doc: self.build_document(),
            monitor_display_id: self.monitor.display_id,
            logical_pos: pos,
            scale,
        })
    }

    pub fn confirm_ocr(&self) -> SessionAction {
        SessionAction::Ocr(self.build_document())
    }

    pub fn confirm_upload(&self) -> SessionAction {
        SessionAction::Upload(self.build_document())
    }

    pub fn confirm_ask_syl(&self) -> SessionAction {
        SessionAction::AskSyl(self.build_document())
    }

    pub fn confirm_qr(&self) -> Option<SessionAction> {
        self.detected_qr.clone().map(SessionAction::CopyQr)
    }

    pub fn confirm_record(&self, kind: RecordKind) -> SessionAction {
        let (vw, vh) = self.view_size();
        let logical_rect = self
            .crop
            .filter(|r| !r.is_empty())
            .unwrap_or_else(|| RectF::new(0.0, 0.0, vw, vh));
        let rect = self.physical_crop().unwrap_or_else(|| {
            PhysicalRect::new(0, 0, self.frame.width, self.frame.height)
        });
        SessionAction::StartRecording {
            rect,
            logical_rect,
            monitor_name: self.monitor.name.clone(),
            monitor_display_id: self.monitor.display_id,
            monitor_logical: self.monitor.logical,
            monitor_scale: self.monitor.scale.max(1.0) as f32,
            kind,
            audio: self.record_audio,
        }
    }

    pub fn confirm_scrolling(&self) -> SessionAction {
        let (vw, vh) = self.view_size();
        let logical_rect = self
            .crop
            .filter(|r| !r.is_empty())
            .unwrap_or_else(|| RectF::new(0.0, 0.0, vw, vh));
        let rect = self.physical_crop().unwrap_or_else(|| {
            PhysicalRect::new(0, 0, self.frame.width, self.frame.height)
        });
        SessionAction::StartScrolling {
            rect,
            logical_rect,
            monitor_name: self.monitor.name.clone(),
            monitor_display_id: self.monitor.display_id,
        }
    }

    /// Handle `Esc` respecting `escape_always_cancels`.
    /// Returns `Some(SessionAction::Cancel)` when the overlay should close.
    pub fn on_escape(&mut self) -> Option<SessionAction> {
        if self.editing_text_pos.take().is_some() {
            self.editing_text_index = None;
            return None;
        }
        if matches!(
            self.phase,
            SelectionPhase::Drawing { .. }
                | SelectionPhase::MovingAnnotation { .. }
                | SelectionPhase::ResizingAnnotation { .. }
                | SelectionPhase::Adjusting { .. }
                | SelectionPhase::Erasing { .. }
        ) {
            let pt = self.cursor.unwrap_or(Pt::new(0.0, 0.0));
            self.on_drag_up(pt, true);
            return None;
        }
        if self.escape_always_cancels {
            return Some(SessionAction::Cancel);
        }
        if self.selected_annotation.take().is_some() {
            return None;
        }
        if self.active_tool != Tool::Select {
            self.active_tool = Tool::Select;
            self.draft = None;
            return None;
        }
        if !self.extra_crops.is_empty() {
            self.crop = self.extra_crops.pop();
            return None;
        }
        if self.crop.is_some() {
            self.crop = None;
            self.source_crop_phys = None;
            self.transform = ImageTransform::IDENTITY;
            self.resize = ImageResize::Original;
            self.detected_qr = None;
            self.last_crop_from_snap = false;
            self.snap_level = 0;
            self.phase = SelectionPhase::Idle;
            self.layers.clear();
            self.undo_stack.clear();
            self.redo_stack.clear();
            self.transform_rev += 1;
            self.annotations_rev += 1;
            self.redact_revision += 1;
            return None;
        }
        Some(SessionAction::Cancel)
    }
}

fn map_transformed_pixel_to_source(
    tx: u32,
    ty: u32,
    src_w: u32,
    src_h: u32,
    transform: ImageTransform,
) -> (u32, u32) {
    let w = src_w.max(1);
    let h = src_h.max(1);
    let (mut sx, sy) = match transform.quarter_turns % 4 {
        0 => (tx, ty),
        1 => (ty, h.saturating_sub(1).saturating_sub(tx)),
        2 => (
            w.saturating_sub(1).saturating_sub(tx),
            h.saturating_sub(1).saturating_sub(ty),
        ),
        3 => (w.saturating_sub(1).saturating_sub(ty), tx),
        _ => unreachable!(),
    };
    if transform.flip_h {
        sx = w.saturating_sub(1).saturating_sub(sx);
    }
    (sx.min(w - 1), sy.min(h - 1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::{LogicalRect, MonitorTransform};

    fn test_session(escape_always_cancels: bool) -> SelectionSession {
        let monitor = MonitorGeometry {
            display_id: 1,
            name: "DP-1".into(),
            logical: LogicalRect {
                x: 0,
                y: 0,
                width: 1280,
                height: 720,
            },
            physical_width: 2560,
            physical_height: 1440,
            scale: 2.0,
            transform: MonitorTransform::Normal,
            focused: true,
        };
        let mut rgba = vec![0u8; 2560 * 1440 * 4];
        let idx = (100 * 2560 + 200) * 4;
        rgba[idx..idx + 4].copy_from_slice(&[0x9C, 0xC4, 0xFF, 0xFF]);
        let frame = Arc::new(CaptureFrame::new(2560, 1440, rgba).unwrap());
        let mut cfg = Config::default();
        cfg.general.escape_always_cancels = escape_always_cancels;
        SelectionSession::new(monitor, frame, &cfg)
    }

    #[test]
    fn two_step_escape_clears_tool_then_selection_then_closes() {
        let mut s = test_session(false);
        s.on_drag_down(Pt::new(100.0, 100.0));
        s.on_drag_move(Pt::new(300.0, 250.0));
        s.on_drag_up(Pt::new(300.0, 250.0), false);
        assert_eq!(s.phase, SelectionPhase::Selected);
        assert_eq!(s.physical_crop(), Some(PhysicalRect::new(200, 200, 400, 300)));

        s.select_tool(Tool::Arrow);
        assert!(s.on_escape().is_none());
        assert_eq!(s.active_tool, Tool::Select);
        assert!(s.crop.is_some());

        assert!(s.on_escape().is_none());
        assert_eq!(s.phase, SelectionPhase::Idle);
        assert!(s.crop.is_none());

        assert!(matches!(s.on_escape(), Some(SessionAction::Cancel)));
    }

    #[test]
    fn escape_always_cancels_closes_immediately() {
        let mut s = test_session(true);
        s.select_fullscreen();
        assert!(matches!(s.on_escape(), Some(SessionAction::Cancel)));
    }

    #[test]
    fn window_snap_selects_hovered_window_on_single_click() {
        let mut s = test_session(false);
        s.set_windows(vec![WindowCandidate {
            address: "0x1".into(),
            class: "ghostty".into(),
            title: "term".into(),
            rect: RectF::new(100.0, 80.0, 500.0, 400.0),
        }]);
        s.on_pointer_move(Pt::new(200.0, 200.0));
        assert_eq!(s.hovered_window().unwrap().class, "ghostty");

        s.on_drag_down(Pt::new(200.0, 200.0));
        s.on_drag_up(Pt::new(200.0, 200.0), false);
        assert_eq!(s.phase, SelectionPhase::Selected);
        assert_eq!(s.crop, Some(RectF::new(100.0, 80.0, 500.0, 400.0)));
    }

    #[test]
    fn drawing_selecting_moving_recoloring_and_undoing_annotations() {
        let mut s = test_session(false);
        s.select_fullscreen();

        s.select_tool(Tool::Arrow);
        s.on_drag_down(Pt::new(100.0, 100.0));
        s.on_drag_move(Pt::new(200.0, 150.0));
        s.on_drag_up(Pt::new(200.0, 150.0), false);
        assert_eq!(s.layers.len(), 1);

        s.select_tool(Tool::Step);
        s.on_drag_down(Pt::new(300.0, 300.0));
        s.on_drag_down(Pt::new(400.0, 300.0));
        assert_eq!(s.layers.len(), 3);
        assert_eq!(s.next_step_number(), 3);

        s.select_tool(Tool::Select);
        s.on_drag_down(Pt::new(300.0, 300.0));
        s.on_drag_move(Pt::new(340.0, 320.0));
        s.on_drag_up(Pt::new(340.0, 320.0), false);
        assert_eq!(s.selected_annotation, Some(1));
        s.set_color(PALETTE_6[4]);
        assert!(s.delete_selected_annotation());
        assert_eq!(s.layers.len(), 2);
        assert!(s.undo());
        assert_eq!(s.layers.len(), 3);
    }

    #[test]
    fn pick_hex_and_nudge_work_at_hidpi() {
        let mut s = test_session(false);
        s.on_pointer_move(Pt::new(100.0, 50.0));
        assert!(matches!(
            s.pick_hex_under_cursor(),
            Some(SessionAction::CopyHex(ref hex)) if hex == "#9CC4FF"
        ));

        s.on_drag_down(Pt::new(100.0, 100.0));
        s.on_drag_move(Pt::new(200.0, 200.0));
        s.on_drag_up(Pt::new(200.0, 200.0), false);
        assert!(s.nudge(10.0, -5.0));
        assert_eq!(s.crop, Some(RectF::new(110.0, 95.0, 100.0, 100.0)));
    }

    #[test]
    fn multi_region_aspect_lock_ruler_and_veil_quads_work() {
        use crate::geometry::compute_veil_quads;
        use crate::pixel::{ScrollingStitcher, flip_horizontal, rotate_90_cw};

        let mut s = test_session(false);
        s.on_drag_down(Pt::new(50.0, 50.0));
        s.on_drag_move(Pt::new(250.0, 200.0));
        s.on_drag_up(Pt::new(250.0, 200.0), false);
        assert_eq!(s.region_count(), 1);

        s.toggle_multi_region();
        s.on_drag_down(Pt::new(400.0, 300.0));
        s.on_drag_move(Pt::new(600.0, 450.0));
        s.on_drag_up(Pt::new(600.0, 450.0), false);
        assert_eq!(s.region_count(), 2);

        let all = s.all_crops();
        let quads = compute_veil_quads(&all, 1280.0, 720.0);
        let exterior_area: f32 = quads.iter().map(|q| q.w * q.h).sum();
        let region_area: f32 = all.iter().map(|r| r.w * r.h).sum();
        assert!((exterior_area + region_area - 1280.0 * 720.0).abs() < 1.0);

        assert!(matches!(s.confirm_pin(), SessionAction::PinMultiple(ref v) if v.len() == 2));

        assert_eq!(s.multi_layout, MultiLayout::Spatial);
        s.cycle_multi_layout();
        assert_eq!(s.multi_layout, MultiLayout::StackHorizontal);

        s.cycle_aspect_preset();
        assert_eq!(s.aspect_preset, AspectPreset::Ratio16x9);

        let mut f1 = vec![0u8; 64 * 100 * 4];
        for y in 0..100u32 {
            for x in 0..64u32 {
                let idx = (y * 64 + x) as usize * 4;
                f1[idx] = ((y * 7 + x) % 251) as u8;
                f1[idx + 1] = ((y * 13 + x * 3) % 251) as u8;
                f1[idx + 2] = ((y * 19 + x * 5) % 251) as u8;
                f1[idx + 3] = 255;
            }
        }
        let mut f2 = vec![0u8; 64 * 100 * 4];
        let shift = 24u32;
        for y in 0..100u32 {
            let src_y = y + shift;
            for x in 0..64u32 {
                let idx = (y * 64 + x) as usize * 4;
                f2[idx] = ((src_y * 7 + x) % 251) as u8;
                f2[idx + 1] = ((src_y * 13 + x * 3) % 251) as u8;
                f2[idx + 2] = ((src_y * 19 + x * 5) % 251) as u8;
                f2[idx + 3] = 255;
            }
        }
        let c1 = CaptureFrame::new(64, 100, f1).unwrap();
        let c2 = CaptureFrame::new(64, 100, f2).unwrap();
        let mut stitcher = ScrollingStitcher::new(c1.clone());
        assert_eq!(stitcher.push_frame(c2), Some(24));
        assert_eq!(stitcher.height(), 124);
        assert_eq!(stitcher.frame_count(), 2);

        let rot = rotate_90_cw(&c1);
        assert_eq!((rot.width, rot.height), (100, 64));
        let flp = flip_horizontal(&c1);
        assert_eq!(flp.sample(0, 0), c1.sample(63, 0));
    }

    #[test]
    fn single_click_selects_full_monitor_and_fullscreen_window_on_first_try() {
        let mut s = test_session(false);
        s.on_pointer_move(Pt::new(640.0, 360.0));
        let (rect, label) = s.hovered_snap().expect("Display DP-1 snap expected");
        assert_eq!(rect, RectF::new(0.0, 0.0, 1280.0, 720.0));
        assert!(label.contains("Display DP-1"));

        s.on_drag_down(Pt::new(640.0, 360.0));
        s.on_drag_up(Pt::new(640.0, 360.0), false);
        assert_eq!(s.phase, SelectionPhase::Selected);
        assert_eq!(s.crop, Some(RectF::new(0.0, 0.0, 1280.0, 720.0)));

        let mut s_max = test_session(false);
        s_max.set_windows(vec![WindowCandidate {
            address: "0xfull".into(),
            class: "firefox".into(),
            title: "Docs".into(),
            rect: RectF::new(0.0, 0.0, 1280.0, 720.0),
        }]);
        s_max.on_pointer_move(Pt::new(400.0, 300.0));
        assert!(s_max.hovered_snap().is_some());
        s_max.on_drag_down(Pt::new(400.0, 300.0));
        s_max.on_drag_up(Pt::new(400.0, 300.0), false);
        assert_eq!(s_max.phase, SelectionPhase::Selected);
        assert_eq!(s_max.crop, Some(RectF::new(0.0, 0.0, 1280.0, 720.0)));

        let mut s_clear = test_session(false);
        s_clear.on_drag_down(Pt::new(100.0, 100.0));
        s_clear.on_drag_move(Pt::new(300.0, 260.0));
        s_clear.on_drag_up(Pt::new(300.0, 260.0), false);
        assert_eq!(s_clear.phase, SelectionPhase::Selected);

        s_clear.on_drag_down(Pt::new(900.0, 500.0));
        s_clear.on_drag_up(Pt::new(900.0, 500.0), false);
        assert_eq!(s_clear.phase, SelectionPhase::Idle);
        assert_eq!(s_clear.crop, None);
    }

    #[test]
    fn layers_paste_image_transforms_resize_and_eyedropper_work() {
        let mut s = test_session(false);
        // Select 400x200 logical region (800x400 physical at 2x).
        s.on_drag_down(Pt::new(100.0, 100.0));
        s.on_drag_move(Pt::new(500.0, 300.0));
        s.on_drag_up(Pt::new(500.0, 300.0), false);

        // Paste an image layer and draw an ellipse over it.
        let img = Arc::new(CaptureFrame::new(200, 100, vec![200u8; 200 * 100 * 4]).unwrap());
        assert!(s.paste_image_layer(img, None));
        assert_eq!(s.layers.len(), 1);
        assert!(matches!(s.layers[0].annotation, Annotation::Image { .. }));

        s.select_tool(Tool::Rect);
        s.set_shape_kind(ShapeKind::Ellipse);
        s.set_rect_fill(FillStyle::Tinted);
        s.on_drag_down(Pt::new(150.0, 140.0));
        s.on_drag_move(Pt::new(250.0, 220.0));
        s.on_drag_up(Pt::new(250.0, 220.0), false);
        assert_eq!(s.layers.len(), 2);

        // Select layer 1 (Ellipse) and send backward -> swaps with Image layer 0.
        s.select_tool(Tool::Select);
        s.selected_annotation = Some(1);
        assert!(s.send_selected_backward());
        assert_eq!(s.selected_annotation, Some(0));
        assert!(matches!(s.layers[0].annotation, Annotation::Rect { .. }));
        assert!(s.undo());
        assert!(matches!(s.layers[1].annotation, Annotation::Rect { .. }));

        // Lock layer 0 -> cannot hit-test or delete until unlocked.
        assert!(s.toggle_layer_locked(0));
        assert!(s.layers[0].locked);
        s.selected_annotation = Some(0);
        assert!(!s.delete_selected_annotation());
        assert!(s.toggle_layer_locked(0));

        // Rotate CW -> swaps 800x400 physical to 400x800, transforms layers, and undoes cleanly.
        assert!(s.apply_transform(TransformOp::RotateCw));
        assert_eq!(s.transformed_crop_dims(), (400, 800));
        let doc = s.build_document();
        assert_eq!(doc.transform.quarter_turns, 1);
        assert!(s.undo());
        assert_eq!(s.transformed_crop_dims(), (800, 400));

        // Upscale 200% -> 1600x800 output.
        s.set_resize_percent(200);
        assert_eq!(s.output_pixel_dims(), (1600, 800));

        // Eyedropper samples (100, 50) -> sets color to #9CC4FF and restores prev tool.
        s.select_tool(Tool::Arrow);
        s.select_tool(Tool::Eyedropper);
        s.on_drag_down(Pt::new(100.0, 50.0));
        assert_eq!(s.active_color, Rgba8::rgb(0x9C, 0xC4, 0xFF));
        assert_eq!(s.active_tool, Tool::Arrow);
        assert!(s.picked_color_feedback.is_some());
    }
}
