//! A session and the exporter together. The colour of every pixel of the pictures here tells where it
//! is, so that each pixel of a file can be asked where it was on the screen.

use std::sync::Arc;

use veil_core::{
    CaptureFrame, Config, LogicalRect, MonitorGeometry, MonitorTransform, PhysicalRect, Pt, RectF,
    RedactMode, Rgba8, SelectionSession, Tool, TransformOp,
};
use veil_export::render_document;

/// Numbers without a pattern, the same ones every time.
struct Dice(u64);

impl Dice {
    fn below(&mut self, most: u32) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as u32 % most
    }

    /// A place on a screen of that size, or a little beside it.
    fn place(&mut self, (w, h): (f32, f32)) -> Pt {
        let mut along = |side: f32| (self.below(1100) as f32 / 1000.0 - 0.05) * side;
        Pt::new(along(w), along(h))
    }
}

fn picture(width: u32, height: u32) -> Arc<CaptureFrame> {
    let pixel = |i: u32| {
        let (x, y) = (i % width + 1, i / width + 1);
        [x as u8, y as u8, (x >> 8 << 4 | y >> 8) as u8, 255]
    };
    let rgba: Vec<u8> = (0..width * height).flat_map(pixel).collect();
    Arc::new(CaptureFrame::new(width, height, rgba).unwrap())
}

/// Where a pixel was, or nothing when it is black.
fn origin(file: &CaptureFrame, x: u32, y: u32) -> Option<(u32, u32)> {
    let px = file.sample(x, y);
    let x = u32::from(px.b >> 4) << 8 | u32::from(px.r);
    let y = u32::from(px.b & 15) << 8 | u32::from(px.g);
    x.checked_sub(1).zip(y.checked_sub(1))
}

/// A monitor of that many pixels, or a picture opened on it.
fn session(scale: f64, opened: Option<(u32, u32)>) -> SelectionSession {
    let (across, down) = (320, 200);
    let points = |pixels: u32| (f64::from(pixels) / scale).round() as u32;
    let mut monitor = MonitorGeometry {
        display_id: 1,
        name: "DP-1".into(),
        logical: LogicalRect {
            x: 0,
            y: 0,
            width: points(across),
            height: points(down),
        },
        physical_width: across,
        physical_height: down,
        scale,
        transform: MonitorTransform::Normal,
        focused: true,
        picture: None,
    };
    if let Some((width, height)) = opened {
        let (vw, vh) = monitor.logical_size();
        let fit = (vw / width as f32)
            .min(vh / height as f32)
            .min(1.0 / scale as f32);
        let (w, h) = (width as f32 * fit, height as f32 * fit);
        monitor.picture = Some(RectF::new((vw - w) * 0.5, (vh - h) * 0.5, w, h));
        (monitor.physical_width, monitor.physical_height) = (width, height);
    }
    let mut config = Config::default();
    config.appearance.redact_mode = RedactMode::Solid;
    let frame = picture(monitor.physical_width, monitor.physical_height);
    SelectionSession::new(monitor, frame, &config)
}

fn drag(s: &mut SelectionSession, from: Pt, to: Pt) {
    s.on_drag_down(from);
    s.on_drag_move(to);
    s.on_drag_up(to, false);
}

/// Hides the middle of the picture, or all but that, and tells which pixels are in it.
fn hide_the_middle(s: &mut SelectionSession, all_but: bool) -> PhysicalRect {
    let shown = s.monitor.picture_rect();
    let at = |across: f32, down: f32| Pt::new(shown.x + shown.w * across, shown.y + shown.h * down);
    drag(s, at(0.1, 0.1), at(0.8, 0.8));
    s.select_tool(Tool::Redact);
    s.set_color(Rgba8::rgb(0, 0, 0));
    s.set_redact_inverse(all_but);
    let pixel = |s: &mut SelectionSession, at| {
        s.on_pointer_move(at);
        let (x, y, _) = s.cursor_pixel().unwrap();
        (x, y)
    };
    let (from, to) = (at(0.413, 0.431), at(0.571, 0.523));
    let ((x, y), (right, bottom)) = (pixel(s, from), pixel(s, to));
    drag(s, from, to);
    s.select_tool(Tool::Select);
    // So that nothing done to the view moves it.
    let id = s.layers[0].id;
    s.toggle_layer_locked(id);
    s.select_layer(None);
    PhysicalRect::new(x, y, right - x + 1, bottom - y + 1)
}

