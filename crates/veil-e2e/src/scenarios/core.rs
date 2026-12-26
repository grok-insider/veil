//! Regions, layers and their history, from the keys to the file.

use std::path::Path;

use super::Check;
use crate::desk::{CTRL, SHIFT, desktop_pixel, key, pause};
use crate::rig::{PATIENCE, Rig, Screen, alike, clear_clipboard, clipboard_png, dimmed, near};
use crate::session::{Home, swaymsg};
use crate::veil::{complaint, wait_until};

pub const ALL: &[(&str, Check)] = &[
    ("undo-after-escape", undo_after_escape),
    (
        "text-is-kept-for-another-screen",
        text_is_kept_for_another_screen,
    ),
    ("space-moves-a-new-region", space_moves_a_new_region),
    ("arrow-keys-are-exact", arrow_keys_are_exact),
    ("copied-when-let-go", copied_when_let_go),
    ("tools-are-kept", tools_are_kept),
    ("tools-go-along", tools_go_along),
    ("hidden-and-turned", hidden_and_turned),
    (
        "from-a-turned-region-to-a-new-one",
        from_a_turned_region_to_a_new_one,
    ),
    ("zoomed-image-is-exact", zoomed_image_is_exact),
    (
        "buttons-move-with-the-toolbar",
        buttons_move_with_the_toolbar,
    ),
];

pub(super) const SOLID: &str = "[appearance]\nredact_mode = \"solid\"\n";
/// What a solid redaction leaves.
const BLACK: [u8; 3] = [10, 10, 12];

type Area = std::ops::Range<u32>;

/// Whether a point of `screen` gets to be of that colour.
fn shows(rig: &mut Rig, screen: &Screen, (x, y): (i32, i32), color: [u8; 3]) -> bool {
    wait_until(PATIENCE, || {
        rig.me
            .look_at(&screen.name, x, y)
            .is_some_and(|seen| near(seen, color, 3))
    })
}

/// Selects (400, 300) to (1200, 900) and hides (500, 400) to (700, 500) in it.
pub(super) fn hide_something(rig: &mut Rig, screen: &Screen) -> Result<(), String> {
    rig.select(screen, (400.0, 300.0), (1200.0, 900.0));
    rig.me.tap(key::B);
    rig.select(screen, (500.0, 400.0), (700.0, 500.0));
    // Out of the way, where it lights nothing up.
    let (x, y) = screen.at(60.0, 1380.0);
    rig.me.glide_to(x, y, 4);
    check!(
        shows(rig, screen, (600, 450), BLACK),
        "what was hidden is seen"
    );
    Ok(())
}

/// Whether a picture is what `screen` has from `(x, y)` on, but for the black part of it.
fn is_desktop(
    img: &image::RgbaImage,
    screen: &Screen,
    (x, y): (u32, u32),
    hidden: (Area, Area),
) -> Result<(), String> {
    for (px, py, seen) in img.enumerate_pixels() {
        let want = if hidden.0.contains(&px) && hidden.1.contains(&py) {
            BLACK
        } else {
            desktop_pixel(screen.index, x + px, y + py, screen.w, screen.h)
        };
        check!(
            seen.0[..3] == want,
            "pixel ({px}, {py}) is {:?} and not {want:?}",
            &seen.0[..3]
        );
    }
    Ok(())
}

/// Copies what is there and compares it with what [`hide_something`] did.
pub(super) fn copy_what_is_hidden(rig: &mut Rig, screen: &Screen) -> Result<(), String> {
    rig.me.tap(key::ENTER);
    let img = clipboard_png(PATIENCE).ok_or("nothing reached the clipboard")?;
    check!(
        img.dimensions() == (800, 600),
        "copied {:?}, selected 800x600",
        img.dimensions()
    );
    is_desktop(&img, screen, (400, 300), (100..300, 100..200))
}

