#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]
// They end Veil when nobody reads them any more. `say!` and `complain!` do not.
#![cfg_attr(not(test), deny(clippy::print_stdout, clippy::print_stderr))]

mod autostart;
mod clipboard;
mod daemon;
mod fixture;
mod last_region;
mod last_tools;
mod overlay;
mod picture;
mod pin;
mod record_hud;
mod settings;
mod setup;
mod startup;
mod theme;
mod toast;
mod trim;
#[cfg(target_os = "linux")]
mod warm_up;
mod wheel;

use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::thread;
use std::time::{Duration, Instant, UNIX_EPOCH};

use clap::{Args, Parser, Subcommand, ValueEnum};
use rune::{App, AppSpec};
use veil_core::{LogicalRect, OnRelease, PhysicalRect};
use veil_ipc::{
    CaptureRequest, CaptureTarget, IpcError, RecordRequest, RecordTarget, Request, Response,
    Server, StatusReport,
};
use veil_platform::console;
use veil_platform::private_file::PrivateFile;

pub const APP_ID: &str = "dev.fabrials.veil";

#[derive(Parser)]
#[command(
    name = "veil",
    version,
    about = "Freeze-first native screenshot and in-place annotation tool in Rust + Rune"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Stay resident, so that captures open at once (tray icon, shortcuts, `veil` commands).
    Daemon,
    /// Capture a region chosen on the frozen screens, or a screen, a window or the last region.
    Capture(CaptureArgs),
    /// Float an image over everything else.
    Pin {
        /// PNG, WebP or JPEG file, or `-` for the standard input. The clipboard when left out.
        path: Option<PathBuf>,
        /// Pin the image in the clipboard.
        #[arg(long, conflicts_with = "path")]
        clipboard: bool,
        /// Close every pin.
        #[arg(long, conflicts_with_all = ["path", "clipboard"])]
        close_all: bool,
        /// Let the pointer reach the click-through pins again.
        #[arg(long, conflicts_with_all = ["path", "clipboard", "close_all"])]
        restore: bool,
    },
    /// Annotate an image.
    Edit {
        /// Image file, or `-` for the standard input. The clipboard when left out.
        path: Option<PathBuf>,
    },
    /// Record the screen in use, another one or a part of one. The same again stops it, waits for
    /// the file and prints where it is.
    Record(RecordArgs),
    /// Stitch the screen in use into one tall image while it scrolls. The same again finishes it,
    /// and waits until the picture is where it goes.
    Scroll {
        /// File to write (.png, .webp or .jpg). The clipboard when left out.
        #[arg(short, long, value_name = "FILE")]
        output: Option<PathBuf>,
        /// Throw away the one under way.
        #[arg(long, conflicts_with = "output")]
        cancel: bool,
    },
    /// Cut a video or a GIF.
    Trim {
        /// The clip, of any kind that ffmpeg reads. Without it the window asks for one.
        path: Option<PathBuf>,
    },
    /// Open the settings.
    Settings,
    /// Start Veil with the session and give the compositor its shortcuts.
    Setup {
        /// Compositor to set up: auto, hyprland, sway, niri or kde.
        #[arg(long)]
        compositor: Option<String>,
        /// Only print what would be written.
        #[arg(long)]
        dry_run: bool,
        /// Take back what `veil setup` did.
        #[arg(long)]
        uninstall: bool,
    },
    /// Show what the daemon is doing.
    Status {
        /// Print it as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Stop the daemon.
    Stop,
    /// Have the graphics driver compile all that Veil draws with, and keep it for later.
    #[cfg(target_os = "linux")]
    #[command(name = warm_up::COMMAND, hide = true)]
    WarmUp,
}

#[derive(Clone, Copy, ValueEnum)]
enum Audio {
    #[value(aliases = ["mute", "off"])]
    None,
    #[value(aliases = ["sys", "desktop"])]
    System,
    #[value(alias = "input")]
    Mic,
    #[value(alias = "all")]
    Both,
}

impl Audio {
    fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::System => "system",
            Self::Mic => "mic",
            Self::Both => "both",
        }
    }
}

