//! Pure interaction state machine for the capture & in-place annotation overlay.
//! Drives window snap, region selection, 8-handle resize/move, all 9 annotation
//! tools, undo/redo, annotation selection/move/recolor/delete, hex picking,
//! Clean Frame toggle, and 2-step Escape without touching Rune.

use std::sync::Arc;

use crate::config::{AudioMode, Config, ExportScale, RedactMode};
use crate::document::{
    Annotation, AspectPreset, Command, Document, MultiLayout, PALETTE_6, RecordKind, RedactKind,
    Tool,
};
use crate::geometry::{
    AnnotationHandle, Handle, LogicalRect, MonitorGeometry, PhysicalRect, Pt, RectF,
    WindowCandidate, apply_handle_drag, constrain_angle_45, constrain_aspect, constrain_square,
    hit_test_annotation, hit_test_annotation_handle, hit_test_crop, resize_annotation,
    scale_annotation_to_physical, translate_annotation,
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
    /// Drawing a new annotation (Arrow, Rect, Freehand, Highlighter, Redact).
    Drawing { anchor: Pt },
    /// Moving an existing selected annotation via `Select` tool.
    MovingAnnotation {
        index: usize,
        original: Annotation,
        start: Pt,
    },
    /// Resizing or re-pointing an existing selected annotation via its interactive handles.
    ResizingAnnotation {
        index: usize,
        handle: AnnotationHandle,
        original: Annotation,
        start: Pt,
    },
    /// Swiping across annotations with `Tool::Eraser`; `pending` holds indices marked for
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
/// Annotations live in monitor-local logical points during editing and are
/// scaled cleanly to physical capture pixels when exporting a `Document`.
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
    /// Optional aspect ratio lock (`Free`, `16:9`, `4:3`, `1:1`).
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
    /// been manually moved/resized/annotated; allows a double-click on a window/panel to promote
    /// cleanly to full-monitor selection.
    pub last_crop_from_snap: bool,
    /// When `true` (or while `alt_held` in `Idle`), displays the 4-way auto pixel ruler.
    pub ruler_active: bool,
    pub alt_held: bool,
    /// Decoded QR payload detected in the current crop (populated lazily by UI/worker).
    pub detected_qr: Option<String>,
    pub active_tool: Tool,
    pub active_color: Rgba8,
    pub stroke_width: f32,
    pub rect_filled: bool,
    pub redact_mode: RedactMode,
    pub pixelate_block_px: u32,
    pub blur_radius: u32,
    pub text_bg: bool,
    pub clean_frame: bool,
    pub clean_frame_padding: u32,
    pub escape_always_cancels: bool,
    pub shift_held: bool,
    /// Committed annotations in monitor-local logical points.
    pub annotations: Vec<Annotation>,
    pub undo_stack: Vec<Command>,
    pub redo_stack: Vec<Command>,
    /// Currently dragged (uncommitted) annotation preview.
    pub draft: Option<Annotation>,
    /// Currently selected annotation index when in `Tool::Select`.
    pub selected_annotation: Option<usize>,
    /// Active inline text placement point (while user types into Rune `TextEdit`).
    pub editing_text_pos: Option<Pt>,
    /// When `Some(idx)`, the active inline `TextEdit` is re-editing an existing `Annotation::Text`.
    pub editing_text_index: Option<usize>,
    /// Incremented whenever pixel-modifying annotations (`Redact`, `Spotlight`, `SmartErase`) change.
    pub redact_revision: u64,
    /// Incremented whenever `annotations` mutates (drives pre-triangulated GPU `Area` cache).
    pub annotations_rev: u64,
    /// Cached snap hierarchy candidates for the last physical cursor position in `Idle`
    /// so high-refresh-rate redraws do not re-run 2D edge projection every frame.
    cached_snap: Option<SnapCache>,
}

