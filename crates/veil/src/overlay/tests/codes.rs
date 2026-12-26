//! Codes in the capture: which are found, and what becomes of them.

use super::*;

const LINK: &str = "https://fabrials.com/veil";
/// Its code, a number for each row. The last bit is the module on the right.
const CODE: [u32; 25] = [
    0x1fd2c7f, 0x104f841, 0x175b85d, 0x174fe5d, 0x174655d, 0x1053d41, 0x1fd557f, 0x8600, 0x1464225,
    0x1c8eb6b, 0x17dabed, 0xe8e5a8, 0x1af7561, 0x635b63, 0x1c6d2cd, 0x4a7478, 0x1a513f2, 0x18511,
    0x1fdf151, 0x1041312, 0x17413f2, 0x1743296, 0x175ea3b, 0x1044530, 0x1fd9189,
];
/// How large a module is, and how much of nothing there is around the code.
const MODULE: u32 = 6;
const AROUND: u32 = 4;
const SIDE: u32 = (25 + AROUND * 2) * MODULE;

/// A picture of nothing but the code.
fn code() -> CaptureFrame {
    let pixels = (0..SIDE * SIDE).flat_map(|at| {
        let module = |at: u32| (at / MODULE).wrapping_sub(AROUND);
        let (x, y) = (module(at % SIDE), module(at / SIDE));
        let is_dark = x < 25 && y < 25 && CODE[y as usize] >> (24 - x) & 1 == 1;
        let shade = if is_dark { 0 } else { 255 };
        [shade, shade, shade, 255]
    });
    CaptureFrame::new(SIDE, SIDE, pixels.collect::<Vec<u8>>()).unwrap()
}

/// Where the code is on the screen.
const PLACE: (u32, u32) = (300, 200);

fn screen_with_a_code() -> Runtime<OverlayState> {
    let mut rt = make_runtime();
    let mut frame = fixture::synthetic_desktop(1280, 720);
    let code = code();
    let (rows, _) = code.rgba.as_chunks::<{ SIDE as usize * 4 }>();
    for (at, row) in rows.iter().enumerate() {
        let from = ((PLACE.1 as usize + at) * 1280 + PLACE.0 as usize) * 4;
        frame.rgba[from..from + row.len()].copy_from_slice(row);
    }
    let monitor = rt.state.session.as_ref().unwrap().monitor.clone();
    let pixels = pixels_of(&frame);
    let config = Config::default();
    let state = &mut rt.state;
    state.load_capture(monitor, Arc::new(frame), pixels, vec![], &config, None);
    rt.frame(0.0);
    rt
}

fn found(rt: &Runtime<OverlayState>) -> Option<&str> {
    rt.state.session.as_ref().unwrap().detected_qr.as_deref()
}

fn cover(rt: &mut Runtime<OverlayState>, tool: Tool) {
    rt.update(|state, _| state.use_tool(tool));
    let (x, y, side) = (PLACE.0 as f32, PLACE.1 as f32, SIDE as f32);
    drag(rt, (x + 4.0, y + 4.0), (x + side - 4.0, y + side - 4.0));
}

#[test]
fn a_code_that_is_covered_cannot_be_copied_any_more() {
    let mut rt = screen_with_a_code();
    drag(&mut rt, (200.0, 120.0), (700.0, 500.0));
    assert_eq!(found(&rt), Some(LINK));
    assert!(rt.find("btn-qr").is_some());

    cover(&mut rt, Tool::SmartErase);
    assert_eq!(rt.state.session.as_ref().unwrap().layers.len(), 1);
    assert_eq!(found(&rt), None);
    rt.frame(0.0);
    assert!(rt.find("btn-qr").is_none());

    command(&mut rt, 'z');
    assert_eq!(found(&rt), Some(LINK), "undo shows it again");

    // An arrow beside it hides nothing.
    press(&mut rt, "1");
    drag(&mut rt, (220.0, 140.0), (280.0, 180.0));
    assert_eq!(rt.state.session.as_ref().unwrap().layers.len(), 1);
    assert_eq!(found(&rt), Some(LINK));
}

#[test]
fn a_code_in_a_picture_that_is_brought_in_is_found() {
    let mut rt = make_runtime();
    drag(&mut rt, (100.0, 100.0), (700.0, 500.0));
    assert_eq!(found(&rt), None);
    rt.update(|state, _| state.receive_paste(&Stop::default(), vec![Ok(Arc::new(code()))]));
    assert_eq!(found(&rt), Some(LINK));
}

#[test]
fn a_code_is_not_offered_once_the_region_or_the_capture_is_another() {
    let mut rt = screen_with_a_code();
    let asked = Asked::default();
    let ask = asked.clone();
    rt.state.on_find_codes = Some(Arc::new(move |_, stop| ask.note(stop)));
    drag(&mut rt, (200.0, 120.0), (700.0, 500.0));
    let first = asked.nth(0);
    held(&mut rt, Key::Right, Mods::default());
    let second = asked.nth(1);
    let codes = [LINK.to_string()];
    let changed =
        |rt: &mut Runtime<OverlayState>, asked: &Stop| rt.state.receive_codes(asked, &codes);
    assert!(!changed(&mut rt, &first), "there is a later question");
    assert_eq!(found(&rt), None);
    assert!(changed(&mut rt, &second));
    assert_eq!(found(&rt), Some(LINK));
    drag(&mut rt, (450.0, 300.0), (440.0, 300.0));
    assert_eq!(found(&rt), None);

    press(&mut rt, "f");
    let of_all = asked.nth(3);
    let monitor = rt.state.session.as_ref().unwrap().monitor.clone();
    rt.state.clear();
    let next = Arc::new(CaptureFrame::blank(1280, 720));
    let pixels = pixels_of(&next);
    let config = Config::default();
    rt.state
        .load_capture(monitor, next, pixels, vec![], &config, None);
    rt.frame(0.0);
    press(&mut rt, "f");
    assert!(!changed(&mut rt, &of_all), "it was of the capture before");
    assert_eq!(found(&rt), None);
}

#[test]
fn copying_a_code_ends_the_capture_only_when_nothing_is_drawn() {
    let copied = Arc::new(Mutex::new(Vec::new()));
    let copy = Arc::clone(&copied);
    let mut rt = screen_with_a_code();
    rt.state.on_copy_text_keep_open = Some(Arc::new(move |text| copy.lock().unwrap().push(text)));
    drag(&mut rt, (200.0, 120.0), (700.0, 500.0));
    press(&mut rt, "q");
    let Some(SessionAction::CopyQr(link)) = rt.state.last_action.take() else {
        panic!("the capture is not done");
    };
    assert_eq!(link, LINK);

    press(&mut rt, "1");
    drag(&mut rt, (220.0, 140.0), (280.0, 180.0));
    press(&mut rt, "q");
    assert!(rt.state.last_action.is_none(), "the arrow would be lost");
    assert_eq!(*copied.lock().unwrap(), [LINK]);
    rt.update(|state, _| state.receive_copied(Ok(())));
    rt.frame(0.0);
    let note = |rt: &Runtime<OverlayState>| {
        let note = rt.elements().into_iter();
        let mut notes = note.filter(|el| el.key.as_deref() == Some("overlay-note"));
        notes.next().and_then(|note| note.label)
    };
    assert_eq!(note(&rt), Some(format!("Copied {LINK}")));
    press(&mut rt, "2");
    assert_eq!(note(&rt), None);
    assert_eq!(
        rt.state.session.as_ref().unwrap().tools.active,
        Tool::Rect,
        "the key does what it always does"
    );
}
