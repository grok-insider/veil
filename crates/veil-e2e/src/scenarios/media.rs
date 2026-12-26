//! Recordings made by the real recorder, with the sound of a server of their own, and what becomes
//! of them when something goes wrong.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use image::RgbaImage;
use rustix::process::{Pid, Signal, kill_process};
use veil_ipc::RecordingReport;

use super::{Check, settle};
use crate::desk::{CTRL, SHIFT, Window, key, pause};
use crate::portal::Portal;
use crate::rig::{PATIENCE, Rig, Screen, clipboard_text, matches_desktop};
use crate::session::{Home, swaymsg, swaymsg_json};
use crate::veil::{Cli, Daemon, Started, complaint, cpu_ticks_of, wait_until};

pub const ALL: &[(&str, Check)] = &[
    ("recording-of-a-changing-screen", a_changing_screen),
    ("recording-of-a-still-screen", a_still_screen),
    ("recording-stopped-at-once", stopped_at_once),
    ("recording-the-first-thing-ever", the_first_thing_ever),
    ("recording-a-gif", a_gif),
    ("recording-where-it-is-told", where_it_is_told),
    ("recording-from-the-overlay", from_the_overlay),
    ("recording-called-off", called_off),
    ("recording-stopped-too-soon", stopped_too_soon),
    ("recording-keeps-what-is-there", keeps_what_is_there),
    ("recording-without-a-sound-server", without_a_sound_server),
    ("recording-without-a-recorder", without_a_recorder),
    ("recording-whose-recorder-dies", whose_recorder_dies),
    ("recording-whose-screen-goes-dark", whose_screen_goes_dark),
    ("recording-on-a-busy-computer", on_a_busy_computer),
    ("recording-that-cannot-be-turned", that_cannot_be_turned),
    ("recording-left-by-a-crash", left_by_a_crash),
    ("recording-when-told-to-end", when_told_to_end),
    ("trimmer-cuts-a-clip", a_clip_is_cut),
    ("trimmer-closed-in-the-middle", closed_in_the_middle),
    ("trimmer-opens-what-is-chosen", opens_what_is_chosen),
    ("scrolling-over-a-still-page", over_a_still_page),
];

/// The first one waits until the graphics driver has compiled what Veil draws with.
const BEGUN_WITHIN: Duration = Duration::from_secs(45);
/// Encoding a clip on a busy computer takes longer than anything else here.
pub(super) const SAVED_WITHIN: Duration = Duration::from_secs(20);
/// Long enough for there to be something in it.
const A_WHILE: u64 = 1500;
/// A part of a screen with nothing of the bar in it, as `--region` and `Person::photo` want it.
const PART: &str = "300,200,640x480";
const PART_OF_A_PHOTO: (i32, i32, i32, i32) = (300, 200, 640, 480);

const QUIET: &str = "[record]\naudio = \"none\"\n";
/// The recorder begins at once then, without any graphics card to wait for.
pub(super) const QUIET_AND_PLAIN: &str = "[record]\naudio = \"none\"\nencoder = \"software\"\n";

/// What a program printed. `Err` with what it complained about.
fn output(command: &mut Command) -> Result<Vec<u8>, String> {
    let out = command.stdin(Stdio::null()).output();
    let out = out.map_err(|err| format!("{:?}: {err}", command.get_program()))?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(format!("{:?}: {}", command.get_program(), complaint(&out)))
    }
}

/// What a clip says of itself.
#[derive(Debug)]
pub(super) struct Clip {
    path: PathBuf,
    size: (u64, u64),
    seconds: f64,
    has_sound: bool,
    codec: String,
}

impl Clip {
    fn open(path: &Path) -> Result<Self, String> {
        let told = output(
            Command::new("ffprobe")
                .args(["-v", "error", "-of", "json", "-show_streams"])
                .arg(path),
        )?;
        let told: serde_json::Value =
            serde_json::from_slice(&told).map_err(|err| err.to_string())?;
        let streams = told["streams"].as_array().cloned().unwrap_or_default();
        let of = |kind: &str| streams.iter().find(|stream| stream["codec_type"] == kind);
        let picture = of("video").ok_or_else(|| format!("there is no picture: {told}"))?;
        Ok(Self {
            path: path.to_path_buf(),
            size: (
                picture["width"].as_u64().unwrap_or(0),
                picture["height"].as_u64().unwrap_or(0),
            ),
            seconds: picture["duration"]
                .as_str()
                .and_then(|seconds| seconds.parse().ok())
                .unwrap_or(0.0),
            has_sound: of("audio").is_some(),
            codec: picture["codec_name"].as_str().unwrap_or("").into(),
        })
    }

    /// The first picture from `seconds` on, as a player shows it. From the end when negative.
    pub(super) fn picture(&self, seconds: f64) -> Result<RgbaImage, String> {
        let from = if seconds < 0.0 { "-sseof" } else { "-ss" };
        let png = output(
            Command::new("ffmpeg")
                .args(["-v", "error", from, &seconds.to_string(), "-i"])
                .arg(&self.path)
                // In a hurry it makes everything a little darker.
                .args(["-sws_flags", "bicubic+accurate_rnd+full_chroma_int"])
                .args(["-frames:v", "1", "-f", "image2pipe", "-c:v", "png", "-"]),
        )?;
        let picture = image::load_from_memory(&png).map_err(|err| err.to_string())?;
        Ok(picture.to_rgba8())
    }

