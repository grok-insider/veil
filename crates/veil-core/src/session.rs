//! Pure interaction state machine for the capture overlay.
//! Drives pointer drag selection, 8-handle resize & move, keyboard nudging,
//! hex color picking, 2-step Escape, and copy/save actions without touching Rune.

use std::sync::Arc;

use crate::config::Config;
use crate::document::Tool;
use crate::geometry::{
    Handle, MonitorGeometry, PhysicalRect, Pt, RectF, apply_handle_drag, hit_test_crop,
};
use crate::pixel::{CaptureFrame, Rgba8};

/// Minimum drag size in logical points before a drag counts as a region.
pub const MIN_CROP_PT: f32 = 4.0;
/// Hit radius in logical points around resize handles.
pub const HANDLE_HIT_RADIUS: f32 = 9.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SelectionPhase {
    /// No region selected yet; hovering with crosshair + 11x11 loupe.
    Idle,
    /// Dragging out a new rectangular selection from `anchor`.
    DraggingNew { anchor: Pt },
    /// A region is selected; handles and floating toolbar are visible.
    Selected,
    /// Resizing or moving an existing selection from `origin`.
    Adjusting {
        handle: Handle,
        origin: RectF,
        start: Pt,
    },
}

/// Terminal or side-effect action emitted by the pure session state machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionAction {
    /// Export crop to PNG and copy to clipboard, then close overlay.
    CopyPng(PhysicalRect),
    /// Export crop to disk (`save_dir` or CLI `--output`), then close overlay.
    SavePng(PhysicalRect),
    /// Copy `#RRGGBB` under cursor to clipboard, then close overlay.
    CopyHex(String),
    /// Cancel and close overlay without exporting.
    Cancel,
}

/// Pure per-monitor capture session state.
#[derive(Clone, Debug)]
pub struct SelectionSession {
    pub monitor: MonitorGeometry,
    pub frame: Arc<CaptureFrame>,
    pub phase: SelectionPhase,
    pub crop: Option<RectF>,
    pub cursor: Option<Pt>,
    pub active_tool: Tool,
    pub escape_always_cancels: bool,
}

impl SelectionSession {
    pub fn new(monitor: MonitorGeometry, frame: Arc<CaptureFrame>, config: &Config) -> Self {
        Self {
            monitor,
            frame,
            phase: SelectionPhase::Idle,
            crop: None,
            cursor: None,
            active_tool: Tool::Select,
            escape_always_cancels: config.general.escape_always_cancels,
        }
    }

    pub fn view_size(&self) -> (f32, f32) {
        self.monitor.logical_size()
    }

    pub fn physical_crop(&self) -> Option<PhysicalRect> {
        let rect = self.crop?;
        let phys = self.monitor.logical_to_physical(rect);
        (!phys.is_empty()).then_some(phys)
    }

    /// Physical pixel coordinate and color directly under the cursor.
    pub fn cursor_pixel(&self) -> Option<(u32, u32, Rgba8)> {
        let pt = self.cursor?;
        let (px, py) = self.monitor.logical_point_to_physical(pt);
        Some((px, py, self.frame.sample(px, py)))
    }

    /// Current hovered handle (used to set the OS cursor shape).
    pub fn hovered_handle(&self) -> Option<Handle> {
        let pt = self.cursor?;
        let crop = self.crop?;
        if self.phase != SelectionPhase::Selected {
            return None;
        }
        hit_test_crop(crop, pt, HANDLE_HIT_RADIUS)
    }

    pub fn on_pointer_move(&mut self, pt: Pt) {
        let (vw, vh) = self.view_size();
        self.cursor = Some(Pt::new(pt.x.clamp(0.0, vw), pt.y.clamp(0.0, vh)));
    }

    pub fn on_drag_down(&mut self, pt: Pt) {
        self.on_pointer_move(pt);
        let pt = self.cursor.unwrap_or(pt);
        if let Some(crop) = self.crop
            && let Some(handle) = hit_test_crop(crop, pt, HANDLE_HIT_RADIUS)
        {
            self.phase = SelectionPhase::Adjusting {
                handle,
                origin: crop,
                start: pt,
            };
            return;
        }
        self.phase = SelectionPhase::DraggingNew { anchor: pt };
        self.crop = Some(RectF::new(pt.x, pt.y, 0.0, 0.0));
    }

    pub fn on_drag_move(&mut self, pt: Pt) {
        self.on_pointer_move(pt);
        let pt = self.cursor.unwrap_or(pt);
        let (vw, vh) = self.view_size();
        match self.phase {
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
            SelectionPhase::Idle | SelectionPhase::Selected => {}
        }
    }

