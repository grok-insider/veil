//! Screens that sleep, vanish, appear, scale and turn.

use std::path::Path;

use super::{Check, direct, settle};
use crate::desk::{self, CTRL, desktop_pixel, key, pause};
use crate::rig::{
    PATIENCE, Rig, Screen, clear_clipboard, clipboard_png, clipboard_text, dimmed, matches_desktop,
    near, same, screens,
};
use crate::session::{Home, swaymsg};
use crate::veil::{complaint, wait_until};

pub const ALL: &[(&str, Check)] = &[
    ("undo-goes-from-screen-to-screen", undo_across_screens),
    ("leaving-from-another-screen", leaving_from_another_screen),
    ("keys-card-goes-along", keys_card_goes_along),
    ("alt-let-go-on-another-screen", alt_let_go_on_another_screen),
    ("color-of-another-screen", color_of_another_screen),
    ("escape-ends-only-the-drag", escape_ends_only_the_drag),
    ("screen-asleep", screen_asleep),
    ("screen-unplugged-while-open", screen_unplugged_while_open),
    ("screen-plugged-in-later", screen_plugged_in_later),
    ("six-screens", six_screens),
    ("fractional-scale", fractional_scale),
    ("region-to-the-last-pixel", region_to_the_last_pixel),
    ("rotated-screen", rotated_screen),
    ("screen-of-16-bits", screen_of_16_bits),
    ("only-screen-goes-away", only_screen_goes_away),
    ("every-screen-sleeps", every_screen_sleeps),
];

/// All screens together have one region and one history.
fn undo_across_screens(binary: &Path, home: &Home) -> Result<(), String> {
    enum Do {
        Select,
        Leave,
        Undo,
        Redo,
    }
    type Step = (Do, usize);
    let mut rig = Rig::new(binary, home, "");
    let screens = [rig.screen(0), rig.screen(1)];
    // The corners of the region on each of them.
    let regions = [((100, 100), (500, 400)), ((200, 150), (500, 350))];
    // What is done, on which screen the pointer is then, and whose region is there in the end.
    let sayings: [(&str, &[Step], usize); 3] = [
        (
            "undo",
            &[(Do::Select, 0), (Do::Select, 1), (Do::Undo, 1)],
            0,
        ),
        (
            "undo and redo",
            &[
                (Do::Select, 0),
                (Do::Select, 1),
                (Do::Undo, 1),
                (Do::Redo, 1),
            ],
            1,
        ),
        (
            "undo of an escape",
            &[
                (Do::Select, 0),
                (Do::Select, 1),
                (Do::Leave, 1),
                (Do::Undo, 0),
            ],
            1,
        ),
    ];
    for (name, steps, left) in sayings {
        clear_clipboard();
        rig.freeze()?;
        for (what, on) in steps {
            let screen = &screens[*on];
            let ((x, y), (right, bottom)) = regions[*on];
            if !matches!(what, Do::Select) {
                let (x, y) = screen.at(900.0, 700.0);
                rig.me.move_to(x, y);
            }
            match what {
                Do::Select => rig.select(
                    screen,
                    (f64::from(x), f64::from(y)),
                    (f64::from(right), f64::from(bottom)),
                ),
                Do::Leave => rig.me.tap(key::ESC),
                Do::Undo => rig.me.chord(CTRL, key::Z),
                Do::Redo => rig.me.chord(CTRL, key::Y),
            }
            pause(150);
        }
        rig.me.tap(key::ENTER);
        let img = clipboard_png(PATIENCE).ok_or(format!("{name}: nothing was copied"))?;
        let ((x, y), (right, bottom)) = regions[left];
        check!(
            img.dimensions() == (right - x, bottom - y),
            "{name}: copied {:?}, which is not the region on screen {left}",
            img.dimensions()
        );
        matches_desktop(&img, &screens[left], x, y).map_err(|e| format!("{name}: {e}"))?;
        check!(
            rig.wait_idle() && rig.wait_clear(),
            "{name}: still busy after copying"
        );
    }
    Ok(())
}

/// The corners of a region of 500 × 300.
const FROM: (f64, f64) = (200.0, 150.0);
const TO: (f64, f64) = (700.0, 450.0);

