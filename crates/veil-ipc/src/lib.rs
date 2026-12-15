//! Minimal newline-delimited JSON protocol between `veil` CLI and `veil daemon`.
//!
//! - Unix: private `0600` Unix domain socket (`$XDG_RUNTIME_DIR/veil/ipc.sock`).
//! - Windows: authenticated loopback TCP listener with per-session 128-bit token
//!   stored in `%LOCALAPPDATA%\veil\ipc.addr`.

use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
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
    #[error("IPC authentication failed")]
    Unauthorized,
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
    Trim {
        #[serde(default)]
        path: Option<PathBuf>,
    },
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

// ---------------------------------------------------------------------------
// Unix implementation (private 0600 Unix domain socket)
// ---------------------------------------------------------------------------

#[cfg(unix)]
mod imp {
    use std::os::fd::{AsRawFd, RawFd};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::{UnixListener, UnixStream};

    use super::*;

    pub struct IpcListener {
        inner: UnixListener,
    }

    pub struct IpcStream {
        inner: UnixStream,
    }

    impl IpcListener {
        pub fn set_nonblocking(&self, nonblocking: bool) -> io::Result<()> {
            self.inner.set_nonblocking(nonblocking)
        }

        pub fn accept(&self) -> io::Result<IpcStream> {
            let (inner, _) = self.inner.accept()?;
            Ok(IpcStream { inner })
        }

        pub fn as_raw_fd(&self) -> RawFd {
            self.inner.as_raw_fd()
        }
    }

    pub fn socket_path() -> PathBuf {
        if let Some(custom) = std::env::var_os("VEIL_SOCKET").filter(|s| !s.is_empty()) {
            return PathBuf::from(custom);
        }
        if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR").filter(|s| !s.is_empty()) {
            return PathBuf::from(runtime).join("veil").join("ipc.sock");
        }
        std::env::temp_dir().join(format!("veil-{}.sock", std::process::id()))
    }

    pub fn bind(path: &Path) -> Result<IpcListener, IpcError> {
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
        Ok(IpcListener { inner: listener })
    }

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

    pub fn handle_connection<F>(stream: IpcStream, handler: F) -> Result<(), IpcError>
    where
        F: FnOnce(Request) -> Response,
    {
        let stream = stream.inner;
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
}

// ---------------------------------------------------------------------------
// Windows implementation (authenticated 127.0.0.1 loopback TCP + port file)
// ---------------------------------------------------------------------------

#[cfg(windows)]
mod imp {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    pub struct IpcListener {
        inner: TcpListener,
        addr: SocketAddr,
        token: String,
    }

    pub struct IpcStream {
        inner: TcpStream,
        expected_token: String,
    }

    impl IpcListener {
        pub fn set_nonblocking(&self, nonblocking: bool) -> io::Result<()> {
            self.inner.set_nonblocking(nonblocking)
        }

        pub fn accept(&self) -> io::Result<IpcStream> {
            let (inner, _) = self.inner.accept()?;
            Ok(IpcStream {
                inner,
                expected_token: self.token.clone(),
            })
        }

        pub fn local_addr(&self) -> SocketAddr {
            self.addr
        }
    }

    /// Wake a blocking Windows `IpcListener::accept()` loop cleanly on shutdown.
    pub fn wake_addr(addr: SocketAddr) {
        let _ = TcpStream::connect_timeout(&addr, Duration::from_millis(200));
    }

    pub fn socket_path() -> PathBuf {
        if let Some(custom) = std::env::var_os("VEIL_SOCKET").filter(|s| !s.is_empty()) {
            return PathBuf::from(custom);
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|s| !s.is_empty()) {
            return PathBuf::from(local).join("veil").join("ipc.addr");
        }
        std::env::temp_dir().join(format!("veil-{}.addr", std::process::id()))
    }

    fn generate_token() -> String {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let pid = std::process::id();
        let mut h1 = RandomState::new().build_hasher();
        h1.write_u128(nanos);
        h1.write_u32(pid);
        let a = h1.finish();
        let mut h2 = RandomState::new().build_hasher();
        h2.write_u64(a);
        h2.write_u128(nanos ^ 0x9e37_79b9_7f4a_7c15);
        let b = h2.finish();
        format!("{a:016x}{b:016x}")
    }

