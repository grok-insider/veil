//! What is seen of the layers while something changes: never what is hidden, not even for a moment.

use veil_core::{RedactKind, Rgba8};

use super::*;
use crate::overlay::paint::without;

const BLACK: Rgba8 = Rgba8::rgb(0, 0, 0);

fn add(rt: &mut Runtime<OverlayState>, annotation: Annotation) -> u64 {
    let session = rt.state.session.as_mut().unwrap();
    let id = session.push_annotation(annotation);
    rt.update(|state, tx| {
        tx.instant();
        state.follow_session();
    });
    rt.frame(0.0);
    id
}

/// A picture of one colour.
fn picture(rect: RectF, Rgba8 { r, g, b, a }: Rgba8) -> Annotation {
    let mut frame = CaptureFrame::blank(rect.w as u32, rect.h as u32);
    for pixel in frame.rgba.as_chunks_mut::<4>().0 {
        *pixel = [r, g, b, a];
    }
    Annotation::Image {
        rect,
        frame: Arc::new(frame),
        opacity: 1.0,
    }
}

fn black_box(rect: RectF) -> Annotation {
    Annotation::Redact {
        rect,
        kind: RedactKind::Solid { color: BLACK },
        inverse: false,
    }
}

/// Where the elements are whose names begin like this, in the order in which they are drawn.
fn places(rt: &Runtime<OverlayState>, name: &str) -> Vec<(usize, RectF)> {
    let all = rt.elements().into_iter().enumerate();
    let named = all.filter(|(_, el)| el.key.as_deref().is_some_and(|key| key.starts_with(name)));
    named
        .map(|(at, el)| {
            let [x, y, w, h] = el.visible;
            (at, RectF::new(x, y, w, h))
        })
        .collect()
}

fn is_there(rt: &Runtime<OverlayState>, name: &str) -> bool {
    !places(rt, name).is_empty()
}

/// Whether the exporter has drawn the layer, or knows that it is not to be seen.
fn is_drawn(rt: &Runtime<OverlayState>, id: u64) -> bool {
    let preview = rt.state.preview.lock().unwrap();
    preview.shows(session(rt).layer(id).unwrap())
}

fn wait_for(rt: &mut Runtime<OverlayState>, told: &mpsc::Receiver<()>, id: u64) {
    while !is_drawn(rt, id) {
        take_drawn(rt, told);
    }
}

/// Where the exporter has not drawn the black box, another one is over what it hides.
fn assert_hidden(rt: &Runtime<OverlayState>, id: u64, hidden: RectF) {
    let shown = session(rt).crop.unwrap();
    let bare = if is_drawn(rt, id) {
        let preview = rt.state.preview.lock().unwrap();
        preview.gained(session(rt), shown)
    } else {
        vec![shown]
    };
    let covers = places(rt, &format!("live-{id}")).into_iter();
    let covers: Vec<RectF> = covers.map(|(_, cover)| cover).collect();
    for part in bare {
        let seen = without(part.intersection(hidden), &covers);
        assert!(seen.is_empty(), "{seen:?} of {part:?} {covers:?}");
    }
}

/// While a spotlight is made the other layers are drawn once more, on top of the dark.
#[test]
fn a_spotlight_does_not_bring_back_what_is_hidden() {
    let (mut rt, _) = with_region();
    press(&mut rt, "2");
    drag(&mut rt, (200.0, 200.0), (300.0, 300.0));
    // Only a part of this one is hidden.
    drag(&mut rt, (310.0, 220.0), (400.0, 280.0));
    press(&mut rt, "5");
    drag(&mut rt, (180.0, 180.0), (320.0, 320.0));
    press(&mut rt, "2");
    drag(&mut rt, (500.0, 200.0), (600.0, 300.0));
    press(&mut rt, "8");
    rt.pointer_down(400.0, 350.0);
    rt.pointer_move(480.0, 450.0);
    rt.frame(0.0);
    assert!(is_there(&rt, "light-") && is_there(&rt, "bright-"));
    assert!(is_there(&rt, "live-4"));
    for hidden in ["live-1", "live-2", "live-3"] {
        assert!(!is_there(&rt, hidden), "{hidden}");
    }
}

