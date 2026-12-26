//! What Hyprland tells over its socket (`$XDG_RUNTIME_DIR/hypr/<instance>/.socket.sock`), in well
//! under a millisecond and without starting a program.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};
use serde_json::Value;
use veil_core::{LogicalRect, MonitorGeometry, MonitorTransform, RectF, WindowCandidate};

use crate::desktop::{Screen, Window};
use crate::{PlatformError, socket};

/// Smaller than this there is nothing in a window to capture.
const LEAST_SIZE: u32 = 16;

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Monitor {
    id: i64,
    name: String,
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    scale: f64,
    transform: u32,
    #[serde(default)]
    focused: bool,
    #[serde(default = "yes")]
    dpms_status: bool,
    #[serde(default, deserialize_with = "workspace_name")]
    active_workspace: String,
    /// The scratchpad shown over the workspace. Empty when none is.
    #[serde(default, deserialize_with = "workspace_name")]
    special_workspace: String,
}

#[derive(Clone, Debug, Deserialize)]
struct Client {
    address: String,
    #[serde(default)]
    class: String,
    #[serde(default)]
    title: String,
    at: [i32; 2],
    size: [u32; 2],
    #[serde(default)]
    monitor: i64,
    #[serde(default)]
    mapped: bool,
    #[serde(default)]
    hidden: bool,
    /// `false` behind a fullscreen window and for the inactive tabs of a group, but not for what is
    /// on a workspace out of sight.
    #[serde(default = "yes")]
    visible: bool,
    #[serde(default)]
    floating: bool,
    #[serde(default)]
    pinned: bool,
    #[serde(default)]
    fullscreen: Value,
    #[serde(default, deserialize_with = "workspace_name")]
    workspace: String,
}

fn yes() -> bool {
    true
}

/// Workspaces go by their name: those with one of their own have no number since Hyprland 0.57.
fn workspace_name<'de, D: Deserializer<'de>>(workspace: D) -> Result<String, D::Error> {
    let workspace = Value::deserialize(workspace)?;
    Ok(workspace["name"].as_str().unwrap_or_default().to_owned())
}

fn list<T: DeserializeOwned>(answer: &[u8]) -> Option<Vec<T>> {
    socket::read(answer).map(socket::known)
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

fn ask(path: &Path, command: &str, limit: Duration) -> io::Result<Vec<u8>> {
    socket::ask(path, command.as_bytes(), limit, |_| false)
}

/// The configuration that the Hyprland in charge was told to read when it was started. Behind a link
/// it goes by the folder of the file itself.
pub fn named_config() -> Option<PathBuf> {
    std::fs::canonicalize(socket::config_of(&socket_path()?)?).ok()
}

/// Have Hyprland read its configuration again, and return what it says is wrong with the file called
/// `name`. When its script has to read that file, `module` is what it calls it. `Ok(false)` when
/// there is no Hyprland in charge.
pub fn reload(name: &str, module: Option<&str>) -> Result<bool, PlatformError> {
    let Some(path) = socket_path() else {
        return Ok(false);
    };
    socket::reloaded("Hyprland", read_again(&path, name, module))
}

fn read_again(path: &Path, name: &str, module: Option<&str>) -> io::Result<Option<String>> {
    const LIMIT: Duration = Duration::from_secs(10);
    let ask = |command: &str| ask(path, command, LIMIT);
    ask("reload")?;
    let errors = ask("configerrors")?;
    if let Some(complaint) = complaint(&errors, name) {
        return Ok(Some(complaint));
    }
    let Some(module) = module else {
        return Ok(None);
    };
    // This makes Hyprland forget its errors, so it comes after them.
    let answer = ask(&format!("eval assert(package.loaded.{module})"))?;
    if answer.trim_ascii() == b"ok" {
        return Ok(None);
    }
    let why = match last_error(&errors) {
        Some(error) => format!(". Its last error is {error}"),
        None => ", or it was started with another one".into(),
    };
    Ok(Some(format!(
        "its script ends before the line that reads {name}{why}"
    )))
}

/// The last of the `errors`, about which more lines can follow. If one ended the script, it is this
/// one, but Hyprland does not say whether it went on.
fn last_error(errors: &[u8]) -> Option<String> {
    let errors = String::from_utf8_lossy(errors);
    let told = errors
        .lines()
        .take_while(|line| *line != "stack traceback:");
    let last = told.filter(|line| line.contains(".lua:")).last()?;
    Some(last.trim_end_matches(':').into())
}

/// The first of the `errors` in a configuration that is about the file called `name`.
fn complaint(errors: &[u8], name: &str) -> Option<String> {
    let errors = String::from_utf8_lossy(errors);
    errors
        .lines()
        .find(|line| line.contains(name))
        .map(|line| line.trim().into())
}

pub fn monitors(path: &Path, limit: Duration) -> io::Result<Option<Vec<Monitor>>> {
    let monitors = list(&ask(path, "j/monitors", limit)?);
    Ok(monitors.filter(|monitors| !monitors.is_empty()))
}

/// The line that Hyprland's configuration needs for Veil to see `screens`, whose pictures do not
/// come. `None` where it asks nobody whether a program may, and when all of them are asleep.
pub fn permission_line(screens: &[&str]) -> Option<&'static str> {
    line_that_permits(&socket_path()?, screens)
}

