//! The card with all the keys.

use rune::{El, ScrollSpec, col, row, text};

use super::OverlayState;
use super::cards::{Card, card, close_button, header};
use super::commands::{Entry, GROUPS, Group, keycaps};
use super::controls::{keycap, rule};
use crate::theme::{self, Palette};

const COLUMN: f32 = 264.0;
const GAP: f32 = 20.0;
const LINE: f32 = 22.0;

/// Which of the groups are below each other in each of `columns`, so that these get about as long.
fn arranged(heights: &[usize], columns: usize) -> Vec<Vec<usize>> {
    let mut arranged = vec![(0, Vec::new()); columns.max(1)];
    for (group, height) in heights.iter().enumerate() {
        let shortest = arranged.iter_mut().min_by_key(|(total, _)| *total);
        if let Some((total, groups)) = shortest {
            *total += height;
            groups.push(group);
        }
    }
    arranged.into_iter().map(|(_, groups)| groups).collect()
}

fn line(entry: &'static Entry, p: Palette) -> El {
    let mut keys = row().gap(3.0).center_y();
    for (at, combination) in entry.keys.iter().enumerate() {
        if at > 0 {
            keys = keys.child(text("or").font(theme::KEYCAP).color(p.ink_muted));
        }
        keys = keys.children(keycaps(combination).map(|key| keycap(key, p)));
    }
    row()
        .w_full()
        .h(LINE)
        .gap(8.0)
        .center_y()
        .help(entry.does)
        .child(text(entry.name).font(theme::LABEL).color(p.ink).grow(1.0))
        .child(keys)
}

fn group(name: &'static str, entries: &[&'static Entry], p: Palette) -> El {
    let name = text(name).font(theme::KEYCAP).color(p.stormlight);
    col()
        .w_full()
        .child(row().h(LINE).center_y().child(name))
        .children(entries.iter().map(|entry| line(entry, p)))
}

/// What can be done with this capture, and with which keys.
pub(super) fn keys_card(state: &OverlayState, (width, height): (f32, f32), p: Palette) -> El {
    let offered = |group: &Group| -> Vec<&'static Entry> {
        let entries = group.entries.iter();
        let offered = |entry: &&Entry| entry.command.is_none_or(|command| state.offers(command));
        entries.filter(offered).collect()
    };
    let groups: Vec<_> = GROUPS.iter().map(|g| (g.name, offered(g))).collect();
    let columns = ((width - 48.0 + GAP) / (COLUMN + GAP)).clamp(1.0, 3.0) as usize;
    let count = columns as f32;
    let inside = COLUMN * count + GAP * (count - 1.0);
    let heights: Vec<_> = groups.iter().map(|(_, all)| all.len() + 1).collect();
    let lists = arranged(&heights, columns).into_iter().map(|column| {
        let groups = column.into_iter().map(|at| {
            let (name, entries) = &groups[at];
            group(name, entries, p)
        });
        col().w(COLUMN).gap(10.0).children(groups)
    });
    let lists = row().items_start().gap(GAP).children(lists);
    card(Card::Keys, p)
        .w((inside + 24.0).min(width - 16.0))
        .child(
            header(Card::Keys, &theme::ICON_KEYBOARD, "Keys", p).child(close_button(
                "keys-close",
                "Close (Esc)",
                p,
                |s| s.keys_open = false,
            )),
        )
        .child(rule(p))
        .child(
            col()
                .key("keys-list")
                .w_full()
                .max_h((height - 80.0).max(120.0))
                .px(12.0)
                .py(8.0)
                .scroll(ScrollSpec::default())
                .child(lists),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_columns_get_about_as_long() {
        let heights = [11, 13, 12, 12, 13];
        for columns in 1..=3 {
            let arranged = arranged(&heights, columns);
            let mut all: Vec<usize> = arranged.concat();
            all.sort_unstable();
            assert_eq!(all, [0, 1, 2, 3, 4]);
            let long = |column: &Vec<usize>| column.iter().map(|at| heights[*at]).sum::<usize>();
            let lengths: Vec<usize> = arranged.iter().map(long).collect();
            let (least, most) = (lengths.iter().min(), lengths.iter().max());
            assert!(most.unwrap() - least.unwrap() <= 13, "{lengths:?}");
        }
    }
}
