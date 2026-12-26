//! Where the panels and badges go, so that they cover as little as possible of what matters.

use super::{Pt, RectF};

/// How far a panel stays away from the edges of the screen, from the others and from what it is
/// beside of.
pub const GAP: f32 = 8.0;

/// The weight of what must not be covered.
pub const NEVER: f32 = 100.0;

/// Something that is on the screen already, and how bad it is to cover a point of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Taken {
    pub rect: RectF,
    pub weight: f32,
}

/// `at`, or the nearest place to it at which a panel of `size` is all on the screen.
pub fn on_screen(at: Pt, size: (f32, f32), view: (f32, f32)) -> Pt {
    let bounds = RectF::new(0.0, 0.0, view.0, view.1).grown(-GAP);
    let rect = RectF::new(at.x, at.y, size.0, size.1).moved_inside(bounds);
    Pt::new(rect.x, rect.y)
}

/// The first of `wishes` at which a panel of `size` covers nothing that is `taken`, or else the one
/// at which that is the least bad. A wish that is not all on the screen is moved onto it.
///
/// When there is something at all of them that must not be covered, the panel goes beside that, as
/// near to one of them as it can.
pub fn place_panel(size: (f32, f32), wishes: &[Pt], taken: &[Taken], view: (f32, f32)) -> Pt {
    let covered = |at: Pt, taken: &Taken| {
        let both = RectF::new(at.x, at.y, size.0, size.1).intersection(taken.rect);
        both.w * both.h * taken.weight
    };
    let covers = |at: Pt| -> f32 { taken.iter().map(|taken| covered(at, taken)).sum() };
    let never = taken.iter().filter(|taken| taken.weight >= NEVER);
    let is_clear = |at: Pt| never.clone().all(|taken| covered(at, taken) <= 0.0);
    let wishes: Vec<Pt> = wishes
        .iter()
        .map(|wish| on_screen(*wish, size, view))
        .collect();
    let mut best = (f32::INFINITY, Pt::new(GAP, GAP));
    for at in &wishes {
        let bad = covers(*at);
        if bad < best.0 {
            best = (bad, *at);
        }
        if bad <= 0.0 {
            break;
        }
    }
    let (_, best) = best;
    if is_clear(best) {
        return best;
    }
    // The nearest place that is free is at the height of a wish or right above or below something
    // that is in the way, and the same goes for the other direction.
    let mut across: Vec<f32> = wishes.iter().map(|wish| wish.x).collect();
    let mut down: Vec<f32> = wishes.iter().map(|wish| wish.y).collect();
    for Taken { rect, .. } in never.clone() {
        across.extend([rect.x - GAP - size.0, rect.right() + GAP]);
        down.extend([rect.y - GAP - size.1, rect.bottom() + GAP]);
    }
    let down = &down;
    let places = across
        .into_iter()
        .flat_map(|x| down.iter().map(move |y| Pt::new(x, *y)))
        .map(|at| on_screen(at, size, view))
        .filter(|at| is_clear(*at));
    let far = |at: &Pt| {
        let ways = wishes.iter().map(|wish| wish.dist(*at));
        ways.fold(f32::INFINITY, f32::min)
    };
    let nearest = places.min_by(|one, other| far(one).total_cmp(&far(other)));
    nearest.unwrap_or(best)
}

/// The places beside `rect` for something small that tells about it, without covering it: above,
/// below and on both sides, and then in it.
pub fn beside(rect: RectF, size: (f32, f32)) -> [Pt; 7] {
    let (left, above) = (rect.x - GAP - size.0, rect.y - GAP - size.1);
    let (right, below) = (rect.right() + GAP, rect.bottom() + GAP);
    let end = rect.right() - size.0;
    [
        Pt::new(rect.x, above),
        Pt::new(end, above),
        Pt::new(rect.x, below),
        Pt::new(end, below),
        Pt::new(right, rect.y),
        Pt::new(left, rect.y),
        Pt::new(rect.x + GAP, rect.y + GAP),
    ]
}