fn line_that_permits(path: &Path, screens: &[&str]) -> Option<&'static str> {
    #[derive(Deserialize)]
    struct Choice {
        #[serde(default)]
        bool: bool,
        /// What earlier versions say instead.
        #[serde(default)]
        int: i64,
    }
    let ask = |question: &str| ask(path, question, socket::LIMIT).ok();
    let choice: Choice = socket::read(&ask("j/getoption ecosystem:enforce_permissions")?)?;
    if !choice.bool && choice.int == 0 {
        return None;
    }
    let monitors = monitors(path, socket::LIMIT).ok()??;
    let mut awake = monitors.iter().filter(|monitor| monitor.dpms_status);
    if !awake.any(|monitor| screens.contains(&monitor.name.as_str())) {
        return None;
    }
    let status: Option<Value> = ask("j/status").and_then(|answer| socket::read(&answer));
    let is_script = status.is_some_and(|status| status["configProvider"] == "lua");
    Some(if is_script {
        r#"hl.permission(".*/bin/veil", "screencopy", "allow")"#
    } else {
        "permission = .*/bin/veil, screencopy, allow"
    })
}

/// Where the pointer is, in the coordinates the screens are laid out in.
pub fn cursor_pos() -> Option<(f32, f32)> {
    #[derive(Deserialize)]
    struct Pointer {
        x: f32,
        y: f32,
    }
    let answer = ask(&socket_path()?, "j/cursorpos", socket::LIMIT);
    let pointer: Pointer = socket::read(&answer.ok()?)?;
    Some((pointer.x, pointer.y))
}

pub fn active_window(
    path: &Path,
    monitors: &[Monitor],
    limit: Duration,
) -> io::Result<Option<Window>> {
    Ok(in_use(&ask(path, "j/activewindow", limit)?, monitors))
}

fn in_use(answer: &[u8], monitors: &[Monitor]) -> Option<Window> {
    let client: Client = socket::read(answer)?;
    let home = monitors.iter().find(|monitor| monitor.id == client.monitor);
    let mut window = client.window(home.map_or("", |home| &home.name));
    // It is somewhere, also when the screen it was on is gone.
    window.roams |= home.is_none();
    Some(window)
}

/// The windows on every workspace in sight, front to back.
pub fn windows(path: &Path, monitors: &[Monitor]) -> Option<Vec<Window>> {
    let clients = ask(path, "j/clients", socket::LIMIT).ok()?;
    Some(front_to_back(list(&clients)?, monitors))
}