/// Copy with Enter what was chosen from `FROM` to `TO`.
fn copy_it(rig: &mut Rig) -> Result<image::RgbaImage, String> {
    clear_clipboard();
    rig.me.tap(key::ENTER);
    let img = clipboard_png(PATIENCE).ok_or("nothing was copied")?;
    check!(
        img.dimensions() == (500, 300),
        "copied {:?}, the region is 500x300",
        img.dimensions()
    );
    check!(
        rig.wait_idle() && rig.wait_clear(),
        "still busy after copying"
    );
    Ok(img)
}

/// Only the screen with the region has something to go back from.
fn leaving_from_another_screen(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let (here, there) = (rig.screen(0), rig.screen(1));
    rig.freeze()?;
    rig.select(&here, FROM, TO);
    let (x, y) = there.at(900.0, 700.0);
    rig.me.move_to(x, y);
    pause(100);
    rig.me.right_click();
    settle();
    check!(
        rig.daemon.status() == Some(true) && rig.is_frozen(&here) && rig.is_frozen(&there),
        "it closed the capture"
    );
    rig.me.chord(CTRL, key::Z);
    pause(150);
    let img = copy_it(&mut rig).map_err(|why| format!("after undoing it: {why}"))?;
    matches_desktop(&img, &here, 200, 150)?;

    rig.freeze()?;
    rig.me.right_click();
    check!(
        rig.wait_idle() && rig.wait_clear(),
        "with nothing chosen it did not close the capture"
    );
    Ok(())
}

/// How many points in the middle of a frozen `screen` are not those of the desktop.
fn covered(rig: &mut Rig, screen: &Screen) -> usize {
    let (w, h) = (screen.w / 2, screen.h / 2);
    let (left, top) = (w / 2, h / 2);
    let area = (left as i32, top as i32, w as i32, h as i32);
    let photo = rig.me.photo(&screen.name, Some(area));
    let is_covered = |(x, y, seen): &(u32, u32, &image::Rgba<u8>)| {
        let live = desktop_pixel(screen.index, left + x, top + y, screen.w, screen.h);
        let seen = [seen[0], seen[1], seen[2]];
        !near(seen, live, 6) && !near(seen, dimmed(live), 6)
    };
    photo.map_or(0, |photo| {
        photo.enumerate_pixels().filter(is_covered).count()
    })
}

/// The card with the keys is where the pointer is, and so is the key that closes it.
fn keys_card_goes_along(binary: &Path, home: &Home) -> Result<(), String> {
    const CARD: usize = 50_000;
    let mut rig = Rig::new(binary, home, "");
    let (here, there) = (rig.screen(0), rig.screen(1));
    let (x, y) = here.at(60.0, 1300.0);
    rig.me.move_to(x, y);
    rig.freeze()?;
    let bare = covered(&mut rig, &here);
    check!(bare < CARD, "{bare} points are covered by themselves");
    rig.me.tap(key::F1);
    check!(
        wait_until(PATIENCE, || covered(&mut rig, &here) > CARD),
        "F1 shows nothing"
    );
    let (x, y) = there.at(60.0, 1300.0);
    rig.me.move_to(x, y);
    check!(
        wait_until(PATIENCE, || covered(&mut rig, &there) > CARD
            && covered(&mut rig, &here) < CARD),
        "the card did not go along: {} and {} points are covered",
        covered(&mut rig, &here),
        covered(&mut rig, &there)
    );
    rig.me.tap(key::ESC);
    check!(
        wait_until(PATIENCE, || covered(&mut rig, &there) < CARD),
        "Escape does not close the card"
    );
    settle();
    check!(
        rig.daemon.status() == Some(true) && rig.is_frozen(&here),
        "Escape closed more than the card"
    );
    rig.escape()
}

