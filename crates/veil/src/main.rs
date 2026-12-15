mod daemon;
mod fixture;
mod overlay;
mod overlay_panels;
mod pin;
mod record_hud;
mod settings;
mod setup;
mod startup;
mod theme;
mod toast;
mod trim;

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use clap::{Parser, Subcommand};
use rune::{App, AppSpec};
use veil_core::Config;
use veil_ipc::{CaptureRequest, CaptureTarget, RecordRequest, Request, Response};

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
    /// Run resident daemon (tray + IPC socket + 0-VRAM hidden Rune overlays).
    Daemon,
    /// Capture screen, window, last region, or interactive region.
    Capture {
        /// Capture the focused monitor immediately.
        #[arg(long, conflicts_with_all = ["window", "last"])]
        screen: bool,
        /// Capture the active window immediately.
        #[arg(long, conflicts_with_all = ["screen", "last"])]
        window: bool,
        /// Repeat the last captured region immediately without opening the overlay.
        #[arg(long, conflicts_with_all = ["screen", "window"])]
        last: bool,
        /// Delay in seconds before freezing the screen.
        #[arg(long, default_value_t = 0)]
        delay: u64,
        /// Output file path, or `-` to write PNG bytes to stdout.
        #[arg(short, long)]
        output: Option<String>,
        /// Run standalone without waking a running daemon.
        #[arg(long)]
        oneshot: bool,
    },
    /// Open an image from disk, stdin (`-`), or clipboard (`--clipboard`) as a floating pin.
    Pin {
        /// Path to PNG/WebP/JPEG file, or `-` for stdin.
        path: Option<PathBuf>,
        /// Pin the current PNG image from the system clipboard (Snipaste F3-style).
        #[arg(long)]
        clipboard: bool,
        /// Close all active floating pins.
        #[arg(long)]
        close_all: bool,
        /// Restore interaction on click-through (ghost) pins.
        #[arg(long)]
        restore: bool,
    },
    /// Open a clipboard image (or file) directly in Veil's in-place annotator.
    Edit {
        /// Optional image path; defaults to the current clipboard PNG.
        path: Option<PathBuf>,
    },
    /// Start or stop MP4 video / animated GIF screen recording.
    Record {
        /// Record animated GIF instead of MP4 video.
        #[arg(long)]
        gif: bool,
        /// Audio source: none, system, mic, or both (defaults to config).
        #[arg(long)]
        audio: Option<String>,
        /// Override capture framerate.
        #[arg(long)]
        fps: Option<u32>,
        /// Output file path.
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// Stop an active recording.
        #[arg(long)]
        stop: bool,
    },
    /// Start a live vertical scrolling screenshot capture on the focused monitor.
    Scroll {
        /// Optional output file path (defaults to copying stitched PNG to clipboard).
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Open the fast Video & GIF Trimmer editor on a clip (or drop zone).
    Trim {
        /// Optional MP4, MOV, WebM, or GIF file path.
        path: Option<PathBuf>,
    },
    /// Open the Veil settings window.
    Settings,
    /// Configure desktop autostart (`veil.service`) and compositor shortcuts (Hyprland, Sway, Niri, KDE).
    Setup {
        /// Target compositor (`auto`, `hyprland`, `sway`, `niri`, `kde`).
        #[arg(long)]
        compositor: Option<String>,
        /// Print what would be written without modifying any files.
        #[arg(long)]
        dry_run: bool,
        /// Remove Veil's compositor drop-in and disable `veil.service`.
        #[arg(long)]
        uninstall: bool,
    },
    /// Query resident daemon status.
    Status,
    /// Stop resident daemon cleanly.
    Stop,
}