/// The places around the pointer for something that goes with it: below and to the right of it first.
pub fn around(at: Pt, size: (f32, f32), gap: f32) -> [Pt; 4] {
    let (right, below) = (at.x + gap, at.y + gap);
    let (left, above) = (at.x - gap - size.0, at.y - gap - size.1);
    [
        Pt::new(right, below),
        Pt::new(left, below),
        Pt::new(right, above),
        Pt::new(left, above),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEW: (f32, f32) = (1280.0, 720.0);

    fn taken(x: f32, y: f32, w: f32, h: f32, weight: f32) -> Taken {
        Taken {
            rect: RectF::new(x, y, w, h),
            weight,
        }
    }

    #[test]
    fn a_panel_goes_to_the_first_place_that_is_free() {
        let corners = [Pt::new(1280.0, 0.0), Pt::new(0.0, 0.0)];
        let place = |taken: &[Taken]| place_panel((300.0, 200.0), &corners, taken, VIEW);
        assert_eq!(place(&[]), Pt::new(972.0, 8.0));
        assert_eq!(
            place(&[taken(1000.0, 100.0, 50.0, 50.0, 1.0)]),
            Pt::new(8.0, 8.0)
        );
        // Below it there is room.
        assert_eq!(
            place(&[taken(1000.0, 208.0, 50.0, 50.0, 1.0)]),
            Pt::new(972.0, 8.0)
        );
    }

    #[test]
    fn where_nothing_is_free_it_covers_what_matters_least() {
        let corners = [Pt::new(1280.0, 0.0), Pt::new(0.0, 0.0)];
        let place = |taken: &[Taken]| place_panel((300.0, 200.0), &corners, taken, VIEW);
        let everything = taken(0.0, 0.0, 1280.0, 720.0, 1.0);
        assert_eq!(place(&[everything]), Pt::new(972.0, 8.0));
        let toolbar = taken(1200.0, 100.0, 80.0, 74.0, 100.0);
        assert_eq!(place(&[everything, toolbar]), Pt::new(8.0, 8.0));
    }

    #[test]
    fn a_panel_goes_beside_what_must_be_seen_when_it_is_in_the_way_everywhere() {
        let size = (120.0, 24.0);
        let region = RectF::new(1.0, 1.0, 1270.0, 700.0);
        let mut taken = vec![
            taken(1.0, 1.0, 1270.0, 700.0, 1.0),
            taken(0.0, 0.0, 400.0, 300.0, NEVER),
            taken(900.0, 0.0, 380.0, 300.0, NEVER),
            taken(0.0, 500.0, 500.0, 220.0, NEVER),
            taken(700.0, 583.0, 580.0, 137.0, NEVER),
        ];
        let wishes = beside(region, size);
        let at = place_panel(size, &wishes, &taken, VIEW);
        // It is nearer to the place right above the last one than to any other that is free.
        assert_eq!(at, Pt::new(1151.0, 551.0));

        // Nowhere is any.
        taken.push(self::taken(0.0, 0.0, 1280.0, 720.0, NEVER));
        let at = place_panel(size, &wishes, &taken, VIEW);
        assert!(
            wishes.map(|wish| on_screen(wish, size, VIEW)).contains(&at),
            "{at:?}"
        );
    }

    #[test]
    fn a_panel_never_leaves_the_screen() {
        for (at, size) in [
            (Pt::new(-50.0, 900.0), (300.0, 200.0)),
            (Pt::new(5000.0, -10.0), (300.0, 200.0)),
        ] {
            let at = on_screen(at, size, VIEW);
            assert!(at.x >= 8.0 && at.x + size.0 <= 1272.0, "{at:?}");
            assert!(at.y >= 8.0 && at.y + size.1 <= 712.0, "{at:?}");
        }
        // One that is too large shows where it begins.
        assert_eq!(
            on_screen(Pt::new(90.0, 90.0), (2000.0, 900.0), VIEW),
            Pt::new(8.0, 8.0)
        );
    }

    #[test]
    fn a_badge_covers_its_region_only_when_there_is_no_room_beside_it() {
        let size = (120.0, 24.0);
        let place = |region: RectF, others: &[Taken]| {
            let mut taken = vec![Taken {
                rect: region,
                weight: 1.0,
            }];
            taken.extend(others);
            place_panel(size, &beside(region, size), &taken, VIEW)
        };
        let region = RectF::new(200.0, 200.0, 400.0, 300.0);
        assert_eq!(place(region, &[]), Pt::new(200.0, 168.0));
        let toolbar = taken(100.0, 116.0, 500.0, 74.0, 100.0);
        assert_eq!(place(region, &[toolbar]), Pt::new(200.0, 508.0));
        // At the top of the screen, and on all of it.
        let top = RectF::new(200.0, 0.0, 400.0, 300.0);
        assert_eq!(place(top, &[]), Pt::new(200.0, 308.0));
        let all = RectF::new(0.0, 0.0, 1280.0, 720.0);
        assert_eq!(place(all, &[]), Pt::new(8.0, 8.0));
    }

    #[test]
    fn what_goes_with_the_pointer_is_never_below_it() {
        let size = (150.0, 200.0);
        for (x, y) in [
            (100.0, 100.0),
            (1270.0, 100.0),
            (100.0, 715.0),
            (1279.0, 719.0),
            (0.0, 0.0),
        ] {
            let pointer = RectF::new(x, y, 0.0, 0.0).grown(12.0);
            let near = Taken {
                rect: pointer,
                weight: 100.0,
            };
            let at = place_panel(size, &around(Pt::new(x, y), size, 18.0), &[near], VIEW);
            let panel = RectF::new(at.x, at.y, size.0, size.1);
            assert!(panel.intersection(pointer).is_empty(), "{x}, {y}: {at:?}");
        }
    }
}