/// For a moment nothing of the exporter shows the spotlight: then it is all drawn by the GPU, or
/// the picture would light up in between.
#[test]
fn a_spotlight_that_was_let_go_stays_as_it_is() {
    let (mut rt, _) = with_region();
    let told = with_a_thread(&mut rt);
    press(&mut rt, "2");
    drag(&mut rt, (500.0, 200.0), (600.0, 300.0));
    wait_for(&mut rt, &told, 1);
    press(&mut rt, "8");
    drag(&mut rt, (150.0, 150.0), (250.0, 250.0));
    loop {
        let drawn = is_drawn(&rt, 2);
        assert_eq!(is_there(&rt, "light-"), !drawn);
        assert_eq!(is_there(&rt, "live-1"), !drawn);
        if drawn {
            break;
        }
        take_drawn(&mut rt, &told);
    }
}

/// What is dragged is on top of all that the exporter has drawn, and so of what hides it.
#[test]
fn a_picture_that_is_dragged_goes_below_a_redaction() {
    for boxed in [
        black_box(RectF::new(300.0, 140.0, 200.0, 160.0)),
        Annotation::SmartErase {
            rect: RectF::new(300.0, 140.0, 200.0, 160.0),
        },
    ] {
        let (mut rt, _) = with_region();
        let red = Rgba8::rgb(250, 10, 20);
        add(
            &mut rt,
            picture(RectF::new(150.0, 150.0, 100.0, 100.0), red),
        );
        add(&mut rt, boxed);
        press(&mut rt, "v");
        rt.pointer_down(200.0, 200.0);
        rt.pointer_move(330.0, 210.0);
        rt.frame(0.0);
        let dragged = places(&rt, "live-1");
        let [(dragged, at)] = dragged.as_slice() else {
            panic!("{dragged:?}");
        };
        assert_eq!(*at, RectF::new(280.0, 160.0, 100.0, 100.0));
        let hidden = RectF::new(300.0, 160.0, 80.0, 100.0);
        let covers = places(&rt, "live-2");
        let [(cover, at)] = covers.as_slice() else {
            panic!("{covers:?}");
        };
        assert!(dragged < cover && at.contains_rect(hidden), "{at:?}");
        rt.pointer_up(330.0, 210.0);
        rt.frame(0.0);
        assert!(!is_there(&rt, "live-"));
    }
}

/// What is deleted and brought back is not in what the exporter has drawn either.
#[test]
fn a_picture_that_comes_back_comes_back_below_a_redaction() {
    let (mut rt, _) = with_region();
    let told = with_a_thread(&mut rt);
    let place = RectF::new(150.0, 150.0, 100.0, 100.0);
    add(&mut rt, picture(place, Rgba8::rgb(250, 10, 20)));
    let hides = add(&mut rt, black_box(place.grown(10.0)));
    wait_for(&mut rt, &told, hides);
    let gone = session(&rt).layer(1).unwrap().clone();
    rt.update(|state, _| {
        state.change(|session| {
            session.select_layer(Some(1));
            session.delete_selected_annotation()
        });
    });
    rt.frame(0.0);
    while rt.state.preview.lock().unwrap().shows(&gone) {
        take_drawn(&mut rt, &told);
    }
    command(&mut rt, 'z');
    assert_eq!(session(&rt).layers.len(), 2);
    loop {
        let (picture, covers) = (places(&rt, "live-1"), places(&rt, "live-2"));
        assert_eq!(picture.is_empty(), is_drawn(&rt, 1));
        if picture.is_empty() {
            break;
        }
        let hidden =
            |(at, cover): &(usize, RectF)| *at > picture[0].0 && cover.contains_rect(place);
        assert!(covers.iter().any(hidden), "{picture:?} {covers:?}");
        take_drawn(&mut rt, &told);
    }
}

