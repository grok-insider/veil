//! What Sway tells over its socket (`$SWAYSOCK`, with the framing of i3).

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Deserializer};
use veil_core::{LogicalRect, MonitorGeometry, MonitorTransform, RectF, WindowCandidate};

use crate::desktop::{Screen, Window};
use crate::{PlatformError, socket};

const MAGIC: &[u8; 6] = b"i3-ipc";
/// The magic, how long what follows is, and what kind of message it is.
const HEADER: usize = 14;
const RUN_COMMAND: u32 = 0;
const GET_OUTPUTS: u32 = 3;
const GET_TREE: u32 = 4;
const GET_VERSION: u32 = 7;
/// It reads its whole configuration, with everything that is included.
const RELOAD_LIMIT: Duration = Duration::from_secs(10);
/// Smaller than this there is nothing in a window to capture.
const LEAST_SIZE: i32 = 16;

/// Its size is below nothing when the titles of a stack take more than there is.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
struct Rect {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

#[derive(Clone, Debug, Deserialize)]
struct Mode {
    width: u32,
    height: u32,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Output {
    name: String,
    #[serde(default)]
    active: bool,
    #[serde(default)]
    focused: bool,
    #[serde(default)]
    power: Option<bool>,
    /// What `power` was called at first, and is still called too.
    #[serde(default)]
    dpms: Option<bool>,
    #[serde(default)]
    scale: Option<f64>,
    #[serde(default)]
    transform: Option<String>,
    rect: Rect,
    #[serde(default)]
    current_mode: Option<Mode>,
    #[serde(default)]
    current_workspace: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Node {
    id: i64,
    name: Option<String>,
    #[serde(rename = "type")]
    kind: String,
    app_id: Option<String>,
    window_properties: Option<Properties>,
    focused: bool,
    visible: Option<bool>,
    fullscreen_mode: u8,
    rect: Rect,
    #[serde(deserialize_with = "each")]
    nodes: Vec<Node>,
    #[serde(deserialize_with = "each")]
    floating_nodes: Vec<Node>,
}

#[derive(Clone, Debug, Deserialize)]
struct Properties {
    #[serde(default)]
    class: Option<String>,
}

/// One told in an odd way does not hide the others.
fn each<'de, D: Deserializer<'de>>(nodes: D) -> Result<Vec<Node>, D::Error> {
    Vec::deserialize(nodes).map(socket::known)
}

pub fn socket_path() -> Option<PathBuf> {
    let path = PathBuf::from(std::env::var_os("SWAYSOCK").filter(|path| !path.is_empty())?);
    path.exists().then_some(path)
}

fn ask(path: &Path, kind: u32, limit: Duration) -> io::Result<Vec<u8>> {
    send(path, kind, "", limit)
}

fn send(path: &Path, kind: u32, words: &str, limit: Duration) -> io::Result<Vec<u8>> {
    let mut question = MAGIC.to_vec();
    question.extend_from_slice(&(words.len() as u32).to_le_bytes());
    question.extend_from_slice(&kind.to_le_bytes());
    question.extend_from_slice(words.as_bytes());
    let mut answer = socket::ask(path, &question, limit, |answer| whole(answer) == Some(true))?;
    if whole(&answer) != Some(true) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "not an answer from Sway",
        ));
    }
    Ok(answer.split_off(HEADER))
}

/// Whether the answer is all there, or `None` when it cannot be told yet.
fn whole(answer: &[u8]) -> Option<bool> {
    let header = answer.first_chunk::<HEADER>()?;
    let length = u32::from_le_bytes([header[6], header[7], header[8], header[9]]) as usize;
    Some(header.starts_with(MAGIC) && answer.len() - HEADER >= length)
}

fn active(answer: &[u8]) -> Option<Vec<Output>> {
    let outputs: Vec<Output> = socket::read(answer)?;
    let active: Vec<Output> = outputs.into_iter().filter(|output| output.active).collect();
    (!active.is_empty()).then_some(active)
}

