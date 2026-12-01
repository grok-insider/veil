//! Direct Sway IPC Unix socket client (`$SWAYSOCK`, i3-ipc binary framing).
//! Zero child processes; replies arrive in < 1 ms.

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use veil_core::{LogicalRect, MonitorGeometry, MonitorTransform, PhysicalRect, RectF, WindowCandidate};

const MAGIC: &[u8; 6] = b"i3-ipc";
const MSG_GET_OUTPUTS: u32 = 3;
const MSG_GET_TREE: u32 = 4;
const REPLY_LIMIT: usize = 4 * 1024 * 1024;
const DEFAULT_TIMEOUT: Duration = Duration::from_millis(300);

#[derive(Clone, Debug, Deserialize)]
pub struct SwayRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, Deserialize)]
pub struct SwayMode {
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, Deserialize)]
pub struct SwayOutput {
    pub name: String,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub focused: bool,
    #[serde(default)]
    pub scale: Option<f64>,
    #[serde(default)]
    pub transform: Option<String>,
    pub rect: SwayRect,
    #[serde(default)]
    pub current_mode: Option<SwayMode>,
    #[serde(default)]
    pub current_workspace: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct SwayWindowProps {
    #[serde(default)]
    class: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct SwayNode {
    pub id: i64,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(rename = "type", default)]
    pub node_type: String,
    #[serde(default)]
    pub app_id: Option<String>,
    #[serde(default)]
    pub window_properties: Option<SwayWindowProps>,
    #[serde(default)]
    pub focused: bool,
    #[serde(default)]
    pub visible: Option<bool>,
    #[serde(default)]
    pub rect: Option<SwayRect>,
    #[serde(default)]
    pub nodes: Vec<SwayNode>,
    #[serde(default)]
    pub floating_nodes: Vec<SwayNode>,
}

pub fn socket_path() -> Option<PathBuf> {
    let raw = std::env::var_os("SWAYSOCK").filter(|s| !s.is_empty())?;
    let path = PathBuf::from(raw);
    path.exists().then_some(path)
}

pub fn is_available() -> bool {
    socket_path().is_some()
}

fn ipc_request_at(path: &Path, msg_type: u32, payload: &[u8]) -> io::Result<Vec<u8>> {
    let mut stream = UnixStream::connect(path)?;
    stream.set_read_timeout(Some(DEFAULT_TIMEOUT))?;
    stream.set_write_timeout(Some(DEFAULT_TIMEOUT))?;

    let mut header = [0u8; 14];
    header[0..6].copy_from_slice(MAGIC);
    header[6..10].copy_from_slice(&(payload.len() as u32).to_le_bytes());
    header[10..14].copy_from_slice(&msg_type.to_le_bytes());
    stream.write_all(&header)?;
    if !payload.is_empty() {
        stream.write_all(payload)?;
    }
    stream.flush()?;

    let mut reply_hdr = [0u8; 14];
    stream.read_exact(&mut reply_hdr)?;
    if &reply_hdr[0..6] != MAGIC {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid Sway IPC magic",
        ));
    }
    let len = u32::from_le_bytes([reply_hdr[6], reply_hdr[7], reply_hdr[8], reply_hdr[9]]) as usize;
    if len > REPLY_LIMIT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Sway IPC reply exceeded limit",
        ));
    }
    let mut body = vec![0u8; len];
    stream.read_exact(&mut body)?;
    Ok(body)
}

fn ipc_request(msg_type: u32) -> io::Result<Vec<u8>> {
    let path = socket_path().ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
    ipc_request_at(&path, msg_type, &[])
}

pub fn parse_transform(name: Option<&str>) -> MonitorTransform {
    match name.unwrap_or("normal") {
        "90" => MonitorTransform::Rotate90,
        "180" => MonitorTransform::Rotate180,
        "270" => MonitorTransform::Rotate270,
        "flipped" => MonitorTransform::Flipped,
        "flipped-90" => MonitorTransform::Flipped90,
        "flipped-180" => MonitorTransform::Flipped180,
        "flipped-270" => MonitorTransform::Flipped270,
        _ => MonitorTransform::Normal,
    }
}

pub fn parse_outputs(raw: &[u8]) -> Option<Vec<SwayOutput>> {
    let outputs: Vec<SwayOutput> = serde_json::from_slice(raw).ok()?;
    let active: Vec<SwayOutput> = outputs.into_iter().filter(|o| o.active).collect();
    (!active.is_empty()).then_some(active)
}

pub fn outputs() -> Option<Vec<SwayOutput>> {
    let raw = ipc_request(MSG_GET_OUTPUTS).ok()?;
    parse_outputs(&raw)
}

