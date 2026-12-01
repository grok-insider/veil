//! Direct Niri IPC Unix socket client (`$NIRI_SOCKET`, newline-delimited JSON).
//! Zero child processes; replies arrive in < 1 ms.

use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;
use veil_core::{LogicalRect, MonitorGeometry, MonitorTransform};

const DEFAULT_TIMEOUT: Duration = Duration::from_millis(300);

#[derive(Clone, Debug, Deserialize)]
struct NiriMode {
    width: u32,
    height: u32,
}

#[derive(Clone, Debug, Deserialize)]
struct NiriPosition {
    x: i32,
    y: i32,
}

#[derive(Clone, Debug, Deserialize)]
struct NiriLogical {
    #[serde(default)]
    x: Option<i32>,
    #[serde(default)]
    y: Option<i32>,
    width: u32,
    height: u32,
    #[serde(default)]
    scale: Option<f64>,
    #[serde(default)]
    transform: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct NiriOutput {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    logical: Option<NiriLogical>,
    #[serde(default)]
    position: Option<NiriPosition>,
    #[serde(default)]
    transform: Option<String>,
    #[serde(default)]
    modes: Vec<NiriMode>,
    /// In niri-ipc, `current_mode` is either a `usize` index into `modes` or an inline `{width, height}` object.
    #[serde(default)]
    current_mode: Option<Value>,
}

pub fn socket_path() -> Option<PathBuf> {
    let raw = std::env::var_os("NIRI_SOCKET").filter(|s| !s.is_empty())?;
    let path = PathBuf::from(raw);
    path.exists().then_some(path)
}

pub fn is_available() -> bool {
    socket_path().is_some()
}

fn ipc_request_at(path: &Path, request_json: &str) -> io::Result<Value> {
    let mut stream = UnixStream::connect(path)?;
    stream.set_read_timeout(Some(DEFAULT_TIMEOUT))?;
    stream.set_write_timeout(Some(DEFAULT_TIMEOUT))?;
    stream.write_all(request_json.as_bytes())?;
    stream.write_all(b"\n")?;
    stream.flush()?;

    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    let n = reader.read_line(&mut line)?;
    if n == 0 {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "empty Niri IPC reply",
        ));
    }
    let val: Value = serde_json::from_str(&line)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    val.get("Ok")
        .cloned()
        .ok_or_else(|| io::Error::other("Niri IPC returned error"))
}

fn ipc_request(request_json: &str) -> io::Result<Value> {
    let path = socket_path().ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
    ipc_request_at(&path, request_json)
}

pub fn parse_transform(name: Option<&str>) -> MonitorTransform {
    match name.unwrap_or("Normal").to_ascii_lowercase().as_str() {
        "90" | "_90" => MonitorTransform::Rotate90,
        "180" | "_180" => MonitorTransform::Rotate180,
        "270" | "_270" => MonitorTransform::Rotate270,
        "flipped" => MonitorTransform::Flipped,
        "flipped90" | "flipped-90" => MonitorTransform::Flipped90,
        "flipped180" | "flipped-180" => MonitorTransform::Flipped180,
        "flipped270" | "flipped-270" => MonitorTransform::Flipped270,
        _ => MonitorTransform::Normal,
    }
}

fn resolve_mode(out: &NiriOutput) -> Option<(u32, u32)> {
    match out.current_mode.as_ref()? {
        Value::Number(n) => {
            let idx = n.as_u64()? as usize;
            out.modes.get(idx).map(|m| (m.width, m.height))
        }
        Value::Object(map) => {
            let w = map.get("width")?.as_u64()? as u32;
            let h = map.get("height")?.as_u64()? as u32;
            Some((w, h))
        }
        _ => None,
    }
}