impl Monitor {
    pub fn screen(&self) -> Screen {
        let scale = self.exact_scale();
        let transform = MonitorTransform::from_wl_value(self.transform);
        let (width, height) = if transform.swaps_axes() {
            (self.height, self.width)
        } else {
            (self.width, self.height)
        };
        let points = |pixels: u32| (f64::from(pixels) / scale).round().max(1.0) as u32;
        Screen {
            geometry: MonitorGeometry {
                display_id: 0,
                name: self.name.clone(),
                logical: LogicalRect {
                    x: self.x,
                    y: self.y,
                    width: points(width),
                    height: points(height),
                },
                physical_width: width,
                physical_height: height,
                scale,
                transform,
                focused: self.focused,
                picture: None,
            },
            asleep: !self.dpms_status,
        }
    }

    /// The scale is told with two decimals: 1.67 for 5/3, which makes a screen three points
    /// narrower than it is. It is a multiple of 1/120, and one that divides the pixels unless the
    /// person insisted on another.
    fn exact_scale(&self) -> f64 {
        const PARTS: u32 = 120;
        if self.scale <= 0.0 {
            return 1.0;
        }
        let nearest = (self.scale * f64::from(PARTS)).round() as u32;
        let scale = |parts: u32| f64::from(parts) / f64::from(PARTS);
        let told = |parts: &u32| (scale(*parts) - self.scale).abs() < 0.0051;
        let divides = |parts: &u32| {
            [self.width, self.height]
                .iter()
                .all(|side| (side * PARTS).is_multiple_of(*parts))
        };
        let near = [nearest, nearest.saturating_sub(1), nearest + 1];
        let mut near = near.into_iter().filter(|parts| *parts > 0).filter(told);
        let first = near.clone().next();
        near.find(divides).or(first).map_or(self.scale, scale)
    }

    fn shows(&self, workspace: &str) -> bool {
        !workspace.is_empty()
            && (workspace == self.active_workspace || workspace == self.special_workspace)
    }
}

impl Client {
    fn rect(&self) -> RectF {
        RectF::new(
            self.at[0] as f32,
            self.at[1] as f32,
            self.size[0] as f32,
            self.size[1] as f32,
        )
    }

    fn is_fullscreen(&self) -> bool {
        // A number since 0.42, and before that whether it was.
        self.fullscreen
            .as_i64()
            .unwrap_or_else(|| self.fullscreen.as_bool().unwrap_or(false).into())
            != 0
    }

    /// The window it is, which belongs to the screen called `home`.
    fn window(self, home: &str) -> Window {
        Window {
            home: home.to_owned(),
            roams: self.floating && !self.is_fullscreen(),
            about: WindowCandidate {
                rect: self.rect(),
                address: self.address,
                class: self.class,
                title: self.title,
            },
        }
    }
}

