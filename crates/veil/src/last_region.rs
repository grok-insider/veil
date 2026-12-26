//! The last region that was captured, for it to be captured again.

use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use veil_core::{MonitorGeometry, PhysicalRect};
use veil_export::save_atomic;
use veil_platform::cache_folder;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastRegion {
    /// The name of the screen it was on.
    pub screen: String,
    /// How many pixels that screen had, across and down.
    size: (u32, u32),
    rect: PhysicalRect,
}

impl LastRegion {
    /// `None` when there is nothing in `rect` to be captured again.
    pub fn new(monitor: &MonitorGeometry, rect: PhysicalRect) -> Option<Self> {
        (!rect.is_empty()).then(|| Self {
            screen: monitor.name.clone(),
            size: size_of(monitor),
            rect,
        })
    }

    /// Where it is on `monitor`, or why it is not there. On a screen that has changed it would be
    /// some other place.
    pub fn on(&self, monitor: &MonitorGeometry) -> Result<PhysicalRect, String> {
        let name = &monitor.name;
        if *name != self.screen {
            return Err(format!("it was on {}, and this is {name}", self.screen));
        }
        let (width, height) = size_of(monitor);
        if (width, height) != self.size || self.rect.clamped_to(width, height) != self.rect {
            let (was_width, was_height) = self.size;
            return Err(format!(
                "{name} is {width} × {height} now, and was {was_width} × {was_height}"
            ));
        }
        Ok(self.rect)
    }

    pub fn load() -> Option<Self> {
        let text = fs::read_to_string(file()).ok()?;
        serde_json::from_str(&text).ok()
    }

    /// It is no loss when that cannot be done.
    pub fn save(&self) {
        if let Ok(text) = serde_json::to_vec(self) {
            let _ = save_atomic(&file(), &text);
        }
    }
}

fn size_of(monitor: &MonitorGeometry) -> (u32, u32) {
    (monitor.physical_width, monitor.physical_height)
}

fn file() -> PathBuf {
    cache_folder().join("last-region.json")
}

#[cfg(test)]
mod tests {
    use veil_core::{LogicalRect, MonitorTransform};

    use super::*;

    fn screen(name: &str, width: u32, height: u32) -> MonitorGeometry {
        MonitorGeometry {
            display_id: 1,
            name: name.into(),
            logical: LogicalRect {
                x: 0,
                y: 0,
                width,
                height,
            },
            physical_width: width,
            physical_height: height,
            scale: 1.0,
            transform: MonitorTransform::Normal,
            focused: true,
            picture: None,
        }
    }

    #[test]
    fn a_region_is_only_the_same_on_the_same_screen() {
        let before = screen("DP-1", 100, 80);
        let rect = PhysicalRect::new(60, 10, 40, 30);
        let last = LastRegion::new(&before, rect).unwrap();
        assert_eq!(last.on(&before), Ok(rect));
        assert!(last.on(&screen("DP-2", 100, 80)).is_err());
        assert_eq!(
            last.on(&screen("DP-1", 80, 100)),
            Err("DP-1 is 80 × 100 now, and was 100 × 80".into())
        );
        // It would fit in this one, and show something else.
        assert!(last.on(&screen("DP-1", 200, 160)).is_err());
        assert!(LastRegion::new(&before, PhysicalRect::new(5, 5, 0, 9)).is_none());

        let mut edited: LastRegion =
            serde_json::from_str(&serde_json::to_string(&last).unwrap()).unwrap();
        assert_eq!(edited, last);
        edited.rect.x = u32::MAX;
        assert!(edited.on(&before).is_err());
    }
}