/// While Alt is held there are more regions to come, and none is copied. It counts no longer than
/// it is held.
fn alt_let_go_on_another_screen(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "[capture]\non_release = \"copy\"\n");
    let (here, there) = (rig.screen(0), rig.screen(1));
    let (x, y) = there.at(1300.0, 900.0);
    rig.me.move_to(x, y);
    rig.freeze()?;
    rig.me.hold_alt(true);
    rig.me.glide_to(x + 100.0, y, 5);
    let (x, y) = here.at(1300.0, 900.0);
    rig.me.move_to(x, y);
    pause(150);
    rig.me.hold_alt(false);
    pause(50);
    rig.select(&there, FROM, TO);
    let img = clipboard_png(PATIENCE).ok_or("Alt still counts where it was held")?;
    matches_desktop(&img, &there, 200, 150)?;
    check!(
        rig.wait_idle() && rig.wait_clear(),
        "still busy after copying"
    );
    Ok(())
}

/// The colour is that of the point under the pointer, wherever the region is.
fn color_of_another_screen(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let (here, there) = (rig.screen(0), rig.screen(1));
    rig.freeze()?;
    rig.select(&here, FROM, TO);
    let (x, y) = there.at(1100.0, 1200.0);
    rig.me.move_to(x, y);
    pause(150);
    rig.me.tap(key::C);
    let [r, g, b] = desktop_pixel(there.index, 1100, 1200, there.w, there.h);
    let want = format!("#{r:02X}{g:02X}{b:02X}");
    let copied = clipboard_text(PATIENCE);
    check!(
        copied.as_deref() == Some(want.as_str()),
        "copied {copied:?}, the point is {want}"
    );
    check!(
        rig.daemon.status() == Some(true) && rig.is_frozen(&here),
        "it closed the capture"
    );
    let img = copy_it(&mut rig)?;
    matches_desktop(&img, &here, 200, 150)
}

/// A drag that is given up takes nothing along of what was typed on another screen before.
fn escape_ends_only_the_drag(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let (here, there) = (rig.screen(0), rig.screen(1));
    rig.freeze()?;
    rig.select(&here, FROM, TO);
    rig.me.tap(key::T);
    let (x, y) = here.at(300.0, 250.0);
    rig.me.move_to(x, y);
    pause(50);
    rig.me.click();
    pause(150);
    rig.me.tap(key::S);
    rig.me.tap(key::S);
    let (x, y) = there.at(500.0, 500.0);
    rig.me.move_to(x, y);
    pause(50);
    rig.me.press();
    rig.me.glide_to(x + 300.0, y + 200.0, 8);
    rig.me.tap(key::ESC);
    pause(100);
    rig.me.release();
    settle();
    check!(
        rig.daemon.status() == Some(true),
        "Escape closed the capture"
    );
    let img = copy_it(&mut rig)?;
    check!(
        matches_desktop(&img, &here, 200, 150).is_err(),
        "what was typed is lost"
    );
    Ok(())
}

fn screen_asleep(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    swaymsg("output HEADLESS-2 power off");
    settle();
    rig.screens = screens();
    check!(rig.screens.len() == 1, "the second screen should be asleep");
    let result = rig.freeze().and_then(|_| rig.escape());
    swaymsg("output HEADLESS-2 power on");
    settle();
    result?;
    rig.screens = screens();
    rig.freeze()
        .map_err(|e| format!("after waking the screen: {e}"))?;
    rig.escape()
}

fn screen_unplugged_while_open(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    swaymsg("create_output");
    settle();
    rig.screens = screens();
    let extra = rig.screens.last().cloned().ok_or("no screens")?;
    rig.me = desk::Person::sit_down(crate::rig::extent(&rig.screens));
    rig.freeze()?;
    // The pointer is on the screen that goes away, so its overlay had the keyboard.
    let (x, y) = extra.at(200.0, 200.0);
    rig.me.move_to(x, y);
    pause(100);
    swaymsg(&format!("output {} unplug", extra.name));
    settle();
    rig.screens = screens();
    rig.me = desk::Person::sit_down(crate::rig::extent(&rig.screens));
    rig.me.move_to(700.0, 700.0);
    pause(100);
    rig.escape()?;
    rig.freeze().map_err(|e| format!("next capture: {e}"))?;
    rig.escape()
}

fn screen_plugged_in_later(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    rig.freeze()?;
    rig.escape()?;
    swaymsg("create_output");
    settle();
    rig.screens = screens();
    check!(
        rig.screens.len() == 3,
        "expected three screens, have {}",
        rig.screens.len()
    );
    check!(rig.wait_clear(), "the new screen never got its wallpaper");
    rig.freeze()?;
    rig.escape()
}

