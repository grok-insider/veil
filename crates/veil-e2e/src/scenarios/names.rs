//! Saving under a name that somebody chooses in the dialog of their desktop.

use std::path::Path;
use std::time::Duration;

use super::core::{SOLID, copy_what_is_hidden, hide_something};
use super::{Check, settle};
use crate::desk::{CTRL, SHIFT, key};
use crate::portal::{Asked, Portal};
use crate::rig::{PATIENCE, Rig};
use crate::session::{Home, swaymsg};
use crate::veil::{Cli, Daemon, complaint, wait_until};

pub const ALL: &[(&str, Check)] = &[
    ("save-as-goes-where-it-is-told", goes_where_it_is_told),
    ("save-as-can-be-thought-better-of", can_be_thought_better_of),
    ("save-as-without-a-dialog", without_a_dialog),
    ("save-as-does-not-hold-up-leaving", does_not_hold_up_leaving),
    ("save-as-outlives-the-screen", outlives_the_screen),
];

/// A daemon on a desktop with that dialog, which was opened with something hidden in a region.
fn asked_for_a_name(binary: &Path, home: &Home) -> Result<(Rig, Portal, Asked), String> {
    let portal = Portal::open(home);
    let cli = portal.on_it(Cli::new(binary, home));
    let mut rig = Rig::of(home, Daemon::start(cli, SOLID));
    let screen = rig.screen(0);
    rig.freeze()?;
    hide_something(&mut rig, &screen)?;
    rig.me.chord(CTRL | SHIFT, key::S);
    let asked = portal.asked()?;
    check!(
        rig.wait_clear(),
        "the frozen screens are in the way of the dialog"
    );
    Ok((rig, portal, asked))
}

fn goes_where_it_is_told(binary: &Path, home: &Home) -> Result<(), String> {
    let (mut rig, portal, asked) = asked_for_a_name(binary, home)?;
    check!(
        asked.formats() == ["PNG", "WebP", "JPEG"],
        "the formats are {:?}",
        asked.formats()
    );
    check!(asked.name.ends_with(".png"), "it began with {}", asked.name);
    check!(
        asked.folder.is_dir() && home.join("Pictures/Screenshots").starts_with(&asked.folder),
        "it began in {}",
        asked.folder.display()
    );
    // It is up to the dialog whether a name gets the end that goes with the format.
    portal.choose(&asked, &home.join("à moi, 100 %"), "WebP");
    let file = home.join("à moi, 100 %.webp");
    check!(
        wait_until(PATIENCE, || file.exists()),
        "it is not there; daemon log: {}",
        rig.daemon.log_text()
    );
    check!(rig.wait_idle(), "still busy after that");
    check!(rig.wait_clear(), "the frozen screens came back");
    let img = image::open(&file).map_err(|err| err.to_string())?;
    check!(
        (img.width(), img.height()) == (800, 600),
        "it is {}x{}",
        img.width(),
        img.height()
    );
    let saved = rig.daemon.saved_files();
    check!(saved.is_empty(), "it was saved as {saved:?} as well");
    Ok(())
}

fn can_be_thought_better_of(binary: &Path, home: &Home) -> Result<(), String> {
    let (mut rig, portal, asked) = asked_for_a_name(binary, home)?;
    // Nobody may know of a dialog that is behind their windows.
    let out = rig.daemon.cli(&["capture"]);
    check!(
        !out.status.success() && complaint(&out).contains("dialog"),
        "a second capture is told: {}",
        complaint(&out)
    );
    portal.cancel(&asked);
    check!(
        rig.wait_frozen().is_some(),
        "the screens did not come back; daemon log: {}",
        rig.daemon.log_text()
    );
    let screen = rig.screen(0);
    // As often as they like.
    rig.me.chord(CTRL | SHIFT, key::S);
    let asked = portal.asked()?;
    check!(rig.wait_clear(), "the second dialog has them in its way");
    portal.cancel(&asked);
    check!(rig.wait_frozen().is_some(), "they came back only once");
    copy_what_is_hidden(&mut rig, &screen)
}

fn without_a_dialog(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, SOLID);
    let screen = rig.screen(0);
    rig.freeze()?;
    hide_something(&mut rig, &screen)?;
    rig.me.chord(CTRL | SHIFT, key::S);
    settle();
    check!(
        rig.wait_frozen().is_some(),
        "the screens did not come back; daemon log: {}",
        rig.daemon.log_text()
    );
    // That still works.
    rig.me.chord(CTRL, key::S);
    check!(
        wait_until(PATIENCE, || rig.daemon.saved_files().len() == 1),
        "there is {:?}",
        rig.daemon.saved_files()
    );
    check!(
        rig.wait_idle() && rig.wait_clear(),
        "still there after that"
    );
    Ok(())
}

fn does_not_hold_up_leaving(binary: &Path, home: &Home) -> Result<(), String> {
    let (mut rig, _portal, _asked) = asked_for_a_name(binary, home)?;
    rig.daemon.terminate();
    let left = rig.daemon.wait_exit(Duration::from_secs(3));
    check!(
        left.is_some(),
        "it is still running; its log: {}",
        rig.daemon.log_text()
    );
    Ok(())
}

/// There may be no screen left by the time there is a name.
fn outlives_the_screen(binary: &Path, home: &Home) -> Result<(), String> {
    swaymsg("output HEADLESS-2 disable");
    settle();
    let (mut rig, portal, asked) = asked_for_a_name(binary, home)?;
    swaymsg("output HEADLESS-1 disable");
    settle();
    let file = home.join("kept.png");
    portal.choose(&asked, &file, "PNG");
    let is_saved = wait_until(PATIENCE, || file.exists());
    let is_idle = rig.wait_idle();
    swaymsg("output HEADLESS-1 enable");
    settle();
    rig.look_around();
    check!(
        is_saved,
        "what was to be saved is lost; daemon log: {}",
        rig.daemon.log_text()
    );
    check!(is_idle, "still busy with no screen to choose on");
    check!(rig.wait_clear(), "the overlay came back with the screen");
    rig.freeze().map_err(|why| format!("next capture: {why}"))?;
    rig.escape()
}