fn undo_after_escape(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, SOLID);
    let screen = rig.screen(0);
    rig.freeze()?;
    hide_something(&mut rig, &screen)?;
    // The tool, and then the region with what is in it.
    rig.me.tap(key::ESC);
    rig.me.tap(key::ESC);
    let away = dimmed(desktop_pixel(0, 1100, 850, screen.w, screen.h));
    check!(
        shows(&mut rig, &screen, (1100, 850), away),
        "the region is still there after Escape"
    );
    rig.me.chord(CTRL, key::Z);
    check!(
        shows(&mut rig, &screen, (600, 450), BLACK),
        "undo did not bring back what was drawn"
    );
    copy_what_is_hidden(&mut rig, &screen)
}

/// A text that nobody confirmed is there when the work on its screen comes back.
fn text_is_kept_for_another_screen(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let (first, second) = (rig.screen(0), rig.screen(1));
    rig.freeze()?;
    rig.select(&first, (400.0, 300.0), (1200.0, 900.0));
    rig.me.tap(key::T);
    rig.select(&first, (600.0, 700.0), (600.0, 700.0));
    for letter in [key::S, key::U, key::R, key::V, key::Y] {
        rig.me.tap(letter);
    }
    rig.select(&second, (300.0, 300.0), (900.0, 1100.0));
    rig.me.chord(CTRL, key::Z);
    pause(120);
    rig.me.tap(key::ENTER);
    let img = clipboard_png(PATIENCE).ok_or("nothing reached the clipboard")?;
    check!(
        img.dimensions() == (800, 600),
        "copied {:?}, the region that came back was 800x600",
        img.dimensions()
    );
    let mut drawn = 0;
    for (x, y, seen) in img.enumerate_pixels() {
        let near_the_text = (180..450).contains(&x) && (380..460).contains(&y);
        if seen.0[..3] != desktop_pixel(first.index, 400 + x, 300 + y, first.w, first.h) {
            check!(
                near_the_text,
                "pixel ({x}, {y}) is not the one of the screen"
            );
            drawn += 1;
        }
    }
    check!(drawn > 50, "the text that was typed is lost");
    Ok(())
}

/// With a region on the first screen, so that the keys have to find the drag on the second one.
fn space_moves_a_new_region(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let (first, second) = (rig.screen(0), rig.screen(1));
    rig.freeze()?;
    rig.select(&first, (400.0, 300.0), (800.0, 600.0));
    let go = |rig: &mut Rig, x: f64, y: f64| {
        let (x, y) = second.at(x, y);
        rig.me.glide_to(x, y, 6);
        pause(40);
    };
    let (x, y) = second.at(300.0, 300.0);
    rig.me.move_to(x, y);
    pause(30);
    rig.me.press();
    go(&mut rig, 700.0, 600.0);
    rig.me.key_down(key::SPACE);
    pause(40);
    go(&mut rig, 900.0, 700.0);
    rig.me.key_up(key::SPACE);
    pause(40);
    go(&mut rig, 1000.0, 800.0);
    rig.me.release();
    pause(120);
    rig.me.tap(key::ENTER);
    let img = clipboard_png(PATIENCE).ok_or("nothing reached the clipboard")?;
    check!(
        img.dimensions() == (500, 400),
        "copied {:?}, 400x300 moved and then made larger by 100 is 500x400",
        img.dimensions()
    );
    is_desktop(&img, &second, (500, 400), (0..0, 0..0))
}

/// At a scale at which a point is not a whole number of pixels.
fn arrow_keys_are_exact(binary: &Path, home: &Home) -> Result<(), String> {
    swaymsg("output HEADLESS-1 scale 1.6");
    swaymsg("output HEADLESS-2 position 1600 0");
    super::settle();
    let mut rig = Rig::new(binary, home, "");
    let screen = rig.screen(0);
    let shot = rig.daemon.cli(&["capture", "--screen", "-o", "-"]);
    let whole = image::load_from_memory(&shot.stdout)
        .map_err(|e| e.to_string())?
        .to_rgba8();
    check!(
        whole.dimensions() == (2560, 1440),
        "the screen is {:?}",
        whole.dimensions()
    );
    rig.freeze()?;
    rig.select(&screen, (500.0, 400.0), (800.0, 600.0));
    for _ in 0..3 {
        rig.me.tap(key::RIGHT);
    }
    rig.me.chord(SHIFT, key::DOWN);
    rig.me.chord(CTRL, key::RIGHT);
    rig.me.chord(CTRL | SHIFT, key::DOWN);
    rig.me.tap(key::ENTER);
    let img = clipboard_png(PATIENCE).ok_or("nothing reached the clipboard")?;
    check!(
        img.dimensions() == (481, 330),
        "copied {:?}, 480x320 pixels made larger by 1 and 10 are 481x330",
        img.dimensions()
    );
    let area = image::imageops::crop_imm(&whole, 803, 650, 481, 330).to_image();
    check!(area == img, "the region is not where the keys moved it");
    Ok(())
}