/// `clients` are listed from the back to the front, but not all on the same level.
fn front_to_back(clients: Vec<Client>, monitors: &[Monitor]) -> Vec<Window> {
    let mut seen: Vec<(Client, &Monitor)> = clients
        .into_iter()
        .rev()
        .filter(|client| client.mapped && !client.hidden && client.visible)
        .filter(|client| client.size.iter().all(|size| *size >= LEAST_SIZE))
        .filter_map(|client| {
            let home = monitors
                .iter()
                .find(|monitor| monitor.id == client.monitor)?;
            (client.pinned || home.shows(&client.workspace)).then_some((client, home))
        })
        .collect();
    seen.sort_by_key(|(client, home)| {
        let special = !client.workspace.is_empty() && client.workspace == home.special_workspace;
        (
            !(client.pinned && client.floating),
            !special,
            !client.floating,
        )
    });
    seen.into_iter()
        .map(|(client, home)| client.window(&home.name))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::socket::tests::served_in_turn;

    fn hyprland(turns: &[(&'static str, &str)]) -> PathBuf {
        let turns = turns.iter().map(|(question, answer)| {
            let answer = answer.as_bytes().to_vec();
            (question.as_bytes(), Duration::ZERO, answer)
        });
        served_in_turn(turns.collect())
    }

    fn monitors(json: &str) -> Vec<Monitor> {
        list(json.as_bytes()).unwrap()
    }

    /// On workspace 1, with nothing special about it but for what `more` says.
    fn client(address: &str, more: &str) -> String {
        format!(
            r#"{{"address":"{address}","class":"app","title":"t","at":[10,20],"size":[300,200],"monitor":0,
                "mapped":true,"hidden":false,"visible":true,"floating":false,"pinned":false,"fullscreen":0,
                "workspace":{{"id":1,"name":"1"}}{more}}}"#
        )
    }

    fn order(clients: &[String], monitors: &[Monitor]) -> Vec<String> {
        // The last of two fields with the same name counts.
        let clients = clients
            .iter()
            .map(|client| serde_json::from_str::<Value>(client).unwrap());
        let clients = serde_json::to_vec(&clients.collect::<Vec<_>>()).unwrap();
        let windows = front_to_back(list(&clients).unwrap(), monitors);
        windows
            .into_iter()
            .map(|window| window.about.address)
            .collect()
    }

    const ONE: &str = r#"[{"id":0,"name":"DP-1","x":0,"y":0,"width":2560,"height":1440,"scale":1.0,
        "transform":0,"focused":true,"activeWorkspace":{"id":1,"name":"1"},
        "specialWorkspace":{"id":0,"name":""}}]"#;

    #[test]
    fn only_errors_in_the_file_that_was_asked_about_count() {
        let errors = b"/home/me/.config/hypr/hyprland.lua:7: hl.config: unknown field 'x'\n\
            /home/me/.config/hypr/veil.lua:9: hl.bind: failed to create bind: Unknown key: Hyper\n";
        assert!(
            complaint(errors, "veil.lua")
                .unwrap()
                .ends_with("Unknown key: Hyper")
        );
        assert_eq!(complaint(errors, "veil.conf"), None);
        assert_eq!(complaint(b"\n", "veil.lua"), None);
    }

    #[test]
    fn a_script_that_ends_before_it_reads_the_file_is_told() {
        const LOADED: &str = "eval assert(package.loaded.veil)";
        const NOT_LOADED: &str =
            r#"error: [string "return assert(package.loaded.veil);"]:1: assertion failed!"#;
        const GOES_ON: &str = "/home/me/.config/hypr/hyprland.lua:7: unknown config key 'x'\n";
        const ENDS_IT: &str = "/home/me/.config/hypr/hyprland.lua:9: module 'x' not found:\n\
            no file '/home/me/.config/hypr/x.lua'\n\
            stack traceback:\n[C]: in global 'require'\n\
            /home/me/.config/hypr/hyprland.lua:9: in main chunk\n";
        let read = |errors: &str, answer: &str| {
            let turns = [("reload", "ok"), ("configerrors", errors), (LOADED, answer)];
            read_again(&hyprland(&turns), "veil.lua", Some("veil")).unwrap()
        };
        assert_eq!(read(GOES_ON, "ok"), None);
        assert_eq!(
            read(&format!("{GOES_ON}{ENDS_IT}"), NOT_LOADED).unwrap(),
            "its script ends before the line that reads veil.lua. Its last error is \
             /home/me/.config/hypr/hyprland.lua:9: module 'x' not found"
        );
        // The others are from one that reads no script: since 0.55, and before.
        for answer in [
            NOT_LOADED,
            "eval is only supported with the lua config manager",
            "unknown request",
        ] {
            assert_eq!(
                read("\n", answer).unwrap(),
                "its script ends before the line that reads veil.lua, or it was started with \
                 another one"
            );
        }

        // Nothing more is asked about a file that is not read that way.
        let turns = [("reload", "ok"), ("configerrors", GOES_ON)];
        let read = read_again(&hyprland(&turns), "veil.conf", None);
        assert_eq!(read.unwrap(), None);
    }

    #[test]
    fn the_line_that_permits_veil_to_see_the_screens_is_told_where_it_is_needed() {
        const OPTION: &str = "j/getoption ecosystem:enforce_permissions";
        let line = |option: &str, status: &str| {
            let turns = [(OPTION, option), ("j/monitors", ONE), ("j/status", status)];
            line_that_permits(&hyprland(&turns), &["DP-2", "DP-1"])
        };
        let on = r#"{"option": "ecosystem:enforce_permissions", "bool": true, "set": true }"#;
        assert_eq!(
            line(
                on,
                "{\n    \"configProvider\": \"lua\",\n    \"backend\": \"drm\"\n}\n"
            ),
            Some(r#"hl.permission(".*/bin/veil", "screencopy", "allow")"#)
        );
        let on = r#"{"option": "ecosystem:enforce_permissions", "int": 1, "set": true }"#;
        assert_eq!(
            line(on, "unknown request"),
            Some("permission = .*/bin/veil, screencopy, allow")
        );
        // No picture comes of a screen that is gone or asleep, whoever is allowed to see it.
        let asleep = ONE.replace("0,\"focused\"", "0,\"dpmsStatus\":false,\"focused\"");
        assert!(monitors(&asleep)[0].screen().asleep);
        for (screens, screen) in [(ONE, "DP-2"), (&*asleep, "DP-1")] {
            let turns = [(OPTION, on), ("j/monitors", screens)];
            let line = line_that_permits(&hyprland(&turns), &[screen]);
            assert_eq!(line, None, "{screen}");
        }
        for off in [
            r#"{"option": "ecosystem:enforce_permissions", "bool": false, "set": false }"#,
            r#"{"option": "ecosystem:enforce_permissions", "int": 0, "set": false }"#,
            "no such option",
        ] {
            let line = line_that_permits(&hyprland(&[(OPTION, off)]), &["DP-1"]);
            assert_eq!(line, None, "{off}");
        }
    }

    #[test]
    fn a_scale_told_with_two_decimals_is_made_exact() {
        for ((width, height), told, points) in [
            ((1920, 1080), "1.00", (1920, 1080)),
            ((3840, 2160), "1.50", (2560, 1440)),
            ((2560, 1440), "1.67", (1536, 864)),
            ((2560, 1440), "1.33", (1920, 1080)),
            ((2560, 1440), "1.07", (2400, 1350)),
            ((2880, 1800), "1.88", (1536, 960)),
        ] {
            let one = ONE
                .replace("2560", &width.to_string())
                .replace("1440", &height.to_string())
                .replace("1.0,", &format!("{told},"));
            let screen = monitors(&one)[0].screen().geometry;
            assert_eq!(
                (screen.logical.width, screen.logical.height),
                points,
                "{told}"
            );
        }
    }

    #[test]
    fn workspaces_without_a_number_are_understood() {
        let two = monitors(
            r#"[{"id":0,"name":"DP-1","x":0,"y":0,"width":2560,"height":1440,"scale":1.0,"transform":0,
                 "focused":false,"dpmsStatus":false,"activeWorkspace":{"id":1,"name":"1"}},
                {"id":1,"name":"DP-2","x":2560,"y":-10,"width":2560,"height":1440,"scale":1.6,"transform":1,
                 "focused":true,"dpmsStatus":true,
                 "activeWorkspace":{"address":"web","type":"normal","name":"web"},"specialWorkspace":null}]"#,
        );
        let [first, second] = [two[0].screen(), two[1].screen()];
        assert!(first.asleep && !first.geometry.focused);
        assert!(!second.asleep && second.geometry.focused);
        assert_eq!(
            (
                second.geometry.physical_width,
                second.geometry.physical_height
            ),
            (1440, 2560)
        );
        let logical = LogicalRect {
            x: 2560,
            y: -10,
            width: 900,
            height: 1600,
        };
        assert_eq!(second.geometry.logical, logical);

        let hidden_scratchpad =
            r#","workspace":{"address":"special:magic","type":"special","name":"special:magic"}"#;
        let clients = [
            client("normal", ""),
            client("scratch", hidden_scratchpad),
            client("odd", r#","at":7"#),
        ];
        assert_eq!(
            order(&clients, &monitors(ONE)),
            ["normal"],
            "one odd window does not hide the others"
        );
        let named = client(
            "named",
            r#","monitor":1,"workspace":{"type":"normal","name":"web"}"#,
        );
        assert_eq!(order(&[named], &two), ["named"]);
    }

    #[test]
    fn windows_are_listed_from_the_front() {
        let mut one = monitors(ONE);
        let floating = r#","floating":true"#;
        let special = r#","workspace":{"name":"special:magic"}"#;
        let clients = [
            client("tiled below", ""),
            client("floating below", floating),
            client("scratch", special),
            client("floating above", floating),
            client(
                "pinned",
                r#","floating":true,"pinned":true,"workspace":{"id":2,"name":"2"}"#,
            ),
            client("tiled above", ""),
        ];
        let without_scratch = [
            "pinned",
            "floating above",
            "floating below",
            "tiled above",
            "tiled below",
        ];
        assert_eq!(order(&clients, &one), without_scratch);
        one[0].special_workspace = "special:magic".into();
        assert_eq!(
            order(&clients, &one)[..3],
            ["pinned", "scratch", "floating above"]
        );
    }

    #[test]
    fn windows_out_of_sight_are_not_offered() {
        let clients = [
            client("fullscreen", r#","fullscreen":2"#),
            client("behind it", r#","visible":false"#),
            client("other workspace", r#","workspace":{"id":2,"name":"2"}"#),
            client("closing", r#","mapped":false"#),
            client("tiny", r#","size":[1,1]"#),
            client("no monitor", r#","monitor":-1"#),
        ];
        assert_eq!(order(&clients, &monitors(ONE)), ["fullscreen"]);
    }

    #[test]
    fn a_title_in_no_encoding_known_does_not_hide_the_windows() {
        let old = client("old", "")
            .replace(r#""title":"t""#, r#""title":"caf@""#)
            .into_bytes();
        let old: Vec<u8> = old
            .into_iter()
            .map(|byte| if byte == b'@' { 0xe9 } else { byte })
            .collect();
        let both = [&b"["[..], client("one", "").as_bytes(), b",", &old, b"]"].concat();
        let windows = front_to_back(list(&both).unwrap(), &monitors(ONE));
        let titles: Vec<&str> = windows
            .iter()
            .map(|window| window.about.title.as_str())
            .collect();
        assert_eq!(titles, ["caf\u{fffd}", "t"]);
        assert_eq!(in_use(&old, &monitors(ONE)).unwrap().about.address, "old");
    }

    #[test]
    fn the_window_in_use_belongs_to_a_screen_unless_it_floats() {
        let one = monitors(ONE);
        let seen = |more: &str| {
            let window: Value = serde_json::from_str(&client("it", more)).unwrap();
            let window = in_use(&serde_json::to_vec(&window).unwrap(), &one).unwrap();
            (window.home, window.roams)
        };
        assert_eq!(seen(""), ("DP-1".into(), false));
        assert_eq!(seen(r#","floating":true"#), ("DP-1".into(), true));
        assert_eq!(
            seen(r#","floating":true,"fullscreen":2"#),
            ("DP-1".into(), false)
        );
        assert_eq!(
            seen(r#","monitor":7"#),
            (String::new(), true),
            "its screen was unplugged"
        );
    }

    #[test]
    fn no_active_window_is_not_an_error() {
        assert!(in_use(b"{}", &monitors(ONE)).is_none());
        assert!(list::<Monitor>(b"unknown request").is_none());
        assert_eq!(list::<Monitor>(b"[{}, 3, null]").unwrap().len(), 0);
    }
}
