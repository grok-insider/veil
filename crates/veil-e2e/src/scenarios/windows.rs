//! What installers and scripts count on.

use std::path::Path;
use std::time::Duration;

use super::failures::{RECORDER, is_a_file};
use super::{Check, settle};
use crate::rig::Rig;
use crate::session::Home;
use crate::veil::{Cli, Daemon, complaint};

pub const ALL: &[(&str, Check)] = &[("stop-waits-for-the-end", stop_waits_for_the_end)];

/// Whoever stops Veil to replace it needs it gone, however long its recording takes to finish.
fn stop_waits_for_the_end(binary: &Path, home: &Home) -> Result<(), String> {
    let slow = RECORDER.replace("exit 0", "sleep 1; exit 0");
    let cli = Cli::new(binary, home).with_fake("wf-recorder", &slow);
    let mut rig = Rig::of(home, Daemon::start(cli, ""));
    let clip = rig.file("clip.mp4");
    let out = rig.daemon.cli(&["record", "-o", &clip.to_string_lossy()]);
    check!(out.status.success(), "record: {}", complaint(&out));
    settle();
    let out = rig.daemon.cli(&["stop"]);
    check!(out.status.success(), "stop: {}", complaint(&out));
    check!(
        rig.daemon.wait_exit(Duration::from_millis(300)).is_some(),
        "it was still running"
    );
    check!(is_a_file(&clip), "there is no recording");
    Ok(())
}