fn copied_when_let_go(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "[capture]\non_release = \"copy\"\n");
    let screen = rig.screen(0);
    rig.freeze()?;
    rig.select(&screen, (300.0, 200.0), (1000.0, 700.0));
    let img = clipboard_png(PATIENCE).ok_or("nothing reached the clipboard")?;
    check!(
        img.dimensions() == (700, 500),
        "copied {:?}, selected 700x500",
        img.dimensions()
    );
    is_desktop(&img, &screen, (300, 200), (0..0, 0..0))?;
    check!(rig.wait_idle(), "still busy after copying");
    check!(
        rig.wait_clear(),
        "the overlay stayed on screen after copying"
    );
    Ok(())
}

/// Whoever hid something in the last capture can do it again without choosing the tool, also after
/// a crash.
fn tools_are_kept(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, SOLID);
    let screen = rig.screen(0);
    for tool in [Some(key::B), None] {
        clear_clipboard();
        rig.freeze()?;
        rig.select(&screen, (400.0, 300.0), (1200.0, 900.0));
        if let Some(tool) = tool {
            rig.me.tap(tool);
        }
        rig.select(&screen, (500.0, 400.0), (700.0, 500.0));
        copy_what_is_hidden(&mut rig, &screen)?;
        check!(
            rig.wait_idle() && rig.wait_clear(),
            "still busy after copying"
        );
        rig.daemon.kill();
        rig.daemon.begin();
    }
    Ok(())
}

/// What was chosen for a tool on one screen holds on the other one.
fn tools_go_along(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let (first, second) = (rig.screen(0), rig.screen(1));
    rig.freeze()?;
    rig.select(&first, (400.0, 300.0), (1200.0, 900.0));
    rig.me.tap(key::B);
    // From the mosaic to a blur, and to black.
    rig.me.tap(key::TAB);
    rig.me.tap(key::TAB);
    hide_something(&mut rig, &second)?;
    copy_what_is_hidden(&mut rig, &second)
}

fn hidden_and_turned(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, SOLID);
    let screen = rig.screen(0);
    rig.freeze()?;
    hide_something(&mut rig, &screen)?;
    rig.me.tap(key::ESC);
    rig.me.tap(key::RIGHT_BRACKET);
    // It is moved by the middle of it, which hides nothing else.
    rig.select(&screen, (800.0, 600.0), (900.0, 640.0));
    rig.me.tap(key::ENTER);
    let img = clipboard_png(PATIENCE).ok_or("nothing reached the clipboard")?;
    check!(
        img.dimensions() == (600, 800),
        "copied {:?}, 800x600 turned is 600x800",
        img.dimensions()
    );
    let back = image::imageops::rotate270(&img);
    is_desktop(&back, &screen, (400, 300), (100..300, 100..200))
}

/// A drag beside what is turned cuts a new region from the screen as it was, where the same is hidden.
fn from_a_turned_region_to_a_new_one(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, SOLID);
    let screen = rig.screen(0);
    rig.freeze()?;
    hide_something(&mut rig, &screen)?;
    rig.me.tap(key::ESC);
    rig.me.tap(key::RIGHT_BRACKET);
    let (x, y) = screen.at(300.0, 250.0);
    rig.me.move_to(x, y);
    pause(30);
    rig.me.press();
    let (x, y) = screen.at(900.0, 700.0);
    rig.me.glide_to(x, y, 6);
    let is_hidden = shows(&mut rig, &screen, (600, 450), BLACK);
    rig.me.release();
    check!(is_hidden, "what was hidden is seen during the drag");
    pause(120);
    rig.me.tap(key::ENTER);
    let img = clipboard_png(PATIENCE).ok_or("nothing reached the clipboard")?;
    check!(
        img.dimensions() == (600, 450),
        "copied {:?}, selected 600x450",
        img.dimensions()
    );
    is_desktop(&img, &screen, (300, 250), (200..400, 150..250))
}

