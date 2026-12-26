//! The programs and the places Veil hands things to, and gets them from.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::process::Command;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

use veil_ipc::{CaptureRequest, CaptureTarget, Request};

use super::everyday::copy_region;
use super::failures::{RECORDER, is_recording};
use super::{Check, settle};
use crate::desk::{ALT, CTRL, NUM_LOCK, SHIFT, key};
use crate::rig::{PATIENCE, Rig, clipboard_png};
use crate::session::{Home, Layouts, close_window, has_window, order, swaymsg_json};
use crate::veil::{Cli, Daemon, complaint, wait_until};

pub const ALL: &[(&str, Check)] = &[
    ("paste-from-a-stuck-program", paste_from_a_stuck_program),
    ("copy-without-wl-copy", copy_without_wl_copy),
    ("leaving-after-a-newer-copy", leaving_after_a_newer_copy),
    ("upload-and-copy-the-link", upload_and_copy_the_link),
    ("upload-called-off", upload_called_off),
    ("upload-that-fails-late", upload_that_fails_late),
    ("upload-beside-another", upload_beside_another),
    (
        "upload-that-fails-in-a-recording",
        upload_that_fails_in_a_recording,
    ),
    ("program-after-a-capture", program_after_a_capture),
    ("program-without-a-daemon", program_without_a_daemon),
    ("text-of-an-old-copy", text_of_an_old_copy),
    (
        "setup-gives-sway-its-shortcuts",
        setup_gives_sway_its_shortcuts,
    ),
    ("settings-with-the-keyboard", settings_with_the_keyboard),
    (
        "keys-pressed-for-the-settings",
        keys_pressed_for_the_settings,
    ),
    ("shortcuts-on-other-keyboards", shortcuts_on_other_keyboards),
    ("screen-right-after-a-region", screen_right_after_a_region),
];

/// What someone copies in another program.
pub(super) fn copy_elsewhere(text: &str) {
    let copied = Command::new("wl-copy").arg(text).status();
    assert!(copied.is_ok_and(|status| status.success()), "wl-copy works");
}

fn copied_text() -> String {
    let out = Command::new("wl-paste").args(["-n", "-t", "text"]).output();
    out.map_or(String::new(), |out| {
        String::from_utf8_lossy(&out.stdout).into_owned()
    })
}

/// Press the button of the notice in the corner of the first screen.
fn press_the_notice(rig: &mut Rig) {
    let screen = rig.screen(0);
    let (x, y) = screen.at(f64::from(screen.w) - 95.0, f64::from(screen.h) - 54.0);
    rig.me.move_to(x, y);
    rig.me.click();
}

/// Whether the process whose number is in the file at `path` is still there.
fn is_running(path: &Path) -> bool {
    let number = fs::read_to_string(path).unwrap_or_default();
    Path::new("/proc").join(number.trim()).exists()
}

/// Stands in for reading what a program that hangs has copied.
const STUCK: &str = r#"case "$*" in
    *list-types*) echo image/png ;;
    *) echo $$ > "$HOME/reading"; exec sleep 60 ;;
esac"#;

fn paste_from_a_stuck_program(binary: &Path, home: &Home) -> Result<(), String> {
    let cli = Cli::new(binary, home).with_fake("wl-paste", STUCK);
    let mut rig = Rig::of(home, Daemon::start(cli, ""));
    let screen = rig.screen(0);
    rig.freeze()?;
    rig.select(&screen, (200.0, 150.0), (700.0, 450.0));
    rig.me.chord(CTRL, key::V);
    let reading = home.join("reading");
    check!(
        wait_until(PATIENCE, || reading.exists()),
        "nothing was read: {}",
        rig.daemon.log_text()
    );
    settle();
    // The first gives the paste up, the others do what they always do.
    rig.me.tap(key::ESC);
    check!(
        wait_until(PATIENCE, || !is_running(&reading)),
        "the program that reads the clipboard was left behind"
    );
    check!(
        rig.daemon.status() == Some(true),
        "giving up the paste closed the overlay"
    );
    rig.escape()?;

    let _ = fs::remove_file(&reading);
    let pin = rig.daemon.start_cli(&["pin", "--clipboard"]);
    check!(
        wait_until(PATIENCE, || reading.exists()),
        "nothing was read to be pinned"
    );
    settle();
    settle();
    check!(
        rig.daemon.status().is_some(),
        "the daemon does not answer while it reads the clipboard"
    );
    press_the_notice(&mut rig);
    let out = pin.finish(Duration::from_secs(1));
    check!(
        out.status.success() && !is_running(&reading),
        "it cannot be given up: {}",
        complaint(&out)
    );

    let pin = rig.daemon.start_cli(&["pin", "--clipboard"]);
    let out = pin.finish(Duration::from_secs(5));
    check!(
        !out.status.success() && complaint(&out).contains("does not answer"),
        "pin --clipboard: {}",
        complaint(&out)
    );
    Ok(())
}