impl SelectionSession {
    pub fn new(monitor: MonitorGeometry, frame: Arc<CaptureFrame>, config: &Config) -> Self {
        let active_color =
            Rgba8::from_hex(&config.appearance.default_color).unwrap_or(PALETTE_6[0]);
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
            active_color,
            stroke_width: config.appearance.default_stroke_width,
            rect_filled: false,
            redact_mode: config.appearance.redact_mode,
            pixelate_block_px: config.appearance.pixelate_block_px,
            blur_radius: config.appearance.blur_radius,
            text_bg: true,
            clean_frame: config.appearance.clean_frame,
            clean_frame_padding: config.appearance.clean_frame_padding,
            escape_always_cancels: config.general.escape_always_cancels,
            shift_held: false,
            annotations: Vec::new(),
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
        let rect = self.crop?;
        let phys = self.monitor.logical_to_physical(rect);
        (!phys.is_empty()).then_some(phys)
    }

    /// Snap hierarchy at the current cursor in `Idle`:
    /// level 0 = exact Hyprland window (when under cursor), then verified straight-border
    /// visual UI panels inside that window (smallest → largest), then full display.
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

    /// Physical pixel coordinate and color directly under the cursor.
    pub fn cursor_pixel(&self) -> Option<(u32, u32, Rgba8)> {
        let pt = self.cursor?;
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
        self.aspect_preset = self.aspect_preset.next();
    }

