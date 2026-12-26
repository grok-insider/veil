//! Where a view may be, from what is on it only once.

use std::cmp::Reverse;

use super::prints::Prints;

/// How many stretches of rows say that a view is at some place, each of them there only once in the
/// view and only once in what is known.
pub(super) struct Votes {
    /// How many there are for each place, from the one where the view ends before the first row.
    places: Vec<u32>,
    height: usize,
}

impl Votes {
    /// How many rows a stretch has.
    const STRETCH: usize = 24;

    pub(super) fn count(seen: &[u64], view: &Prints) -> Self {
        /// More often than once.
        const OFTEN: u32 = u32::MAX;
        #[derive(Clone, Copy, Default)]
        struct Slot {
            print: u64,
            /// Where it is in the view and in what is known, counted from one.
            in_view: u32,
            in_seen: u32,
        }
        let height = view.height();
        let mut places = vec![0; seen.len() / view.strips + height];
        let mut slots = vec![Slot::default(); (height * 2).next_power_of_two()];
        let find = |slots: &[Slot], print: u64| {
            let mut at = (print >> 20) as usize % slots.len();
            while ![0, print].contains(&slots[at].print) {
                at = (at + 1) % slots.len();
            }
            at
        };
        for strip in 0..view.strips {
            slots.fill(Slot::default());
            Self::stretches(&view.cells, view.strips, strip, |row, print| {
                let at = find(&slots, print);
                let new = slots[at].print == 0;
                slots[at].print = print;
                slots[at].in_view = if new { row as u32 + 1 } else { OFTEN };
            });
            Self::stretches(seen, view.strips, strip, |row, print| {
                let slot = find(&slots, print);
                let slot = &mut slots[slot];
                if slot.print == print {
                    let new = slot.in_seen == 0;
                    slot.in_seen = if new { row as u32 + 1 } else { OFTEN };
                }
            });
            for slot in &slots {
                let rows = [slot.in_view, slot.in_seen];
                if !rows.contains(&0) && !rows.contains(&OFTEN) {
                    places[slot.in_seen as usize + height - slot.in_view as usize] += 1;
                }
            }
        }
        Self { places, height }
    }

    /// Call `with` for every stretch of a strip that is not the same all over, with its first row
    /// and a number for what is on it.
    fn stretches(cells: &[u64], strips: usize, strip: usize, mut with: impl FnMut(usize, u64)) {
        const BASE: u64 = 0x2545_f491_4f6c_dd1d;
        let gone = BASE.wrapping_pow(Self::STRETCH as u32);
        let cell = |row: usize| cells[row * strips + strip];
        let (mut sum, mut same) = (0_u64, 0);
        for row in 0..cells.len() / strips {
            sum = sum.wrapping_mul(BASE).wrapping_add(cell(row));
            same = if row > 0 && cell(row) == cell(row - 1) {
                same + 1
            } else {
                1
            };
            if row >= Self::STRETCH {
                sum = sum.wrapping_sub(cell(row - Self::STRETCH).wrapping_mul(gone));
            }
            if row + 1 >= Self::STRETCH && same < Self::STRETCH {
                with(row + 1 - Self::STRETCH, sum | 1);
            }
        }
    }

    /// The places with the most votes, and how many they have.
    pub(super) fn most(&self) -> Vec<(isize, usize)> {
        let places = (-(self.height as isize)..).zip(&self.places);
        let mut most: Vec<_> = places
            .filter(|(_, votes)| **votes >= 24)
            .map(|(place, votes)| (place, *votes as usize))
            .collect();
        most.sort_unstable_by_key(|(place, votes)| (Reverse(*votes), place.abs()));
        most.truncate(4);
        most
    }

    pub(super) fn at(&self, place: isize) -> usize {
        self.places[(self.height as isize + place) as usize] as usize
    }
}