pub fn outputs_to_monitors<F>(outputs: &[SwayOutput], mut display_id_for: F) -> Vec<MonitorGeometry>
where
    F: FnMut(&str) -> i64,
{
    let any_focused = outputs.iter().any(|o| o.focused);
    outputs
        .iter()
        .enumerate()
        .map(|(idx, o)| {
            let scale = o.scale.unwrap_or(1.0).max(1.0);
            let transform = parse_transform(o.transform.as_deref());
            let (phys_w, phys_h) = match &o.current_mode {
                Some(mode) if mode.width > 0 && mode.height > 0 => {
                    if transform.swaps_axes() {
                        (mode.height, mode.width)
                    } else {
                        (mode.width, mode.height)
                    }
                }
                _ => (
                    (f64::from(o.rect.width) * scale).round().max(1.0) as u32,
                    (f64::from(o.rect.height) * scale).round().max(1.0) as u32,
                ),
            };
            MonitorGeometry {
                display_id: display_id_for(&o.name),
                name: o.name.clone(),
                logical: LogicalRect {
                    x: o.rect.x,
                    y: o.rect.y,
                    width: o.rect.width.max(1),
                    height: o.rect.height.max(1),
                },
                physical_width: phys_w,
                physical_height: phys_h,
                scale,
                transform,
                focused: if any_focused { o.focused } else { idx == 0 },
            }
        })
        .collect()
}

pub fn monitors() -> Option<Vec<MonitorGeometry>> {
    let outs = outputs()?;
    let ids = crate::wayland::output_display_ids();
    Some(outputs_to_monitors(&outs, |name| {
        ids.get(name).copied().unwrap_or(0)
    }))
}

fn collect_leaf_windows(
    node: &SwayNode,
    out_rect: &SwayRect,
    floating_out: &mut Vec<WindowCandidate>,
    tiled_out: &mut Vec<WindowCandidate>,
    in_floating: bool,
) {
    let is_floating = in_floating || node.node_type == "floating_con";
    let is_leaf = node.nodes.is_empty() && node.floating_nodes.is_empty();
    let is_window = (node.node_type == "con" || node.node_type == "floating_con")
        && is_leaf
        && node.visible.unwrap_or(true);

    if is_window && let Some(rc) = &node.rect {
        let local_x = (rc.x - out_rect.x) as f32;
        let local_y = (rc.y - out_rect.y) as f32;
        let w = rc.width as f32;
        let h = rc.height as f32;
        if w >= 8.0 && h >= 8.0 {
            let class = node
                .app_id
                .clone()
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    node.window_properties
                        .as_ref()
                        .and_then(|p| p.class.clone())
                })
                .unwrap_or_default();
            let title = node.name.clone().unwrap_or_default();
            let cand = WindowCandidate {
                address: format!("sway:{}", node.id),
                class,
                title,
                rect: RectF::new(local_x, local_y, w, h),
            };
            if is_floating {
                floating_out.push(cand);
            } else {
                tiled_out.push(cand);
            }
        }
    }

    for child in &node.floating_nodes {
        collect_leaf_windows(child, out_rect, floating_out, tiled_out, true);
    }
    for child in &node.nodes {
        collect_leaf_windows(child, out_rect, floating_out, tiled_out, is_floating);
    }
}

fn find_focused_window(node: &SwayNode) -> Option<&SwayNode> {
    let is_leaf = node.nodes.is_empty() && node.floating_nodes.is_empty();
    if node.focused && is_leaf && (node.node_type == "con" || node.node_type == "floating_con") {
        return Some(node);
    }
    for child in node.floating_nodes.iter().chain(node.nodes.iter()) {
        if let Some(found) = find_focused_window(child) {
            return Some(found);
        }
    }
    None
}

pub fn parse_visible_windows(
    tree_raw: &[u8],
    outputs: &[SwayOutput],
) -> HashMap<String, Vec<WindowCandidate>> {
    let Ok(root) = serde_json::from_slice::<SwayNode>(tree_raw) else {
        return HashMap::new();
    };
    let active_ws: HashMap<&str, &str> = outputs
        .iter()
        .filter_map(|o| Some((o.name.as_str(), o.current_workspace.as_deref()?)))
        .collect();
    let out_rects: HashMap<&str, &SwayRect> =
        outputs.iter().map(|o| (o.name.as_str(), &o.rect)).collect();

    let mut out: HashMap<String, Vec<WindowCandidate>> = HashMap::new();
    for output_node in &root.nodes {
        if output_node.node_type != "output" {
            continue;
        }
        let Some(out_name) = output_node.name.as_deref() else {
            continue;
        };
        if out_name == "__i3" {
            continue;
        }
        let Some(&out_rect) = out_rects.get(out_name) else {
            continue;
        };
        let target_ws = active_ws.get(out_name).copied();
        let mut floating = Vec::new();
        let mut tiled = Vec::new();
        for ws in &output_node.nodes {
            if ws.node_type != "workspace" {
                continue;
            }
            if let Some(want) = target_ws
                && ws.name.as_deref() != Some(want)
            {
                continue;
            }
            collect_leaf_windows(ws, out_rect, &mut floating, &mut tiled, false);
        }
        floating.extend(tiled);
        if !floating.is_empty() {
            out.insert(out_name.to_string(), floating);
        }
    }
    out
}

