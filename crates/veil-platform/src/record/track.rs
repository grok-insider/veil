//! What a device hears, at its place in a recording. An output tells nothing while nothing is
//! played, and no two clocks go at the same pace for long.

use std::collections::VecDeque;

/// How many times in a second it is measured how loud it is.
pub(super) const RATE: u32 = 48_000;
/// The samples of the two sides come by turns.
pub(super) const SIDES: usize = 2;

/// Places are counted in samples of one side, from the beginning of the recording.
#[derive(Default)]
pub(super) struct Track {
    /// What has not been taken yet.
    waiting: VecDeque<f32>,
    /// Where what is heard next goes.
    end: u64,
}

impl Track {
    /// Take in what was heard until `now`.
    pub fn hear(&mut self, heard: &[f32], now: u64) {
        /// Devices tell a bit sooner at one time than at another. That is not to become a click.
        const SLACK: u64 = RATE as u64 / 20;
        let began = now.saturating_sub((heard.len() / SIDES) as u64);
        let mut heard = heard;
        if began > self.end + SLACK {
            let silence = (began - self.end) as usize * SIDES;
            self.waiting.resize(self.waiting.len() + silence, 0.0);
            self.end = began;
        } else if began + SLACK < self.end {
            let ahead = (self.end - began) as usize * SIDES;
            heard = heard.get(ahead..).unwrap_or_default();
        }
        self.waiting.extend(heard);
        self.end += (heard.len() / SIDES) as u64;
    }

    /// Add what goes on from where the last one ended to `sum`, which ends at `until`. Silence
    /// where nothing was heard.
    pub fn add_until(&mut self, until: u64, sum: &mut [f32]) {
        let there = self.waiting.len().min(sum.len());
        for (sum, heard) in sum.iter_mut().zip(self.waiting.drain(..there)) {
            *sum += heard;
        }
        self.end = self.end.max(until);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// This long, in samples of one side.
    fn ms(time: u64) -> u64 {
        time * u64::from(RATE) / 1000
    }

    fn sound(length: u64, loud: f32) -> Vec<f32> {
        vec![loud; length as usize * SIDES]
    }

    /// The next `length` of what is on the tracks together, until `until`.
    fn taken(tracks: &mut [&mut Track], length: u64, until: u64) -> Vec<f32> {
        let mut sum = sound(length, 0.0);
        for track in tracks {
            track.add_until(until, &mut sum);
        }
        sum
    }

    /// Where it is not silent, in samples of one side.
    fn heard(sound: &[f32]) -> Option<(u64, u64)> {
        let first = sound.iter().position(|sample| *sample != 0.0)?;
        let last = sound.iter().rposition(|sample| *sample != 0.0)?;
        Some(((first / SIDES) as u64, (last / SIDES) as u64 + 1))
    }

    #[test]
    fn what_is_played_after_a_silence_is_at_its_moment() {
        let mut track = Track::default();
        assert_eq!(heard(&taken(&mut [&mut track], ms(900), ms(900))), None);
        track.hear(&sound(ms(10), 0.5), ms(990));
        track.hear(&sound(ms(10), 0.5), ms(1000));
        let sum = taken(&mut [&mut track], ms(300), ms(1200));
        assert_eq!(heard(&sum), Some((ms(80), ms(100))));
        // It was quiet for less than is taken at a time.
        track.hear(&sound(ms(10), 0.5), ms(1290));
        track.hear(&sound(ms(10), 0.5), ms(1390));
        let sum = taken(&mut [&mut track], ms(200), ms(1400));
        assert_eq!(heard(&sum), Some((ms(80), ms(190))));
        assert!(
            sum[ms(90) as usize * SIDES..ms(180) as usize * SIDES]
                .iter()
                .all(|s| *s == 0.0)
        );
    }

    #[test]
    fn what_comes_a_bit_early_or_late_goes_on_without_a_gap() {
        let mut track = Track::default();
        for (turn, late) in [0, 12, 3, 20, 7, 0, 15, 9].into_iter().enumerate() {
            track.hear(&sound(ms(10), 0.5), ms(10 * (turn as u64 + 1) + late));
        }
        let sum = taken(&mut [&mut track], ms(80), ms(80));
        assert!(sum.iter().all(|sample| *sample == 0.5));
    }

    #[test]
    fn a_clock_that_goes_too_fast_is_kept_back() {
        let mut track = Track::default();
        let mut written = 0;
        // Eleven for every ten that pass, for ten seconds.
        for turn in 1..=1000 {
            let now = ms(10 * turn);
            track.hear(&sound(ms(11), 0.5), now);
            taken(&mut [&mut track], now - written, now);
            written = now;
            assert!(track.waiting.len() <= ms(65) as usize * SIDES, "at {turn}");
        }
    }

    #[test]
    fn two_devices_are_heard_together() {
        let (mut one, mut other) = (Track::default(), Track::default());
        one.hear(&sound(ms(100), 0.5), ms(100));
        other.hear(&sound(ms(20), 0.25), ms(100));
        let sum = taken(&mut [&mut one, &mut other], ms(100), ms(100));
        assert_eq!(sum[0], 0.5);
        assert_eq!(sum[sum.len() - 1], 0.75);
    }
}
