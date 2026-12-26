//! Menus beside the page.

use std::collections::HashMap;

use super::prints::Prints;
use super::step::Step;
use crate::frame::CaptureFrame;

/// What stands still beside the page, such as a menu. Every view has all of it, so pieces of it
/// would be all over the picture.
pub(super) struct Sides {
    /// The first view with it, which is what stays of it, and the row of the picture that it is at.
    first: CaptureFrame,
    top: usize,
    /// The row of the picture where it begins, below what is over the page in that view.
    start: usize,
    columns: Vec<Column>,
    /// The row up to which the page was seen to move in a view.
    bottom: usize,
}

struct Column {
    x: usize,
    /// How often something stood still in it while the page moved, and in how many steps.
    still: u32,
    steps: u32,
    /// How often something moved in it.
    moved: u32,
    /// How often something else was there.
    changed: u32,
}

impl Sides {
    /// Those that stand still at `step`, away from the view `first` that is at `top`.
    pub(super) fn on(step: &Step, first: &CaptureFrame, top: usize) -> Option<Self> {
        let strips = step.moving.len();
        let near = |strip: usize| {
            let around = strip.saturating_sub(1)..(strip + 2).min(strips);
            step.moving[around].contains(&false)
        };
        let columns: Vec<_> = (0..first.width as usize)
            .filter(|x| near((x / Prints::STRIP).min(strips - 1)))
            .map(|x| Column {
                x,
                still: 0,
                steps: 0,
                moved: 0,
                changed: 0,
            })
            .collect();
        (!columns.is_empty()).then(|| Self {
            first: first.clone(),
            top,
            // At the top of the picture everything stays.
            start: if top == 0 { 0 } else { top + step.rows.start },
            columns,
            bottom: 0,
        })
    }

    pub(super) fn watch(&mut self, step: &Step, last: &CaptureFrame, view: &CaptureFrame) {
        let width = view.width as usize;
        let (last, now) = (last.rgba.as_chunks::<4>().0, view.rgba.as_chunks::<4>().0);
        for column in &mut self.columns {
            let still_before = column.still;
            for row in step.rows.clone() {
                // Two pixels on top of each other that are not the same.
                let pair = |view: &[[u8; 4]], row: usize| {
                    let at = row * width + column.x;
                    [view[at - width], view[at]]
                };
                let here = pair(now, row);
                if here[0] == here[1] {
                    continue;
                }
                match (here == pair(last, row), here == pair(last, row + step.by)) {
                    (true, false) => column.still += 1,
                    (false, true) => column.moved += 1,
                    (false, false) => column.changed += 1,
                    (true, true) => {}
                }
            }
            column.steps += u32::from(column.still > still_before);
        }
        self.bottom = self.bottom.max(step.rows.end + step.by);
    }

    /// Leave one of each in a finished picture that was made of `views`.
    pub(super) fn clean(&self, rgba: &mut [u8], views: &[(usize, usize)]) {
        let row = self.first.width as usize * 4;
        let stays = |column: &Column| column.still > 0 && column.moved <= column.still / 32;
        let mut columns = &self.columns[..];
        while let Some(start) = columns.iter().position(&stays) {
            columns = &columns[start..];
            let next_to = |pair: &[Column]| pair[0].x + 1 == pair[1].x;
            let same = |pair: &[Column]| next_to(pair) && (pair[1].moved == 0 || stays(&pair[1]));
            let run = 1 + columns.windows(2).take_while(|pair| same(pair)).count();
            let (side, rest) = columns.split_at(run);
            columns = rest;
            let end = side.iter().rposition(&stays).unwrap_or(0);
            let side = &side[..=end];
            if side.iter().all(|column| column.steps < 2) {
                continue;
            }
            let bytes = side[0].x * 4..(side[end].x + 1) * 4;
            let first = self.first.rgba.chunks_exact(row);
            let first: Vec<_> = first.map(|row| &row[bytes.clone()]).collect();
            // What the most rows of it have is what is behind it.
            let mut often: HashMap<&[u8], usize> = HashMap::new();
            for row in &first {
                *often.entry(row).or_default() += 1;
            }
            let Some((ground, count)) = often.into_iter().max_by_key(|(_, count)| *count) else {
                continue;
            };
            if count * 4 < first.len() {
                continue;
            }
            // A scroll bar changes more often than the menu next to it.
            let mut changes: Vec<_> = side.iter().map(|column| column.changed).collect();
            changes.sort_unstable();
            let usual = changes[changes.len() / 2];
            let steady = side.iter().filter(|column| column.changed <= usual);
            let steady: Vec<_> = steady.map(|column| (column.x - side[0].x) * 4).collect();
            let is_side = |there: &[u8], side: &[u8]| {
                let same = |at: &usize| there[*at..at + 4] == side[*at..at + 4];
                steady.iter().all(same)
            };
            // The rows that are as they were at their place on the screen, by which a side is known,
            // and that place.
            let ends = views[1..].iter().map(|(start, _)| *start);
            let parts = views.iter().zip(ends.chain([rgba.len() / row]));
            let rows = parts.flat_map(|((start, top), end)| {
                ((*start).max(self.start)..end).map(move |at| (at, at - top))
            });
            let is_known = |(at, on_screen): &(usize, usize)| {
                let there = &rgba[at * row..][bytes.clone()];
                *on_screen < self.bottom && is_side(there, first[*on_screen])
            };
            let known: Vec<_> = rows.filter(is_known).collect();
            // A button over the page may have been left out altogether, but in the last view.
            let last = views.last().map_or(0, |(start, _)| *start);
            let is_piece = |(at, on_screen): &(usize, usize)| {
                let is_first = *at == self.top + on_screen;
                *at < last && !is_first && !is_side(ground, first[*on_screen])
            };
            if !known.iter().any(is_piece) {
                continue;
            }
            for (at, _) in known {
                let due = first[..self.bottom.min(first.len())].get(at - self.top);
                rgba[at * row..][bytes.clone()].copy_from_slice(due.unwrap_or(&ground));
            }
        }
    }
}