    /// How loud the loudest of its sound is, in dB below what is possible.
    fn loudest(&self) -> Result<f64, String> {
        let out = Command::new("ffmpeg")
            .args(["-nostdin", "-i"])
            .arg(&self.path)
            .args(["-map", "0:a", "-af", "volumedetect", "-f", "null", "-"])
            .output()
            .map_err(|err| err.to_string())?;
        let told = complaint(&out);
        let loudest = told.split("max_volume: ").nth(1);
        loudest
            .and_then(|told| told.split(' ').next()?.parse().ok())
            .ok_or(told)
    }
}

/// Whether two pictures look the same: video only comes close at the edges, and a GIF everywhere,
/// but the colours of every small patch have to be right.
pub(super) fn look_alike(seen: &RgbaImage, wanted: &RgbaImage) -> Result<(), String> {
    const PATCH: u32 = 16;
    const SLACK: f64 = 6.0;
    check!(
        seen.dimensions() == wanted.dimensions(),
        "{:?} is not the size of {:?}",
        seen.dimensions(),
        wanted.dimensions()
    );
    let average = |picture: &RgbaImage, left: u32, top: u32| {
        let mut sum = [0u32; 3];
        for y in top..top + PATCH {
            for x in left..left + PATCH {
                let pixel = picture.get_pixel(x, y);
                (0..3).for_each(|c| sum[c] += u32::from(pixel[c]));
            }
        }
        sum.map(|sum| f64::from(sum) / f64::from(PATCH * PATCH))
    };
    for top in (0..seen.height() / PATCH).map(|y| y * PATCH) {
        for left in (0..seen.width() / PATCH).map(|x| x * PATCH) {
            let (is, should) = (average(seen, left, top), average(wanted, left, top));
            let furthest = is
                .iter()
                .zip(should)
                .map(|(is, should)| (is - should).abs());
            check!(
                furthest.fold(0.0, f64::max) <= SLACK,
                "it is {is:.0?} around ({left}, {top}), which should be {should:.0?}"
            );
        }
    }
    Ok(())
}

/// A sound server that nobody else hears, with one output.
struct SoundServer {
    server: Child,
    player: Child,
}

impl SoundServer {
    /// Start it, with a steady tone playing.
    fn start() -> Result<Self, String> {
        let folder = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_default());
        let socket = folder.join("pulse/native");
        std::fs::create_dir_all(folder.join("pulse")).map_err(|err| err.to_string())?;
        let silent = |command: &mut Command| {
            let command = command.stdin(Stdio::null()).stdout(Stdio::null());
            command.stderr(Stdio::null()).spawn()
        };
        let mut server = silent(
            Command::new("pulseaudio")
                .args(["-n", "--daemonize=no", "--exit-idle-time=-1"])
                .args(["--use-pid-file=no", "--disable-shm=yes"])
                .arg(format!(
                    "--load=module-native-protocol-unix socket={}",
                    socket.display()
                ))
                .arg("--load=module-null-sink sink_name=out norewinds=1"),
        )
        .map_err(|err| format!("pulseaudio: {err}"))?;
        let player = wait_until(PATIENCE, || socket.exists())
            .then(|| {
                silent(
                    Command::new("ffmpeg")
                        .args(["-re", "-f", "lavfi", "-i", "sine=frequency=440"])
                        .args(["-f", "pulse", "tone"]),
                )
            })
            .and_then(Result::ok);
        let Some(player) = player else {
            let _ = server.kill();
            let _ = server.wait();
            return Err("there is no sound to record".into());
        };
        let started = Self { server, player };
        // Until it can be heard.
        pause(700);
        Ok(started)
    }
}