#[derive(Args, Default)]
struct CaptureArgs {
    /// Capture the screen in use.
    #[arg(long, group = "target")]
    screen: bool,
    /// Capture the active window: what can be seen of it on the screen that shows most of it.
    #[arg(long, group = "target")]
    window: bool,
    /// Capture the same region as last time.
    #[arg(long, group = "target")]
    last: bool,
    /// Copy it as soon as it is chosen, and wait until it is.
    #[arg(long, group = "then")]
    copy: bool,
    /// Save it as soon as it is chosen, wait until it is and print where.
    #[arg(long, group = "then")]
    save: bool,
    /// Annotate it, whatever `capture.on_release` says.
    #[arg(long, group = "then", conflicts_with = "target")]
    edit: bool,
    /// Wait this many seconds first. Asking again begins anew, and the button of the countdown calls
    /// it off.
    #[arg(long, value_name = "SECONDS", default_value_t = 0, value_parser = clap::value_parser!(u64).range(0..=3600))]
    delay: u64,
    /// File to write (.png, .webp or .jpg), or `-` for a PNG on the standard output.
    #[arg(short, long, value_name = "FILE")]
    output: Option<PathBuf>,
    /// Do it in this process even if the daemon is running.
    #[arg(long)]
    oneshot: bool,
}

impl CaptureArgs {
    fn request(&self) -> CaptureRequest {
        let target = if self.screen {
            CaptureTarget::Screen
        } else if self.window {
            CaptureTarget::Window
        } else if self.last {
            CaptureTarget::Last
        } else {
            CaptureTarget::Region
        };
        let on_release = if self.copy {
            Some(OnRelease::Copy)
        } else if self.save {
            Some(OnRelease::Save)
        } else if self.edit {
            Some(OnRelease::Edit)
        } else {
            None
        };
        let stdout = self.output.as_ref().is_some_and(|path| is_dash(path));
        let request = CaptureRequest {
            target,
            delay_ms: self.delay * 1000,
            output_path: self.output.clone().filter(|_| !stdout).map(absolute),
            stdout,
            on_release,
            ..CaptureRequest::default()
        };
        CaptureRequest {
            wait: request.wants_result(),
            ..request
        }
    }
}

#[derive(Args, Default)]
struct RecordArgs {
    /// Make an animated GIF instead of an MP4.
    #[arg(long)]
    gif: bool,
    /// Sound to record. The configured one when left out.
    #[arg(long)]
    audio: Option<Audio>,
    /// Frames per second.
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..=240))]
    fps: Option<u32>,
    /// File to write, .mp4 or .gif.
    #[arg(short, long, value_name = "FILE")]
    output: Option<PathBuf>,
    /// Record this part of the desktop, in points. What `slurp` prints will do.
    #[arg(long, value_name = "X,Y,WxH", group = "place", allow_hyphen_values = true, value_parser = region)]
    region: Option<LogicalRect>,
    /// Record the same region as last time.
    #[arg(long, group = "place")]
    last: bool,
    /// Record the screen with this name, such as DP-1.
    #[arg(long, value_name = "NAME", group = "place")]
    screen: Option<String>,
    /// Count down this many seconds first. The configured ones when left out.
    #[arg(long, value_name = "SECONDS", value_parser = clap::value_parser!(u64).range(0..=3600))]
    delay: Option<u64>,
    /// Stop, wait for the file and print where it is. An error when nothing is being recorded.
    #[arg(long, exclusive = true)]
    stop: bool,
}

impl RecordArgs {
    fn request(self) -> Request {
        if self.stop {
            return Request::StopRecord;
        }
        let target = if let Some(region) = self.region {
            RecordTarget::Region(region)
        } else if let Some(name) = self.screen {
            RecordTarget::Named(name)
        } else if self.last {
            RecordTarget::Last
        } else {
            RecordTarget::Screen
        };
        Request::Record(RecordRequest {
            kind: if self.gif { "gif" } else { "video" }.into(),
            audio: self.audio.map(|audio| audio.name().into()),
            fps: self.fps,
            output_path: self.output.map(absolute),
            target,
            delay_ms: self.delay.map(|seconds| seconds * 1000),
            ..RecordRequest::default()
        })
    }
}