fn six_screens(binary: &Path, home: &Home) -> Result<(), String> {
    for _ in 0..4 {
        swaymsg("create_output");
    }
    settle();
    let mut rig = Rig::new(binary, home, "");
    check!(
        rig.screens.len() == 6,
        "expected six screens, have {}",
        rig.screens.len()
    );
    rig.freeze()?;
    let last = rig.screen(5);
    let img = {
        rig.select(&last, (100.0, 100.0), (500.0, 400.0));
        rig.me.tap(key::ENTER);
        clipboard_png(PATIENCE).ok_or("nothing reached the clipboard from the sixth screen")?
    };
    matches_desktop(&img, &last, 100, 100)
}

fn fractional_scale(binary: &Path, home: &Home) -> Result<(), String> {
    swaymsg("output HEADLESS-1 scale 1.6");
    swaymsg("output HEADLESS-2 position 1600 0");
    settle();
    let mut rig = Rig::new(binary, home, "");
    let screen = rig.screen(0);
    check!(
        (screen.w, screen.h) == (1600, 900),
        "scaled screen is {}x{}",
        screen.w,
        screen.h
    );
    rig.freeze()?;
    rig.select(&screen, (100.0, 100.0), (600.0, 400.0));
    rig.me.tap(key::ENTER);
    let img = clipboard_png(PATIENCE).ok_or("nothing reached the clipboard")?;
    check!(
        img.dimensions() == (800, 480),
        "copied {:?}, 500x300 at 1.6 is 800x480",
        img.dimensions()
    );
    // The wallpaper is drawn at scale 1 and stretched, so compare against what grim-style capture
    // of the same area returns rather than against the pattern.
    let shot = rig.daemon.cli(&["capture", "--screen", "-o", "-"]);
    let whole = image::load_from_memory(&shot.stdout)
        .map_err(|e| e.to_string())?
        .to_rgba8();
    if whole.dimensions() == (2560, 1440) {
        let area = image::imageops::crop_imm(&whole, 160, 160, 800, 480).to_image();
        check!(
            area == img,
            "the region differs from the same area of a full capture"
        );
    }
    Ok(())
}

/// 2560 pixels are 1706 points and two thirds at this scale, and no pointer gets to the last ones.
fn region_to_the_last_pixel(binary: &Path, home: &Home) -> Result<(), String> {
    swaymsg("output HEADLESS-1 scale 1.5");
    swaymsg("output HEADLESS-2 position 1707 0");
    settle();
    let mut rig = Rig::new(binary, home, "");
    let screen = rig.screen(0);
    let shot = rig.daemon.cli(&["capture", "--screen", "-o", "-"]);
    let whole = image::load_from_memory(&shot.stdout)
        .map_err(|e| e.to_string())?
        .to_rgba8();
    let (width, height) = whole.dimensions();
    let scale = (f64::from(width) / f64::from(screen.w) * 120.0).round() / 120.0;
    let middle = (600.0, 400.0);
    let at = ((middle.0 * scale) as u32, (middle.1 * scale) as u32);
    let far = (f64::from(screen.w) + 40.0, f64::from(screen.h) + 40.0);
    for (name, to, (x, y, w, h)) in [
        (
            "down to the right",
            far,
            (at.0, at.1, width - at.0, height - at.1),
        ),
        ("up to the left", (0.0, 0.0), (0, 0, at.0, at.1)),
    ] {
        clear_clipboard();
        rig.freeze()?;
        rig.select(&screen, middle, to);
        rig.me.tap(key::ENTER);
        let img = clipboard_png(PATIENCE).ok_or(format!("{name}: nothing was copied"))?;
        let want = image::imageops::crop_imm(&whole, x, y, w, h).to_image();
        same(&img, &want).map_err(|e| format!("{name}: {e}"))?;
        check!(
            rig.wait_idle() && rig.wait_clear(),
            "{name}: still busy after copying"
        );
    }
    Ok(())
}