impl Drop for SoundServer {
    fn drop(&mut self) {
        for child in [&mut self.player, &mut self.server] {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn recording(rig: &Rig) -> Option<RecordingReport> {
    rig.daemon.report()?.recording
}

/// Begin to record `what` into `clip`.
pub(super) fn record(rig: &Rig, clip: &Path, what: &[&str]) -> Result<Instant, String> {
    let clip = clip.to_string_lossy();
    let beginning = rig
        .daemon
        .start_cli(&[&["record", "-o", &clip], what].concat());
    let out = beginning.finish(BEGUN_WITHIN);
    check!(out.status.success(), "record: {}", complaint(&out));
    check!(recording(rig).is_some(), "it does not say that it records");
    Ok(Instant::now())
}

pub(super) fn stop(rig: &Rig) -> Result<(), String> {
    // It waits for the file.
    let ending = rig.daemon.start_cli(&["record", "--stop"]);
    let out = ending.finish(SAVED_WITHIN);
    check!(out.status.success(), "record --stop: {}", complaint(&out));
    Ok(())
}

/// Wait until the recording that was stopped is at `clip`, with nothing left beside it.
pub(super) fn saved(rig: &Rig, clip: &Path) -> Result<Clip, String> {
    let is_there = || std::fs::metadata(clip).is_ok_and(|file| file.len() > 0);
    check!(
        wait_until(SAVED_WITHIN, is_there),
        "there is no {}: {}",
        clip.display(),
        rig.daemon.log_text()
    );
    check!(recording(rig).is_none(), "it says that it still records");
    let left = hidden_beside(clip);
    check!(left.is_empty(), "it left {left:?}");
    Clip::open(clip)
}

fn hidden_beside(clip: &Path) -> Vec<String> {
    let files = std::fs::read_dir(clip.parent().unwrap_or(clip));
    files
        .into_iter()
        .flatten()
        .flatten()
        .map(|file| file.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(".veil-"))
        .collect()
}

fn photo(rig: &mut Rig, screen: &Screen) -> Result<RgbaImage, String> {
    let photo = rig.me.photo(&screen.name, Some(PART_OF_A_PHOTO));
    photo.ok_or_else(|| "the screen could not be read".into())
}

fn is_about(is: f64, should: f64) -> bool {
    // This is how long it can take for the first picture to come and the last one to go.
    (is - should).abs() < 0.8
}

fn a_changing_screen(binary: &Path, home: &Home) -> Result<(), String> {
    let _sound = SoundServer::start()?;
    let mut rig = Rig::new(binary, home, "");
    let screen = rig.screen(0);
    let clip = rig.file("clip.mp4");
    let before = photo(&mut rig, &screen)?;
    let began = record(&rig, &clip, &["--region", PART])?;
    pause(A_WHILE);
    let _window = Window::open("paper", (800, 600));
    pause(A_WHILE);
    let after = photo(&mut rig, &screen)?;
    check!(
        look_alike(&after, &before).is_err(),
        "the window did not open there"
    );
    let problem = recording(&rig).and_then(|recording| recording.problem);
    check!(problem.is_none(), "there is a problem: {problem:?}");
    let seconds = began.elapsed().as_secs_f64();
    stop(&rig)?;
    let clip = saved(&rig, &clip)?;
    check!(
        clip.size == (640, 480) && clip.codec == "h264" && clip.has_sound,
        "it is {clip:?}"
    );
    check!(
        is_about(clip.seconds, seconds),
        "it goes on for {} s, and {seconds} s were recorded",
        clip.seconds
    );
    look_alike(&clip.picture(0.0)?, &before)?;
    look_alike(&clip.picture(-0.3)?, &after)?;
    let loudest = clip.loudest()?;
    check!(loudest > -30.0, "the tone is {loudest} dB loud in it");
    let log = rig.daemon.log_text();
    let complaints: Vec<_> = log.lines().filter(|line| !line.contains("tray")).collect();
    check!(complaints.is_empty(), "it complains: {complaints:?}");
    Ok(())
}

/// A recorder only wakes up when the screen changes, so someone has to see to that.
fn a_still_screen(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, QUIET_AND_PLAIN);
    let screen = rig.screen(0);
    let clip = rig.file("made/up/clip.mp4");
    let before = photo(&mut rig, &screen)?;
    let began = record(&rig, &clip, &["--region", PART])?;
    pause(2 * A_WHILE);
    let seconds = began.elapsed().as_secs_f64();
    stop(&rig)?;
    let clip = saved(&rig, &clip)?;
    check!(
        is_about(clip.seconds, seconds) && !clip.has_sound,
        "after {seconds} s it is {clip:?}"
    );
    look_alike(&clip.picture(-0.3)?, &before)
}

fn stopped_at_once(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, QUIET);
    let screen = rig.screen(0);
    let before = photo(&mut rig, &screen)?;
    for name in ["one.mp4", "two.mp4", "three.gif"] {
        let clip = rig.file(name);
        let kind: &[&str] = if name.ends_with("gif") {
            &["--gif", "--region", PART]
        } else {
            &["--region", PART]
        };
        record(&rig, &clip, kind)?;
        stop(&rig)?;
        let clip = saved(&rig, &clip)?;
        check!(clip.seconds < 1.5, "it is {clip:?}");
        look_alike(&clip.picture(0.0)?, &before)?;
    }
    Ok(())
}

/// What Veil draws with is still being compiled then, which takes seconds. Until that is done it
/// cannot make the screen change for the recorder either.
fn the_first_thing_ever(binary: &Path, home: &Home) -> Result<(), String> {
    const COMPILED_WITHIN: Duration = Duration::from_secs(40);
    let fresh = home.with_nothing_compiled("fresh-cache");
    let daemon = Daemon::none(Cli::new(binary, &fresh), QUIET_AND_PLAIN);
    let mut rig = Rig::of(&fresh, daemon);
    let screen = rig.screen(0);
    let clip = rig.file("clip.mp4");
    let before = photo(&mut rig, &screen)?;
    rig.daemon.begin();
    let path = clip.to_string_lossy();
    let record = ["record", "--region", PART, "-o", &path];
    let out = rig.daemon.start_cli(&record).finish(COMPILED_WITHIN);
    check!(out.status.success(), "record: {}", complaint(&out));
    stop(&rig)?;
    let clip = saved(&rig, &clip)?;
    check!(clip.seconds < 1.5, "it is {clip:?}");
    look_alike(&clip.picture(0.0)?, &before)
}

fn a_gif(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "[record]\ngif_fps = 10\n");
    let screen = rig.screen(0);
    let clip = rig.file("clip.gif");
    let before = photo(&mut rig, &screen)?;
    let began = record(&rig, &clip, &["--gif", "--region", PART])?;
    pause(A_WHILE);
    let _window = Window::open("paper", (800, 600));
    pause(A_WHILE);
    let after = photo(&mut rig, &screen)?;
    let seconds = began.elapsed().as_secs_f64();
    stop(&rig)?;
    let clip = saved(&rig, &clip)?;
    check!(
        clip.size == (640, 480) && clip.codec == "gif",
        "it is {clip:?}"
    );
    check!(
        is_about(clip.seconds, seconds),
        "it goes on for {} s, and {seconds} s were recorded",
        clip.seconds
    );
    // With 256 colours it only comes close.
    look_alike(&clip.picture(0.0)?, &before)?;
    look_alike(&clip.picture(clip.seconds - 0.3)?, &after)
}