    fn read_endpoint(path: &Path) -> Result<(SocketAddr, String), IpcError> {
        let raw = fs::read_to_string(path)?;
        let mut lines = raw.lines();
        let port: u16 = lines
            .next()
            .and_then(|s| s.trim().parse().ok())
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid IPC port"))?;
        let token = lines
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing IPC token"))?
            .to_string();
        Ok((SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port), token))
    }

    fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
        if a.len() != b.len() {
            return false;
        }
        let mut diff = 0u8;
        for (&x, &y) in a.iter().zip(b.iter()) {
            diff |= x ^ y;
        }
        diff == 0
    }

    pub fn bind(path: &Path) -> Result<IpcListener, IpcError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        if path.exists() {
            if let Ok((addr, _)) = read_endpoint(path)
                && TcpStream::connect_timeout(&addr, Duration::from_millis(150)).is_ok()
            {
                return Err(IpcError::AlreadyRunning(path.to_path_buf()));
            }
            let _ = fs::remove_file(path);
        }
        let listener = TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0))?;
        let addr = listener.local_addr()?;
        let token = generate_token();
        let payload = format!("{}\n{}\n", addr.port(), token);
        fs::write(path, payload)?;
        Ok(IpcListener {
            inner: listener,
            addr,
            token,
        })
    }

    pub fn send(path: &Path, request: &Request, timeout: Duration) -> Result<Response, IpcError> {
        let (addr, token) = read_endpoint(path)?;
        let mut stream = TcpStream::connect_timeout(&addr, timeout)?;
        let _ = stream.set_nodelay(true);
        stream.set_write_timeout(Some(timeout))?;
        stream.set_read_timeout(Some(timeout))?;
        let mut frame = format!("{token}\n");
        frame.push_str(&serde_json::to_string(request)?);
        frame.push('\n');
        stream.write_all(frame.as_bytes())?;
        stream.flush()?;

        let mut reader = BufReader::new(stream);
        let mut reply = String::new();
        let n = reader.read_line(&mut reply)?;
        if n == 0 {
            return Err(IpcError::Eof);
        }
        Ok(serde_json::from_str(&reply)?)
    }

    pub fn handle_connection<F>(stream: IpcStream, handler: F) -> Result<(), IpcError>
    where
        F: FnOnce(Request) -> Response,
    {
        let expected_token = stream.expected_token;
        let stream = stream.inner;
        let _ = stream.set_nodelay(true);
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        stream.set_write_timeout(Some(Duration::from_secs(2)))?;
        let mut writer = stream.try_clone()?;
        let mut reader = BufReader::new(stream).take(MAX_REQUEST_BYTES);

        let mut token_line = String::new();
        if reader.read_line(&mut token_line)? == 0 {
            return Ok(());
        }
        if !constant_time_eq(token_line.trim().as_bytes(), expected_token.as_bytes()) {
            return Err(IpcError::Unauthorized);
        }

        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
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
}

pub use imp::{IpcListener, IpcStream, bind, handle_connection, send, socket_path};
#[cfg(windows)]
pub use imp::wake_addr;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_ping_and_capture_over_ipc() {
        let dir = std::env::temp_dir().join(format!("veil-ipc-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let sock = dir.join("ipc.sock");
        let listener = bind(&sock).unwrap();

        let server = std::thread::spawn(move || {
            for _ in 0..3 {
                let stream = listener.accept().unwrap();
                handle_connection(stream, |req| match req {
                    Request::Ping => Response::Pong,
                    Request::Capture(_) | Request::Trim { .. } => Response::Accepted,
                    _ => Response::Error {
                        message: "unexpected".into(),
                    },
                })
                .unwrap();
            }
        });

        assert_eq!(
            send(&sock, &Request::Ping, Duration::from_secs(2)).unwrap(),
            Response::Pong
        );
        assert_eq!(
            send(
                &sock,
                &Request::Capture(CaptureRequest::default()),
                Duration::from_secs(2)
            )
            .unwrap(),
            Response::Accepted
        );
        assert_eq!(
            send(
                &sock,
                &Request::Trim {
                    path: Some(PathBuf::from("/tmp/demo.mp4"))
                },
                Duration::from_secs(2)
            )
            .unwrap(),
            Response::Accepted
        );
        server.join().unwrap();
        let _ = fs::remove_dir_all(&dir);
    }
}