/// `X,Y,WxH`, or `X,Y WxH` as `slurp` has it.
fn region(text: &str) -> Result<LogicalRect, String> {
    let parts: Vec<_> = text.trim().split([',', ' ', 'x']).collect();
    let rect = match parts[..] {
        [x, y, width, height] => (|| {
            Some(LogicalRect {
                x: x.parse().ok()?,
                y: y.parse().ok()?,
                width: width.parse().ok().filter(|width| *width > 0)?,
                height: height.parse().ok().filter(|height| *height > 0)?,
            })
        })(),
        _ => None,
    };
    rect.ok_or_else(|| "a region is written like 100,50,640x480".into())
}

fn is_dash(path: &Path) -> bool {
    path.as_os_str() == "-"
}

/// Whether what is at `path` comes from another program, and only to this process: the standard
/// input, or what a shell makes of `<(…)`.
fn comes_in(path: &Path) -> bool {
    let is_no_file = |about: std::fs::Metadata| !about.is_file() && !about.is_dir();
    is_dash(path) || path.metadata().is_ok_and(is_no_file)
}

/// All that comes in through `path`, in a file that the daemon can read as well.
fn bring_in(path: &Path) -> io::Result<PrivateFile> {
    /// More than any image Veil opens. Somebody may send what never ends.
    const MOST: u64 = 1 << 30;
    let mut bytes = Vec::new();
    if is_dash(path) {
        io::stdin().take(MOST).read_to_end(&mut bytes)?;
    } else {
        File::open(path)?.take(MOST).read_to_end(&mut bytes)?;
    }
    PrivateFile::new("image from a pipe", &bytes)
}

/// Do what `request` makes of the image at `path`.
fn with_image(path: PathBuf, request: impl Fn(PathBuf) -> Request) -> Result<(), String> {
    if !comes_in(&path) {
        return ask_or_do(request(absolute(path)));
    }
    let failed = |err| format!("could not read {}: {err}", path.display());
    let file = bring_in(&path).map_err(failed)?;
    ask_or_do(request(file.path().to_path_buf()))
}

/// The daemon runs somewhere else, so a path has to mean the same there.
fn absolute(path: PathBuf) -> PathBuf {
    std::path::absolute(&path).unwrap_or(path)
}

fn run_headless_snap() {
    let args: Vec<String> = std::env::args().collect();
    let mode = args.get(1).map(String::as_str);
    let res = match mode {
        Some("settings") => {
            let spec = AppSpec {
                scenes: fixture::SETTINGS_SCENES,
                fonts: theme::FONTS,
                families: theme::FAMILIES,
                on_key: Some(settings::on_key),
                ..AppSpec::new(
                    "Veil Settings",
                    settings::SETTINGS_SIZE,
                    settings::SettingsState::default,
                    settings::view,
                )
            };
            App::new(spec).try_run()
        }
        Some("pin") => {
            let spec = AppSpec {
                scenes: fixture::PIN_SCENES,
                fonts: theme::FONTS,
                families: theme::FAMILIES,
                on_key: Some(pin::on_key),
                ..AppSpec::new(
                    "Veil Pin",
                    (480.0 + 2.0 * pin::AROUND, 300.0 + 2.0 * pin::AROUND),
                    pin::PinState::default,
                    pin::view,
                )
            };
            App::new(spec).try_run()
        }
        Some("toast") => {
            let spec = AppSpec {
                scenes: fixture::TOAST_SCENES,
                fonts: theme::FONTS,
                families: theme::FAMILIES,
                ..AppSpec::new(
                    "Veil Toast",
                    toast::TOAST_SIZE,
                    toast::ToastState::default,
                    toast::view,
                )
            };
            App::new(spec).fit_content_height().try_run()
        }
        Some("hud") => {
            let spec = AppSpec {
                scenes: fixture::HUD_SCENES,
                fonts: theme::FONTS,
                families: theme::FAMILIES,
                on_key: Some(record_hud::on_key),
                ..AppSpec::new(
                    "Veil Bar",
                    record_hud::HUD_SIZE,
                    record_hud::HudState::default,
                    record_hud::view,
                )
            };
            App::new(spec).try_run()
        }
        Some("trim") => {
            let spec = AppSpec {
                scenes: fixture::TRIM_SCENES,
                ..trim::spec()
            };
            App::new(spec).try_run()
        }
        _ => {
            let spec = AppSpec {
                scenes: fixture::SCENES,
                fonts: theme::FONTS,
                families: theme::FAMILIES,
                on_key: Some(overlay::on_key),
                ..AppSpec::new(
                    "Veil",
                    fixture::VIEWPORT,
                    fixture::idle_select,
                    overlay::view,
                )
            };
            App::new(spec).try_run()
        }
    };
    if let Err(err) = res {
        veil_platform::complain!("{err}");
        std::process::exit(1);
    }
}