fn where_it_is_told(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, QUIET);
    let (left, right) = (rig.screen(0), rig.screen(1));

    // A whole screen, with nothing in the picture that Veil put there.
    let whole = rig.me.photo(&right.name, None);
    let whole = whole.ok_or("the screen could not be read")?;
    matches_desktop(&whole, &right, 0, 0)?;
    let clip = rig.file("screen.mp4");
    record(&rig, &clip, &["--screen", &right.name])?;
    let told = recording(&rig).ok_or("it does not record")?;
    check!(
        told.screen == right.name
            && (told.region.width, told.region.height) == (right.w, right.h)
            && told.output_path == clip
            && told.kind == "video",
        "it says {told:?}"
    );
    pause(500);
    stop(&rig)?;
    let clip = saved(&rig, &clip)?;
    check!(
        clip.size == (u64::from(right.w), u64::from(right.h)),
        "it is {clip:?}"
    );
    look_alike(&clip.picture(0.0)?, &whole)?;
    look_alike(&clip.picture(-0.1)?, &whole)?;

    // What was captured last.
    rig.freeze()?;
    rig.select(&left, (400.0, 300.0), (720.0, 540.0));
    rig.me.tap(key::ENTER);
    check!(rig.wait_idle(), "still busy after copying");
    let clip = rig.file("last.mp4");
    record(&rig, &clip, &["--last"])?;
    let told = recording(&rig).ok_or("it does not record")?;
    let region = told.region;
    check!(
        told.screen == left.name
            && (region.x, region.y, region.width, region.height) == (400, 300, 320, 240),
        "it says {told:?}"
    );
    stop(&rig)?;
    saved(&rig, &clip)?;

    // Nowhere.
    let across_the_edge = format!("{},10,100x100", right.x - 50);
    for (what, why) in [
        (["--screen", "DP-9"], left.name.as_str()),
        (["--region", &across_the_edge], "only one screen"),
        (
            ["--region", "9000,10,100x100"],
            "no screen where the region is",
        ),
    ] {
        let out = rig.daemon.cli(&[&["record"], &what[..]].concat());
        check!(
            !out.status.success() && complaint(&out).contains(why),
            "record {what:?}: {}",
            complaint(&out)
        );
    }
    check!(
        recording(&rig).is_none(),
        "it records something all the same"
    );
    Ok(())
}

/// The toolbar and the frozen screens are gone before the first picture is taken.
fn from_the_overlay(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(
        binary,
        home,
        "[record]\naudio = \"none\"\nsave_dir = \"~\"\n",
    );
    let screen = rig.screen(0);
    let whole = rig.me.photo(&screen.name, None);
    let whole = whole.ok_or("the screen could not be read")?;
    rig.freeze()?;
    // Only inside is there a place for the toolbar.
    let (right, bottom) = (f64::from(screen.w) - 3.0, f64::from(screen.h) - 3.0);
    rig.select(&screen, (2.0, 2.0), (right, bottom));
    rig.me.chord(CTRL, key::R);
    check!(
        wait_until(PATIENCE * 3, || recording(&rig).is_some()),
        "nothing is recorded: {}",
        rig.daemon.log_text()
    );
    let told = recording(&rig).ok_or("it does not record")?;
    pause(500);
    stop(&rig)?;
    let clip = saved(&rig, &told.output_path)?;
    let region = told.region;
    let size = (region.width & !1, region.height & !1);
    check!(
        clip.size == (size.0.into(), size.1.into()),
        "it is {clip:?}"
    );
    let part = image::imageops::crop_imm(&whole, region.x, region.y, size.0, size.1).to_image();
    look_alike(&clip.picture(0.0)?, &part)
}

fn called_off(binary: &Path, home: &Home) -> Result<(), String> {
    let rig = Rig::new(binary, home, QUIET);
    let clip = rig.file("clip.mp4");
    let mut waiting = rig.daemon.start_cli(&[
        "record",
        "--region",
        PART,
        "--delay",
        "30",
        "-o",
        &clip.to_string_lossy(),
    ]);
    settle();
    check!(waiting.is_running(), "it did not wait");
    check!(recording(&rig).is_none(), "it already records");
    stop(&rig)?;
    let out = waiting.finish(PATIENCE);
    check!(
        !out.status.success() && complaint(&out).contains("cancelled"),
        "record: {}",
        complaint(&out)
    );
    settle();
    check!(
        recording(&rig).is_none() && !clip.exists(),
        "it recorded all the same"
    );
    // The next one waits no longer than it is told.
    record(&rig, &clip, &["--region", PART, "--delay", "1"])?;
    stop(&rig)?;
    saved(&rig, &clip).map(drop)
}