/// Turns, zooms, drags and undoes, in any order.
fn change_the_view(s: &mut SelectionSession, dice: &mut Dice) -> String {
    let view = s.view_size();
    let whole = (s.frame.width, s.frame.height);
    match dice.below(16) {
        turn @ 0..4 => {
            let ops = [
                TransformOp::RotateCw,
                TransformOp::RotateCcw,
                TransformOp::FlipH,
                TransformOp::FlipV,
            ];
            let op = ops[turn as usize];
            s.apply_transform(op);
            format!("{op:?}")
        }
        4 => {
            s.select_fullscreen();
            "all of it".into()
        }
        5 => {
            let (x, y) = (dice.below(whole.0), dice.below(whole.1));
            let region = PhysicalRect::new(x, y, 1 + dice.below(whole.0), 1 + dice.below(whole.1));
            s.select_physical_region(region);
            format!("{region:?}")
        }
        6..9 => {
            let (from, to) = (dice.place(view), dice.place(view));
            drag(s, from, to);
            format!("from {from:?} to {to:?}")
        }
        9 => {
            let (dx, dy) = (dice.below(21) as i32 - 10, dice.below(21) as i32 - 10);
            s.nudge(dx, dy);
            s.resize_region(dy, dx);
            format!("by {dx}, {dy}")
        }
        10 => {
            s.reset_transforms();
            "reset".into()
        }
        11 => {
            s.cycle_aspect_preset();
            format!("{:?}", s.aspect_preset)
        }
        12 => {
            s.undo();
            if s.layers.is_empty() {
                s.redo();
            }
            "undo".into()
        }
        13 => {
            s.redo();
            "redo".into()
        }
        14 => {
            let (by, at) = (0.4 + dice.below(300) as f32 / 100.0, dice.place(view));
            s.zoom_by(by, at);
            format!("zoom {by} at {at:?}")
        }
        _ => {
            if dice.below(3) == 0 {
                s.toggle_multi_region();
                s.cycle_multi_layout();
            }
            let (dx, dy) = (
                dice.below(200) as f32 - 100.0,
                dice.below(200) as f32 - 100.0,
            );
            s.pan(dx, dy);
            format!("pan {dx}, {dy}")
        }
    }
}

/// Chooses how large the file will be, and whether it has a frame.
fn change_the_size(s: &mut SelectionSession, dice: &mut Dice) -> String {
    match dice.below(6) {
        0 | 1 => {
            let mut side = || (dice.below(3) > 0).then(|| 1 + dice.below(900));
            let (width, height) = (side(), side());
            s.set_resize_custom(width, height);
            format!("{width:?} by {height:?}")
        }
        2 => {
            let percent = 1 + dice.below(250) as u16;
            s.set_resize_percent(percent);
            format!("{percent} %")
        }
        3 => {
            s.cycle_export_scale();
            format!("{:?}", s.export_scale)
        }
        4 => {
            s.toggle_clean_frame();
            format!("frame: {}", s.clean_frame)
        }
        _ => {
            s.set_clean_frame_padding(dice.below(150));
            format!("{} of padding", s.clean_frame_style.padding)
        }
    }
}

/// The screens: at every scale, and with a picture that is larger or smaller than they are.
fn sessions() -> impl Iterator<Item = SelectionSession> {
    [
        (1.0, None),
        (1.25, None),
        (1.5, None),
        (2.0, None),
        (1.0, Some((740, 350))),
        (1.5, Some((450, 560))),
        (1.25, Some((211, 97))),
    ]
    .into_iter()
    .map(|(scale, opened)| session(scale, opened))
}

#[test]
fn what_is_hidden_is_in_no_file_whatever_is_done_to_the_view() {
    for all_but in [false, true] {
        for (seed, mut s) in std::iter::zip(1.., sessions()) {
            let middle = hide_the_middle(&mut s, all_but);
            let mut dice = Dice(0x9e37_79b9 * seed);
            let mut done = Vec::new();
            let mut seen = 0;
            for _ in 0..60 {
                done.push(change_the_view(&mut s, &mut dice));
                let file = render_document(&s.build_document()).unwrap();
                for (x, y) in (0..file.height).flat_map(|y| (0..file.width).map(move |x| (x, y))) {
                    let Some((px, py)) = origin(&file, x, y) else {
                        continue;
                    };
                    seen += 1;
                    let inside = |at: u32, from: u32, size: u32| (from..from + size).contains(&at);
                    let is_middle =
                        inside(px, middle.x, middle.width) && inside(py, middle.y, middle.height);
                    assert!(
                        is_middle == all_but,
                        "{px},{py} of {middle:?} is at {x},{y} on screen {seed}: {done:#?}"
                    );
                }
            }
            assert!(seen > 1000, "{seen} on screen {seed}");
        }
    }
}