fn rotated_screen(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    for turn in [
        "180",
        "270",
        "flipped",
        "flipped-90",
        "flipped-180",
        "flipped-270",
        "90",
    ] {
        swaymsg(&format!("output HEADLESS-2 transform {turn}"));
        settle();
        rig.look_around();
        check!(
            rig.wait_clear(),
            "{turn}: the wallpaper never got to every screen"
        );
        let screen = rig.screen(1);
        let (x, y) = screen.at(200.0, 200.0);
        rig.me.move_to(x, y);
        pause(100);
        let shot = rig.daemon.cli(&["capture", "--screen", "-o", "-"]);
        check!(shot.status.success(), "{turn}: {}", complaint(&shot));
        let img = image::load_from_memory(&shot.stdout)
            .map_err(|e| e.to_string())?
            .to_rgba8();
        check!(
            img.dimensions() == (screen.w, screen.h),
            "{turn}: the picture is {:?}, the screen {}x{}",
            img.dimensions(),
            screen.w,
            screen.h
        );
        matches_desktop(&img, &screen, 0, 0).map_err(|e| format!("{turn}: {e}"))?;
    }

    let screen = rig.screen(1);
    check!(
        (screen.w, screen.h) == (1440, 2560),
        "turned screen is {}x{}",
        screen.w,
        screen.h
    );
    rig.freeze()?;
    rig.select(&screen, (100.0, 300.0), (1100.0, 2000.0));
    rig.me.tap(key::ENTER);
    let img = clipboard_png(PATIENCE).ok_or("nothing reached the clipboard")?;
    check!(
        img.dimensions() == (1000, 1700),
        "copied {:?}, selected 1000x1700",
        img.dimensions()
    );
    matches_desktop(&img, &screen, 100, 300)
}

/// A screen with 5 bits for red and for blue, and 6 for green.
fn screen_of_16_bits(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    swaymsg("output HEADLESS-2 render_bit_depth 6");
    settle();
    rig.look_around();
    let screen = rig.screen(1);
    let (x, y) = screen.at(200.0, 200.0);
    rig.me.move_to(x, y);
    pause(100);
    let shot = rig.daemon.cli(&["capture", "--screen", "-o", "-"]);
    check!(shot.status.success(), "{}", complaint(&shot));
    let img = direct::picture(&shot.stdout)?;
    check!(
        img.dimensions() == (screen.w, screen.h),
        "the picture is {:?}, the screen {}x{}",
        img.dimensions(),
        screen.w,
        screen.h
    );
    let mut rounded = 0;
    for (x, y, seen) in img.enumerate_pixels() {
        if x < desk::TICKER && y < desk::TICKER {
            continue;
        }
        let want = desktop_pixel(screen.index, x, y, screen.w, screen.h);
        let seen = [seen[0], seen[1], seen[2]];
        check!(
            near(seen, want, 8),
            "pixel ({x}, {y}) is {seen:?}, the desktop had {want:?}"
        );
        rounded += usize::from(seen != want);
    }
    check!(rounded > 0, "the screen had all of its colors");

    // The harness cannot read that one.
    rig.screens.truncate(1);
    rig.freeze().map_err(|e| format!("the other screen: {e}"))?;
    rig.escape()
}

fn only_screen_goes_away(binary: &Path, home: &Home) -> Result<(), String> {
    swaymsg("output HEADLESS-2 disable");
    settle();
    let mut rig = Rig::new(binary, home, "");
    check!(
        rig.screens.len() == 1,
        "expected one screen, have {}",
        rig.screens.len()
    );
    rig.freeze()?;
    swaymsg("output HEADLESS-1 disable");
    let idle = wait_until(PATIENCE, || rig.daemon.status() == Some(false));
    swaymsg("output HEADLESS-1 enable");
    settle();
    rig.look_around();
    check!(
        idle,
        "still busy with no screen to choose on: {}",
        rig.daemon.log_text()
    );
    check!(rig.wait_clear(), "the overlay came back with the screen");
    rig.freeze().map_err(|e| format!("next capture: {e}"))?;
    rig.escape()
}

fn every_screen_sleeps(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    rig.freeze()?;
    swaymsg("output * power off");
    settle();
    swaymsg("output * power on");
    settle();
    rig.look_around();
    rig.escape()?;
    rig.freeze().map_err(|e| format!("next capture: {e}"))?;
    rig.escape()
}
