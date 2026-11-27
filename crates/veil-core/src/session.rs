//! Pure interaction state machine for the capture & in-place annotation overlay.
//! Drives window snap, region selection, 8-handle resize/move, all 7 annotation
//! tools, undo/redo, annotation selection/move/recolor/delete, hex picking,
//! Clean Frame toggle, and 2-step Escape without touching Rune.

use std::sync::Arc;

use crate::config::{Config, RedactMode};
use crate::document::{Annotation, Command, Document, PALETTE_6, RedactKind, Tool};
use crate::geometry::{
    Handle, MonitorGeometry, PhysicalRect, Pt, RectF, WindowCandidate, apply_handle_drag,
    constrain_angle_45, constrain_square, hit_test_annotation, hit_test_crop,
    scale_annotation_to_physical, translate_annotation,
};
use crate::pixel::{CaptureFrame, Rgba8};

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
    DraggingNew { anchor: Pt },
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
}

/// Terminal or side-effect action emitted by the pure session state machine.
#[derive(Clone, Debug)]
pub enum SessionAction {
    /// Export annotated document to PNG and copy to clipboard, then close overlay.
    CopyPng(Document),
    /// Export annotated document to disk (`save_dir` or CLI `--output`), then close overlay.
    SavePng(Document),
    /// Open floating pin overlay with the rendered annotated crop.
    Pin(Document),
    /// Run OCR on the rendered annotated crop and copy text to clipboard.
    Ocr(Document),
    /// Upload rendered annotated crop to configured endpoint and copy URL.
    Upload(Document),
    /// Copy `#RRGGBB` under cursor to clipboard, then close overlay.
    CopyHex(String),
    /// Cancel and close overlay without exporting.
    Cancel,
}