/// The region is what was under the pointer, in the pixels of the image and not of the screen.
fn zoomed_image_is_exact(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let file = rig.file("large.png");
    // Every pixel tells where it is.
    let large = image::RgbaImage::from_fn(4000, 3000, |x, y| {
        image::Rgba([x as u8, y as u8, (x >> 8 << 4 | y >> 8) as u8, 255])
    });
    large.save(&file).map_err(|e| e.to_string())?;
    let screen = rig.screen(0);
    swaymsg("focus output HEADLESS-1");
    let (x, y) = screen.at(1280.0, 720.0);
    rig.me.move_to(x, y);
    let out = rig.daemon.cli(&["edit", &file.to_string_lossy()]);
    check!(out.status.success(), "edit: {}", complaint(&out));
    // It fills the height of the screen, with its middle in the middle, until a pixel is a point.
    let (left, top) = (4000 / 2 - 2560 / 2, 3000 / 2 - 1440 / 2);
    let is_as_large = |rig: &mut Rig| {
        [(1080, 600), (1480, 900)].into_iter().all(|(x, y)| {
            let [r, g, b, _] = large.get_pixel(x + left, y + top).0;
            let seen = rig.me.look_at(&screen.name, x as i32, y as i32);
            seen.is_some_and(|seen| near(seen, [r, g, b], 6))
        })
    };
    let is_zoomed = wait_until(PATIENCE * 2, || {
        rig.me.glide_to(x + 1.0, y, 1);
        rig.me.glide_to(x, y, 1);
        rig.me.chord(CTRL, key::ONE);
        pause(120);
        is_as_large(&mut rig)
    });
    check!(is_zoomed, "it is not to be seen pixel by pixel");
    rig.select(&screen, (1000.0, 500.0), (1500.0, 800.0));
    rig.me.tap(key::ENTER);
    let img = clipboard_png(PATIENCE).ok_or("nothing reached the clipboard")?;
    check!(
        img.dimensions() == (500, 300),
        "copied {:?}, selected 500x300",
        img.dimensions()
    );
    let area = image::imageops::crop_imm(&large, 1000 + left, 500 + top, 500, 300).to_image();
    check!(
        area == img,
        "it is not what was under the pointer: the first pixel is {:?} and not {:?}",
        img.get_pixel(0, 0),
        area.get_pixel(0, 0)
    );
    Ok(())
}

/// Above a region the toolbar moves up when it gets another row. It looks the same whether that was
/// because of a key or of a click.
fn buttons_move_with_the_toolbar(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let screen = rig.screen(0);
    rig.freeze()?;
    rig.select(&screen, (900.0, 700.0), (1900.0, 1400.0));
    let look = |rig: &mut Rig| {
        let (x, y) = screen.at(60.0, 1380.0);
        rig.me.glide_to(x, y, 4);
        pause(300);
        let bar = rig.me.photo(&screen.name, Some((1100, 560, 830, 135)));
        bar.ok_or("no photo")
    };
    let without = look(&mut rig)?;
    rig.me.tap(key::ONE);
    let by_key = look(&mut rig)?;
    check!(
        alike(&by_key, &without, 2).is_err(),
        "the key does not choose a tool"
    );
    // The button of the same tool.
    let (x, y) = screen.at(1231.0, 634.0);
    rig.me.tap(key::ESC);
    rig.me.glide_to(x, y, 4);
    pause(150);
    rig.me.click();
    alike(&look(&mut rig)?, &by_key, 2).map_err(|e| format!("by its button: {e}"))
}
