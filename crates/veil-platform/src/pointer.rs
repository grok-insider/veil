//! Where the pointer is, and which screen it has gone to, for what is moved with it.

use veil_core::MonitorGeometry;

/// Where the pointer is, in points of the screen `display`. What counts is how far it is from where
/// it was said to be before. `None` where nobody tells.
pub fn pointer(display: i64) -> Option<(f32, f32)> {
    #[cfg(target_os = "linux")]
    {
        // It has the same points on every screen.
        let _ = display;
        crate::hyprland::cursor_pos()
    }
    #[cfg(target_os = "windows")]
    {
        crate::windows::cursor_pos(display)
    }
}

/// The other screen that has a place that is `at` so many points from the corner of the screen
/// `from`, and where on that one it is.
pub fn screen_beside(from: i64, at: (f32, f32)) -> Option<(MonitorGeometry, (f32, f32))> {
    let mut screens = crate::monitors();
    let own = screens
        .iter()
        .position(|screen| screen.display_id == from)?;
    let own = screens.swap_remove(own);
    let place = Laid::out(&own)?.place(at);
    screens.into_iter().find_map(|screen| {
        let there = Laid::out(&screen)?.points(place)?;
        Some((screen, there))
    })
}

/// A screen on the desktop, which is in pixels on Windows and in points on Wayland.
struct Laid {
    corner: (f64, f64),
    size: (f64, f64),
    /// How many of those a point of the screen is.
    scale: f64,
}

impl Laid {
    fn out(screen: &MonitorGeometry) -> Option<Self> {
        #[cfg(target_os = "linux")]
        {
            let area = screen.logical;
            Some(Self {
                corner: (area.x.into(), area.y.into()),
                size: (area.width.into(), area.height.into()),
                scale: 1.0,
            })
        }
        #[cfg(target_os = "windows")]
        {
            let (x, y) = crate::windows::monitor_physical_origin(&screen.name)?;
            Some(Self {
                corner: (x.into(), y.into()),
                size: (screen.physical_width.into(), screen.physical_height.into()),
                scale: screen.scale,
            })
        }
    }

    /// Where on the desktop something is that is `at` so many points from the corner.
    fn place(&self, at: (f32, f32)) -> (f64, f64) {
        let along = |corner: f64, at: f32| corner + f64::from(at) * self.scale;
        (along(self.corner.0, at.0), along(self.corner.1, at.1))
    }

    /// How far a `place` on the desktop is from the corner, in points, when it is on this screen.
    fn points(&self, place: (f64, f64)) -> Option<(f32, f32)> {
        let along = |place: f64, corner: f64, side: f64| {
            let way = place - corner;
            (way >= 0.0 && way < side).then_some((way / self.scale) as f32)
        };
        let x = along(place.0, self.corner.0, self.size.0)?;
        Some((x, along(place.1, self.corner.1, self.size.1)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_is_found_on_the_screen_that_has_it() {
        let laid = |x: f64, y: f64, size, scale| Laid {
            corner: (x, y),
            size,
            scale,
        };
        // As Windows lays them out: a large one at 150 % on the right of one at 100 %.
        let first = laid(0.0, 0.0, (1920.0, 1080.0), 1.0);
        let second = laid(1920.0, -270.0, (2880.0, 1620.0), 1.5);
        let place = first.place((1935.0, 30.0));
        assert_eq!(first.points(place), None);
        assert_eq!(second.points(place), Some((10.0, 200.0)));
        // And back.
        let place = second.place((-20.0, 200.0));
        assert_eq!(second.points(place), None);
        assert_eq!(first.points(place), Some((1890.0, 30.0)));

        assert_eq!(
            first.points(first.place((1919.5, 0.0))),
            Some((1919.5, 0.0))
        );
        for outside in [(1920.0, 0.0), (0.0, 1080.0), (-0.5, 0.0), (0.0, -0.5)] {
            assert_eq!(first.points(first.place(outside)), None, "{outside:?}");
        }
    }
}