/// Recorders take their time, and whoever stops one that has not begun means it all the same.
fn stopped_too_soon(binary: &Path, home: &Home) -> Result<(), String> {
    let slow = format!(r#"sleep 1; exec {} "$@""#, found("wf-recorder")?);
    let cli = Cli::new(binary, home).with_fake("wf-recorder", &slow);
    let rig = Rig::of(home, Daemon::start(cli, QUIET_AND_PLAIN));
    let clip = rig.file("clip.mp4");
    let path = clip.to_string_lossy();
    let mut beginning = rig
        .daemon
        .start_cli(&["record", "--region", PART, "-o", &path]);
    pause(500);
    check!(
        beginning.is_running() && recording(&rig).is_none(),
        "it already records"
    );
    stop(&rig)?;
    let out = beginning.finish(PATIENCE);
    check!(out.status.success(), "record: {}", complaint(&out));
    saved(&rig, &clip).map(drop)
}

fn keeps_what_is_there(binary: &Path, home: &Home) -> Result<(), String> {
    let rig = Rig::new(binary, home, QUIET);
    let clip = rig.file("clip.mp4");
    std::fs::write(&clip, "something else").map_err(|err| err.to_string())?;
    record(&rig, &clip, &["--region", PART])?;
    stop(&rig)?;
    saved(&rig, &rig.file("clip (2).mp4"))?;
    let kept = std::fs::read_to_string(&clip).unwrap_or_default();
    check!(
        kept == "something else",
        "what was there is now {} bytes long",
        kept.len()
    );
    Ok(())
}

fn without_a_sound_server(binary: &Path, home: &Home) -> Result<(), String> {
    let rig = Rig::new(binary, home, "");
    let clip = rig.file("clip.mp4");
    record(&rig, &clip, &["--region", PART])?;
    let problem = || recording(&rig).and_then(|recording| recording.problem);
    check!(
        wait_until(PATIENCE, || problem().is_some()),
        "it does not say that there is no sound"
    );
    stop(&rig)?;
    let clip = saved(&rig, &clip)?;
    check!(!clip.has_sound, "it is {clip:?}");
    let told = || rig.daemon.log_text().contains("no sound server is running");
    check!(
        wait_until(PATIENCE, told),
        "nobody was told: {}",
        rig.daemon.log_text()
    );
    Ok(())
}

fn without_a_recorder(binary: &Path, home: &Home) -> Result<(), String> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let others = std::env::split_paths(&path).filter(|folder| {
        let has = |name: &str| folder.join(name).exists();
        !["wf-recorder", "wl-screenrec", "gpu-screen-recorder"]
            .map(has)
            .contains(&true)
    });
    let others = std::env::join_paths(others).map_err(|err| err.to_string())?;
    let cli = Cli::new(binary, home).with("PATH", others);
    let rig = Rig::of(home, Daemon::start(cli, ""));
    let clip = rig.file("clip.mp4");
    let out = rig.daemon.cli(&["record", "-o", &clip.to_string_lossy()]);
    check!(
        !out.status.success() && complaint(&out).contains("install wf-recorder or"),
        "record: {}",
        complaint(&out)
    );
    check!(!clip.exists(), "it left an empty file");
    Ok(())
}

pub(super) fn noise(x: u32, y: u32) -> [u8; 3] {
    let hash = (x ^ (y << 16)).wrapping_mul(0x9E37_79B1);
    [hash >> 24, hash >> 16, hash >> 8].map(|part| part as u8)
}

fn whose_recorder_dies(binary: &Path, home: &Home) -> Result<(), String> {
    let rig = Rig::new(binary, home, QUIET);
    let screen = rig.screen(0);
    let clip = rig.file("clip.mp4");
    let began = record(&rig, &clip, &["--screen", &screen.name])?;
    pause(2 * A_WHILE);
    let recorders = rig.daemon.running("wf-recorder");
    check!(recorders.len() == 1, "the recorders are {recorders:?}");
    let seconds = began.elapsed().as_secs_f64();
    send(&recorders, Signal::KILL);
    check!(
        wait_until(PATIENCE, || recording(&rig).is_none()),
        "it says that it still records"
    );
    let clip = saved(&rig, &clip)?;
    check!(
        clip.seconds > seconds - 1.5,
        "after {seconds} s it is {clip:?}"
    );
    let told = || rig.daemon.log_text().contains("SIGKILL");
    check!(
        wait_until(PATIENCE, told),
        "nobody was told why: {}",
        rig.daemon.log_text()
    );
    // What comes next is not in its way.
    let clip = rig.file("next.mp4");
    record(&rig, &clip, &["--region", PART])?;
    stop(&rig)?;
    saved(&rig, &clip)?;

    // One that dies at once has nothing to leave, and the same is said of it.
    let already = told_times(&rig);
    let clip = rig.file("last.mp4");
    record(&rig, &clip, &["--region", PART])?;
    send(&rig.daemon.running("wf-recorder"), Signal::KILL);
    check!(
        wait_until(PATIENCE, || told_times(&rig) > already),
        "nobody was told why the next one ended: {}",
        rig.daemon.log_text()
    );
    Ok(())
}

/// How often somebody was told that a recorder was killed.
fn told_times(rig: &Rig) -> usize {
    rig.daemon.log_text().matches("SIGKILL").count()
}

/// As it does when nobody is there for a while.
fn whose_screen_goes_dark(binary: &Path, home: &Home) -> Result<(), String> {
    let rig = Rig::new(binary, home, QUIET);
    let screen = rig.screen(0);
    let clip = rig.file("clip.mp4");
    let began = record(&rig, &clip, &["--screen", &screen.name])?;
    pause(2 * A_WHILE);
    let seconds = began.elapsed().as_secs_f64();
    swaymsg(&format!("output {} power off", screen.name));
    let clip = saved(&rig, &clip)?;
    check!(
        clip.seconds > seconds - 1.0,
        "it went dark after {seconds} s, and it is {clip:?}"
    );
    let told = || rig.daemon.log_text().contains("is off, locked or gone");
    check!(
        wait_until(PATIENCE, told),
        "nobody was told why: {}",
        rig.daemon.log_text()
    );
    Ok(())
}

