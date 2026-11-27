//! Direct Hyprland IPC socket client (`$XDG_RUNTIME_DIR/hypr/<sig>/.socket.sock`).
//! Zero child processes; replies arrive in < 1 ms.

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::Deserialize;
use veil_core::{LogicalRect, RectF, WindowCandidate};

const REPLY_LIMIT: usize = 2 * 1024 * 1024;
const DEFAULT_TIMEOUT: Duration = Duration::from_millis(300);

#[derive(Clone, Debug, Deserialize)]
pub struct HyprWorkspaceRef {
    pub id: i64,
}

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
    #[serde(rename = "activeWorkspace", default)]
    pub active_workspace: Option<HyprWorkspaceRef>,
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
    #[serde(default)]
    pub mapped: bool,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub floating: bool,
    #[serde(default)]
    pub workspace: Option<HyprWorkspaceRef>,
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

#[derive(Clone, Debug, Deserialize)]
struct HyprCursorPos {
    x: f64,
    y: f64,
}

pub fn monitors() -> Option<Vec<HyprMonitor>> {
    let bytes = request("j/monitors", DEFAULT_TIMEOUT).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Global compositor pointer position in logical layout coordinates (`< 0.1 ms` over socket).
pub fn cursor_pos() -> Option<(f32, f32)> {
    let bytes = request("j/cursorpos", DEFAULT_TIMEOUT).ok()?;
    let pos: HyprCursorPos = serde_json::from_slice(&bytes).ok()?;
    Some((pos.x as f32, pos.y as f32))
}

pub fn active_window() -> Option<HyprWindow> {
    let bytes = request("j/activewindow", DEFAULT_TIMEOUT).ok()?;
    let win: HyprWindow = serde_json::from_slice(&bytes).ok()?;
    (win.size[0] > 0 && win.size[1] > 0).then_some(win)
}

pub fn clients() -> Option<Vec<HyprWindow>> {
    let bytes = request("j/clients", DEFAULT_TIMEOUT).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Return mapped, visible windows per monitor name using a pre-fetched monitor list.
pub fn visible_windows_for_monitors(mons: &[HyprMonitor]) -> HashMap<String, Vec<WindowCandidate>> {
    let Some(clients) = clients() else {
        return HashMap::new();
    };
    let mut out: HashMap<String, Vec<WindowCandidate>> = HashMap::new();
    for mon in mons {
        let active_ws = mon.active_workspace.as_ref().map(|w| w.id);
        let mut wins: Vec<&HyprWindow> = clients
            .iter()
            .filter(|c| {
                c.monitor == mon.id
                    && c.mapped
                    && !c.hidden
                    && c.size[0] >= 16
                    && c.size[1] >= 16
                    && active_ws.is_none_or(|ws| c.workspace.as_ref().is_some_and(|cw| cw.id == ws))
            })
            .collect();
        // Floating windows sit above tiled windows.
        wins.sort_by_key(|c| !c.floating);
        let list = wins
            .into_iter()
            .map(|c| WindowCandidate {
                address: c.address.clone(),
                class: c.class.clone(),
                title: c.title.clone(),
                rect: RectF::new(
                    (c.at[0] - mon.x) as f32,
                    (c.at[1] - mon.y) as f32,
                    c.size[0] as f32,
                    c.size[1] as f32,
                ),
            })
            .collect();
        out.insert(mon.name.clone(), list);
    }
    out
}

/// Return mapped, visible windows per monitor name, converted to monitor-local
/// logical coordinates and sorted floating-first (so hover snap picks frontmost).
pub fn visible_windows_by_monitor() -> HashMap<String, Vec<WindowCandidate>> {
    let Some(mons) = monitors() else {
        return HashMap::new();
    };
    visible_windows_for_monitors(&mons)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hyprland_monitors_and_active_window() {
        let raw = br#"[{"id":0,"name":"DP-1","x":0,"y":0,"width":2560,"height":1440,"scale":1.0,"transform":0,"focused":true,"activeWorkspace":{"id":1}}]"#;
        let mons: Vec<HyprMonitor> = serde_json::from_slice(raw).unwrap();
        assert_eq!(mons.len(), 1);
        assert_eq!(mons[0].name, "DP-1");
        assert!(mons[0].focused);
        assert_eq!(mons[0].active_workspace.as_ref().unwrap().id, 1);

        let win_raw = br#"{"address":"0x123","class":"ghostty","title":"term","at":[100,80],"size":[900,600],"monitor":0,"mapped":true,"hidden":false,"floating":false,"workspace":{"id":1}}"#;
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

        let cur: HyprCursorPos = serde_json::from_slice(br#"{"x":1605,"y":913}"#).unwrap();
        assert_eq!((cur.x as f32, cur.y as f32), (1605.0, 913.0));
    }
}