pub fn outputs(path: &Path, limit: Duration) -> io::Result<Option<Vec<Output>>> {
    Ok(active(&ask(path, GET_OUTPUTS, limit)?))
}

fn tree(path: &Path, limit: Duration) -> io::Result<Option<Node>> {
    Ok(socket::read(&ask(path, GET_TREE, limit)?))
}

/// The windows on every workspace in sight, front to back.
pub fn windows(path: &Path, outputs: &[Output]) -> Option<Vec<Window>> {
    Some(front_to_back(&tree(path, socket::LIMIT).ok()??, outputs))
}

pub fn active_window(path: &Path, limit: Duration) -> io::Result<Option<Window>> {
    Ok(tree(path, limit)?.as_ref().and_then(in_use))
}

/// The configuration that the Sway in charge has read, which includes the others.
pub fn loaded_config() -> Option<PathBuf> {
    #[derive(Deserialize)]
    struct Version {
        loaded_config_file_name: PathBuf,
    }
    let answer = ask(&socket_path()?, GET_VERSION, socket::LIMIT);
    let version: Version = socket::read(&answer.ok()?)?;
    Some(version.loaded_config_file_name)
}

/// Have Sway read its configuration again. It keeps the one it has when it finds an error, and says
/// so. `Ok(false)` when there is no Sway in charge.
pub fn reload() -> Result<bool, PlatformError> {
    let Some(path) = socket_path() else {
        return Ok(false);
    };
    let answer = send(&path, RUN_COMMAND, "reload", RELOAD_LIMIT);
    socket::reloaded("Sway", answer.map(|answer| refusal(&answer)))
}

/// Why Sway did not do what it was told to.
fn refusal(answer: &[u8]) -> Option<String> {
    #[derive(Deserialize)]
    struct Done {
        success: bool,
        #[serde(default)]
        error: String,
    }
    let done: Vec<Done> = serde_json::from_slice(answer).unwrap_or_default();
    done.into_iter()
        .find(|done| !done.success)
        .map(|done| done.error)
}

impl Rect {
    fn size(self) -> (u32, u32) {
        (self.width.max(0) as u32, self.height.max(0) as u32)
    }
}

impl From<Rect> for RectF {
    fn from(rect: Rect) -> Self {
        let (width, height) = rect.size();
        Self::new(rect.x as f32, rect.y as f32, width as f32, height as f32)
    }
}

/// Sway counts its quarter turns clockwise and Wayland the other way round, but only when nothing
/// is mirrored.
fn transform_named(name: &str) -> MonitorTransform {
    match name {
        "90" => MonitorTransform::Rotate270,
        "180" => MonitorTransform::Rotate180,
        "270" => MonitorTransform::Rotate90,
        "flipped" => MonitorTransform::Flipped,
        "flipped-90" => MonitorTransform::Flipped90,
        "flipped-180" => MonitorTransform::Flipped180,
        "flipped-270" => MonitorTransform::Flipped270,
        _ => MonitorTransform::Normal,
    }
}

impl Output {
    pub fn screen(&self) -> Screen {
        let scale = self.scale.filter(|scale| *scale > 0.0).unwrap_or(1.0);
        let transform = transform_named(self.transform.as_deref().unwrap_or_default());
        let pixels = |points: u32| (f64::from(points) * scale).round().max(1.0) as u32;
        let points = self.rect.size();
        let mode = self
            .current_mode
            .as_ref()
            .filter(|mode| mode.width > 0 && mode.height > 0);
        let (width, height) = match mode {
            Some(mode) if transform.swaps_axes() => (mode.height, mode.width),
            Some(mode) => (mode.width, mode.height),
            None => (pixels(points.0), pixels(points.1)),
        };
        Screen {
            geometry: MonitorGeometry {
                display_id: 0,
                name: self.name.clone(),
                logical: LogicalRect {
                    x: self.rect.x,
                    y: self.rect.y,
                    width: points.0.max(1),
                    height: points.1.max(1),
                },
                physical_width: width,
                physical_height: height,
                scale,
                transform,
                focused: self.focused,
                picture: None,
            },
            asleep: self.power.or(self.dpms) == Some(false),
        }
    }
}