fn prepare_ui() {
    startup::prepare();
    // Nothing on screen goes away because a terminal is closed.
    veil_platform::leave_console();
    rune::set_app_id(APP_ID);
}

/// Quick things are answered at once, and what takes longer says so.
const PATIENCE: Duration = Duration::from_secs(5);
/// What a capture may take from the moment it is due until it is where it goes.
const CAPTURE_PATIENCE: Duration = Duration::from_secs(20);
/// Someone choosing a region may leave for a while, and a long recording takes as long to be a GIF.
/// A daemon that ends in the meantime says so.
const LONG_PATIENCE: Duration = Duration::from_secs(24 * 3600);
/// What the daemon may take to end, since it finishes its recording first.
const ENDING_PATIENCE: Duration = Duration::from_secs(50);
/// Another process that is starting or closing is given these many chances to be done with it.
const TRIES: usize = 30;
const BETWEEN_TRIES: Duration = Duration::from_millis(100);

fn send(request: &Request, patience: Duration) -> Result<Response, IpcError> {
    veil_ipc::send(&veil_ipc::socket_path(), request, patience)
}

/// Ask the daemon and tell what it answers.
fn ask(request: &Request, patience: Duration) -> Result<Result<(), String>, IpcError> {
    match send(request, patience)? {
        // It is as good as gone, or there for something else, and nothing was done.
        Response::Closing | Response::Declined => Err(IpcError::NotRunning),
        answer => Ok(tell(answer, request)),
    }
}

/// Tell whoever ran this command what came of `request`.
fn tell(answer: Response, request: &Request) -> Result<(), String> {
    match answer {
        Response::Error { message } => return Err(message),
        Response::Saved { path } => veil_platform::say!("{}", path.display()),
        Response::Cancelled if request.wants_result() => return Err("cancelled".into()),
        _ => {}
    }
    Ok(())
}

/// Ask the daemon, which has to be there.
fn ask_daemon(request: &Request) -> Result<(), String> {
    ask(request, patience_for(request)).unwrap_or_else(|err| Err(err.to_string()))
}

/// End the daemon, and wait until it has.
fn stop() -> Result<(), String> {
    let told = who_answers();
    ask_daemon(&Request::Shutdown)?;
    let path = veil_ipc::socket_path();
    let asked = Instant::now();
    while veil_ipc::is_held(&path) {
        // Another one that waited for its place may have it by now.
        if told.is_some() && who_answers().is_some_and(|other| Some(other) != told) {
            break;
        }
        if asked.elapsed() > ENDING_PATIENCE {
            return Err("the Veil daemon is still finishing what it was doing".into());
        }
        thread::sleep(BETWEEN_TRIES);
    }
    Ok(())
}

/// The number of the process that answers the commands now.
fn who_answers() -> Option<u32> {
    match send(&Request::Status, PATIENCE) {
        Ok(Response::Status(report)) => Some(report.pid),
        _ => None,
    }
}

/// How long `request` may take to be answered.
fn patience_for(request: &Request) -> Duration {
    match request {
        Request::Capture(request) => {
            let chooses = request.wait && request.target == CaptureTarget::Region;
            let patience = if chooses {
                LONG_PATIENCE
            } else {
                CAPTURE_PATIENCE
            };
            patience + Duration::from_millis(request.delay_ms)
        }
        // They may be about the one under way, and are answered when its file is there.
        Request::Record(_) | Request::StopRecord | Request::ScrollCapture { cancel: false, .. } => {
            LONG_PATIENCE
        }
        _ => PATIENCE,
    }
}