/// Leave a thread with one processor, which is the same for all of them. Zero is this one.
fn confine(thread: i32) {
    use libc::{CPU_ISSET, CPU_SET, CPU_SETSIZE, cpu_set_t, sched_getaffinity, sched_setaffinity};
    const SIZE: usize = size_of::<cpu_set_t>();
    // SAFETY: a set is nothing but bits, and the calls keep to the one they are given.
    #[allow(unsafe_code)]
    unsafe {
        let (mut all, mut one): (cpu_set_t, cpu_set_t) = std::mem::zeroed();
        sched_getaffinity(0, SIZE, &mut all);
        if let Some(last) = (0..CPU_SETSIZE as usize).rfind(|cpu| CPU_ISSET(*cpu, &all)) {
            CPU_SET(last, &mut one);
            sched_setaffinity(thread, SIZE, &one);
        }
    }
}

fn threads_of(program: u32) -> Vec<i32> {
    let threads = std::fs::read_dir(format!("/proc/{program}/task"));
    let threads = threads.into_iter().flatten().flatten();
    threads
        .filter_map(|thread| thread.file_name().to_string_lossy().parse().ok())
        .collect()
}

fn on_a_busy_computer(binary: &Path, home: &Home) -> Result<(), String> {
    /// That want the same processor all the time.
    const OTHERS: usize = 3;
    let rig = Rig::new(binary, home, QUIET_AND_PLAIN);
    let is_over = AtomicBool::new(false);
    std::thread::scope(|scope| {
        for _ in 0..OTHERS {
            scope.spawn(|| {
                confine(0);
                while !is_over.load(Ordering::Relaxed) {
                    std::hint::spin_loop();
                }
            });
        }
        let done = with_little_to_do(&rig).and_then(|()| with_too_much_to_do(&rig));
        is_over.store(true, Ordering::Relaxed);
        done
    })
}

/// Have the recorder get no more than its part of the one processor that all the others want.
fn hold_back_the_recorder(rig: &Rig) {
    let recorders = rig.daemon.running("wf-recorder").into_iter();
    recorders.flat_map(threads_of).for_each(confine);
}

/// It is kept waiting all the time, and still it is in time.
fn with_little_to_do(rig: &Rig) -> Result<(), String> {
    const LONG_ENOUGH: Duration = Duration::from_secs(7);
    let clip = rig.file("quiet.mp4");
    let began = record(rig, &clip, &["--region", PART])?;
    hold_back_the_recorder(rig);
    while began.elapsed() < LONG_ENOUGH {
        let problem = recording(rig).and_then(|recording| recording.problem);
        check!(problem.is_none(), "all is well, and it says {problem:?}");
        pause(100);
    }
    stop(rig)?;
    saved(rig, &clip)?;
    let said = rig.daemon.log_text();
    check!(
        !said.contains("keep up"),
        "all is well, and it says: {said}"
    );
    Ok(())
}

/// Pictures are left out then.
fn with_too_much_to_do(rig: &Rig) -> Result<(), String> {
    const LONG_ENOUGH: Duration = Duration::from_secs(20);
    let screen = rig.screen(0);
    let clip = rig.file("noisy.mp4");
    let began = record(rig, &clip, &["--screen", &screen.name])?;
    hold_back_the_recorder(rig);
    let mut problem = None;
    while problem.is_none() && began.elapsed() < LONG_ENOUGH {
        let _window = Window::showing("noise", (screen.w, screen.h), noise);
        pause(10);
        problem = recording(rig).and_then(|recording| recording.problem);
    }
    let problem = problem.ok_or("nobody was told that it falls behind")?;
    check!(problem.contains("could not keep up"), "it says: {problem}");
    stop(rig)?;
    saved(rig, &clip)?;
    let told = || rig.daemon.log_text().contains("could not keep up");
    check!(
        wait_until(PATIENCE, told),
        "nobody was told what came of it: {}",
        rig.daemon.log_text()
    );
    Ok(())
}

/// Where the real program called `name` is.
pub(super) fn found(name: &str) -> Result<String, String> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|folder| folder.join(name))
        .find(|program| program.exists())
        .map(|program| program.to_string_lossy().into_owned())
        .ok_or_else(|| format!("{name} is not installed"))
}

fn that_cannot_be_turned(binary: &Path, home: &Home) -> Result<(), String> {
    let ffmpeg = found("ffmpeg")?;
    let fake = format!(
        r#"case "$*" in *faststart*) echo "no room for it" >&2; exit 1 ;; esac
exec {ffmpeg} "$@""#
    );
    let cli = Cli::new(binary, home).with_fake("ffmpeg", &fake);
    let rig = Rig::of(home, Daemon::start(cli, QUIET));
    let clip = rig.file("clip.mp4");
    record(&rig, &clip, &["--region", PART])?;
    pause(500);
    let out = rig.daemon.cli(&["record", "--stop"]);
    let is_told = |by: &str| by.contains("no room for it") && by.contains("clip.mkv");
    check!(
        !out.status.success() && is_told(&complaint(&out)),
        "record --stop: {}",
        complaint(&out)
    );
    let kept = saved(&rig, &rig.file("clip.mkv"))?;
    check!(kept.size == (640, 480), "it is {kept:?}");
    check!(!clip.exists(), "there is an empty file as well");
    check!(
        wait_until(PATIENCE, || is_told(&rig.daemon.log_text())),
        "nobody else was told: {}",
        rig.daemon.log_text()
    );
    Ok(())
}