    pub fn on_drag_up(&mut self, pt: Pt, cancelled: bool) {
        self.on_pointer_move(pt);
        if cancelled {
            if let SelectionPhase::Adjusting { origin, .. } = self.phase {
                self.crop = Some(origin);
                self.phase = SelectionPhase::Selected;
            } else {
                self.crop = None;
                self.phase = SelectionPhase::Idle;
            }
            return;
        }
        match self.phase {
            SelectionPhase::DraggingNew { .. } => {
                if let Some(crop) = self.crop {
                    if crop.w < MIN_CROP_PT || crop.h < MIN_CROP_PT {
                        self.crop = None;
                        self.phase = SelectionPhase::Idle;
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

    /// `C` key: copy `#RRGGBB` under cursor and close.
    pub fn pick_hex_under_cursor(&self) -> Option<SessionAction> {
        let (_, _, rgba) = self.cursor_pixel()?;
        Some(SessionAction::CopyHex(rgba.to_hex()))
    }

    /// `Enter` or `Ctrl+C`: copy PNG of active crop (or full monitor if none selected).
    pub fn confirm_copy(&self) -> SessionAction {
        let rect = self.physical_crop().unwrap_or_else(|| {
            PhysicalRect::new(0, 0, self.frame.width, self.frame.height)
        });
        SessionAction::CopyPng(rect)
    }

    /// `Ctrl+S`: save PNG of active crop (or full monitor if none selected).
    pub fn confirm_save(&self) -> SessionAction {
        let rect = self.physical_crop().unwrap_or_else(|| {
            PhysicalRect::new(0, 0, self.frame.width, self.frame.height)
        });
        SessionAction::SavePng(rect)
    }

    /// Handle `Esc` respecting `escape_always_cancels`.
    /// Returns `Some(SessionAction::Cancel)` when the overlay should close.
    pub fn on_escape(&mut self) -> Option<SessionAction> {
        if self.escape_always_cancels {
            return Some(SessionAction::Cancel);
        }
        if self.active_tool != Tool::Select {
            self.active_tool = Tool::Select;
            return None;
        }
        if self.crop.is_some() {
            self.crop = None;
            self.phase = SelectionPhase::Idle;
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
        // Paint pixel (200, 100) bright Stormlight (#9CC4FF)
        let idx = (100 * 2560 + 200) * 4;
        rgba[idx..idx + 4].copy_from_slice(&[0x9C, 0xC4, 0xFF, 0xFF]);
        let frame = Arc::new(CaptureFrame::new(2560, 1440, rgba).unwrap());
        let mut cfg = Config::default();
        cfg.general.escape_always_cancels = escape_always_cancels;
        SelectionSession::new(monitor, frame, &cfg)
    }

    #[test]
    fn two_step_escape_clears_selection_then_closes() {
        let mut s = test_session(false);
        s.on_drag_down(Pt::new(100.0, 100.0));
        s.on_drag_move(Pt::new(300.0, 250.0));
        s.on_drag_up(Pt::new(300.0, 250.0), false);
        assert_eq!(s.phase, SelectionPhase::Selected);
        assert_eq!(s.physical_crop(), Some(PhysicalRect::new(200, 200, 400, 300)));

        // First Esc clears crop, does NOT cancel yet.
        assert_eq!(s.on_escape(), None);
        assert_eq!(s.phase, SelectionPhase::Idle);
        assert!(s.crop.is_none());

        // Second Esc closes.
        assert_eq!(s.on_escape(), Some(SessionAction::Cancel));
    }

    #[test]
    fn escape_always_cancels_closes_immediately() {
        let mut s = test_session(true);
        s.select_fullscreen();
        assert_eq!(s.on_escape(), Some(SessionAction::Cancel));
    }

    #[test]
    fn pick_hex_and_nudge_work_at_hidpi() {
        let mut s = test_session(false);
        // Logical (100, 50) -> physical (200, 100)
        s.on_pointer_move(Pt::new(100.0, 50.0));
        assert_eq!(
            s.pick_hex_under_cursor(),
            Some(SessionAction::CopyHex("#9CC4FF".into()))
        );

        s.on_drag_down(Pt::new(100.0, 100.0));
        s.on_drag_move(Pt::new(200.0, 200.0));
        s.on_drag_up(Pt::new(200.0, 200.0), false);
        assert!(s.nudge(10.0, -5.0));
        assert_eq!(s.crop, Some(RectF::new(110.0, 95.0, 100.0, 100.0)));
    }
}