    pub fn cycle_export_scale(&mut self) {
        self.export_scale = self.export_scale.next();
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
            self.last_crop_from_snap = false;
            self.phase = SelectionPhase::Selected;
        }
    }

    /// Interactive handle currently hovered on the selected annotation (`Tool::Select`, `Selected`).
    pub fn hovered_annotation_handle(&self) -> Option<(usize, AnnotationHandle)> {
        if self.active_tool != Tool::Select || self.phase != SelectionPhase::Selected {
            return None;
        }
        let idx = self.selected_annotation?;
        let ann = self.annotations.get(idx)?;
        let pt = self.cursor?;
        hit_test_annotation_handle(ann, pt, HANDLE_HIT_RADIUS).map(|h| (idx, h))
    }

    /// Top-most annotation under the cursor when in `Tool::Select` and `Selected`
    /// (matches the exact priority of `on_drag_down` so hover outlines match what clicking grabs).
    pub fn hovered_annotation(&self) -> Option<usize> {
        if self.active_tool != Tool::Select || self.phase != SelectionPhase::Selected {
            return None;
        }
        let pt = self.cursor?;
        if self.hovered_annotation_handle().is_some() {
            return self.selected_annotation;
        }
        // Perimeter crop resize handles win over annotations touching the crop border.
        if let Some(crop) = self.crop
            && matches!(hit_test_crop(crop, pt, HANDLE_HIT_RADIUS), Some(h) if h != Handle::Move)
        {
            return None;
        }
        self.annotations
            .iter()
            .enumerate()
            .rev()
            .find(|(_, ann)| hit_test_annotation(ann, pt, ANNOTATION_HIT_TOLERANCE))
            .map(|(i, _)| i)
    }

    /// Top-most annotation under the cursor when in `Tool::Eraser` and `Selected`
    /// (shown with a red erase-preview outline before clicking or swiping).
    pub fn hovered_erasable(&self) -> Option<usize> {
        if self.active_tool != Tool::Eraser || self.phase != SelectionPhase::Selected {
            return None;
        }
        let pt = self.cursor?;
        self.annotations
            .iter()
            .enumerate()
            .rev()
            .find(|(_, ann)| hit_test_annotation(ann, pt, ANNOTATION_HIT_TOLERANCE))
            .map(|(i, _)| i)
    }

    /// Current hovered handle (only when in `Tool::Select` and `Selected`).
    pub fn hovered_handle(&self) -> Option<Handle> {
        if self.active_tool != Tool::Select || self.phase != SelectionPhase::Selected {
            return None;
        }
        let pt = self.cursor?;
        let crop = self.crop?;
        hit_test_crop(crop, pt, HANDLE_HIT_RADIUS)
    }

    pub fn next_step_number(&self) -> u32 {
        self.annotations
            .iter()
            .filter_map(|a| match a {
                Annotation::Step { number, .. } => Some(*number),
                _ => None,
            })
            .max()
            .unwrap_or(0)
            + 1
    }

    pub fn select_tool(&mut self, tool: Tool) {
        self.active_tool = tool;
        self.draft = None;
        if matches!(self.phase, SelectionPhase::Erasing { .. }) {
            self.phase = if self.crop.is_some() {
                SelectionPhase::Selected
            } else {
                SelectionPhase::Idle
            };
        }
        if tool != Tool::Select {
            self.selected_annotation = None;
        }
        if tool != Tool::Text {
            self.editing_text_pos = None;
            self.editing_text_index = None;
        }
    }

    pub fn set_color(&mut self, color: Rgba8) {
        self.active_color = color;
        if let Some(idx) = self.selected_annotation
            && let Some(existing) = self.annotations.get(idx).cloned()
        {
            let mut updated = existing.clone();
            if updated.set_color(color) && updated != existing {
                self.annotations[idx] = updated.clone();
                self.undo_stack.push(Command::Replace {
                    index: idx,
                    old: existing,
                    new: updated,
                });
                self.redo_stack.clear();
                self.annotations_rev += 1;
            }
        }
    }

    pub fn set_stroke_width(&mut self, width: f32) {
        let w = width.clamp(1.5, 24.0);
        self.stroke_width = w;
        if let Some(idx) = self.selected_annotation
            && let Some(existing) = self.annotations.get(idx).cloned()
        {
            let mut updated = existing.clone();
            let changed = match &mut updated {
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
                Annotation::Redact { .. }
                | Annotation::Spotlight { .. }
                | Annotation::SmartErase { .. } => false,
            };
            if changed && updated != existing {
                self.annotations[idx] = updated.clone();
                self.undo_stack.push(Command::Replace {
                    index: idx,
                    old: existing,
                    new: updated,
                });
                self.redo_stack.clear();
                self.annotations_rev += 1;
            }
        }
    }

    pub fn adjust_stroke_width(&mut self, delta: f32) {
        if let Some(idx) = self.selected_annotation
            && let Some(existing) = self.annotations.get(idx).cloned()
        {
            let mut updated = existing.clone();
            let changed = match &mut updated {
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
                Annotation::Redact { .. }
                | Annotation::Spotlight { .. }
                | Annotation::SmartErase { .. } => false,
            };
            if changed && updated != existing {
                self.annotations[idx] = updated.clone();
                // Coalesce consecutive wheel ticks on the same selected annotation into one undo entry.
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

    /// Toggle style (`Tab`) on the currently selected annotation (`Rect` fill, `Text` pill,
    /// `Redact` Pixelate/Blur). Returns `true` if a selected annotation was toggled.
    pub fn toggle_selected_style(&mut self) -> bool {
        let Some(idx) = self.selected_annotation else {
            return false;
        };
        let Some(existing) = self.annotations.get(idx).cloned() else {
            return false;
        };
        let mut updated = existing.clone();
        let mut touched_px = false;
        let changed = match &mut updated {
            Annotation::Rect { filled, .. } => {
                *filled = !*filled;
                true
            }
            Annotation::Text { bg, .. } => {
                *bg = !*bg;
                true
            }
            Annotation::Redact { kind, .. } => {
                *kind = match kind {
                    RedactKind::Pixelate { .. } => RedactKind::Blur {
                        radius: self.blur_radius,
                    },
                    RedactKind::Blur { .. } => RedactKind::Pixelate {
                        block_px: self.pixelate_block_px,
                    },
                };
                touched_px = true;
                true
            }
            _ => false,
        };
        if changed && updated != existing {
            self.annotations[idx] = updated.clone();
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

    /// Duplicate the currently selected annotation (`Ctrl+D`) with a slight offset (+16, +16),
    /// auto-incrementing `Step` numbers, and select the new copy.
    pub fn duplicate_selected_annotation(&mut self) -> bool {
        let Some(idx) = self.selected_annotation else {
            return false;
        };
        let Some(mut copy) = self.annotations.get(idx).cloned() else {
            return false;
        };
        translate_annotation(&mut copy, 16.0, 16.0);
        if let Annotation::Step { number, .. } = &mut copy {
            *number = self.next_step_number();
        }
        self.push_annotation(copy);
        self.selected_annotation = Some(self.annotations.len().saturating_sub(1));
        true
    }

    /// Re-open inline editing for an existing `Annotation::Text` at `pt` (e.g. on double-click).
    /// Returns the existing text string so the UI can pre-fill `TextEdit`.
    pub fn try_begin_edit_text_at(&mut self, pt: Pt) -> Option<String> {
        if self.crop.is_none() || !matches!(self.active_tool, Tool::Select | Tool::Text) {
            return None;
        }
        let idx = self
            .annotations
            .iter()
            .enumerate()
            .rev()
            .find(|(_, ann)| {
                matches!(ann, Annotation::Text { .. })
                    && hit_test_annotation(ann, pt, ANNOTATION_HIT_TOLERANCE)
            })
            .map(|(i, _)| i)?;
        let Annotation::Text { pos, text, .. } = self.annotations.get(idx)? else {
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
        self.redact_mode = self.redact_mode.toggled();
    }

    pub fn toggle_rect_filled(&mut self) {
        self.rect_filled = !self.rect_filled;
    }

    pub fn toggle_text_bg(&mut self) {
        self.text_bg = !self.text_bg;
    }

    pub fn toggle_clean_frame(&mut self) {
        self.clean_frame = !self.clean_frame;
    }

    pub fn toggle_window_snap(&mut self) {
        self.window_snap_enabled = !self.window_snap_enabled;
        self.cached_snap = None;
    }

    pub fn push_annotation(&mut self, ann: Annotation) {
        let affects_px = ann.affects_pixels();
        self.annotations.push(ann.clone());
        self.undo_stack.push(Command::Push(ann));
        self.redo_stack.clear();
        self.last_crop_from_snap = false;
        self.annotations_rev += 1;
        if affects_px {
            self.redact_revision += 1;
        }
    }

    pub fn delete_selected_annotation(&mut self) -> bool {
        if let Some(idx) = self.selected_annotation.take() {
            if idx >= self.annotations.len() {
                return false;
            }
            let removed = self.annotations.remove(idx);
            let affects_px = removed.affects_pixels();
            self.undo_stack.push(Command::Remove {
                index: idx,
                annotation: removed,
            });
            self.redo_stack.clear();
            self.annotations_rev += 1;
            if affects_px {
                self.redact_revision += 1;
            }
            return true;
        }
        // When no annotation is selected and multiple regions exist, Delete removes the active region.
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
            Command::Push(ann) => {
                self.annotations.pop();
                ann.affects_pixels()
            }
            Command::Remove { index, annotation } => {
                let idx = (*index).min(self.annotations.len());
                self.annotations.insert(idx, annotation.clone());
                annotation.affects_pixels()
            }
            Command::RemoveBatch(items) => {
                let mut px = false;
                for (index, annotation) in items {
                    let idx = (*index).min(self.annotations.len());
                    self.annotations.insert(idx, annotation.clone());
                    px |= annotation.affects_pixels();
                }
                px
            }
            Command::Replace { index, old, new } => {
                if let Some(slot) = self.annotations.get_mut(*index) {
                    *slot = old.clone();
                }
                old.affects_pixels() || new.affects_pixels()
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
            Command::Push(annotation) => {
                self.annotations.push(annotation.clone());
                annotation.affects_pixels()
            }
            Command::Remove { index, annotation } => {
                if *index < self.annotations.len() {
                    self.annotations.remove(*index);
                }
                annotation.affects_pixels()
            }
            Command::RemoveBatch(items) => {
                let mut px = false;
                for (index, annotation) in items.iter().rev() {
                    if *index < self.annotations.len() {
                        self.annotations.remove(*index);
                    }
                    px |= annotation.affects_pixels();
                }
                px
            }
            Command::Replace { index, old, new } => {
                if let Some(slot) = self.annotations.get_mut(*index) {
                    *slot = new.clone();
                }
                old.affects_pixels() || new.affects_pixels()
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
            let Some(existing) = self.annotations.get(idx).cloned() else {
                return false;
            };
            if trimmed.is_empty() {
                let removed = self.annotations.remove(idx);
                self.undo_stack.push(Command::Remove {
                    index: idx,
                    annotation: removed,
                });
                self.redo_stack.clear();
                self.selected_annotation = None;
                self.annotations_rev += 1;
                return true;
            }
            let mut updated = existing.clone();
            if let Annotation::Text { text, .. } = &mut updated {
                *text = trimmed.to_string();
            }
            if updated != existing {
                self.annotations[idx] = updated.clone();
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
        let size = (self.stroke_width * 3.8 + 6.0).clamp(14.0, 40.0);
        self.push_annotation(Annotation::Text {
            pos,
            text: trimmed.to_string(),
            color: self.active_color,
            size,
            bg: self.text_bg,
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
        }
    }

    pub fn on_drag_down(&mut self, pt: Pt) {
        self.on_pointer_move(pt);
        let pt = self.cursor.unwrap_or(pt);

        if let Some(crop) = self.crop {
            // Canvas element eraser: click or swipe across annotations to delete them atomically.
            if self.active_tool == Tool::Eraser {
                let mut pending = Vec::new();
                if let Some(idx) = self
                    .annotations
                    .iter()
                    .enumerate()
                    .rev()
                    .find(|(_, ann)| hit_test_annotation(ann, pt, ANNOTATION_HIT_TOLERANCE))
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
                        let radius = (self.stroke_width * 2.2 + 8.0).clamp(12.0, 24.0);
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
                        });
                        return;
                    }
                    Tool::Rect => {
                        self.phase = SelectionPhase::Drawing { anchor: pt };
                        self.draft = Some(Annotation::Rect {
                            rect: RectF::new(pt.x, pt.y, 0.0, 0.0),
                            color: self.active_color,
                            width: self.stroke_width,
                            filled: self.rect_filled,
                        });
                        return;
                    }
                    Tool::Freehand => {
                        self.phase = SelectionPhase::Drawing { anchor: pt };
                        self.draft = Some(Annotation::Freehand {
                            points: vec![pt],
                            color: self.active_color,
                            width: self.stroke_width,
                        });
                        return;
                    }
                    Tool::Highlighter => {
                        self.phase = SelectionPhase::Drawing { anchor: pt };
                        self.draft = Some(Annotation::Highlighter {
                            points: vec![pt],
                            color: self.active_color,
                            width: (self.stroke_width * 4.2).clamp(12.0, 40.0),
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
                    Tool::Select | Tool::Eraser => unreachable!(),
                }
            }

            // Tool::Select priority:
            // 1. Selected annotation's interactive resize / endpoint handles.
            if let Some(idx) = self.selected_annotation
                && let Some(ann) = self.annotations.get(idx)
                && let Some(handle) = hit_test_annotation_handle(ann, pt, HANDLE_HIT_RADIUS)
            {
                let original = ann.clone();
                self.phase = SelectionPhase::ResizingAnnotation {
                    index: idx,
                    handle,
                    original,
                    start: pt,
                };
                return;
            }

            // 2. Crop perimeter resize handles (takes precedence over annotations touching the crop border).
            let crop_handle = hit_test_crop(crop, pt, HANDLE_HIT_RADIUS);
            if let Some(handle) = crop_handle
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

            // 3. Existing annotation body (top-most first) -> select & move.
            if let Some(idx) = self
                .annotations
                .iter()
                .enumerate()
                .rev()
                .find(|(_, ann)| hit_test_annotation(ann, pt, ANNOTATION_HIT_TOLERANCE))
                .map(|(i, _)| i)
            {
                let original = self.annotations[idx].clone();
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
            if let Some(handle) = crop_handle {
                self.phase = SelectionPhase::Adjusting {
                    handle,
                    origin: crop,
                    start: pt,
                };
                return;
            }

            // Clicking an extra region swaps it into the active `crop` slot.
            if let Some(extra_idx) = self.extra_crops.iter().rposition(|r| r.contains(pt)) {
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

            // Multi-region additive drag: Shift+drag outside OR `multi_region_mode` keeps the previous crop!
            if (self.shift_held || self.multi_region_mode) && !crop.is_empty() {
                self.extra_crops.push(crop);
            } else {
                self.extra_crops.clear();
            }
        }

        // Snapshot the exact hovered target while in `Idle` so a single click without dragging
        // always selects what the user saw highlighted (including `Display <name>` or a
        // maximized/fullscreen window). When clicking outside an existing crop, only snap to a
        // non-fullscreen window under the cursor (empty desktop clicks clear/restore cleanly).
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

        // Start a brand-new region drag (or window/box/display snap on click-release if no drag).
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
                self.crop = Some(apply_handle_drag(*origin, *handle, dx, dy, vw, vh));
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
                        | Annotation::Spotlight { rect }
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
                        Annotation::Text { .. } | Annotation::Step { .. } => {}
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
                if let Some(slot) = self.annotations.get_mut(idx) {
                    let mut moved = original.clone();
                    translate_annotation(&mut moved, dx, dy);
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
                if let Some(slot) = self.annotations.get_mut(idx) {
                    *slot = resize_annotation(&orig, h, st, pt, self.shift_held, vw, vh);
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
                        .annotations
                        .iter()
                        .enumerate()
                        .rev()
                        .find(|(_, ann)| hit_test_annotation(ann, sample, ANNOTATION_HIT_TOLERANCE))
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
                    if let Some(slot) = self.annotations.get_mut(index) {
                        let affects_px = original.affects_pixels();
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
                        // Single click without drag: select the exact target that was highlighted
                        // at press time (window, visual panel, or full display).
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
                        | Annotation::Spotlight { rect }
                        | Annotation::SmartErase { rect } => rect.w >= 4.0 && rect.h >= 4.0,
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
                    && let Some(current) = self.annotations.get(index).cloned()
                    && current != original
                {
                    let affects_px = current.affects_pixels() || original.affects_pixels();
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
                    let mut removed: Vec<(usize, Annotation)> = Vec::with_capacity(pending.len());
                    let mut touched_px = false;
                    for &idx in pending.iter().rev() {
                        if idx < self.annotations.len() {
                            let ann = self.annotations.remove(idx);
                            touched_px |= ann.affects_pixels();
                            removed.push((idx, ann));
                        }
                    }
                    removed.reverse();
                    if !removed.is_empty() {
                        if removed.len() == 1 {
                            let (index, annotation) = removed.pop().unwrap();
                            self.undo_stack.push(Command::Remove { index, annotation });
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
        self.crop = Some(RectF::new(0.0, 0.0, vw, vh));
        self.last_crop_from_snap = false;
        self.phase = SelectionPhase::Selected;
    }

    /// Nudge selected annotation (if one is selected) or crop region by `(dx, dy)` logical points
    /// (arrows = 1, Shift+arrows = 10).
    pub fn nudge(&mut self, dx: f32, dy: f32) -> bool {
        if let Some(idx) = self.selected_annotation
            && let Some(existing) = self.annotations.get(idx).cloned()
        {
            let mut updated = existing.clone();
            translate_annotation(&mut updated, dx, dy);
            let affects_px = updated.affects_pixels();
            self.annotations[idx] = updated.clone();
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
        self.crop = Some(crop.translated_clamped(dx, dy, vw, vh));
        self.last_crop_from_snap = false;
        true
    }

    /// Build a complete physical-coordinate `Document` ready for 1:1 CPU export.
    pub fn build_document(&self) -> Document {
        let phys_crop = self.physical_crop().unwrap_or_else(|| {
            PhysicalRect::new(0, 0, self.frame.width, self.frame.height)
        });
        let mut doc = Document::new(self.frame.clone(), phys_crop);
        doc.extra_crops = self
            .extra_crops
            .iter()
            .map(|r| self.monitor.logical_to_physical(*r))
            .filter(|r| !r.is_empty())
            .collect();
        doc.multi_layout = self.multi_layout;
        doc.clean_frame = self.clean_frame;
        doc.clean_frame_padding = self.clean_frame_padding;
        doc.export_scale = self.export_scale;
        doc.source_scale = self.monitor.scale.max(1.0) as f32;
        doc.annotations = self
            .annotations
            .iter()
            .map(|ann| scale_annotation_to_physical(ann, &self.monitor))
            .collect();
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
        if all.len() > 1 {
            let scaled_anns: Vec<Annotation> = self
                .annotations
                .iter()
                .map(|ann| scale_annotation_to_physical(ann, &self.monitor))
                .collect();
            let targets = all
                .into_iter()
                .filter_map(|r| {
                    let phys = self.monitor.logical_to_physical(r);
                    if phys.is_empty() {
                        return None;
                    }
                    let mut doc = Document::new(self.frame.clone(), phys);
                    doc.clean_frame = self.clean_frame;
                    doc.clean_frame_padding = self.clean_frame_padding;
                    doc.export_scale = self.export_scale;
                    doc.source_scale = scale;
                    doc.annotations = scaled_anns.clone();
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
            self.detected_qr = None;
            self.last_crop_from_snap = false;
            self.snap_level = 0;
            self.phase = SelectionPhase::Idle;
            self.annotations.clear();
            self.undo_stack.clear();
            self.redo_stack.clear();
            self.annotations_rev += 1;
            self.redact_revision += 1;
            return None;
        }
        Some(SessionAction::Cancel)
    }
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

        // Activate Arrow tool -> 1st Esc returns to Select
        s.select_tool(Tool::Arrow);
        assert!(s.on_escape().is_none());
        assert_eq!(s.active_tool, Tool::Select);
        assert!(s.crop.is_some());

        // 2nd Esc clears crop
        assert!(s.on_escape().is_none());
        assert_eq!(s.phase, SelectionPhase::Idle);
        assert!(s.crop.is_none());

        // 3rd Esc closes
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

        // Single click without dragging snaps to window bounds
        s.on_drag_down(Pt::new(200.0, 200.0));
        s.on_drag_up(Pt::new(200.0, 200.0), false);
        assert_eq!(s.phase, SelectionPhase::Selected);
        assert_eq!(s.crop, Some(RectF::new(100.0, 80.0, 500.0, 400.0)));
    }

    #[test]
    fn drawing_selecting_moving_recoloring_and_undoing_annotations() {
        let mut s = test_session(false);
        s.select_fullscreen();

        // Draw arrow
        s.select_tool(Tool::Arrow);
        s.on_drag_down(Pt::new(100.0, 100.0));
        s.on_drag_move(Pt::new(200.0, 150.0));
        s.on_drag_up(Pt::new(200.0, 150.0), false);
        assert_eq!(s.annotations.len(), 1);

        // Place Step 1 and Step 2
        s.select_tool(Tool::Step);
        s.on_drag_down(Pt::new(300.0, 300.0));
        s.on_drag_down(Pt::new(400.0, 300.0));
        assert_eq!(s.annotations.len(), 3);
        assert_eq!(s.next_step_number(), 3);

        // Select Step 1 with V, move it, recolor it, delete it, then undo
        s.select_tool(Tool::Select);
        s.on_drag_down(Pt::new(300.0, 300.0));
        s.on_drag_move(Pt::new(340.0, 320.0));
        s.on_drag_up(Pt::new(340.0, 320.0), false);
        assert_eq!(s.selected_annotation, Some(1));
        s.set_color(PALETTE_6[4]);
        assert!(s.delete_selected_annotation());
        assert_eq!(s.annotations.len(), 2);
        assert!(s.undo());
        assert_eq!(s.annotations.len(), 3);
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
        // Region 1
        s.on_drag_down(Pt::new(50.0, 50.0));
        s.on_drag_move(Pt::new(250.0, 200.0));
        s.on_drag_up(Pt::new(250.0, 200.0), false);
        assert_eq!(s.region_count(), 1);

        // Toggle multi-region and add Region 2
        s.toggle_multi_region();
        s.on_drag_down(Pt::new(400.0, 300.0));
        s.on_drag_move(Pt::new(600.0, 450.0));
        s.on_drag_up(Pt::new(600.0, 450.0), false);
        assert_eq!(s.region_count(), 2);

        // Y-band veil decomposition leaves zero overlap and covers exterior cleanly.
        let all = s.all_crops();
        let quads = compute_veil_quads(&all, 1280.0, 720.0);
        let exterior_area: f32 = quads.iter().map(|q| q.w * q.h).sum();
        let region_area: f32 = all.iter().map(|r| r.w * r.h).sum();
        assert!((exterior_area + region_area - 1280.0 * 720.0).abs() < 1.0);

        // Ctrl+P with 2 regions produces PinMultiple(2)
        assert!(matches!(s.confirm_pin(), SessionAction::PinMultiple(ref v) if v.len() == 2));

        // Cycle multi layout (Spatial default -> StackHorizontal)
        assert_eq!(s.multi_layout, MultiLayout::Spatial);
        s.cycle_multi_layout();
        assert_eq!(s.multi_layout, MultiLayout::StackHorizontal);

        // Aspect ratio preset lock
        s.cycle_aspect_preset();
        assert_eq!(s.aspect_preset, AspectPreset::Ratio16x9);

        // Scrolling stitcher joins two vertically shifted frames cleanly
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

        // Rotate + flip helpers
        let rot = rotate_90_cw(&c1);
        assert_eq!((rot.width, rot.height), (100, 64));
        let flp = flip_horizontal(&c1);
        assert_eq!(flp.sample(0, 0), c1.sample(63, 0));
    }

    #[test]
    fn single_click_selects_full_monitor_and_fullscreen_window_on_first_try() {
        // 1. Empty desktop on DP-1: hovered_snap highlights "Display DP-1", 1st click selects it.
        let mut s = test_session(false);
        s.on_pointer_move(Pt::new(640.0, 360.0));
        let (rect, label) = s.hovered_snap().expect("Display DP-1 snap expected");
        assert_eq!(rect, RectF::new(0.0, 0.0, 1280.0, 720.0));
        assert!(label.contains("Display DP-1"));

        s.on_drag_down(Pt::new(640.0, 360.0));
        s.on_drag_up(Pt::new(640.0, 360.0), false);
        assert_eq!(s.phase, SelectionPhase::Selected);
        assert_eq!(s.crop, Some(RectF::new(0.0, 0.0, 1280.0, 720.0)));

        // 2. Fullscreen / gapless maximized window: 1st click selects it too.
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

        // 3. Clicking outside an existing manual crop on empty desktop clears back to Idle
        //    rather than unexpectedly snapping to fullscreen.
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
}
