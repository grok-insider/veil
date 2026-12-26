//! The pictures that the output is put together from.

use veil_core::{CaptureFrame, Document, ImageTransform, MultiLayout, PhysicalRect};

use crate::area::{Area, Canvas};

/// A region, or all of them with the room between them when they keep their places.
pub(crate) struct Sheet {
    /// Where it is for the layers.
    pub area: Area,
    pub regions: Vec<Area>,
    /// What is in none of the regions.
    pub gaps: Vec<Area>,
    /// The part of the capture that the only region shows, and how it is turned, when it is.
    turned: Option<(PhysicalRect, ImageTransform)>,
}

impl Sheet {
    fn new(regions: Vec<Area>) -> Self {
        let area = regions.iter().copied().fold(Area::default(), Area::joined);
        Self {
            area,
            gaps: area.without_all(&regions),
            regions,
            turned: None,
        }
    }

    /// All the pictures of `doc`.
    pub fn all(doc: &Document) -> Vec<Self> {
        let crops = doc.all_crops();
        match crops[..] {
            [] => Vec::new(),
            [crop] if !doc.transform.is_identity() => {
                let mut place = crop;
                if doc.transform.swaps_axes() {
                    (place.width, place.height) = (crop.height, crop.width);
                }
                let turned = Some((crop, doc.transform));
                vec![Self {
                    turned,
                    ..Self::new(vec![place.into()])
                }]
            }
            [_, _, ..] if doc.multi_layout == MultiLayout::Spatial => {
                vec![Self::new(crops.into_iter().map(Area::from).collect())]
            }
            _ => crops
                .into_iter()
                .map(|crop| Self::new(vec![crop.into()]))
                .collect(),
        }
    }

    /// The parts of `area` that show the capture. No two of them overlap.
    pub fn shown(&self, area: Area) -> Vec<Area> {
        let regions = self.regions.iter().enumerate();
        regions
            .flat_map(|(at, region)| region.and(area).without_all(&self.regions[..at]))
            .collect()
    }

    /// The capture in `area`, which has to be inside, with nothing drawn on it yet.
    pub fn capture(&self, source: &CaptureFrame, area: Area) -> CaptureFrame {
        let frame = match (self.turned, self.regions.len()) {
            (Some((crop, transform)), _) => {
                let part = area.moved(-self.area.x0, -self.area.y0);
                source.crop_turned(crop, transform, part.into())
            }
            (None, 1) => source.crop(area.into()),
            _ => None,
        };
        frame.unwrap_or_else(|| {
            let mut frame = CaptureFrame::blank(area.width() as u32, area.height() as u32);
            let mut canvas = Canvas::new(area, frame.rgba.as_chunks_mut().0);
            let (pixels, width) = (source.rgba.as_chunks::<4>().0, source.width as usize);
            for part in self.shown(area) {
                for y in part.y0..part.y1 {
                    let row = &pixels[y as usize * width..][part.x0 as usize..part.x1 as usize];
                    canvas.row_mut(y, part.x0, part.x1).copy_from_slice(row);
                }
            }
            frame
        })
    }
}