/// Pure per-monitor capture & annotation session state.
/// Annotations live in monitor-local logical points during editing and are
/// scaled cleanly to physical capture pixels when exporting a `Document`.
#[derive(Clone, Debug)]
pub struct SelectionSession {
    pub monitor: MonitorGeometry,
    pub frame: Arc<CaptureFrame>,
    pub phase: SelectionPhase,
    pub crop: Option<RectF>,
    pub cursor: Option<Pt>,
    pub windows: Vec<WindowCandidate>,
    pub window_snap_enabled: bool,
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
    /// Incremented whenever redact annotations change so GPU preview can refresh.
    pub redact_revision: u64,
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
            cursor: None,
            windows: Vec::new(),
            window_snap_enabled: config.capture.window_snap,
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
            redact_revision: 0,
        }
    }

    pub fn set_windows(&mut self, windows: Vec<WindowCandidate>) {
        self.windows = windows;
    }

    pub fn view_size(&self) -> (f32, f32) {
        self.monitor.logical_size()
    }

    pub fn physical_crop(&self) -> Option<PhysicalRect> {
        let rect = self.crop?;
        let phys = self.monitor.logical_to_physical(rect);
        (!phys.is_empty()).then_some(phys)
    }

    /// Top-most window under the cursor when in `Idle` mode and `window_snap_enabled`.
    pub fn hovered_window(&self) -> Option<&WindowCandidate> {
        if !self.window_snap_enabled || self.phase != SelectionPhase::Idle {
            return None;
        }
        let pt = self.cursor?;
        self.windows.iter().find(|w| w.rect.contains(pt))
    }

    /// Physical pixel coordinate and color directly under the cursor.
    pub fn cursor_pixel(&self) -> Option<(u32, u32, Rgba8)> {
        let pt = self.cursor?;
        let (px, py) = self.monitor.logical_point_to_physical(pt);
        Some((px, py, self.frame.sample(px, py)))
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
        if tool != Tool::Select {
            self.selected_annotation = None;
        }
        if tool != Tool::Text {
            self.editing_text_pos = None;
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
            }
        }
    }

    pub fn set_stroke_width(&mut self, width: f32) {
        self.stroke_width = width.clamp(1.5, 24.0);
    }

    pub fn adjust_stroke_width(&mut self, delta: f32) {
        self.set_stroke_width(self.stroke_width + delta);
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
    }

    pub fn push_annotation(&mut self, ann: Annotation) {
        let is_redact = matches!(ann, Annotation::Redact { .. });
        self.annotations.push(ann.clone());
        self.undo_stack.push(Command::Push(ann));
        self.redo_stack.clear();
        if is_redact {
            self.redact_revision += 1;
        }
    }

    pub fn delete_selected_annotation(&mut self) -> bool {
        let Some(idx) = self.selected_annotation.take() else {
            return false;
        };
        if idx >= self.annotations.len() {
            return false;
        }
        let removed = self.annotations.remove(idx);
        let is_redact = matches!(removed, Annotation::Redact { .. });
        self.undo_stack.push(Command::Remove {
            index: idx,
            annotation: removed,
        });
        self.redo_stack.clear();
        if is_redact {
            self.redact_revision += 1;
        }
        true
    }

    pub fn undo(&mut self) -> bool {
        let Some(cmd) = self.undo_stack.pop() else {
            return false;
        };
        let touched_redact = match &cmd {
            Command::Push(ann) => {
                self.annotations.pop();
                matches!(ann, Annotation::Redact { .. })
            }
            Command::Remove { index, annotation } => {
                let idx = (*index).min(self.annotations.len());
                self.annotations.insert(idx, annotation.clone());
                matches!(annotation, Annotation::Redact { .. })
            }
            Command::Replace { index, old, new } => {
                if let Some(slot) = self.annotations.get_mut(*index) {
                    *slot = old.clone();
                }
                matches!(old, Annotation::Redact { .. })
                    || matches!(new, Annotation::Redact { .. })
            }
        };
        self.selected_annotation = None;
        self.redo_stack.push(cmd);
        if touched_redact {
            self.redact_revision += 1;
        }
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(cmd) = self.redo_stack.pop() else {
            return false;
        };
        let touched_redact = match &cmd {
            Command::Push(annotation) => {
                self.annotations.push(annotation.clone());
                matches!(annotation, Annotation::Redact { .. })
            }
            Command::Remove { index, annotation } => {
                if *index < self.annotations.len() {
                    self.annotations.remove(*index);
                }
                matches!(annotation, Annotation::Redact { .. })
            }
            Command::Replace { index, old, new } => {
                if let Some(slot) = self.annotations.get_mut(*index) {
                    *slot = new.clone();
                }
                matches!(old, Annotation::Redact { .. })
                    || matches!(new, Annotation::Redact { .. })
            }
        };
        self.selected_annotation = None;
        self.undo_stack.push(cmd);
        if touched_redact {
            self.redact_revision += 1;
        }
        true
    }

    /// Commit inline text currently being edited at `editing_text_pos`.
    pub fn commit_text(&mut self, content: &str) -> bool {
        let Some(pos) = self.editing_text_pos.take() else {
            return false;
        };
        let trimmed = content.trim();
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
        self.cursor = Some(Pt::new(pt.x.clamp(0.0, vw), pt.y.clamp(0.0, vh)));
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
            // If an annotation tool is active and click starts inside crop:
            if self.active_tool != Tool::Select {
                if !crop.contains(pt) {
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
                    Tool::Select => unreachable!(),
                }
            }

            // Tool::Select: check existing annotations (top-most first) inside crop before crop Move.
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

            if let Some(handle) = hit_test_crop(crop, pt, HANDLE_HIT_RADIUS) {
                self.phase = SelectionPhase::Adjusting {
                    handle,
                    origin: crop,
                    start: pt,
                };
                return;
            }
        }

        // Start a brand-new region drag (or window snap on click-release if no drag).
        self.selected_annotation = None;
        self.phase = SelectionPhase::DraggingNew { anchor: pt };
        self.crop = Some(RectF::new(pt.x, pt.y, 0.0, 0.0));
    }

    pub fn on_drag_move(&mut self, pt: Pt) {
        self.on_pointer_move(pt);
        let pt = self.cursor.unwrap_or(pt);
        let (vw, vh) = self.view_size();
        match self.phase.clone() {
            SelectionPhase::DraggingNew { anchor } => {
                self.crop = Some(RectF::from_points(anchor, pt).clamped(vw, vh));
            }
            SelectionPhase::Adjusting {
                handle,
                origin,
                start,
            } => {
                let dx = pt.x - start.x;
                let dy = pt.y - start.y;
                self.crop = Some(apply_handle_drag(origin, handle, dx, dy, vw, vh));
            }
            SelectionPhase::Drawing { anchor } => {
                let clamped = if let Some(crop) = self.crop {
                    Pt::new(
                        pt.x.clamp(crop.x, crop.right()),
                        pt.y.clamp(crop.y, crop.bottom()),
                    )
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
                        Annotation::Redact { rect, .. } => {
                            *rect = RectF::from_points(anchor, clamped);
                        }
                        Annotation::Freehand { points, .. }
                        | Annotation::Highlighter { points, .. } => {
                            if points.last().is_none_or(|last| last.dist(clamped) >= 2.0) {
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
                if let Some(slot) = self.annotations.get_mut(index) {
                    let mut moved = original;
                    translate_annotation(&mut moved, pt.x - start.x, pt.y - start.y);
                    let is_redact = matches!(moved, Annotation::Redact { .. });
                    *slot = moved;
                    if is_redact {
                        self.redact_revision += 1;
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
                } => {
                    if let Some(slot) = self.annotations.get_mut(index) {
                        let is_redact = matches!(original, Annotation::Redact { .. });
                        *slot = original;
                        if is_redact {
                            self.redact_revision += 1;
                        }
                    }
                    self.phase = SelectionPhase::Selected;
                }
                _ => {
                    self.crop = None;
                    self.phase = SelectionPhase::Idle;
                }
            }
            return;
        }

        match self.phase.clone() {
            SelectionPhase::DraggingNew { anchor } => {
                if let Some(crop) = self.crop {
                    if crop.w < MIN_CROP_PT || crop.h < MIN_CROP_PT {
                        // Single click without drag: snap to window under cursor if enabled.
                        if self.window_snap_enabled
                            && let Some(win) = self
                                .windows
                                .iter()
                                .find(|w| w.rect.contains(anchor))
                                .cloned()
                        {
                            let (vw, vh) = self.view_size();
                            self.crop = Some(win.rect.clamped(vw, vh));
                            self.phase = SelectionPhase::Selected;
                        } else {
                            self.crop = None;
                            self.phase = SelectionPhase::Idle;
                        }
                    } else {
                        self.phase = SelectionPhase::Selected;
                    }
                } else {
                    self.phase = SelectionPhase::Idle;
                }
            }
            SelectionPhase::Adjusting { .. } => {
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
                        Annotation::Rect { rect, .. } | Annotation::Redact { rect, .. } => {
                            rect.w >= 4.0 && rect.h >= 4.0
                        }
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
            } => {
                self.phase = SelectionPhase::Selected;
                if pt.dist(start) >= 1.0
                    && let Some(current) = self.annotations.get(index).cloned()
                    && current != original
                {
                    self.undo_stack.push(Command::Replace {
                        index,
                        old: original,
                        new: current,
                    });
                    self.redo_stack.clear();
                }
            }
            SelectionPhase::Idle | SelectionPhase::Selected => {}
        }
    }

    /// Select the entire monitor (`F` or double click).
    pub fn select_fullscreen(&mut self) {
        let (vw, vh) = self.view_size();
        self.crop = Some(RectF::new(0.0, 0.0, vw, vh));
        self.phase = SelectionPhase::Selected;
    }

    /// Nudge selection by `(dx, dy)` logical points (arrows = 1, Shift+arrows = 10).
    pub fn nudge(&mut self, dx: f32, dy: f32) -> bool {
        let Some(crop) = self.crop else {
            return false;
        };
        let (vw, vh) = self.view_size();
        self.crop = Some(crop.translated_clamped(dx, dy, vw, vh));
        true
    }

    /// Build a complete physical-coordinate `Document` ready for 1:1 CPU export.
    pub fn build_document(&self) -> Document {
        let phys_crop = self.physical_crop().unwrap_or_else(|| {
            PhysicalRect::new(0, 0, self.frame.width, self.frame.height)
        });
        let mut doc = Document::new(self.frame.clone(), phys_crop);
        doc.clean_frame = self.clean_frame;
        doc.clean_frame_padding = self.clean_frame_padding;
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
        SessionAction::Pin(self.build_document())
    }

    pub fn confirm_ocr(&self) -> SessionAction {
        SessionAction::Ocr(self.build_document())
    }

    pub fn confirm_upload(&self) -> SessionAction {
        SessionAction::Upload(self.build_document())
    }

    /// Handle `Esc` respecting `escape_always_cancels`.
    /// Returns `Some(SessionAction::Cancel)` when the overlay should close.
    pub fn on_escape(&mut self) -> Option<SessionAction> {
        if self.editing_text_pos.take().is_some() {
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
        if self.crop.is_some() {
            self.crop = None;
            self.phase = SelectionPhase::Idle;
            self.annotations.clear();
            self.undo_stack.clear();
            self.redo_stack.clear();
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
            wayland_name: 1,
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
}