pub fn parse_outputs_reply(
    outputs_ok: &Value,
    focused_name: Option<&str>,
) -> Option<Vec<MonitorGeometry>> {
    let map_val = outputs_ok.get("Outputs").unwrap_or(outputs_ok);
    let map: HashMap<String, NiriOutput> = serde_json::from_value(map_val.clone()).ok()?;
    let mut entries: Vec<(String, NiriOutput)> = map.into_iter().collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));

    let mut monitors = Vec::with_capacity(entries.len());
    for (key, mut out) in entries {
        if out.name.is_empty() {
            out.name = key;
        }
        let Some(logical) = &out.logical else {
            continue;
        };
        let scale = logical.scale.unwrap_or(1.0).max(1.0);
        let transform =
            parse_transform(logical.transform.as_deref().or(out.transform.as_deref()));
        let lx = logical
            .x
            .or_else(|| out.position.as_ref().map(|p| p.x))
            .unwrap_or(0);
        let ly = logical
            .y
            .or_else(|| out.position.as_ref().map(|p| p.y))
            .unwrap_or(0);
        let (phys_w, phys_h) = match resolve_mode(&out) {
            Some((mw, mh)) if mw > 0 && mh > 0 => {
                if transform.swaps_axes() {
                    (mh, mw)
                } else {
                    (mw, mh)
                }
            }
            _ => (
                (f64::from(logical.width) * scale).round().max(1.0) as u32,
                (f64::from(logical.height) * scale).round().max(1.0) as u32,
            ),
        };
        let focused = focused_name.is_some_and(|f| f == out.name);
        monitors.push(MonitorGeometry {
            display_id: 0,
            name: out.name,
            logical: LogicalRect {
                x: lx,
                y: ly,
                width: logical.width.max(1),
                height: logical.height.max(1),
            },
            physical_width: phys_w,
            physical_height: phys_h,
            scale,
            transform,
            focused,
        });
    }
    if monitors.is_empty() {
        return None;
    }
    if !monitors.iter().any(|m| m.focused) {
        monitors[0].focused = true;
    }
    Some(monitors)
}

pub fn monitors() -> Option<Vec<MonitorGeometry>> {
    let ok = ipc_request("\"Outputs\"").ok()?;
    let focused_name = ipc_request("\"FocusedOutput\"")
        .ok()
        .and_then(|v| {
            v.get("FocusedOutput")
                .and_then(|o| o.get("name"))
                .and_then(|n| n.as_str())
                .map(ToOwned::to_owned)
        });
    let mut mons = parse_outputs_reply(&ok, focused_name.as_deref())?;
    let ids = crate::wayland::output_display_ids();
    for mon in &mut mons {
        mon.display_id = ids.get(&mon.name).copied().unwrap_or(0);
    }
    Some(mons)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_niri_outputs_with_mode_index_and_inline_mode() {
        let reply: Value = serde_json::from_str(
            r#"{
                "Outputs": {
                    "DP-1": {
                        "name": "DP-1",
                        "modes": [{ "width": 3840, "height": 2160 }],
                        "current_mode": 0,
                        "logical": {
                            "x": 0,
                            "y": 0,
                            "width": 2560,
                            "height": 1440,
                            "scale": 1.5,
                            "transform": "Normal"
                        }
                    },
                    "HDMI-A-1": {
                        "name": "HDMI-A-1",
                        "position": { "x": 2560, "y": 0 },
                        "transform": "90",
                        "current_mode": { "width": 1920, "height": 1080 },
                        "logical": {
                            "width": 1080,
                            "height": 1920,
                            "scale": 1.0
                        }
                    }
                }
            }"#,
        )
        .unwrap();

        let mons = parse_outputs_reply(&reply, Some("HDMI-A-1")).unwrap();
        assert_eq!(mons.len(), 2);
        assert_eq!(mons[0].name, "DP-1");
        assert_eq!((mons[0].physical_width, mons[0].physical_height), (3840, 2160));
        assert_eq!(mons[0].scale, 1.5);
        assert!(!mons[0].focused);

        assert_eq!(mons[1].name, "HDMI-A-1");
        assert_eq!((mons[1].physical_width, mons[1].physical_height), (1080, 1920));
        assert_eq!(mons[1].transform, MonitorTransform::Rotate90);
        assert!(mons[1].focused);
    }
}