impl Node {
    fn is_window(&self) -> bool {
        self.nodes.is_empty()
            && self.floating_nodes.is_empty()
            && (self.kind == "con" || self.kind == "floating_con")
    }

    fn children(&self) -> impl Iterator<Item = &Self> {
        self.floating_nodes.iter().chain(&self.nodes)
    }

    fn about(&self) -> WindowCandidate {
        let class = self
            .window_properties
            .as_ref()
            .and_then(|properties| properties.class.clone());
        WindowCandidate {
            address: format!("sway:{}", self.id),
            class: self
                .app_id
                .clone()
                .filter(|id| !id.is_empty())
                .or(class)
                .unwrap_or_default(),
            title: self.name.clone().unwrap_or_default(),
            rect: self.rect.into(),
        }
    }

    /// Whether the part of it over another screen is seen there, which `around` says of what it is
    /// in. So it is with what floats, and with all that is in a split over every screen.
    fn roams(&self, around: bool) -> bool {
        const ON_ITS_SCREEN: u8 = 1;
        const ON_ALL: u8 = 2;
        match self.fullscreen_mode {
            ON_ITS_SCREEN => false,
            ON_ALL => true,
            _ => around,
        }
    }

    /// The window it is, on the screen called `home`.
    fn window(&self, home: &str, roams: bool) -> Window {
        Window {
            about: self.about(),
            home: home.to_owned(),
            roams,
        }
    }
}

/// The window in use in `node`, and whether it roams.
fn focused(node: &Node, around: bool) -> Option<(&Node, bool)> {
    let roams = node.roams(around);
    if node.focused && node.is_window() {
        return Some((node, roams));
    }
    node.children().find_map(|child| focused(child, roams))
}

fn in_use(root: &Node) -> Option<Window> {
    root.nodes.iter().find_map(|output| {
        let home = output.name.as_deref().unwrap_or_default();
        output.nodes.iter().find_map(|workspace| {
            let floating = workspace.floating_nodes.iter().map(|node| (node, true));
            let tiled = workspace.nodes.iter().map(|node| (node, false));
            floating.chain(tiled).find_map(|(node, floats)| {
                let (window, roams) = focused(node, floats)?;
                Some(window.window(home, roams))
            })
        })
    })
}

fn front_to_back(root: &Node, outputs: &[Output]) -> Vec<Window> {
    let (mut floating, mut tiled) = (Vec::new(), Vec::new());
    for output in outputs {
        let workspaces = root
            .nodes
            .iter()
            .filter(|node| node.kind == "output" && node.name.as_ref() == Some(&output.name))
            .flat_map(|node| &node.nodes)
            .filter(|node| node.kind == "workspace")
            .filter(|node| {
                output.current_workspace.is_none() || node.name == output.current_workspace
            });
        for workspace in workspaces {
            // Sway lists what floats from the back to the front.
            for node in workspace.floating_nodes.iter().rev() {
                leaves(node, &output.name, true, &mut floating);
            }
            for node in &workspace.nodes {
                leaves(node, &output.name, false, &mut tiled);
            }
        }
    }
    floating.append(&mut tiled);
    floating
}