/// Ask the daemon, or do it in this process when there is none.
fn ask_or_do(request: Request) -> Result<(), String> {
    let patience = patience_for(&request);
    for _ in 0..TRIES {
        match send(&request, patience) {
            Ok(Response::Declined) => break,
            Ok(Response::Closing) | Err(IpcError::NotRunning) => {}
            Err(err) => return Err(err.to_string()),
            Ok(answer) => return tell(answer, &request),
        }
        match Server::bind(&veil_ipc::socket_path()) {
            // Another one got there a moment before, and will answer.
            Err(IpcError::AlreadyRunning(_)) => thread::sleep(BETWEEN_TRIES),
            // Not being found by the others is no reason not to do it.
            server => {
                prepare_ui();
                return daemon::run_once(request, server.ok());
            }
        }
    }
    // Nobody could end these from here on, or they were to end what the other one is still doing.
    if matches!(request, Request::Record(_) | Request::ScrollCapture { .. }) {
        return Err("another Veil is starting or closing, and does not finish".into());
    }
    prepare_ui();
    daemon::run_once(request, None)
}

fn do_here(request: Request) -> Result<(), String> {
    let server = Server::bind(&veil_ipc::socket_path()).ok();
    prepare_ui();
    daemon::run_once(request, server)
}

/// Have the daemon take `request`, and write what comes out of it to the standard output, which is
/// out of its reach. Quicker than having somebody choose on screens that this process would freeze.
fn have_it_handed_on(request: &CaptureRequest) -> Result<Result<(), String>, IpcError> {
    let place = || {
        let file = PrivateFile::new("picture.png", b"")?;
        // Should this process be ended, the daemon finds out that nobody waits for it any more.
        let held = veil_ipc::hold(file.path())?;
        Ok::<_, io::Error>((file, held))
    };
    let Ok((file, _held)) = place() else {
        // This process can still do it all by itself.
        return Err(IpcError::NotRunning);
    };
    let was_chosen = request.target == CaptureTarget::Region;
    let request = Request::Capture(CaptureRequest {
        stdout: false,
        handed_on: true,
        output_path: Some(file.path().to_path_buf()),
        ..request.clone()
    });
    let problem = match send(&request, patience_for(&request))? {
        Response::Closing | Response::Declined => return Err(IpcError::NotRunning),
        Response::Cancelled => return Ok(Err("cancelled".into())),
        // The picture may be there all the same, when only what was asked for besides went wrong.
        Response::Error { message } => Some(message),
        // A daemon of before says where it wrote what was only for this process.
        Response::Saved { path } if path != file.path() => {
            veil_platform::complain!("saved as {}", path.display());
            None
        }
        _ => None,
    };
    let png = std::fs::read(file.path());
    let png = png.map_err(|err| format!("the daemon left no picture: {err}"));
    let handed_on = png.and_then(|png| {
        if problem.is_some() && png.is_empty() {
            return Ok(());
        }
        daemon::hand_on(&png, was_chosen)
    });
    Ok(match (problem, handed_on) {
        (None, handed_on) => handed_on,
        (Some(problem), Ok(())) => Err(problem),
        (Some(problem), Err(also)) => Err(format!("{problem}. {also}")),
    })
}

fn capture(args: &CaptureArgs) -> Result<(), String> {
    let request = args.request();
    let here = args.oneshot || request.stdout;
    // Whoever pressed a shortcut has no terminal to read in.
    let is_heard = console::is_read();
    let is_told_on_screen = !here && !is_heard && !request.wants_result();
    // Someone has to choose, or to see how long is left, or how it went.
    if request.target == CaptureTarget::Region || request.delay_ms > 0 || is_told_on_screen {
        if request.stdout && !args.oneshot {
            match have_it_handed_on(&request) {
                Err(IpcError::NotRunning) => {}
                Err(err) => return Err(err.to_string()),
                Ok(done) => return done,
            }
        }
        let request = Request::Capture(request);
        return if here {
            do_here(request)
        } else {
            ask_or_do(request)
        };
    }
    if !here {
        match ask(&Request::Capture(request.clone()), CAPTURE_PATIENCE) {
            Err(IpcError::NotRunning) => {}
            Err(err) => return Err(err.to_string()),
            Ok(done) => return done,
        }
    }
    startup::prepare();
    daemon::capture_and_leave(&request).inspect_err(|reason| {
        // It may be a shortcut all the same.
        if !is_heard && request.output_path.is_none() && !request.stdout {
            let _ = veil_platform::notify("Capture failed", reason);
        }
    })
}

