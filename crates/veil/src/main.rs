mod daemon;
mod fixture;
mod overlay;
mod startup;
mod theme;

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use clap::{Parser, Subcommand};
use rune::{App, AppSpec};
use veil_core::Config;
use veil_ipc::{CaptureRequest, CaptureTarget, Request, Response};

pub const APP_ID: &str = "dev.fabrials.veil";

#[derive(Parser)]
#[command(
    name = "veil",
    version,
    about = "Freeze-first native screenshot and annotation tool in Rust + Rune"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Run resident daemon (IPC socket + 0-VRAM hidden Rune overlays).
    Daemon,
    /// Capture screen, window, or interactive region.
    Capture {
        /// Capture the focused monitor immediately.
        #[arg(long, conflicts_with = "window")]
        screen: bool,
        /// Capture the active window immediately (Hyprland IPC).
        #[arg(long, conflicts_with = "screen")]
        window: bool,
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
                eprintln!("veil: invalid config at {}: {err} (using defaults)", path.display());
                Config::default()
            }
        },
        Err(_) => Config::default(),
    }
}

fn run_headless_snap() {
    let spec = AppSpec {
        scenes: fixture::SCENES,
        fonts: theme::FONTS,
        families: theme::FAMILIES,
        on_key: Some(overlay::on_key),
        ..AppSpec::new("Veil", fixture::VIEWPORT, fixture::idle_select, overlay::view)
    };
    if let Err(err) = App::new(spec).try_run() {
        eprintln!("veil: {err}");
        std::process::exit(1);
    }
}

fn main() {
    startup::prepare();
    rune::set_app_id(APP_ID);

    // Let Rune handle `--snap`, `--scene`, `--list-scenes`, `--tree`, etc. directly.
    if rune::is_headless() {
        run_headless_snap();
        return;
    }

    let cli = Cli::parse();
    let config = load_config();

    let result = match cli.command.unwrap_or(Command::Capture {
        screen: false,
        window: false,
        delay: 0,
        output: None,
        oneshot: false,
    }) {
        Command::Daemon => daemon::run_daemon(config),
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
        Command::Capture {
            screen,
            window,
            delay,
            output,
            oneshot,
        } => {
            let target = if screen {
                CaptureTarget::Screen
            } else if window {
                CaptureTarget::Window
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

            // stdout pipes and immediate screen/window captures run locally so stdout
            // reaches the caller's pipe directly.
            if stdout || target != CaptureTarget::Region {
                daemon::capture_immediate(&config, &req)
            } else if !oneshot {
                let sock = veil_ipc::socket_path();
                match veil_ipc::send(&sock, &Request::Capture(req.clone()), Duration::from_secs(1)) {
                    Ok(Response::Accepted) => Ok(()),
                    Ok(Response::Error { message }) => Err(message),
                    Ok(_) => Ok(()),
                    Err(_) => daemon::run_oneshot_region(config, req),
                }
            } else {
                daemon::run_oneshot_region(config, req)
            }
        }
    };

    if let Err(err) = result {
        eprintln!("veil: {err}");
        std::process::exit(1);
    }
}
