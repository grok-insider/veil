mod daemon;
mod fixture;
mod overlay;
mod pin;
mod record_hud;
mod settings;
mod startup;
mod theme;
mod toast;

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
        /// Capture the active window immediately (Hyprland IPC).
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
        /// Pin the current PNG image from the Wayland clipboard (Snipaste F3-style).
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
        /// Optional image path; defaults to the current Wayland clipboard PNG.
        path: Option<PathBuf>,
    },
    /// Start or stop MP4 video / animated GIF screen recording (with PipeWire audio).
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
    /// Open the Veil settings window.
    Settings,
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
        Command::Stop => {
            let sock = veil_ipc::socket_path();
            match veil_ipc::send(&sock, &Request::Shutdown, Duration::from_secs(1)) {
                Ok(Response::Accepted) => Ok(()),
                Ok(other) => Err(format!("unexpected response: {other:?}")),
                Err(err) => Err(format!("daemon not reachable at {}: {err}", sock.display())),
            }
        }
        Command::Pin {
            path,
            clipboard,
            close_all,
            restore,
        } => {
            let sock = veil_ipc::socket_path();
            if close_all {
                match veil_ipc::send(&sock, &Request::CloseAllPins, Duration::from_secs(1)) {
                    Ok(Response::Accepted) => Ok(()),
                    Ok(Response::Error { message }) => Err(message),
                    Ok(_) => Ok(()),
                    Err(err) => Err(format!("daemon not reachable at {}: {err}", sock.display())),
                }
            } else if restore {
                match veil_ipc::send(&sock, &Request::RestorePins, Duration::from_secs(1)) {
                    Ok(Response::Accepted) => Ok(()),
                    Ok(Response::Error { message }) => Err(message),
                    Ok(_) => Ok(()),
                    Err(err) => Err(format!("daemon not reachable at {}: {err}", sock.display())),
                }
            } else if let Some(path) = path.filter(|_| !clipboard) {
                if path.as_os_str() != "-" {
                    let abs = fs::canonicalize(&path).unwrap_or(path.clone());
                    match veil_ipc::send(&sock, &Request::Pin { path: abs }, Duration::from_secs(2))
                    {
                        Ok(Response::Accepted) => Ok(()),
                        Ok(Response::Error { message }) => Err(message),
                        Ok(_) => Ok(()),
                        Err(_) => {
                            prepare_ui();
                            daemon::run_standalone_pin(&path)
                        }
                    }
                } else {
                    prepare_ui();
                    daemon::run_standalone_pin(&path)
                }
            } else {
                match veil_ipc::send(&sock, &Request::PinClipboard, Duration::from_secs(2)) {
                    Ok(Response::Accepted) => Ok(()),
                    Ok(Response::Error { message }) => Err(message),
                    Ok(_) => Ok(()),
                    Err(_) => {
                        prepare_ui();
                        daemon::load_clipboard_frame().and_then(daemon::run_standalone_pin_frame)
                    }
                }
            }
        }
        Command::Edit { path } => {
            let sock = veil_ipc::socket_path();
            let abs = path.map(|p| fs::canonicalize(&p).unwrap_or(p));
            match veil_ipc::send(&sock, &Request::Edit { path: abs }, Duration::from_secs(2)) {
                Ok(Response::Accepted) => Ok(()),
                Ok(Response::Error { message }) => Err(message),
                Ok(_) => Ok(()),
                Err(err) => Err(format!(
                    "veil daemon required for `veil edit` (start `veil daemon`): {err}"
                )),
            }
        }
        Command::Record {
            gif,
            audio,
            fps,
            output,
            stop,
        } => {
            let sock = veil_ipc::socket_path();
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
            match veil_ipc::send(&sock, &req, Duration::from_secs(2)) {
                Ok(Response::Accepted) => Ok(()),
                Ok(Response::Error { message }) => Err(message),
                Ok(_) => Ok(()),
                Err(err) => Err(format!(
                    "veil daemon required for `veil record` (start `veil daemon`): {err}"
                )),
            }
        }
        Command::Scroll { output } => {
            let sock = veil_ipc::socket_path();
            match veil_ipc::send(
                &sock,
                &Request::ScrollCapture { output_path: output },
                Duration::from_secs(2),
            ) {
                Ok(Response::Accepted) => Ok(()),
                Ok(Response::Error { message }) => Err(message),
                Ok(_) => Ok(()),
                Err(err) => Err(format!(
                    "veil daemon required for `veil scroll` (start `veil daemon`): {err}"
                )),
            }
        }
        Command::Settings => {
            let sock = veil_ipc::socket_path();
            match veil_ipc::send(&sock, &Request::Settings, Duration::from_secs(1)) {
                Ok(Response::Accepted) => Ok(()),
                Ok(Response::Error { message }) => Err(message),
                Ok(_) => Ok(()),
                Err(_) => {
                    prepare_ui();
                    daemon::run_standalone_settings(load_config())
                }
            }
        }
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
                daemon::capture_immediate(&load_config(), &req).map(|_| ())
            } else if !oneshot {
                let sock = veil_ipc::socket_path();
                match veil_ipc::send(&sock, &Request::Capture(req.clone()), Duration::from_secs(1)) {
                    Ok(Response::Accepted) => Ok(()),
                    Ok(Response::Error { message }) => Err(message),
                    Ok(_) => Ok(()),
                    Err(_) => {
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