fn load_config() -> Config {
    let path = veil_core::config::config_path();
    match fs::read_to_string(&path) {
        Ok(raw) => match Config::parse(&raw) {
            Ok(cfg) => cfg,
            Err(err) => {
                eprintln!(
                    "veil: invalid config at {}: {err} (using defaults)",
                    path.display()
                );
                Config::default()
            }
        },
        Err(_) => Config::default(),
    }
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
                ..AppSpec::new("Veil Pin", (480.0, 300.0), pin::PinState::default, pin::view)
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
            App::new(spec).try_run()
        }
        Some("trim") => {
            let spec = AppSpec {
                scenes: fixture::TRIM_SCENES,
                fonts: theme::FONTS,
                families: theme::FAMILIES,
                on_key: Some(trim::on_key),
                poll: Some(trim::poll),
                setup: Some(trim::setup),
                ..AppSpec::new(
                    "Veil Trimmer",
                    trim::TRIM_SIZE,
                    trim::TrimState::default,
                    trim::view,
                )
            };
            App::new(spec).try_run()
        }
        _ => {
            let spec = AppSpec {
                scenes: fixture::SCENES,
                fonts: theme::FONTS,
                families: theme::FAMILIES,
                on_key: Some(overlay::on_key),
                ..AppSpec::new("Veil", fixture::VIEWPORT, fixture::idle_select, overlay::view)
            };
            App::new(spec).try_run()
        }
    };
    if let Err(err) = res {
        eprintln!("veil: {err}");
        std::process::exit(1);
    }
}

fn prepare_ui() {
    startup::prepare();
    rune::set_app_id(APP_ID);
}

enum IpcOutcome {
    Ok,
    DaemonError(String),
    Unreachable(String),
}

fn send_ipc(req: &Request, timeout: Duration) -> IpcOutcome {
    let sock = veil_ipc::socket_path();
    match veil_ipc::send(&sock, req, timeout) {
        Ok(Response::Error { message }) => IpcOutcome::DaemonError(message),
        Ok(_) => IpcOutcome::Ok,
        Err(err) => IpcOutcome::Unreachable(format!("{} ({err})", sock.display())),
    }
}

fn require_daemon(req: &Request, timeout: Duration, context: &str) -> Result<(), String> {
    match send_ipc(req, timeout) {
        IpcOutcome::Ok => Ok(()),
        IpcOutcome::DaemonError(msg) => Err(msg),
        IpcOutcome::Unreachable(info) => Err(format!("{context}: {info}")),
    }
}

