//! Minimal newline-delimited JSON protocol over `$XDG_RUNTIME_DIR/veil/ipc.sock`
//! so `veil capture` wakes the resident `veil daemon` in < 1 ms.

use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use thiserror::Error;

const MAX_REQUEST_BYTES: u64 = 64 * 1024;

#[derive(Debug, Error)]
pub enum IpcError {
    #[error("IPC I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("IPC JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("daemon is already running on {0}")]
    AlreadyRunning(PathBuf),
    #[error("unexpected EOF from daemon")]
    Eof,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureTarget {
    #[default]
    Region,
    Screen,
    Window,
    Last,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptureRequest {
    pub target: CaptureTarget,
    pub delay_ms: u64,
    pub output_path: Option<PathBuf>,
    pub stdout: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordRequest {
    /// `"video"` or `"gif"`.
    pub kind: String,
    /// `"none"`, `"system"`, `"mic"`, or `"both"`.
    pub audio: Option<String>,
    pub fps: Option<u32>,
    pub output_path: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Request {
    Ping,
    Capture(CaptureRequest),
    Pin { path: PathBuf },
    PinClipboard,
    CloseAllPins,
    RestorePins,
    Edit { path: Option<PathBuf> },
    Record(RecordRequest),
    StopRecord,
    ScrollCapture { output_path: Option<PathBuf> },
    Settings,
    Status,
    Shutdown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Response {
    Pong,
    Accepted,
    Status { overlays: usize, busy: bool },
    Error { message: String },
}

/// Default socket path: `$VEIL_SOCKET` or `$XDG_RUNTIME_DIR/veil/ipc.sock`.
pub fn socket_path() -> PathBuf {
    if let Some(custom) = std::env::var_os("VEIL_SOCKET").filter(|s| !s.is_empty()) {
        return PathBuf::from(custom);
    }
    if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR").filter(|s| !s.is_empty()) {
        return PathBuf::from(runtime).join("veil").join("ipc.sock");
    }
    PathBuf::from("/tmp").join(format!("veil-{}.sock", std::process::id()))
}

/// Bind a private `0600` Unix socket listener, removing a stale socket file if
/// no live daemon responds to it.
pub fn bind(path: &Path) -> Result<UnixListener, IpcError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
        let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
    }
    if path.exists() {
        if UnixStream::connect(path).is_ok() {
            return Err(IpcError::AlreadyRunning(path.to_path_buf()));
        }
        let _ = fs::remove_file(path);
    }
    let listener = UnixListener::bind(path)?;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    Ok(listener)
}

/// Send one request to a running daemon and read one response line.
pub fn send(path: &Path, request: &Request, timeout: Duration) -> Result<Response, IpcError> {
    let mut stream = UnixStream::connect(path)?;
    stream.set_write_timeout(Some(timeout))?;
    stream.set_read_timeout(Some(timeout))?;
    let mut line = serde_json::to_string(request)?;
    line.push('\n');
    stream.write_all(line.as_bytes())?;
    stream.flush()?;

    let mut reader = BufReader::new(stream);
    let mut reply = String::new();
    let n = reader.read_line(&mut reply)?;
    if n == 0 {
        return Err(IpcError::Eof);
    }
    Ok(serde_json::from_str(&reply)?)
}

/// Read one request from a client connection and write back the handler's response.
pub fn handle_connection<F>(stream: UnixStream, handler: F) -> Result<(), IpcError>
where
    F: FnOnce(Request) -> Response,
{
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    let mut writer = stream.try_clone()?;
    let mut reader = BufReader::new(stream).take(MAX_REQUEST_BYTES);
    let mut line = String::new();
    let n = reader.read_line(&mut line)?;
    if n == 0 {
        return Ok(());
    }
    let response = match serde_json::from_str::<Request>(&line) {
        Ok(req) => handler(req),
        Err(err) => Response::Error {
            message: format!("invalid request: {err}"),
        },
    };
    let mut out = serde_json::to_string(&response)?;
    out.push('\n');
    writer.write_all(out.as_bytes())?;
    writer.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_ping_and_capture_over_unix_socket() {
        let dir = PathBuf::from(format!("/tmp/veil-ipc-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let sock = dir.join("ipc.sock");
        let listener = bind(&sock).unwrap();

        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let (stream, _) = listener.accept().unwrap();
                handle_connection(stream, |req| match req {
                    Request::Ping => Response::Pong,
                    Request::Capture(_) => Response::Accepted,
                    _ => Response::Error {
                        message: "unexpected".into(),
                    },
                })
                .unwrap();
            }
        });

        assert_eq!(
            send(&sock, &Request::Ping, Duration::from_secs(1)).unwrap(),
            Response::Pong
        );
        assert_eq!(
            send(
                &sock,
                &Request::Capture(CaptureRequest::default()),
                Duration::from_secs(1)
            )
            .unwrap(),
            Response::Accepted
        );
        server.join().unwrap();
        let _ = fs::remove_dir_all(&dir);
    }
}
