//! How far a wheel was turned, or two fingers went over a touchpad.

use rune::{GesturePhase, WheelEvent};

/// Two fingers go this many points for what is one notch of a wheel.
const NOTCH: f32 = 60.0;

/// How many notches up it was, also a part of one. Down is less than nothing.
pub fn notches(ev: &WheelEvent) -> f32 {
    ev.ticks.unwrap_or(ev.dy / NOTCH)
}

/// Adds up what comes in pieces, so that a touchpad or a smooth wheel does not do more than one
/// that clicks.
#[derive(Default)]
pub struct Wheel(f32);

impl Wheel {
    /// How many whole notches up it is since the last time.
    pub fn turned(&mut self, ev: &WheelEvent) -> i32 {
        let up = notches(ev);
        if up * self.0 < 0.0 {
            self.0 = 0.0;
        }
        self.0 += up;
        // Three thirds are a whole one.
        let whole = (self.0 + 0.01_f32.copysign(self.0)).trunc();
        self.0 -= whole;
        if ev.phase == GesturePhase::Ended {
            self.0 = 0.0;
        }
        whole as i32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(wheel: &mut Wheel, events: &[WheelEvent]) -> i32 {
        events.iter().map(|ev| wheel.turned(ev)).sum()
    }

    #[test]
    fn a_notch_counts_once_however_many_points_it_is() {
        let notch = |up: f32| WheelEvent::new(0.0, up * 120.0).ticks(Some(up));
        let mut wheel = Wheel::default();
        assert_eq!(wheel.turned(&notch(1.0)), 1);
        assert_eq!(wheel.turned(&notch(-1.0)), -1);
        assert_eq!(wheel.turned(&notch(3.0)), 3);
        // A wheel that tells it in smaller parts.
        for parts in [3.0, 4.0, 8.0] {
            let part = notch(1.0 / parts);
            assert_eq!(all(&mut wheel, &vec![part; parts as usize]), 1);
            assert_eq!(all(&mut wheel, &vec![part; parts as usize * 5]), 5);
        }
    }

    #[test]
    fn a_touchpad_goes_a_step_for_a_whole_way_only() {
        let by = |dx: f32, dy: f32| WheelEvent::new(dx, dy).precise(true);
        let mut wheel = Wheel::default();
        assert_eq!(all(&mut wheel, &[by(0.0, 2.0); 10]), 0);
        assert_eq!(all(&mut wheel, &[by(0.0, 2.0); 20]), 1);
        // The end of it is no step, and what was left does not count for the next one.
        assert_eq!(all(&mut wheel, &[by(0.0, 2.0); 29]), 0);
        assert_eq!(wheel.turned(&by(0.0, 0.0).phase(GesturePhase::Ended)), 0);
        assert_eq!(all(&mut wheel, &[by(0.0, 2.0); 29]), 0);
        // Neither do ways to the side, nor the ones back.
        assert_eq!(all(&mut wheel, &[by(50.0, 0.0); 10]), 0);
        assert_eq!(all(&mut wheel, &[by(0.0, -2.0); 29]), 0);
        assert_eq!(wheel.turned(&by(0.0, -2.0)), -1);
    }
}