/// Undo turns the picture as well, and with it goes what was drawn for it.
#[test]
fn what_is_drawn_on_a_turned_picture_comes_back_with_it() {
    let (mut rt, _) = with_region();
    press(&mut rt, "]");
    press(&mut rt, "5");
    let shown = session(&rt).crop.unwrap();
    let middle = shown.center();
    drag(
        &mut rt,
        (middle.x - 60.0, middle.y - 50.0),
        (middle.x + 60.0, middle.y + 50.0),
    );
    press(&mut rt, "k");
    let is_all_there = |rt: &Runtime<OverlayState>| {
        is_there(rt, "piece-0-") && is_there(rt, "clean-frame-0") && !is_there(rt, "live-")
    };
    assert!(is_all_there(&rt));
    while session(&rt).has_region() {
        held(&mut rt, Key::Escape, Mods::NONE);
    }
    assert!(rt.state.last_action.is_none());
    command(&mut rt, 'z');
    assert_eq!(session(&rt).crop, Some(shown));
    assert!(is_all_there(&rt));
}

/// There is a new picture for it only after a moment, and what was erased is in the bare one.
#[test]
fn what_was_erased_does_not_come_back_while_the_picture_is_turned() {
    let (mut rt, _) = with_region();
    let told = with_a_thread(&mut rt);
    press(&mut rt, "9");
    drag(&mut rt, (200.0, 200.0), (420.0, 380.0));
    wait_for(&mut rt, &told, 1);
    for turn in ["]", "]", "["] {
        press(&mut rt, turn);
        assert_eq!(is_there(&rt, "live-1"), !is_drawn(&rt, 1));
        wait_for(&mut rt, &told, 1);
        assert!(!is_there(&rt, "live-1"));
    }
}

/// The exporter has drawn nothing yet where the region was not before.
#[test]
fn a_region_that_grows_shows_nothing_that_is_hidden() {
    let (mut rt, _) = with_region();
    let told = with_a_thread(&mut rt);
    let hidden = RectF::new(500.0, 150.0, 300.0, 100.0);
    add(&mut rt, black_box(hidden));
    wait_for(&mut rt, &told, 1);
    rt.pointer_down(700.0, 300.0);
    for x in [720.0, 760.0, 790.0] {
        rt.pointer_move(x, 300.0);
        rt.frame(0.0);
        assert_eq!(session(&rt).crop.unwrap().right(), x);
        assert_hidden(&rt, 1, hidden);
    }
    rt.pointer_up(790.0, 300.0);
    rt.frame(0.0);
    let all_drawn = |rt: &Runtime<OverlayState>| {
        let preview = rt.state.preview.lock().unwrap();
        let session = session(rt);
        preview.gained(session, session.crop.unwrap()).is_empty()
    };
    while !all_drawn(&rt) {
        take_drawn(&mut rt, &told);
    }
    assert!(!is_there(&rt, "live-1"));
}

/// It is cut from the picture as it was taken, and the exporter has only drawn the turned one.
#[test]
fn a_region_beside_a_turned_one_shows_nothing_that_is_hidden() {
    let (mut rt, _) = with_region();
    let told = with_a_thread(&mut rt);
    let hidden = RectF::new(200.0, 200.0, 100.0, 200.0);
    add(&mut rt, black_box(hidden));
    press(&mut rt, "]");
    wait_for(&mut rt, &told, 1);
    rt.pointer_down(900.0, 50.0);
    for (x, y) in [(600.0, 250.0), (290.0, 300.0), (150.0, 450.0)] {
        rt.pointer_move(x, y);
        rt.frame(0.0);
        let shown = RectF::from_points(Pt::new(x, y), Pt::new(900.0, 50.0));
        assert_eq!(session(&rt).crop, Some(shown));
        assert_hidden(&rt, 1, hidden);
    }
}

