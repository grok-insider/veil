//! Direct Hyprland IPC socket client (`$XDG_RUNTIME_DIR/hypr/<sig>/.socket.sock`).
//! Zero child processes; replies arrive in < 1 ms.

use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::Deserialize;
use veil_core::LogicalRect;

const REPLY_LIMIT: usize = 2 * 1024 * 1024;
const DEFAULT_TIMEOUT: Duration = Duration::from_millis(300);

#[derive(Clone, Debug, Deserialize)]
pub struct HyprMonitor {
    pub id: i64,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale: f64,
    pub transform: u32,
    #[serde(default)]
    pub focused: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct HyprWindow {
    pub address: String,
    #[serde(default)]
    pub class: String,
    #[serde(default)]
    pub title: String,
    pub at: [i32; 2],
    pub size: [u32; 2],
    pub monitor: i64,
}

impl HyprWindow {
    pub fn logical_rect(&self) -> LogicalRect {
        LogicalRect {
            x: self.at[0],
            y: self.at[1],
            width: self.size[0],
            height: self.size[1],
        }
    }
}

pub fn socket_path() -> Option<PathBuf> {
    let signature = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").filter(|s| !s.is_empty())?;
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").filter(|s| !s.is_empty())?;
    let path = Path::new(&runtime)
        .join("hypr")
        .join(signature)
        .join(".socket.sock");
    path.exists().then_some(path)
}

pub fn request(command: &str, timeout: Duration) -> io::Result<Vec<u8>> {
    let path = socket_path().ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
    request_at(&path, command, timeout)
}

pub fn request_at(path: &Path, command: &str, timeout: Duration) -> io::Result<Vec<u8>> {
    let deadline = Instant::now() + timeout;
    let mut stream = UnixStream::connect(path)?;
    stream.set_write_timeout(Some(timeout))?;
    stream.write_all(command.as_bytes())?;
    let mut reply = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        stream.set_read_timeout(Some(left))?;
        match stream.read(&mut chunk) {
            Ok(0) => return Ok(reply),
            Ok(read) => {
                reply.extend_from_slice(&chunk[..read]);
                if reply.len() > REPLY_LIMIT {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "Hyprland reply exceeded size limit",
                    ));
                }
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                return Err(io::ErrorKind::TimedOut.into());
            }
            Err(err) => return Err(err),
        }
    }
}

pub fn monitors() -> Option<Vec<HyprMonitor>> {
    let bytes = request("j/monitors", DEFAULT_TIMEOUT).ok()?;
    serde_json::from_slice(&bytes).ok()
}

pub fn active_window() -> Option<HyprWindow> {
    let bytes = request("j/activewindow", DEFAULT_TIMEOUT).ok()?;
    let win: HyprWindow = serde_json::from_slice(&bytes).ok()?;
    (win.size[0] > 0 && win.size[1] > 0).then_some(win)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hyprland_monitors_and_active_window() {
        let raw = br#"[{"id":0,"name":"DP-1","x":0,"y":0,"width":2560,"height":1440,"scale":1.0,"transform":0,"focused":true}]"#;
        let mons: Vec<HyprMonitor> = serde_json::from_slice(raw).unwrap();
        assert_eq!(mons.len(), 1);
        assert_eq!(mons[0].name, "DP-1");
        assert!(mons[0].focused);

        let win_raw = br#"{"address":"0x123","class":"ghostty","title":"term","at":[100,80],"size":[900,600],"monitor":0}"#;
        let win: HyprWindow = serde_json::from_slice(win_raw).unwrap();
        assert_eq!(
            win.logical_rect(),
            LogicalRect {
                x: 100,
                y: 80,
                width: 900,
                height: 600
            }
        );
    }
}
