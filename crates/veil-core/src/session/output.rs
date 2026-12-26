//! What comes out of a session: documents, and the action that each button stands for.

use super::view::Size;
use super::{PinTarget, SelectionPhase, SelectionSession, SessionAction};
use crate::config::{ExportScale, FramePreset, ImageFormat};
use crate::document::{Document, ImageResize, Layer, RecordKind};
use crate::geometry::{Affine, PhysicalRect, RectF};

impl SelectionSession {
    /// The next of the few sizes of the file. After another size it begins with the first.
    pub fn cycle_export_scale(&mut self) {
        let now = self.usual_size();
        self.set_export_scale(now.map_or(ExportScale::Native, ExportScale::next));
    }

    /// Makes the file that large, whatever size was asked for before.
    pub fn set_export_scale(&mut self, scale: ExportScale) {
        self.export_scale = scale;
        self.set_size(Size::Usual, None);
    }

    /// Which of the few sizes the file has, unless it has another one.
    pub fn usual_size(&self) -> Option<ExportScale> {
        match self.resize {
            ImageResize::Original => Some(self.export_scale),
            ImageResize::ScalePercent(50) => Some(ExportScale::Half),
            _ => None,
        }
    }

    /// How large the file is, against the picture, unless that is no round number.
    pub fn percent(&self) -> Option<u16> {
        match (self.resize, self.export_scale) {
            (ImageResize::ScalePercent(percent), _) => Some(percent),
            (ImageResize::Custom { .. }, _) => None,
            (ImageResize::Original, ExportScale::Half) => Some(50),
            (ImageResize::Original, _) => {
                (self.output_pixel_dims() == self.picture_dims()).then_some(100)
            }
        }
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

    pub fn toggle_clean_frame(&mut self) {
        self.clean_frame = !self.clean_frame;
    }

    pub fn set_clean_frame_preset(&mut self, preset: FramePreset) {
        self.clean_frame_style.preset = preset;
        self.clean_frame = true;
    }

    pub fn set_clean_frame_padding(&mut self, pad: u32) {
        self.clean_frame_style.padding = pad.clamp(8, 128);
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

    /// The layers where they are in a document of `region`: in pixels of the whole picture, or when
    /// the region is turned, in those of the region as it is turned, counted from its corner.
    fn exported_layers(&self, region: PhysicalRect) -> Vec<Layer> {
        let mut layers = self.kept.clone();
        if self.view.turned.is_some() {
            let turned = self.turning().rect(region.into());
            let (dx, dy) = (region.x as f32 - turned.x, region.y as f32 - turned.y);
            for layer in &mut layers {
                layer
                    .annotation
                    .go(&Affine::moving(f64::from(dx), f64::from(dy)));
            }
        }
        layers
    }

    fn document_of(&self, region: PhysicalRect) -> Document {
        let mut doc = Document::new(self.frame.clone(), region);
        doc.multi_layout = self.multi_layout;
        doc.transform = self.transform;
        doc.resize = self.share_of(region);
        doc.clean_frame = self.clean_frame;
        doc.clean_frame_style = self.clean_frame_style;
        doc.export_scale = self.export_scale;
        doc.source_scale = self.monitor.source_scale();
        doc.px_per_pt = self.unit;
        doc.export_format = Some(self.export_format);
        doc.jpeg_quality = Some(self.jpeg_quality);
        doc.layers = self.exported_layers(region);
        doc
    }

    /// A custom size is that of everything put together. This is what a region has of it.
    fn share_of(&self, region: PhysicalRect) -> ImageResize {
        let ImageResize::Custom { width, height } = self.resize else {
            return self.resize;
        };
        let (whole_w, whole_h) = self.picture_dims();
        let (w, h) = self.transform.transformed_dims(region.width, region.height);
        let share = |size: u32, own: u32, whole: u32| {
            let share = f64::from(size) * f64::from(own) / f64::from(whole.max(1));
            (share.round() as u32).max(1)
        };
        ImageResize::Custom {
            width: share(width, w, whole_w),
            height: share(height, h, whole_h),
        }
    }

    /// Everything as it is shown now, in pixels of the picture, to be drawn into a file.
    pub fn build_document(&self) -> Document {
        let mut doc = self.document_of(self.exported());
        if let [others @ .., _] = self.view.regions.as_slice() {
            doc.extra_crops = others.to_vec();
            doc.resize = self.resize;
        }
        doc
    }

    /// Ends the drag that is going on, as if the button was let go. While a region is still too
    /// small to be one, there is nothing yet to do something with.
    fn ready(&mut self) -> Option<()> {
        let begins = self.may_be_a_click();
        if (begins || self.phase == SelectionPhase::DraggingNew)
            && !self.crop.is_some_and(|crop| self.is_a_region(crop))
        {
            return None;
        }
        if begins {
            // It would take a window, or let go of the region that this is about.
            self.cancel_drag();
        }
        self.finish_drag();
        Some(())
    }

    pub fn confirm_copy(&mut self) -> Option<SessionAction> {
        self.ready()
            .map(|()| SessionAction::CopyPng(self.build_document()))
    }

    pub fn confirm_save(&mut self) -> Option<SessionAction> {
        self.ready()
            .map(|()| SessionAction::SavePng(self.build_document()))
    }

    pub fn confirm_save_as(&mut self) -> Option<SessionAction> {
        self.ready()
            .map(|()| SessionAction::SaveAs(self.build_document()))
    }

    pub fn confirm_pin(&mut self) -> Option<SessionAction> {
        self.ready()?;
        let screen = self.monitor.logical;
        let at = |doc: Document, rect: RectF| PinTarget {
            doc,
            monitor_display_id: self.monitor.display_id,
            screen: (screen.width as f32, screen.height as f32),
            logical_pos: (rect.x, rect.y),
            scale: self.monitor.scale.max(1.0) as f32,
        };
        if self.region_count() > 1 {
            let targets = std::iter::zip(&self.view.regions, self.all_crops());
            return Some(SessionAction::PinMultiple(
                targets
                    .map(|(region, crop)| at(self.document_of(*region), crop))
                    .collect(),
            ));
        }
        let crop = self.crop.unwrap_or_else(|| self.monitor.picture_rect());
        Some(SessionAction::Pin(at(self.build_document(), crop)))
    }

    pub fn confirm_upload(&mut self) -> Option<SessionAction> {
        self.ready()
            .map(|()| SessionAction::Upload(self.build_document()))
    }

    /// Whether what is seen is still on the screen, to be recorded or scrolled. An opened picture
    /// never was.
    pub fn can_record(&self) -> bool {
        self.home.is_none()
    }

    /// The region that is recorded, in pixels and in points: where it is on the screen and not where
    /// it is shown while it is turned.
    fn recorded(&mut self) -> Option<(PhysicalRect, RectF)> {
        if !self.can_record() {
            return None;
        }
        self.ready()?;
        let region = self.exported();
        Some((region, self.monitor.physical_to_logical(region)))
    }

    pub fn confirm_record(&mut self, kind: RecordKind) -> Option<SessionAction> {
        let (rect, logical_rect) = self.recorded()?;
        Some(SessionAction::StartRecording {
            rect,
            logical_rect,
            monitor_name: self.monitor.name.clone(),
            monitor_display_id: self.monitor.display_id,
            monitor_logical: self.monitor.logical,
            monitor_scale: self.monitor.scale.max(1.0) as f32,
            kind,
            audio: self.record_audio,
        })
    }

    pub fn confirm_scrolling(&mut self) -> Option<SessionAction> {
        let (rect, logical_rect) = self.recorded()?;
        Some(SessionAction::StartScrolling {
            rect,
            logical_rect,
            monitor_name: self.monitor.name.clone(),
            monitor_display_id: self.monitor.display_id,
            monitor_logical: self.monitor.logical,
            monitor_scale: self.monitor.scale.max(1.0) as f32,
        })
    }
}