/// The eyedropper, C and the magnifier: all of them tell what is on the screen.
#[test]
fn the_colour_under_the_pointer_is_the_one_that_is_seen() {
    let (mut rt, copied) = with_region();
    let red = Rgba8::rgb(250, 10, 20);
    add(
        &mut rt,
        picture(RectF::new(200.0, 200.0, 200.0, 200.0), red),
    );
    // From here on the exporter takes its time.
    let _told = with_a_thread(&mut rt);
    add(&mut rt, black_box(RectF::new(300.0, 200.0, 50.0, 200.0)));
    press(&mut rt, "z");
    for (x, seen) in [(250.0, red), (320.0, BLACK), (380.0, red)] {
        rt.pointer_move(x, 300.0);
        rt.frame(0.0);
        assert_eq!(rt.state.color_under_pointer(), Some(seen));
        let (across, down) = rt.state.loupe_pixels.size();
        rt.state.loupe_pixels.with_rgba(|_, _, rgba| {
            let middle = (down / 2 * across + across / 2) as usize;
            let Rgba8 { r, g, b, a } = seen;
            assert_eq!(rgba.as_chunks::<4>().0[middle], [r, g, b, a]);
        });
        press(&mut rt, "c");
        assert_eq!(copied.lock().unwrap().last(), Some(&seen.to_hex()));
    }
    press(&mut rt, "i");
    rt.pointer_move(330.0, 300.0);
    drag(&mut rt, (330.0, 300.0), (330.0, 300.0));
    assert_eq!(session(&rt).tools.color, BLACK);
    assert_eq!(copied.lock().unwrap().last(), Some(&BLACK.to_hex()));
}

/// It is as large as the text, whatever that looked like before.
#[test]
fn a_text_with_other_letters_is_measured_again() {
    let (mut rt, _) = with_region();
    let told = with_a_thread(&mut rt);
    let extent = |rt: &Runtime<OverlayState>| match session(rt).layers[0].annotation {
        Annotation::Text { extent, .. } => extent,
        _ => unreachable!(),
    };
    press(&mut rt, "6");
    drag(&mut rt, (200.0, 200.0), (200.0, 200.0));
    rt.state.text_edit = TextEdit::new("illicit");
    held(&mut rt, Key::Enter, Mods::NONE);
    let mut measured = Vec::new();
    for mono in [None, Some(true), Some(false)] {
        if let Some(mono) = mono {
            rt.update(|state, _| {
                state.change(|session| {
                    session.select_layer(Some(1));
                    session.set_text_mono(mono);
                    true
                });
            });
            rt.frame(0.0);
            assert_eq!(extent(&rt), None);
        }
        while extent(&rt).is_none() {
            take_drawn(&mut rt, &told);
        }
        measured.push(extent(&rt).unwrap().0);
    }
    assert!(measured[0] < measured[1] && measured[0] == measured[2]);
}

/// In the field, in what the exporter draws and while it is dragged.
#[test]
fn a_long_text_goes_on_below_at_the_edge_of_the_region() {
    let (mut rt, _) = with_region();
    let told = with_a_thread(&mut rt);
    let words = "words that go on and on https://example.org/without/a/gap".repeat(2);
    for mono in [false, true] {
        press(&mut rt, "6");
        rt.update(move |state, _| {
            state.change(|session| {
                session.set_text_mono(mono);
                true
            });
        });
        drag(&mut rt, (450.0, 150.0), (450.0, 150.0));
        rt.state.text_edit = TextEdit::new(words.clone());
        rt.state.text_edit.focused = true;
        rt.frame(0.0);
        let field = places(&rt, "inline-text-input")[0].1;
        assert!(field.x == 450.0 && field.right() <= 692.5, "{field:?}");
        held(&mut rt, Key::Enter, Mods::NONE);
        let id = session(&rt).layers[0].id;
        let is_measured = |rt: &Runtime<OverlayState>| {
            let text = &session(rt).layers[0].annotation;
            matches!(text, Annotation::Text { extent, .. } if extent.is_some())
        };
        while !is_measured(&rt) {
            take_drawn(&mut rt, &told);
        }
        // With the room around it that a pill has.
        let bounds = session(&rt).layer_bounds(id).unwrap();
        let lines = (bounds.h - 10.0) / 23.0;
        assert!(bounds.right() <= 700.0 && lines >= 4.0, "{bounds:?}");
        assert!(
            (field.h - lines * 23.0).abs() < 1.0,
            "{field:?}, {lines} lines"
        );

        press(&mut rt, "v");
        rt.pointer_down(500.0, 160.0);
        rt.pointer_move(480.0, 180.0);
        rt.frame(0.0);
        let dragged = places(&rt, &format!("live-{id}"))[0].1;
        let shown = session(&rt).layer_bounds(id).unwrap();
        assert!((dragged.h - shown.h).abs() < 1.0, "{dragged:?}, {shown:?}");
        rt.pointer_up(480.0, 180.0);
        rt.frame(0.0);
        rt.update(|state, _| {
            state.change(SelectionSession::clear_layers);
        });
        rt.frame(0.0);
    }
}