pub fn visible_windows_for_outputs(outputs: &[SwayOutput]) -> HashMap<String, Vec<WindowCandidate>> {
    let Ok(raw) = ipc_request(MSG_GET_TREE) else {
        return HashMap::new();
    };
    parse_visible_windows(&raw, outputs)
}

pub fn visible_windows_by_monitor() -> HashMap<String, Vec<WindowCandidate>> {
    let Some(outs) = outputs() else {
        return HashMap::new();
    };
    visible_windows_for_outputs(&outs)
}

pub fn parse_active_window_physical(
    tree_raw: &[u8],
    outputs: &[SwayOutput],
) -> Option<(String, PhysicalRect)> {
    let root: SwayNode = serde_json::from_slice(tree_raw).ok()?;
    for output_node in &root.nodes {
        if output_node.node_type != "output" {
            continue;
        }
        let out_name = output_node.name.as_deref()?;
        if out_name == "__i3" {
            continue;
        }
        if let Some(win) = find_focused_window(output_node) {
            let rc = win.rect.as_ref()?;
            let mon = outputs.iter().find(|o| o.name == out_name)?;
            let scale = mon.scale.unwrap_or(1.0).max(1.0);
            let lx = (rc.x - mon.rect.x).max(0) as f64;
            let ly = (rc.y - mon.rect.y).max(0) as f64;
            let lw = rc.width.max(1) as f64;
            let lh = rc.height.max(1) as f64;
            return Some((
                mon.name.clone(),
                PhysicalRect::new(
                    (lx * scale).round() as u32,
                    (ly * scale).round() as u32,
                    (lw * scale).round() as u32,
                    (lh * scale).round() as u32,
                ),
            ));
        }
    }
    None
}

pub fn active_window_physical() -> Option<(String, PhysicalRect)> {
    let outs = outputs()?;
    let raw = ipc_request(MSG_GET_TREE).ok()?;
    parse_active_window_physical(&raw, &outs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sway_outputs_tree_windows_and_active_window() {
        let outputs_json = br#"[
            {
                "name": "DP-1",
                "active": true,
                "focused": true,
                "scale": 1.5,
                "transform": "normal",
                "rect": { "x": 0, "y": 0, "width": 2560, "height": 1440 },
                "current_mode": { "width": 3840, "height": 2160 },
                "current_workspace": "1"
            },
            {
                "name": "HDMI-A-1",
                "active": false,
                "focused": false,
                "scale": 1.0,
                "rect": { "x": 2560, "y": 0, "width": 1920, "height": 1080 }
            }
        ]"#;
        let outs = parse_outputs(outputs_json).unwrap();
        assert_eq!(outs.len(), 1);
        let mons = outputs_to_monitors(&outs, |_| 7);
        assert_eq!(mons[0].name, "DP-1");
        assert_eq!((mons[0].physical_width, mons[0].physical_height), (3840, 2160));
        assert_eq!(mons[0].scale, 1.5);
        assert!(mons[0].focused);

        let tree_json = br#"{
            "id": 1,
            "type": "root",
            "nodes": [
                {
                    "id": 2,
                    "name": "DP-1",
                    "type": "output",
                    "nodes": [
                        {
                            "id": 3,
                            "name": "1",
                            "type": "workspace",
                            "nodes": [
                                {
                                    "id": 10,
                                    "name": "Terminal",
                                    "type": "con",
                                    "app_id": "foot",
                                    "focused": true,
                                    "visible": true,
                                    "rect": { "x": 100, "y": 50, "width": 800, "height": 600 },
                                    "nodes": [],
                                    "floating_nodes": []
                                }
                            ],
                            "floating_nodes": [
                                {
                                    "id": 11,
                                    "name": "Calculator",
                                    "type": "floating_con",
                                    "app_id": "qalculate",
                                    "focused": false,
                                    "visible": true,
                                    "rect": { "x": 200, "y": 100, "width": 400, "height": 300 },
                                    "nodes": [],
                                    "floating_nodes": []
                                }
                            ]
                        },
                        {
                            "id": 4,
                            "name": "2",
                            "type": "workspace",
                            "nodes": [
                                {
                                    "id": 12,
                                    "name": "Hidden WS",
                                    "type": "con",
                                    "app_id": "browser",
                                    "focused": false,
                                    "visible": true,
                                    "rect": { "x": 0, "y": 0, "width": 1000, "height": 900 },
                                    "nodes": [],
                                    "floating_nodes": []
                                }
                            ],
                            "floating_nodes": []
                        }
                    ],
                    "floating_nodes": []
                }
            ],
            "floating_nodes": []
        }"#;

        let by_mon = parse_visible_windows(tree_json, &outs);
        let dp1 = &by_mon["DP-1"];
        assert_eq!(dp1.len(), 2);
        // Floating window comes first for topmost hit-testing.
        assert_eq!(dp1[0].class, "qalculate");
        assert_eq!(dp1[1].class, "foot");

        let (mon_name, phys) = parse_active_window_physical(tree_json, &outs).unwrap();
        assert_eq!(mon_name, "DP-1");
        assert_eq!(phys, PhysicalRect::new(150, 75, 1200, 900));
    }
}