fn main() {
    if rune::is_headless() {
        prepare_ui();
        run_headless_snap();
        return;
    }

    let cli = Cli::parse();

    let result = match cli.command.unwrap_or(Command::Capture {
        screen: false,
        window: false,
        last: false,
        delay: 0,
        output: None,
        oneshot: false,
    }) {
        Command::Daemon => {
            prepare_ui();
            daemon::run_daemon(load_config())
        }
        Command::Status => {
            let sock = veil_ipc::socket_path();
            match veil_ipc::send(&sock, &Request::Status, Duration::from_secs(1)) {
                Ok(Response::Status { overlays, busy }) => {
                    println!("veil daemon running (overlays={overlays}, busy={busy})");
                    Ok(())
                }
                Ok(other) => Err(format!("unexpected response: {other:?}")),
                Err(err) => Err(format!("daemon not reachable at {}: {err}", sock.display())),
            }
        }
        Command::Stop => require_daemon(
            &Request::Shutdown,
            Duration::from_secs(1),
            "daemon not reachable at",
        ),
        Command::Pin {
            path,
            clipboard,
            close_all,
            restore,
        } => {
            if close_all {
                require_daemon(
                    &Request::CloseAllPins,
                    Duration::from_secs(1),
                    "daemon not reachable at",
                )
            } else if restore {
                require_daemon(
                    &Request::RestorePins,
                    Duration::from_secs(1),
                    "daemon not reachable at",
                )
            } else if let Some(path) = path.filter(|_| !clipboard) {
                if path.as_os_str() != "-" {
                    let abs = fs::canonicalize(&path).unwrap_or(path.clone());
                    match send_ipc(&Request::Pin { path: abs }, Duration::from_secs(2)) {
                        IpcOutcome::Ok => Ok(()),
                        IpcOutcome::DaemonError(msg) => Err(msg),
                        IpcOutcome::Unreachable(_) => {
                            prepare_ui();
                            daemon::run_standalone_pin(&path)
                        }
                    }
                } else {
                    prepare_ui();
                    daemon::run_standalone_pin(&path)
                }
            } else {
                match send_ipc(&Request::PinClipboard, Duration::from_secs(2)) {
                    IpcOutcome::Ok => Ok(()),
                    IpcOutcome::DaemonError(msg) => Err(msg),
                    IpcOutcome::Unreachable(_) => {
                        prepare_ui();
                        daemon::load_clipboard_frame().and_then(daemon::run_standalone_pin_frame)
                    }
                }
            }
        }
        Command::Edit { path } => {
            let abs = path.map(|p| fs::canonicalize(&p).unwrap_or(p));
            require_daemon(
                &Request::Edit { path: abs },
                Duration::from_secs(2),
                "veil daemon required for `veil edit` (start `veil daemon`)",
            )
        }
        Command::Record {
            gif,
            audio,
            fps,
            output,
            stop,
        } => {
            let req = if stop {
                Request::StopRecord
            } else {
                Request::Record(RecordRequest {
                    kind: if gif { "gif".into() } else { "video".into() },
                    audio,
                    fps,
                    output_path: output,
                })
            };
            require_daemon(
                &req,
                Duration::from_secs(2),
                "veil daemon required for `veil record` (start `veil daemon`)",
            )
        }
        Command::Scroll { output } => require_daemon(
            &Request::ScrollCapture { output_path: output },
            Duration::from_secs(2),
            "veil daemon required for `veil scroll` (start `veil daemon`)",
        ),
        Command::Trim { path } => {
            let abs = path.map(|p| fs::canonicalize(&p).unwrap_or(p));
            match send_ipc(&Request::Trim { path: abs.clone() }, Duration::from_secs(1)) {
                IpcOutcome::Ok => Ok(()),
                IpcOutcome::DaemonError(msg) => Err(msg),
                IpcOutcome::Unreachable(_) => {
                    prepare_ui();
                    daemon::run_standalone_trim(abs)
                }
            }
        }
        Command::Settings => match send_ipc(&Request::Settings, Duration::from_secs(1)) {
            IpcOutcome::Ok => Ok(()),
            IpcOutcome::DaemonError(msg) => Err(msg),
            IpcOutcome::Unreachable(_) => {
                prepare_ui();
                daemon::run_standalone_settings(load_config())
            }
        },
        Command::Setup {
            compositor,
            dry_run,
            uninstall,
        } => setup::run_cli(&load_config(), compositor.as_deref(), dry_run, uninstall),
        Command::Capture {
            screen,
            window,
            last,
            delay,
            output,
            oneshot,
        } => {
            let target = if screen {
                CaptureTarget::Screen
            } else if window {
                CaptureTarget::Window
            } else if last {
                CaptureTarget::Last
            } else {
                CaptureTarget::Region
            };
            let (stdout, output_path) = match output.as_deref() {
                Some("-") => (true, None),
                Some(path) => (false, Some(PathBuf::from(path))),
                None => (false, None),
            };
            let req = CaptureRequest {
                target,
                delay_ms: delay.saturating_mul(1000),
                output_path,
                stdout,
            };

            if stdout || target != CaptureTarget::Region {
                startup::prepare();
                daemon::capture_immediate(&load_config(), &req).map(|_| ())
            } else if !oneshot {
                match send_ipc(&Request::Capture(req.clone()), Duration::from_secs(1)) {
                    IpcOutcome::Ok => Ok(()),
                    IpcOutcome::DaemonError(msg) => Err(msg),
                    IpcOutcome::Unreachable(_) => {
                        prepare_ui();
                        daemon::run_oneshot_region(load_config(), req)
                    }
                }
            } else {
                prepare_ui();
                daemon::run_oneshot_region(load_config(), req)
            }
        }
    };

    if let Err(err) = result {
        eprintln!("veil: {err}");
        std::process::exit(1);
    }
}