/// It would be cut off at the edges of the region, on the screen as in the file.
#[test]
fn a_text_that_begins_in_the_corner_stays_in_the_region() {
    let (mut rt, _) = with_region();
    let told = with_a_thread(&mut rt);
    let region = session(&rt).crop.unwrap();
    press(&mut rt, "6");
    let begun = (region.right() - 20.0, region.bottom() - 12.0);
    drag(&mut rt, begun, begun);
    let field = |rt: &Runtime<OverlayState>| places(rt, "inline-text-box")[0].1;
    // A letter fits where it was begun, but for the line, which is higher than what is left.
    let empty = field(&rt);
    assert!(
        (empty.x - (begun.0 - 8.0)).abs() < 8.0 && region.contains_rect(empty),
        "{empty:?}"
    );
    let mut left = empty.x;
    for more in [
        "A",
        " text that",
        " goes on and",
        " on until it has several lines",
    ] {
        for letter in more.chars() {
            press(&mut rt, &letter.to_string());
        }
        let now = field(&rt);
        assert!(region.contains_rect(now) && now.x <= left, "{now:?}");
        left = now.x;
    }
    let shown = field(&rt);
    assert!(shown.h > 60.0, "{shown:?}");
    // It is kept where it was seen, also when it is copied at once.
    let doc = {
        let session = rt.state.session.as_ref().unwrap();
        assert_eq!(session.editing.unwrap().pos, Pt::new(begun.0, begun.1));
        rt.state.last_action = None;
        command(&mut rt, 'c');
        let Some(SessionAction::CopyPng(doc)) = rt.state.last_action.clone() else {
            panic!("nothing was copied");
        };
        doc
    };
    let Annotation::Text { pos, .. } = &doc.layers[0].annotation else {
        panic!("no text");
    };
    let scale = doc.crop.width as f32 / region.w;
    let from = Pt::new(pos.x / scale, pos.y / scale);
    assert!((from.x - (shown.x + 8.0)).abs() < 0.6 && (from.y - (shown.y + 5.0)).abs() < 0.6);
    let id = session(&rt).layers[0].id;
    while matches!(
        session(&rt).layers[0].annotation,
        Annotation::Text { extent: None, .. }
    ) {
        take_drawn(&mut rt, &told);
    }
    let kept = session(&rt).layer_bounds(id).unwrap();
    assert!((kept.x - shown.x).abs() < 0.6 && (kept.bottom() - shown.bottom()).abs() < 1.0);
}

/// The background of the frame is seen between them, as in the file.
#[test]
fn the_frame_of_two_regions_is_also_between_them() {
    let mut rt = make_runtime();
    drag(&mut rt, (100.0, 100.0), (300.0, 300.0));
    press(&mut rt, "m");
    drag(&mut rt, (400.0, 100.0), (600.0, 300.0));
    assert_eq!(session(&rt).region_count(), 2);
    press(&mut rt, "k");
    let frame = places(&rt, "clean-frame-");
    let is_framed = |x: f32, y: f32| frame.iter().any(|(_, part)| part.contains(Pt::new(x, y)));
    assert!(is_framed(350.0, 200.0) && is_framed(98.0, 200.0));
    assert!(!is_framed(200.0, 200.0) && !is_framed(500.0, 200.0));
}