/// Does what `wl-copy` does, and leaves word that it was needed.
const NOTED: &str = r#"echo "$*" >> "$HOME/wl-copy"
PATH=${PATH#*:} exec wl-copy "$@""#;

fn copy_without_wl_copy(binary: &Path, home: &Home) -> Result<(), String> {
    let cli = Cli::new(binary, home).with_fake("wl-copy", NOTED);
    let mut rig = Rig::of(home, Daemon::start(cli, ""));
    let noted = rig.file("wl-copy");
    let screen = rig.screen(0);
    let image = copy_region(&mut rig, &screen, (100, 100), (400, 300))?;
    check!(!noted.exists(), "a program was started just to copy");
    rig.daemon.terminate();
    check!(
        rig.daemon.wait_exit(PATIENCE).is_some(),
        "the daemon did not leave"
    );
    check!(noted.exists(), "nobody keeps what the daemon had copied");
    check!(
        clipboard_png(PATIENCE) == Some(image),
        "the clipboard changed when the daemon left"
    );
    Ok(())
}

fn leaving_after_a_newer_copy(binary: &Path, home: &Home) -> Result<(), String> {
    let cli = Cli::new(binary, home).with_fake("wl-copy", NOTED);
    let mut rig = Rig::of(home, Daemon::start(cli, ""));
    let noted = rig.file("wl-copy");
    let screen = rig.screen(0);
    copy_region(&mut rig, &screen, (100, 100), (400, 300))?;
    copy_elsewhere("newer");
    settle();
    rig.daemon.terminate();
    check!(
        rig.daemon.wait_exit(PATIENCE).is_some(),
        "the daemon did not leave"
    );
    check!(
        !noted.exists() && copied_text() == "newer",
        "an old copy came back: {:?}",
        copied_text()
    );
    Ok(())
}

/// A server that takes images, and leaves it to the scenario to answer each.
struct Uploads {
    config: String,
    asked: Receiver<Uploaded>,
}

/// An image that is here, and whoever sent it waits for the answer.
struct Uploaded {
    image: Vec<u8>,
    sender: TcpStream,
}

impl Uploaded {
    fn answer(mut self, body: &str) {
        let _ = write!(
            self.sender,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
    }
}

impl Uploads {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a free port");
        let place = listener.local_addr().expect("it has an address");
        let (ask, asked) = mpsc::channel();
        thread::spawn(move || {
            for stream in listener.incoming().map_while(Result::ok) {
                let mut stream = BufReader::new(stream);
                let mut length = 0;
                let mut line = String::new();
                while stream.read_line(&mut line).is_ok_and(|read| read > 2) {
                    let line = std::mem::take(&mut line).to_ascii_lowercase();
                    if let Some(told) = line.strip_prefix("content-length:") {
                        length = told.trim().parse().unwrap_or(0);
                    }
                }
                let mut image = vec![0; length];
                let _ = stream.read_exact(&mut image);
                let sender = stream.into_inner();
                if ask.send(Uploaded { image, sender }).is_err() {
                    return;
                }
            }
        });
        Self {
            config: format!(
                "[upload]\nenabled = true\nmethod = \"POST\"\nendpoint = \"http://{place}/up\"\n"
            ),
            asked,
        }
    }

    /// Select a region, upload it, and wait until all of it is here.
    fn take(&self, rig: &mut Rig) -> Result<Uploaded, String> {
        let screen = rig.screen(0);
        check!(rig.wait_idle(), "the capture before this one is still open");
        rig.freeze()?;
        rig.select(&screen, (200.0, 150.0), (700.0, 450.0));
        rig.me.chord(CTRL, key::U);
        let log = |rig: &Rig| rig.daemon.log_text();
        self.asked
            .recv_timeout(PATIENCE)
            .map_err(|_| format!("nothing was uploaded: {}", log(rig)))
    }
}

fn upload_and_copy_the_link(binary: &Path, home: &Home) -> Result<(), String> {
    let server = Uploads::start();
    let mut rig = Rig::new(binary, home, &server.config);
    let uploaded = server.take(&mut rig)?;
    let sent = image::load_from_memory(&uploaded.image).map_err(|err| err.to_string())?;
    check!(
        (sent.width(), sent.height()) == (500, 300),
        "it uploaded an image of {} x {}",
        sent.width(),
        sent.height()
    );
    check!(
        clipboard_png(PATIENCE) == Some(sent.to_rgba8()),
        "the image is not in the clipboard while it is uploaded"
    );
    uploaded.answer(r#"{"url": "https://example.com/a1"}"#);
    check!(
        wait_until(PATIENCE, || copied_text() == "https://example.com/a1"),
        "the link was not copied: {}",
        rig.daemon.log_text()
    );

    let uploaded = server.take(&mut rig)?;
    copy_elsewhere("newer");
    uploaded.answer(r#"{"url": "https://example.com/a2"}"#);
    settle();
    settle();
    check!(
        copied_text() == "newer",
        "a late link replaced a newer copy with {:?}",
        copied_text()
    );
    Ok(())
}

/// The numbers of the programs called `name` that the daemon has started.
fn started(rig: &Rig, name: &str) -> Vec<String> {
    let tasks = fs::read_dir(format!("/proc/{}/task", rig.daemon.pid()));
    let children = tasks.into_iter().flatten().flatten().filter_map(|task| {
        let children = fs::read_to_string(task.path().join("children")).ok()?;
        Some(
            children
                .split_whitespace()
                .map(String::from)
                .collect::<Vec<_>>(),
        )
    });
    let is_it = |number: &String| {
        fs::read_to_string(format!("/proc/{number}/comm")).is_ok_and(|comm| comm.trim() == name)
    };
    children.flatten().filter(is_it).collect()
}

fn upload_called_off(binary: &Path, home: &Home) -> Result<(), String> {
    let server = Uploads::start();
    let mut rig = Rig::new(binary, home, &server.config);
    let _unanswered = server.take(&mut rig)?;
    settle();
    check!(!started(&rig, "curl").is_empty(), "nothing is uploading");
    check!(
        rig.wait_idle(),
        "an upload keeps the next capture from starting"
    );
    press_the_notice(&mut rig);
    check!(
        wait_until(PATIENCE, || started(&rig, "curl").is_empty()),
        "it goes on after it was called off"
    );
    settle();
    check!(
        clipboard_png(PATIENCE).is_some_and(|image| image.dimensions() == (500, 300)),
        "the image is not in the clipboard"
    );
    check!(
        rig.daemon.saved_files().is_empty(),
        "it saved what is in the clipboard"
    );

    let _unanswered = server.take(&mut rig)?;
    copy_elsewhere("newer");
    settle();
    press_the_notice(&mut rig);
    check!(
        wait_until(PATIENCE, || rig.daemon.saved_files().len() == 1),
        "the image is nowhere any more"
    );
    check!(
        copied_text() == "newer",
        "it replaced a newer copy with {:?}",
        copied_text()
    );
    check!(
        !rig.daemon.log_text().contains("Upload failed"),
        "it complains about what was wanted: {}",
        rig.daemon.log_text()
    );
    Ok(())
}

/// What was to be uploaded was copied, too. When something else has been copied since, it is in a
/// file.
fn upload_that_fails_late(binary: &Path, home: &Home) -> Result<(), String> {
    let server = Uploads::start();
    let mut rig = Rig::new(binary, home, &server.config);
    let mut uploaded = server.take(&mut rig)?;
    let sent = std::mem::take(&mut uploaded.image);
    copy_elsewhere("newer");
    settle();
    uploaded.answer("no link in here");
    check!(
        wait_until(PATIENCE, || rig.daemon.log_text().contains("Upload failed")),
        "nobody was told: {}",
        rig.daemon.log_text()
    );
    let saved = rig.daemon.saved_files();
    check!(saved.len() == 1, "what was to be uploaded is in {saved:?}");
    let name = saved[0].file_name().unwrap_or_default().to_string_lossy();
    let log = rig.daemon.log_text();
    check!(log.contains(&*name), "it does not say where: {log}");
    let read = |bytes: &[u8]| image::load_from_memory(bytes).map(|image| image.to_rgba8());
    let kept = fs::read(&saved[0]).map_err(|err| err.to_string())?;
    check!(
        read(&kept).is_ok_and(|kept| read(&sent).is_ok_and(|sent| kept == sent)),
        "it is another picture"
    );
    check!(
        copied_text() == "newer",
        "it replaced a newer copy with {:?}",
        copied_text()
    );
    Ok(())
}

/// What Veil copies for one upload is nothing newer to that upload, whoever else is waiting for the
/// next copy.
fn upload_beside_another(binary: &Path, home: &Home) -> Result<(), String> {
    let server = Uploads::start();
    let mut rig = Rig::new(binary, home, &server.config);
    let first = server.take(&mut rig)?;
    let second = server.take(&mut rig)?;
    second.answer(r#"{"url": "https://example.com/second"}"#);
    check!(
        wait_until(PATIENCE, || copied_text() == "https://example.com/second"),
        "the link was not copied: {}",
        rig.daemon.log_text()
    );
    first.answer(r#"{"url": "https://example.com/first"}"#);
    settle();
    settle();
    check!(
        copied_text() == "https://example.com/second",
        "the link of an older image replaced it with {:?}",
        copied_text()
    );
    Ok(())
}

/// Nothing is told in the middle of a recording of the whole screen. What went wrong meanwhile is
/// told after it, however much else there is to tell.
fn upload_that_fails_in_a_recording(binary: &Path, home: &Home) -> Result<(), String> {
    let server = Uploads::start();
    let cli = Cli::new(binary, home).with_fake("wf-recorder", RECORDER);
    let mut rig = Rig::of(home, Daemon::start(cli, &server.config));
    let screen = rig.screen(0);
    let clip = rig.file("clip.mp4");
    let out = rig.daemon.cli(&["record", "-o", &clip.to_string_lossy()]);
    check!(
        out.status.success() && is_recording(&rig),
        "record: {}",
        complaint(&out)
    );
    server.take(&mut rig)?.answer("no link in here");
    check!(
        wait_until(PATIENCE, || rig.daemon.log_text().contains("Upload failed")),
        "it did not fail: {}",
        rig.daemon.log_text()
    );
    settle();
    check!(
        !rig.tells_a_mistake(&screen),
        "it is told in the middle of the recording"
    );
    copy_region(&mut rig, &screen, (100, 100), (400, 300))?;
    let out = rig.daemon.cli(&["record", "--stop"]);
    check!(out.status.success(), "record --stop: {}", complaint(&out));
    check!(
        wait_until(Duration::from_secs(15), || rig.tells_a_mistake(&screen)),
        "nobody was told"
    );
    Ok(())
}

fn program_after_a_capture(binary: &Path, home: &Home) -> Result<(), String> {
    const CONFIG: &str = r#"[after_capture]
on = ["copy"]
command = ["sh", "-c", """
echo "$VEIL_EVENT $1" > "$HOME/told"
cp "$1" "$HOME/given.png"
echo 'It is at https://example.com/b1'
""", "sh", "{file}"]
"#;
    let mut rig = Rig::new(binary, home, CONFIG);
    let screen = rig.screen(0);
    rig.freeze()?;
    rig.select(&screen, (200.0, 150.0), (700.0, 450.0));
    rig.me.tap(key::ENTER);
    check!(
        wait_until(PATIENCE, || copied_text() == "https://example.com/b1"),
        "its link was not copied: {}",
        rig.daemon.log_text()
    );
    let told = fs::read_to_string(rig.file("told")).unwrap_or_default();
    let (event, file) = told.trim().split_once(' ').unwrap_or_default();
    check!(event == "copy", "it was told of {event:?}");
    check!(
        wait_until(PATIENCE, || !Path::new(file).exists()),
        "what was never saved is still at {file}"
    );
    let given = image::open(rig.file("given.png")).map_err(|err| err.to_string())?;
    check!(
        (given.width(), given.height()) == (500, 300),
        "it got an image of {} x {}",
        given.width(),
        given.height()
    );
    Ok(())
}

/// There is no notice then to find a link in that did not get to the clipboard.
fn program_without_a_daemon(binary: &Path, home: &Home) -> Result<(), String> {
    const CONFIG: &str = r#"[after_capture]
on = ["copy"]
command = "sh -c 'printf newer | wl-copy; sleep 0.5; echo https://example.com/b1'"
"#;
    let daemon = Daemon::none(Cli::new(binary, home), CONFIG);
    let out = daemon.cli(&["capture", "--screen", "--copy"]);
    check!(out.status.success(), "it failed: {}", complaint(&out));
    let text = copied_text();
    check!(
        text == "newer",
        "a newer copy was replaced (link: {}, empty: {}): {}",
        text == "https://example.com/b1",
        text.is_empty(),
        complaint(&out)
    );
    check!(
        complaint(&out).contains("https://example.com/b1"),
        "nobody was told of the link: {}",
        complaint(&out)
    );
    let without_copy = CONFIG.replace("printf newer | wl-copy; sleep 0.5; ", "");
    let daemon = Daemon::none(Cli::new(binary, home), &without_copy);
    let out = daemon.cli(&["capture", "--screen", "--copy"]);
    check!(out.status.success(), "it failed: {}", complaint(&out));
    check!(
        copied_text() == "https://example.com/b1",
        "the link did not replace Veil's own copy: {}",
        complaint(&out)
    );
    Ok(())
}

/// Stands in for reading the text of an image, which takes for ever.
const SLOW_READER: &str = r#"case "$*" in
    *list-langs*) printf 'List of languages\neng\n' ;;
    *) echo $$ > "$HOME/reading"; exec sleep 60 ;;
esac"#;

fn text_of_an_old_copy(binary: &Path, home: &Home) -> Result<(), String> {
    let socket = home.join("ditox.sock");
    let listener = UnixListener::bind(&socket).map_err(|err| err.to_string())?;
    let (tell, told) = mpsc::channel();
    thread::spawn(move || {
        for mut stream in listener.incoming().map_while(Result::ok) {
            let mut asked = Vec::new();
            let _ = stream.read_to_end(&mut asked);
            if !asked.is_empty() {
                let _ = tell.send(asked.len());
            }
        }
    });
    let cli = Cli::new(binary, home)
        .with_fake("tesseract", SLOW_READER)
        .with("DITOX_SOCKET", &socket);
    let mut rig = Rig::of(home, Daemon::start(cli, ""));
    let screen = rig.screen(0);
    copy_region(&mut rig, &screen, (100, 100), (400, 300))?;
    let reading = rig.file("reading");
    check!(
        wait_until(PATIENCE, || reading.exists()),
        "the text in it is not read for Ditox: {}",
        rig.daemon.log_text()
    );
    settle();
    check!(is_running(&reading), "it was left without a reason");
    copy_elsewhere("newer");
    check!(
        wait_until(PATIENCE, || !is_running(&reading)),
        "it goes on reading what nobody has copied any more"
    );
    settle();
    check!(told.try_recv().is_err(), "Ditox was told of an old copy");
    Ok(())
}

const NO_SYSTEMD: &str = "echo 'no systemd in this home' >&2; exit 1";

fn setup_gives_sway_its_shortcuts(binary: &Path, home: &Home) -> Result<(), String> {
    let cli = Cli::new(binary, home).with_fake("systemctl", NO_SYSTEMD);
    let config = "[hotkeys]\ncapture = \"Ctrl+Shift+U\"\n";
    let mut rig = Rig::of(home, Daemon::start(cli, config));
    let version = swaymsg_json("get_version");
    let main = version["loaded_config_file_name"]
        .as_str()
        .unwrap_or_default();
    let main = Path::new(main);
    let whole = fs::read(main).map_err(|err| format!("{}: {err}", main.display()))?;
    let setup = |rig: &Rig, args: &[&str]| {
        let out = rig.daemon.cli(&[&["setup"], args].concat());
        String::from_utf8_lossy(&out.stdout).into_owned() + &complaint(&out)
    };
    let veils = main.with_file_name("veil.conf");

    // Sway makes do with a mistake that its owner has in it, and so does Veil.
    let before = [&whole[..], b"no such command\n"].concat();
    fs::write(main, &before).expect("the configuration can be written");

    let told = setup(&rig, &[]);
    check!(
        told.contains("Sway has the shortcuts of Veil now")
            && told.contains("no systemd in this home"),
        "{told}"
    );
    rig.me.chord(CTRL | SHIFT, key::U);
    check!(
        rig.wait_frozen().is_some(),
        "the shortcut does nothing: {}",
        rig.daemon.log_text()
    );
    rig.escape()?;
    let told = setup(&rig, &[]);
    check!(
        told.contains("Sway has the shortcuts of Veil already"),
        "{told}"
    );

    // A change of the settings reaches the compositor by itself, and a line that somebody has put in
    // Veil's file is not lost.
    let with_more = fs::read_to_string(&veils).unwrap_or_default() + "set $mine 1\n";
    fs::write(&veils, &with_more).expect("Veil's file can be written");
    let config = home.join(".config/veil/config.toml");
    fs::write(&config, "[hotkeys]\ncapture = \"Ctrl+U\"\n").expect("the settings can be written");
    let _ = rig.daemon.report();
    check!(
        wait_until(PATIENCE, || {
            fs::read_to_string(&veils).is_ok_and(|text| text.contains("Control+u exec veil\n"))
        }),
        "the new shortcut was not passed on: {}",
        rig.daemon.log_text()
    );
    let copy = main.with_file_name("veil.conf.veil-backup");
    let kept = fs::read_to_string(&copy).unwrap_or_default();
    check!(kept == with_more, "the copy has {kept:?}");
    fs::remove_file(&copy).expect("it was read just now");
    check!(
        wait_until(PATIENCE, || rig.daemon.log_text().contains(".veil-backup")),
        "it does not say where the line went: {}",
        rig.daemon.log_text()
    );
    settle();
    rig.me.chord(CTRL, key::U);
    check!(rig.wait_frozen().is_some(), "the new shortcut does nothing");
    rig.escape()?;

    let told = setup(&rig, &["--uninstall"]);
    let left = fs::read(main).unwrap_or_default();
    fs::write(main, &whole).expect("the configuration can be written");
    check!(
        told.contains("Sway has no shortcuts of Veil any more")
            && left == before
            && !veils.exists(),
        "{told}"
    );
    rig.me.chord(CTRL, key::U);
    settle();
    check!(
        rig.daemon.status() == Some(false),
        "the shortcut works after it was taken away"
    );
    Ok(())
}

/// What the window of the settings is called.
const SETTINGS: &str = "Veil Settings";

fn settings_with_the_keyboard(binary: &Path, home: &Home) -> Result<(), String> {
    let config = home.join(".config/veil/config.toml");
    let text = "# Mine\n[capture]\nwindow_snap = true # for now\n";
    let mut rig = Rig::new(binary, home, text);
    let is_open = || has_window(SETTINGS);
    // To the sections, down to Capture, past what is done with a region, and to the windows.
    let turn_window_snap = |rig: &mut Rig| {
        let out = rig.daemon.cli(&["settings"]);
        check!(out.status.success(), "{}", complaint(&out));
        check!(wait_until(PATIENCE, is_open), "there is no window");
        settle();
        for code in [key::TAB, key::DOWN, key::TAB, key::TAB, key::SPACE] {
            rig.me.tap(code);
        }
        settle();
        Ok(())
    };

    turn_window_snap(&mut rig)?;
    close_window(SETTINGS);
    settle();
    check!(is_open(), "it closed without a word about the changes");
    let _ = rig.daemon.cli(&["settings"]);
    rig.me.chord(CTRL, key::S);
    check!(
        wait_until(PATIENCE, || !is_open()),
        "it stays open after saving"
    );
    let saved = fs::read_to_string(&config).unwrap_or_default();
    let wanted = text.replace("true", "false");
    check!(saved == wanted, "it saved {saved:?}");

    turn_window_snap(&mut rig)?;
    for _ in 0..2 {
        check!(is_open(), "the first Escape closed it");
        rig.me.tap(key::ESC);
        settle();
    }
    check!(
        wait_until(PATIENCE, || !is_open()),
        "it cannot be left without saving"
    );
    let left = fs::read_to_string(&config).unwrap_or_default();
    check!(left == wanted, "it saved {left:?} nevertheless");
    Ok(())
}

/// The compositor lets go of its own shortcuts for as long as the settings wait for one, and no
/// longer.
fn keys_pressed_for_the_settings(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let mark = home.join("pressed");
    let command = format!("touch {}", mark.display());
    order(
        &format!("bindsym Ctrl+Mod1+l exec {command}"),
        &format!("hl.bind(\"CTRL + ALT + L\", hl.dsp.exec_cmd({command:?}))"),
    );
    // Whether the compositor does something about it.
    let press = |rig: &mut Rig| {
        rig.me.chord(CTRL | ALT, key::L);
        settle();
        fs::remove_file(&mark).is_ok()
    };
    check!(press(&mut rig), "the compositor has no such shortcut");
    have_the_settings_wait_for_keys(&mut rig)?;
    check!(
        !press(&mut rig),
        "the compositor took what the settings waited for"
    );
    check!(press(&mut rig), "the compositor lost its shortcuts");
    save_the_shortcut(&mut rig, "Ctrl+Alt+L")
}

/// Open the settings, and have the shortcut for a region be the next keys that are pressed.
fn have_the_settings_wait_for_keys(rig: &mut Rig) -> Result<(), String> {
    let out = rig.daemon.cli(&["settings"]);
    check!(out.status.success(), "{}", complaint(&out));
    check!(
        wait_until(PATIENCE, || has_window(SETTINGS)),
        "there is no window"
    );
    settle();
    // To the sections, the last of which has the shortcuts, and past the first of them.
    for code in [key::TAB, key::UP, key::TAB, key::TAB, key::TAB, key::SPACE] {
        rig.me.tap(code);
    }
    settle();
    Ok(())
}

/// Save the settings, in which the shortcut for a region is `expected` by now. The compositor gets
/// none from Veil, and the window stays to say so.
fn save_the_shortcut(rig: &mut Rig, expected: &str) -> Result<(), String> {
    rig.me.chord(CTRL, key::S);
    let config = rig.file(".config/veil/config.toml");
    let mut saved = String::new();
    let is_saved = wait_until(PATIENCE, || {
        saved = fs::read_to_string(&config).unwrap_or_default();
        saved.contains(&format!("capture = \"{expected}\""))
    });
    check!(is_saved, "it saved {saved:?} and not {expected}");
    settle();
    check!(
        has_window(SETTINGS),
        "it closes without a word about the compositor"
    );
    close_window(SETTINGS);
    check!(
        wait_until(PATIENCE, || !has_window(SETTINGS)),
        "it cannot be closed after saving"
    );
    Ok(())
}

/// What is pressed for the settings has to be what the compositor is given: xkb has two names for
/// most letters that are not in English, and for the keys of the keypad, and compositors go by one
/// of several layouts.
fn shortcuts_on_other_keyboards(binary: &Path, home: &Home) -> Result<(), String> {
    // Hyprland says in it what it would have to read.
    let hyprlands = home.join(".config/hypr/hyprland.lua");
    fs::create_dir_all(hyprlands.parent().unwrap_or(&hyprlands)).expect("a folder of its own");
    fs::write(&hyprlands, "").expect("the configuration can be written");
    let cli = Cli::new(binary, home).with_fake("systemctl", NO_SYSTEMD);
    let mut rig = Rig::of(home, Daemon::start(cli, ""));
    let mut keypad = None;
    for (layouts, layout, locked, code, expected) in [
        ("cz", 0, 0, key::TWO, "Ctrl+Alt+Ě"),
        ("us", 0, NUM_LOCK, key::KEYPAD_1, "Ctrl+Alt+Numpad1"),
        ("us,ru", 1, 0, key::S, "Ctrl+Alt+S"),
        ("us", 0, 0, key::KEYPAD_1, "Ctrl+Alt+Numpad1"),
    ] {
        let mark = home.join(&format!("pressed-{code}"));
        let _layouts = Layouts::new(layouts);
        rig.me.take_keyboard(layouts, layout, locked);
        have_the_settings_wait_for_keys(&mut rig)?;
        rig.me.chord(CTRL | ALT, code);
        settle();
        save_the_shortcut(&mut rig, expected).map_err(|why| {
            format!("{expected} on {layouts} layout {layout}, locked {locked}: {why}")
        })?;

        let out = rig.daemon.cli(&["setup", "--dry-run"]);
        let told = String::from_utf8_lossy(&out.stdout);
        let mut lines = told.lines().filter_map(|line| line.strip_prefix("+ "));
        let line = lines.find(|line| line.ends_with(" veil") || line.ends_with("(\"veil\"))"));
        let Some(line) = line else {
            return Err(format!("the setup only tells {told}{}", complaint(&out)));
        };
        // The same keys, for something that leaves a mark.
        let marks = format!("touch {}", mark.display());
        let line = line
            .replace("exec veil", &format!("exec {marks}"))
            .replace("(\"veil\")", &format!("(\"{marks}\")"));
        check!(!mark.exists(), "{expected} fired while being recorded");
        if code == key::KEYPAD_1
            && let Some(bound) = keypad.as_ref()
        {
            check!(&line == bound, "Num Lock changed {bound} into {line}");
        } else {
            order(&line, &line);
            if code == key::KEYPAD_1 {
                keypad = Some(line.clone());
            }
        }
        rig.me.chord(CTRL | ALT, code);
        settle();
        check!(
            fs::remove_file(&mark).is_ok(),
            "nothing comes of it on a keyboard for {layouts}: {line}"
        );
    }
    Ok(())
}

/// What was chosen is on its way before the frozen screens are gone, and whoever waited for it may
/// ask for the next capture at once.
fn screen_right_after_a_region(binary: &Path, home: &Home) -> Result<(), String> {
    let mut rig = Rig::new(binary, home, "");
    let screen = rig.screen(0);
    let path = rig.file("screen.png");
    let take = |daemon: &Daemon| {
        let _ = fs::remove_file(&path);
        daemon.send(&Request::Capture(CaptureRequest {
            target: CaptureTarget::Screen,
            output_path: Some(path.clone()),
            ..CaptureRequest::default()
        }));
        fs::read(&path).unwrap_or_default()
    };
    let alone = take(&rig.daemon);
    check!(!alone.is_empty(), "the screen was not saved");
    for time in 1..=10 {
        rig.freeze()?;
        rig.select(&screen, (100.0, 100.0), (600.0, 400.0));
        rig.me.tap(key::ENTER);
        let is_decided = || {
            let report = rig.daemon.report();
            report.is_some_and(|report| !report.choosing)
        };
        check!(
            wait_until(PATIENCE, is_decided),
            "Enter did not copy the region"
        );
        check!(
            take(&rig.daemon) == alone,
            "something of Veil is in the capture after region {time}"
        );
        check!(rig.wait_idle(), "the capture stays open");
    }
    Ok(())
}