#[test]
fn the_file_is_as_large_as_it_was_said_to_be() {
    for (seed, mut s) in std::iter::zip(1.., sessions()) {
        let mut dice = Dice(0x5851_f42d * seed);
        let mut done = Vec::new();
        for _ in 0..60 {
            done.push(change_the_view(&mut s, &mut dice));
            done.push(change_the_size(&mut s, &mut dice));
            let file = render_document(&s.build_document()).unwrap();
            let size = (file.width, file.height);
            assert_eq!(size, s.file_dims(), "on screen {seed}: {done:#?}");
        }
    }
}

#[test]
fn a_typed_size_does_not_stretch_several_regions() {
    for layout in 0..3 {
        for typed_first in [true, false] {
            let mut s = session(1.0, None);
            drag(&mut s, Pt::new(20.0, 20.0), Pt::new(170.0, 110.0));
            if typed_first {
                s.set_resize_custom(Some(120), None);
            }
            s.toggle_multi_region();
            drag(&mut s, Pt::new(220.0, 30.0), Pt::new(280.0, 90.0));
            (0..layout).for_each(|_| s.cycle_multi_layout());
            if !typed_first {
                s.set_resize_custom(Some(120), None);
            }
            let file = render_document(&s.build_document()).unwrap();
            assert_eq!((file.width, file.height), s.output_pixel_dims());
            s.reset_transforms();
            let whole = render_document(&s.build_document()).unwrap();
            assert_eq!((whole.width, whole.height), s.picture_dims());
            let across = file.width as f32 / whole.width as f32;
            let down = file.height as f32 / whole.height as f32;
            assert!((across / down - 1.0).abs() < 0.02, "{across} by {down}");
        }
    }
}

#[test]
fn a_few_pixels_made_large_do_not_get_a_frame_larger_than_a_screen() {
    let mut s = session(2.0, None);
    drag(&mut s, Pt::new(20.0, 20.0), Pt::new(40.0, 35.0));
    s.set_resize_custom(Some(1000), None);
    s.clean_frame = true;
    s.clean_frame_style.padding = 128;
    let (picture, file) = (s.output_pixel_dims(), s.file_dims());
    assert!(file.0 <= picture.0 + 2048, "{file:?} for {picture:?}");
    let drawn = render_document(&s.build_document()).unwrap();
    assert_eq!((drawn.width, drawn.height), file);
}

#[test]
fn the_file_has_the_pixels_that_are_under_the_pointer() {
    for (seed, mut s) in std::iter::zip(1.., sessions()) {
        let mut dice = Dice(0x2545_f491 * seed);
        let mut done = Vec::new();
        let mut compared = 0;
        for _ in 0..100 {
            done.push(change_the_view(&mut s, &mut dice));
            let Some(crop) = s.crop.filter(|_| s.region_count() == 1) else {
                continue;
            };
            let file = render_document(&s.build_document()).unwrap();
            let screen = RectF::new(0.0, 0.0, s.view_size().0, s.view_size().1);
            for _ in 0..40 {
                let (x, y) = (dice.below(file.width), dice.below(file.height));
                let at = Pt::new(
                    crop.x + (x as f32 + 0.5) / file.width as f32 * crop.w,
                    crop.y + (y as f32 + 0.5) / file.height as f32 * crop.h,
                );
                if !screen.contains(at) {
                    continue;
                }
                s.on_pointer_move(at);
                let (px, py, color) = s.cursor_pixel().unwrap();
                compared += 1;
                assert_eq!(
                    (origin(&file, x, y), color),
                    (Some((px, py)), file.sample(x, y)),
                    "{at:?} on screen {seed}: {done:#?}"
                );
            }
        }
        assert!(compared > 500, "{compared} on screen {seed}");
    }
}