fn leaves(node: &Node, home: &str, around: bool, windows: &mut Vec<Window>) {
    let roams = node.roams(around);
    let large = node.rect.width >= LEAST_SIZE && node.rect.height >= LEAST_SIZE;
    if node.is_window() && large && node.visible.unwrap_or(true) {
        windows.push(node.window(home, roams));
    }
    for child in node.children() {
        leaves(child, home, roams, windows);
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::thread;
    use std::time::Duration;

    use super::*;

    const OUTPUTS: &str = r#"[
        {"name":"DP-1","active":true,"focused":true,"dpms":true,"power":true,"scale":1.5,"transform":"normal",
         "rect":{"x":0,"y":0,"width":2560,"height":1440},"current_mode":{"width":3840,"height":2160},
         "current_workspace":"1"},
        {"name":"DP-2","active":true,"focused":false,"power":false,"scale":0.5,"transform":"90",
         "rect":{"x":2560,"y":-40,"width":2160,"height":3840},"current_mode":{"width":1920,"height":1080},
         "current_workspace":"3"},
        {"name":"HDMI-A-1","active":false,"rect":{"x":0,"y":0,"width":0,"height":0}}]"#;

    fn window(id: i64, kind: &str, more: &str) -> String {
        format!(
            r#"{{"id":{id},"type":"{kind}","name":"window {id}","app_id":"app","visible":true,
                "rect":{{"x":{id},"y":20,"width":300,"height":200}},"nodes":[],"floating_nodes":[]{more}}}"#
        )
    }

    fn tree(workspace: &str) -> Node {
        let json = format!(
            r#"{{"type":"root","nodes":[
                {{"type":"output","name":"__i3","nodes":[{{"type":"workspace","name":"__i3_scratch",
                    "floating_nodes":[{}]}}]}},
                {{"type":"output","name":"DP-1","nodes":[
                    {{"type":"workspace","name":"1",{workspace}}},
                    {{"type":"workspace","name":"2","nodes":[{}]}}]}}]}}"#,
            window(90, "floating_con", ""),
            window(91, "con", ""),
        );
        // By way of a `Value`: of a key that is there twice, the last one counts.
        serde_json::from_value(serde_json::from_str(&json).unwrap()).unwrap()
    }

    #[test]
    fn screens_are_read_whatever_their_scale_and_turn() {
        let outputs = active(OUTPUTS.as_bytes()).unwrap();
        let [first, second] = &outputs[..] else {
            panic!("one is off")
        };
        let first = first.screen();
        assert_eq!(
            (
                first.geometry.physical_width,
                first.geometry.physical_height
            ),
            (3840, 2160)
        );
        assert!(first.geometry.focused && !first.asleep);
        let second = second.screen();
        assert_eq!(
            (
                second.geometry.physical_width,
                second.geometry.physical_height
            ),
            (1080, 1920)
        );
        assert_eq!(
            (second.geometry.scale, second.geometry.logical.y),
            (0.5, -40)
        );
        assert_eq!(second.geometry.transform, MonitorTransform::Rotate270);
        assert!(second.asleep);
        assert!(active(b"[]").is_none());
        assert!(active(b"nonsense").is_none());
    }

    #[test]
    fn a_command_that_sway_refuses_is_told_from_one_it_obeys() {
        let refused = br#"[ { "success": false, "parse_error": false, "error": "Error(s) reloading config." } ]"#;
        assert_eq!(
            refusal(refused).as_deref(),
            Some("Error(s) reloading config.")
        );
        assert_eq!(refusal(br#"[ { "success": true } ]"#), None);
    }

    #[test]
    fn windows_are_listed_from_the_front() {
        let tree = tree(&format!(
            r#""nodes":[{},{{"id":7,"type":"con","nodes":[{},{}]}}],"floating_nodes":[{},{}]"#,
            window(1, "con", ""),
            window(2, "con", r#","visible":false"#),
            window(
                3,
                "con",
                r#","app_id":null,"window_properties":{"class":"XTerm"},"focused":true"#
            ),
            window(4, "floating_con", ""),
            window(5, "floating_con", ""),
        ));
        let windows = front_to_back(&tree, &active(OUTPUTS.as_bytes()).unwrap());
        let listed: Vec<_> = windows
            .iter()
            .map(|window| (window.about.address.as_str(), window.roams))
            .collect();
        assert_eq!(
            listed,
            [
                ("sway:5", true),
                ("sway:4", true),
                ("sway:1", false),
                ("sway:3", false)
            ]
        );
        assert_eq!(windows[3].about.class, "XTerm");
        assert_eq!(windows[0].home, "DP-1");
        let in_use = in_use(&tree).unwrap();
        assert_eq!(
            (
                in_use.about.address.as_str(),
                in_use.home.as_str(),
                in_use.roams
            ),
            ("sway:3", "DP-1", false)
        );
    }

    #[test]
    fn an_empty_workspace_has_no_window_in_use() {
        assert!(in_use(&tree(r#""focused":true,"nodes":[]"#)).is_none());
    }

    #[test]
    fn a_window_over_the_whole_screen_does_not_reach_the_next() {
        let roams = |more: &str| {
            let window = window(1, "floating_con", &format!(r#","focused":true{more}"#));
            in_use(&tree(&format!(r#""floating_nodes":[{window}]"#)))
                .unwrap()
                .roams
        };
        assert!(roams(""));
        assert!(!roams(r#","fullscreen_mode":1"#));
        assert!(roams(r#","fullscreen_mode":2"#), "it is over all of them");
    }

    #[test]
    fn what_is_in_a_split_goes_as_far_as_the_split() {
        let roams = |mode: u8| {
            let (left, right) = (window(2, "con", ""), window(3, "con", r#","focused":true"#));
            let split = format!(
                r#"{{"id":7,"type":"con","fullscreen_mode":{mode},"nodes":[{left},{right}]}}"#
            );
            let beside = window(1, "con", "");
            let tree = tree(&format!(r#""nodes":[{beside},{split}]"#));
            let listed = front_to_back(&tree, &active(OUTPUTS.as_bytes()).unwrap());
            let listed: Vec<bool> = listed.iter().map(|window| window.roams).collect();
            (in_use(&tree).unwrap().roams, listed)
        };
        assert_eq!(roams(0), (false, vec![false, false, false]));
        assert_eq!(roams(1), (false, vec![false, false, false]));
        assert_eq!(roams(2), (true, vec![false, true, true]));
    }

    #[test]
    fn a_window_told_in_an_odd_way_does_not_hide_the_others() {
        let below_nothing = r#","rect":{"x":0,"y":0,"width":300,"height":-24}"#;
        let tree = tree(&format!(
            r#""nodes":[{},{},{}],"floating_nodes":[{}]"#,
            window(1, "con", below_nothing),
            window(2, "con", r#","rect":"nowhere""#),
            window(3, "con", ""),
            window(4, "floating_con", r#","rect":{"x":0.5}"#),
        ));
        let windows = front_to_back(&tree, &active(OUTPUTS.as_bytes()).unwrap());
        let listed: Vec<_> = windows
            .iter()
            .map(|window| window.about.address.as_str())
            .collect();
        assert_eq!(listed, ["sway:3"]);
    }

    #[test]
    fn a_title_in_no_encoding_known_does_not_hide_the_windows() {
        let title = [
            &br#"{"type":"root","nodes":[{"type":"output","name":"caf"#[..],
            b"\xe9",
            br#""}]}"#,
        ]
        .concat();
        let root: Node = socket::read(&title).unwrap();
        assert_eq!(root.nodes[0].name.as_deref(), Some("caf\u{fffd}"));
    }

    #[test]
    fn an_answer_is_as_long_as_it_says() {
        let framed = |body: &[u8], length: u32| {
            let mut answer = MAGIC.to_vec();
            answer.extend_from_slice(&length.to_le_bytes());
            answer.extend_from_slice(&GET_TREE.to_le_bytes());
            answer.extend_from_slice(body);
            answer
        };
        let whole = framed(b"{}", 2);
        const QUESTION: &[u8] = b"i3-ipc\0\0\0\0\x04\0\0\0";
        let path = socket::tests::served(QUESTION, move |mut caller| {
            for part in whole.chunks(5) {
                caller.write_all(part).unwrap();
                thread::sleep(Duration::from_millis(5));
            }
            // Sway keeps the connection open.
            let _ = caller.read(&mut [0]);
        });
        assert_eq!(ask(&path, GET_TREE, socket::LIMIT).unwrap(), b"{}");
        for wrong in [
            framed(b"{}", 90),
            b"HTTP/1.1 400 Bad Request".to_vec(),
            Vec::new(),
        ] {
            let path = socket::tests::served(QUESTION, move |mut caller| {
                caller.write_all(&wrong).unwrap()
            });
            assert!(ask(&path, GET_TREE, socket::LIMIT).is_err());
        }
    }
}