/// Be the daemon. A `veil` that is only doing one thing leaves the place to it.
fn stay_resident() -> Result<(), Failure> {
    let path = veil_ipc::socket_path();
    let began = Instant::now();
    let mut unanswered = 0;
    while unanswered < TRIES && began.elapsed() < ENDING_PATIENCE {
        match Server::bind(&path) {
            Ok(server) => {
                prepare_ui();
                #[cfg(target_os = "windows")]
                autostart::stay_found();
                return Ok(daemon::run_resident(server)?);
            }
            Err(IpcError::AlreadyRunning(_)) => {}
            Err(err) => return Err(err.to_string().into()),
        }
        match send(&Request::GiveWay, PATIENCE) {
            Ok(Response::Error { .. }) => break,
            // A daemon that ends leaves once its recording is a file.
            Ok(_) => {}
            Err(_) => unanswered += 1,
        }
        thread::sleep(BETWEEN_TRIES);
    }
    Err(Failure {
        message: IpcError::AlreadyRunning(path).to_string(),
        code: ALREADY_RUNNING,
    })
}

fn status(json: bool) -> Result<(), String> {
    match send(&Request::Status, PATIENCE).map_err(|err| err.to_string())? {
        Response::Status(report) if json => {
            let report = serde_json::to_string_pretty(&report).map_err(|err| err.to_string())?;
            veil_platform::say!("{report}");
        }
        Response::Status(report) => veil_platform::say!("{}", describe(&report).trim_end()),
        other => return Err(format!("unexpected answer: {other:?}")),
    }
    Ok(())
}

fn describe(report: &StatusReport) -> String {
    use std::fmt::Write;

    let doing = match report {
        StatusReport {
            recording: Some(_), ..
        } => "recording",
        StatusReport { saving: true, .. } => "saving a recording",
        StatusReport {
            scrolling: true, ..
        } => "scrolling",
        StatusReport { busy: true, .. } => "capturing",
        _ => "idle",
    };
    let mut text = format!("Veil {} is running ({doing})\n", report.version);
    let mut line = |name: &str, value: String| {
        let _ = writeln!(text, "{name:<14}{value}");
    };
    line("Process", report.pid.to_string());
    line("Up for", in_words(Duration::from_secs(report.uptime_secs)));
    if report.memory_kb > 0 {
        line(
            "Memory",
            format!("{:.1} MB", report.memory_kb as f64 / 1024.0),
        );
    }
    if let Some(recording) = &report.recording {
        let PhysicalRect {
            x,
            y,
            width,
            height,
        } = recording.region;
        let screen = &recording.screen;
        line(
            "Recording",
            format!("{width} × {height} at {x}, {y} on {screen}"),
        );
        let since = UNIX_EPOCH + Duration::from_secs(recording.since);
        line("Recorded", in_words(since.elapsed().unwrap_or_default()));
        line("Goes to", recording.output_path.display().to_string());
        if let Some(problem) = &recording.problem {
            line("Problem", problem.clone());
        }
    }
    if let Some(times) = report.last_capture {
        let screens = if times.screens == 1 {
            "screen"
        } else {
            "screens"
        };
        line(
            "Last capture",
            format!(
                "{} {screens} read in {} ms, shown in {} ms",
                times.screens, times.read_ms, times.shown_ms
            ),
        );
    }
    if report.pins > 0 {
        line("Pins", report.pins.to_string());
    }
    if let Some(path) = &report.last_saved {
        line("Last saved", path.display().to_string());
    }
    for problem in &report.config_problems {
        line("config.toml", problem.clone());
    }
    text
}