fn left_by_a_crash(binary: &Path, home: &Home) -> Result<(), String> {
    let _sound = SoundServer::start()?;
    let mut rig = Rig::new(binary, home, "");
    left_by(&mut rig, "alone.mp4", |rig, _| rig.daemon.kill())?;
    // The recorders are killed along with it when the computer runs out of memory, or when a
    // session ends that does not wait for anyone.
    left_by(&mut rig, "together.mp4", |rig, recorders| {
        send(recorders, Signal::STOP);
        rig.daemon.kill();
        send(recorders, Signal::KILL);
    })
}

fn send(programs: &[u32], signal: Signal) {
    let programs = programs.iter().map(|pid| *pid as i32);
    for program in programs.filter_map(Pid::from_raw) {
        let _ = kill_process(program, signal);
    }
}

/// What is there of a recording after Veil and its recorders were ended by `end`.
fn left_by(rig: &mut Rig, name: &str, end: impl Fn(&mut Rig, &[u32])) -> Result<(), String> {
    let clip = rig.file(name);
    let began = record(rig, &clip, &["--region", PART])?;
    pause(2 * A_WHILE);
    let programs = [
        rig.daemon.running("wf-recorder"),
        rig.daemon.running("ffmpeg"),
    ]
    .concat();
    check!(programs.len() == 2, "it runs {programs:?}");
    let seconds = began.elapsed().as_secs_f64();
    end(rig, &programs);
    let is_running = |pid: &u32| {
        std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .is_ok_and(|stat| !stat.contains(") Z "))
    };
    // Even if nothing on the screen wakes them up.
    let ended = wait_until(PATIENCE, || {
        rig.me.sweep(20);
        !programs.iter().any(is_running)
    });
    check!(ended, "they went on without Veil");
    rig.daemon.begin();
    let clip = saved(rig, &clip)?;
    check!(
        clip.seconds > seconds - 1.5 && clip.has_sound,
        "after {seconds} s what was left of {name} is {clip:?}"
    );
    let told = || {
        let said = rig.daemon.log_text();
        said.contains(&format!("{name}: it ended by itself: Veil was closed"))
    };
    check!(
        wait_until(PATIENCE, told),
        "nobody was told: {}",
        rig.daemon.log_text()
    );
    let copied = clipboard_text(Duration::ZERO);
    check!(
        copied.is_none(),
        "it took the clipboard long afterwards: {copied:?}"
    );
    Ok(())
}

/// Turning a long recording into its file takes a while, and nobody has to wait for that before
/// leaving.
fn when_told_to_end(binary: &Path, home: &Home) -> Result<(), String> {
    let ffmpeg = found("ffmpeg")?;
    let fake = format!(
        r#"case "$*" in *paletteuse*) sleep 2 ;; esac
exec {ffmpeg} "$@""#
    );
    let cli = Cli::new(binary, home).with_fake("ffmpeg", &fake);
    let mut rig = Rig::of(home, Daemon::start(cli, QUIET));
    let clip = rig.file("clip.gif");
    record(&rig, &clip, &["--gif", "--region", PART])?;
    pause(500);
    let ending = rig.daemon.start_cli(&["record", "--stop"]);
    let is_saving = || rig.daemon.report().is_some_and(|report| report.saving);
    check!(
        wait_until(PATIENCE, is_saving),
        "it does not say that it is still at it"
    );
    rig.daemon.terminate();
    let status = rig
        .daemon
        .wait_exit(SAVED_WITHIN)
        .ok_or("the daemon did not end")?;
    check!(
        status.success(),
        "the daemon ended with {status}: {}",
        rig.daemon.log_text()
    );
    let out = ending.finish(PATIENCE);
    check!(out.status.success(), "record --stop: {}", complaint(&out));
    let clip = Clip::open(&clip)?;
    check!(clip.size == (640, 480), "it is {clip:?}");
    Ok(())
}

/// A clip that is different at every moment, with sound, as Veil records them.
fn sample(clip: &Path, seconds: u32) -> Result<(), String> {
    output(
        Command::new("ffmpeg")
            .args(["-v", "error", "-f", "lavfi", "-i"])
            .arg(format!("testsrc2=s=640x480:r=25:d={seconds}"))
            .args(["-f", "lavfi", "-i"])
            .arg(format!("sine=d={seconds}"))
            .args(["-c:v", "libx264", "-preset", "veryfast", "-crf", "18"])
            .args(["-bf", "0", "-g", "50", "-pix_fmt", "yuv420p", "-c:a", "aac"])
            .arg(clip),
    )
    .map(drop)
}

/// Whether there is a window of this name.
fn is_open(name: &str) -> bool {
    fn look(node: &serde_json::Value, name: &str) -> bool {
        let kinds = ["nodes", "floating_nodes"];
        let inside = kinds.iter().filter_map(|kind| node[kind].as_array());
        node["name"] == name || inside.flatten().any(|node| look(node, name))
    }
    look(&swaymsg_json("get_tree"), name)
}

