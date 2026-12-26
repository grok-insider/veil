//! How the `veil` command talks to the resident daemon: one line of JSON each way per connection.
//!
//! - Unix: a private socket, `$XDG_RUNTIME_DIR/veil/ipc.sock`.
//! - Windows: a loopback port, whose number and per-session token are in
//!   `%LOCALAPPDATA%\veil\ipc.addr`.

mod messages;
mod screens;
mod server;
#[cfg(unix)]
#[path = "unix.rs"]
mod transport;
#[cfg(windows)]
#[path = "windows.rs"]
mod transport;

use std::io::{self, BufRead, BufReader, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;
use thiserror::Error;

pub use messages::{
    CaptureRequest, CaptureTarget, CaptureTimes, RecordRequest, RecordTarget, RecordingReport,
    Request, Response, StatusReport,
};
pub use screens::Screens;
pub use server::{Running, Server, hold, is_held};
pub use transport::socket_path;

const MAX_LINE_BYTES: u64 = 64 * 1024;

#[derive(Debug, Error)]
pub enum IpcError {
    #[error("the Veil daemon is not running")]
    NotRunning,
    #[error("the Veil daemon is running but did not answer")]
    NoAnswer,
    #[error("the Veil daemon is already running ({0})")]
    AlreadyRunning(PathBuf),
    #[error("could not talk to the Veil daemon: {0}")]
    Io(#[from] io::Error),
    #[error("the Veil daemon answered something this version does not understand: {0}")]
    Json(#[from] serde_json::Error),
}

/// Ask the daemon listening at `path` for something and wait up to `timeout` for its answer.
pub fn send(path: &Path, request: &Request, timeout: Duration) -> Result<Response, IpcError> {
    let mut stream = transport::connect(path, timeout)?;
    let answered = write_line(&mut stream, request).and_then(|()| read_line(&mut stream));
    match answered {
        Ok(Some(line)) => Ok(serde_json::from_str(&line)?),
        Ok(None) => Err(IpcError::NoAnswer),
        Err(err) if matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
            Err(IpcError::NoAnswer)
        }
        Err(err) => Err(err.into()),
    }
}

fn write_line(stream: &mut impl Write, message: &impl Serialize) -> io::Result<()> {
    let mut line = serde_json::to_vec(message)?;
    line.push(b'\n');
    stream.write_all(&line)?;
    stream.flush()
}

/// The one line the other side sends, or `None` when it closed without sending it.
fn read_line(stream: &mut impl Read) -> io::Result<Option<String>> {
    BufReader::new(stream.take(MAX_LINE_BYTES))
        .lines()
        .next()
        .transpose()
}