fn in_words(time: Duration) -> String {
    let minutes = time.as_secs() / 60;
    let (days, hours) = (minutes / (24 * 60), minutes / 60 % 24);
    match (days, hours, minutes % 60) {
        (0, 0, 0) => format!("{} s", time.as_secs()),
        (0, 0, minutes) => format!("{minutes} min"),
        (0, hours, minutes) => format!("{hours} h {minutes} min"),
        (days, hours, _) => format!("{days} d {hours} h"),
    }
}

/// Why it did not go well, and what the process ends with.
struct Failure {
    message: String,
    code: u8,
}

/// The service is not started again after this one.
const ALREADY_RUNNING: u8 = 75;

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self { message, code: 1 }
    }
}

fn main() -> ExitCode {
    veil_platform::attach_console();
    if rune::is_headless() {
        startup::prepare();
        run_headless_snap();
        return ExitCode::SUCCESS;
    }
    let command = Cli::parse().command;
    match run(command.unwrap_or(Command::Capture(CaptureArgs::default()))) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Failure { message, code }) => {
            veil_platform::attach_console();
            veil_platform::complain!("{message}");
            ExitCode::from(code)
        }
    }
}

fn run(command: Command) -> Result<(), Failure> {
    match command {
        Command::Daemon => return stay_resident(),
        Command::Capture(args) => capture(&args),
        Command::Pin {
            close_all: true, ..
        } => ask_daemon(&Request::CloseAllPins),
        Command::Pin { restore: true, .. } => ask_daemon(&Request::RestorePins),
        Command::Pin {
            path: Some(path), ..
        } => with_image(path, |path| Request::Pin { path }),
        Command::Pin { path: None, .. } => ask_or_do(Request::PinClipboard),
        Command::Edit { path: Some(path) } => {
            with_image(path, |path| Request::Edit { path: Some(path) })
        }
        Command::Edit { path: None } => ask_or_do(Request::Edit { path: None }),
        Command::Record(args) => match args.request() {
            Request::StopRecord => ask_daemon(&Request::StopRecord),
            request => ask_or_do(request),
        },
        Command::Scroll { cancel: true, .. } => ask_daemon(&Request::ScrollCapture {
            output_path: None,
            cancel: true,
            wait: false,
        }),
        Command::Scroll {
            output: Some(path), ..
        } if is_dash(&path) => Err("a page that scrolls goes to a file or to the clipboard".into()),
        Command::Scroll { output, .. } => ask_or_do(Request::ScrollCapture {
            output_path: output.map(absolute),
            cancel: false,
            wait: false,
        }),
        Command::Trim { path } => {
            prepare_ui();
            daemon::open_trimmer(path)
        }
        Command::Settings => match ask(&Request::Settings, PATIENCE) {
            Err(IpcError::NotRunning) => {
                prepare_ui();
                daemon::open_settings()
            }
            Err(err) => Err(err.to_string()),
            Ok(done) => done,
        },
        Command::Setup {
            compositor,
            dry_run,
            uninstall,
        } => setup::run_cli(compositor.as_deref(), dry_run, uninstall),
        Command::Status { json } => status(json),
        Command::Stop => stop(),
        #[cfg(target_os = "linux")]
        Command::WarmUp => warm_up::compile(),
    }
    .map_err(Failure::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn what_another_program_writes_is_there_for_the_daemon() {
        use std::io::Write;
        use std::os::fd::AsRawFd;

        // More than a pipe holds at once.
        let sent: Vec<_> = (0..300_000_u64).map(|at| ((at * at) >> 7) as u8).collect();
        let (reader, mut writer) = io::pipe().unwrap();
        let path = PathBuf::from(format!("/dev/fd/{}", reader.as_raw_fd()));
        assert!(comes_in(&path) && comes_in(Path::new("-")));
        assert!(!comes_in(Path::new("/")) && !comes_in(Path::new("/nowhere/a.png")));
        assert!(!comes_in(&std::env::current_exe().unwrap()));

        let bytes = sent.clone();
        let writing = thread::spawn(move || writer.write_all(&bytes));
        let file = bring_in(&path).unwrap();
        writing.join().unwrap().unwrap();
        assert!(!comes_in(file.path()));
        assert!(std::fs::read(file.path()).unwrap() == sent);
    }

    fn capture_args(words: &[&str]) -> Result<CaptureRequest, clap::Error> {
        let words = ["veil", "capture"].iter().chain(words);
        match Cli::try_parse_from(words)?.command {
            Some(Command::Capture(args)) => Ok(args.request()),
            _ => unreachable!("only captures are parsed here"),
        }
    }

    #[test]
    fn a_capture_goes_where_it_is_told() {
        let request = capture_args(&["--save", "--delay", "3"]).unwrap();
        assert_eq!(request.target, CaptureTarget::Region);
        assert_eq!(request.on_release, Some(OnRelease::Save));
        assert_eq!(request.delay_ms, 3000);

        let request = capture_args(&["--last", "-o", "a.png"]).unwrap();
        assert_eq!(request.target, CaptureTarget::Last);
        assert!(request.output_path.unwrap().is_absolute());

        let request = capture_args(&["-o", "-"]).unwrap();
        assert!(request.stdout && request.output_path.is_none());
    }

    #[test]
    fn a_capture_cannot_be_two_things() {
        assert!(capture_args(&["--screen", "--window"]).is_err());
        assert!(capture_args(&["--copy", "--save"]).is_err());
        assert!(capture_args(&["--screen", "--edit"]).is_err());
        assert!(capture_args(&["--delay", "-1"]).is_err());
    }

    fn record_args(words: &[&str]) -> Result<Request, clap::Error> {
        let words = ["veil", "record"].iter().chain(words);
        match Cli::try_parse_from(words)?.command {
            Some(Command::Record(args)) => Ok(args.request()),
            _ => unreachable!("only recordings are parsed here"),
        }
    }

    #[test]
    fn a_recording_is_of_what_it_is_told() {
        let target = |words: &[&str]| match record_args(words) {
            Ok(Request::Record(request)) => Some(request.target),
            _ => None,
        };
        let region = |x, y, width, height| {
            Some(RecordTarget::Region(LogicalRect {
                x,
                y,
                width,
                height,
            }))
        };
        assert_eq!(target(&[]), Some(RecordTarget::Screen));
        assert_eq!(target(&["--last"]), Some(RecordTarget::Last));
        assert_eq!(
            target(&["--screen", "DP-1"]),
            Some(RecordTarget::Named("DP-1".into()))
        );
        assert_eq!(
            target(&["--region", "10,20,640x480"]),
            region(10, 20, 640, 480)
        );
        assert_eq!(
            target(&["--region", "-1920,0 300x200"]),
            region(-1920, 0, 300, 200)
        );
        for wrong in [
            "10,20,640",
            "10,20,0x480",
            "a,b,cxd",
            "",
            "1,2,3x4x5",
            "1,2,-3x4",
        ] {
            assert_eq!(target(&["--region", wrong]), None, "{wrong:?}");
        }
        assert_eq!(target(&["--last", "--screen", "DP-1"]), None);
        assert_eq!(target(&["--region", "1,2,3x4", "--last"]), None);
    }

    #[test]
    fn a_recording_waits_only_when_told_to() {
        let delay = |words: &[&str]| match record_args(words) {
            Ok(Request::Record(request)) => request.delay_ms,
            _ => panic!("{words:?}"),
        };
        assert_eq!(delay(&[]), None);
        assert_eq!(delay(&["--delay", "0"]), Some(0));
        assert_eq!(delay(&["--delay", "3", "--gif"]), Some(3000));
        assert_eq!(record_args(&["--stop"]).unwrap(), Request::StopRecord);
        assert!(record_args(&["--stop", "--gif"]).is_err());
    }

    #[test]
    fn a_report_leaves_out_what_there_is_not() {
        let report = StatusReport {
            version: "1.2.3".into(),
            pid: 42,
            uptime_secs: 7500,
            ..StatusReport::default()
        };
        let text = describe(&report);
        assert_eq!(
            text,
            "Veil 1.2.3 is running (idle)\nProcess       42\nUp for        2 h 5 min\n"
        );
    }
}