/// Open the trimmer on `clip` and wait until it has seen all there is to see of it.
fn trimmer(rig: &Rig, clip: &Path) -> Result<Started, String> {
    let mut trimmer = rig.daemon.start_cli(&["trim", &clip.to_string_lossy()]);
    let name = clip.file_name().unwrap_or_default().to_string_lossy();
    if !wait_until(PATIENCE, || is_open(&name)) {
        let out = trimmer.finish(Duration::ZERO);
        return Err(format!("it did not open: {}", complaint(&out)));
    }
    let is_at_rest = || {
        let before = cpu_ticks_of(trimmer.pid());
        pause(300);
        readers(clip) == 0 && cpu_ticks_of(trimmer.pid()) <= before + 1
    };
    check!(wait_until(PATIENCE, is_at_rest), "it never comes to rest");
    check!(trimmer.is_running(), "it has gone");
    Ok(trimmer)
}

/// How many programs of ffmpeg have `clip` open.
fn readers(clip: &Path) -> usize {
    let clip = clip.to_string_lossy();
    let processes = std::fs::read_dir("/proc").into_iter().flatten().flatten();
    let lines = processes.filter_map(|process| std::fs::read(process.path().join("cmdline")).ok());
    lines
        .map(|line| String::from_utf8_lossy(&line).into_owned())
        .filter(|line| line.starts_with("ff") && line.contains(&*clip))
        .count()
}

fn a_clip_is_cut(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::alone(binary, home);
    let source = rig.file("clip.mp4");
    sample(&source, 4)?;
    let source_was = std::fs::read(&source).map_err(|err| err.to_string())?;
    let trimmer = trimmer(&rig, &source)?;
    // Ten pictures at a time, to 1.6 s and on to 2.8 s.
    let mut go_on = |times: u32, key: u32| {
        for _ in 0..times {
            rig.me.chord(SHIFT, key::RIGHT);
            pause(30);
        }
        rig.me.tap(key);
        pause(30);
    };
    go_on(4, key::I);
    go_on(3, key::O);
    rig.me.tap(key::ENTER);
    let made = rig.file("clip-trimmed.mp4");
    let is_made = || std::fs::metadata(&made).is_ok_and(|file| file.len() > 0);
    check!(wait_until(SAVED_WITHIN, is_made), "nothing was saved");
    let (made, source) = (Clip::open(&made)?, Clip::open(&source)?);
    check!(
        made.size == (640, 480) && made.has_sound && (made.seconds - 1.2).abs() < 0.03,
        "it is {made:?}"
    );
    look_alike(&made.picture(0.0)?, &source.picture(1.6)?)?;
    look_alike(&made.picture(1.12)?, &source.picture(2.72)?)?;
    let is_the_same = std::fs::read(&source.path).is_ok_and(|now| now == source_was);
    check!(is_the_same, "the clip was changed");

    rig.me.tap(key::ESC);
    let out = trimmer.finish(PATIENCE);
    check!(out.status.success(), "it ended badly: {}", complaint(&out));
    Ok(())
}

/// By the desktop while it plays, and by whoever ends the session.
fn closed_in_the_middle(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::alone(binary, home);
    let clip = rig.file("clip.mp4");
    sample(&clip, 20)?;
    for by_the_desktop in [true, false] {
        let trimmer = trimmer(&rig, &clip)?;
        rig.me.tap(key::SPACE);
        check!(
            wait_until(PATIENCE, || readers(&clip) == 1),
            "it does not play"
        );
        pause(500);
        if by_the_desktop {
            swaymsg("[title=\"clip.mp4\"] kill");
        } else {
            send(&[trimmer.pid()], Signal::TERM);
        }
        let out = trimmer.finish(PATIENCE);
        check!(out.status.success(), "it ended badly: {}", complaint(&out));
        check!(
            wait_until(PATIENCE, || readers(&clip) == 0),
            "something still reads the clip"
        );
    }
    Ok(())
}

/// In the dialog of the desktop, by whoever began without a clip.
fn opens_what_is_chosen(binary: &Path, home: &Home) -> Result<(), String> {
    let portal = Portal::open(home);
    let cli = portal.on_it(Cli::new(binary, home));
    let mut rig = Rig::of(home, Daemon::none(cli, ""));
    let name = "à moi, 100 %.mp4";
    let clip = rig.file(name);
    sample(&clip, 1)?;
    let trimmer = rig.daemon.start_cli(&["trim"]);
    check!(
        wait_until(PATIENCE, || is_open("Veil Trimmer")),
        "there is no window"
    );
    rig.me.chord(CTRL, key::O);
    portal.choose(&portal.asked()?, &clip, "Videos and GIFs");
    check!(wait_until(PATIENCE, || is_open(name)), "it did not open");
    rig.me.tap(key::ESC);
    let out = trimmer.finish(PATIENCE);
    check!(out.status.success(), "it ended badly: {}", complaint(&out));
    Ok(())
}

/// Before anyone scrolls there is nothing to do but wait.
fn over_a_still_page(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let page = rig.file("page.png");
    let out = rig.daemon.cli(&["scroll", "-o", &page.to_string_lossy()]);
    check!(out.status.success(), "scroll: {}", complaint(&out));
    pause(1000);
    let before = rig.daemon.cpu_ticks();
    pause(5000);
    let used = rig.daemon.cpu_ticks() - before;
    check!(used < 25, "it used {used} ticks in 5 s");
    let out = rig.daemon.cli(&["scroll", "--cancel"]);
    check!(out.status.success(), "scroll --cancel: {}", complaint(&out));
    check!(rig.wait_clear(), "something is still on the screens");
    Ok(())
}
