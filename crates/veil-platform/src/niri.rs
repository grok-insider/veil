//! What Niri tells over its socket (`$NIRI_SOCKET`, one line of JSON each way).

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;
use veil_core::{LogicalRect, MonitorGeometry, MonitorTransform};

use crate::desktop::Screen;
use crate::socket;

#[derive(Clone, Copy, Debug, Deserialize)]
struct Size {
    width: u32,
    height: u32,
}

#[derive(Clone, Debug, Deserialize)]
struct Logical {
    #[serde(default)]
    x: i32,
    #[serde(default)]
    y: i32,
    width: u32,
    height: u32,
    #[serde(default)]
    scale: Option<f64>,
    #[serde(default)]
    transform: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct Output {
    /// `null` when it is off.
    #[serde(default)]
    logical: Option<Logical>,
    #[serde(default)]
    modes: Vec<Size>,
    /// Which of `modes` is in use.
    #[serde(default)]
    current_mode: Option<usize>,
}

fn socket_path() -> Option<PathBuf> {
    let path = PathBuf::from(std::env::var_os("NIRI_SOCKET").filter(|path| !path.is_empty())?);
    path.exists().then_some(path)
}

/// The configuration that the Niri in charge was told to read when it was started.
pub fn named_config() -> Option<PathBuf> {
    socket::config_of(&socket_path()?)
}

fn ask(path: &Path, request: &str) -> io::Result<Value> {
    let question = format!("\"{request}\"\n");
    let answer = socket::ask(path, question.as_bytes(), socket::LIMIT, |answer| {
        answer.ends_with(b"\n")
    })?;
    let mut answer: Value = serde_json::from_str(&String::from_utf8_lossy(&answer))?;
    match answer
        .get_mut("Ok")
        .and_then(|told| told.get_mut(request))
        .map(Value::take)
    {
        Some(told) if !told.is_null() => Ok(told),
        _ => Err(io::Error::other(format!(
            "Niri does not answer {request}: {answer}"
        ))),
    }
}

fn transform_named(name: &str) -> MonitorTransform {
    match name.to_ascii_lowercase().trim_start_matches('_') {
        "90" => MonitorTransform::Rotate90,
        "180" => MonitorTransform::Rotate180,
        "270" => MonitorTransform::Rotate270,
        "flipped" => MonitorTransform::Flipped,
        "flipped90" => MonitorTransform::Flipped90,
        "flipped180" => MonitorTransform::Flipped180,
        "flipped270" => MonitorTransform::Flipped270,
        _ => MonitorTransform::Normal,
    }
}

fn screens_in(outputs: &Value, focused: Option<&str>) -> Vec<Screen> {
    let Ok(outputs) = BTreeMap::<String, Value>::deserialize(outputs) else {
        return Vec::new();
    };
    outputs
        .into_iter()
        .filter_map(|(name, output)| {
            let output: Output = serde_json::from_value(output).ok()?;
            let logical = output.logical?;
            let scale = logical.scale.filter(|scale| *scale > 0.0).unwrap_or(1.0);
            let transform = transform_named(logical.transform.as_deref().unwrap_or_default());
            let pixels = |points: u32| (f64::from(points) * scale).round().max(1.0) as u32;
            let (width, height) = match output.current_mode.and_then(|mode| output.modes.get(mode))
            {
                Some(mode) if transform.swaps_axes() => (mode.height, mode.width),
                Some(mode) => (mode.width, mode.height),
                None => (pixels(logical.width), pixels(logical.height)),
            };
            Some(Screen {
                geometry: MonitorGeometry {
                    display_id: 0,
                    focused: focused == Some(name.as_str()),
                    picture: None,
                    name,
                    logical: LogicalRect {
                        x: logical.x,
                        y: logical.y,
                        width: logical.width.max(1),
                        height: logical.height.max(1),
                    },
                    physical_width: width,
                    physical_height: height,
                    scale,
                    transform,
                },
                // Niri does not tell.
                asleep: false,
            })
        })
        .collect()
}

pub fn screens() -> Option<Vec<Screen>> {
    let path = socket_path()?;
    let outputs = ask(&path, "Outputs").ok()?;
    let focused = ask(&path, "FocusedOutput").ok();
    let focused = focused.as_ref().and_then(|output| output["name"].as_str());
    Some(screens_in(&outputs, focused)).filter(|screens| !screens.is_empty())
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};

    use super::*;

    const OUTPUTS: &str = r#"{"Ok":{"Outputs":{
        "DP-1":{"name":"DP-1","modes":[{"width":1920,"height":1080},{"width":3840,"height":2160}],"current_mode":1,
            "logical":{"x":0,"y":0,"width":2560,"height":1440,"scale":1.5,"transform":"Normal"}},
        "HDMI-A-1":{"name":"HDMI-A-1","modes":[{"width":1920,"height":1080}],"current_mode":0,
            "logical":{"x":2560,"y":-5,"width":1080,"height":1920,"scale":1.0,"transform":"90"}},
        "eDP-1":{"name":"eDP-1","modes":[],"current_mode":null,"logical":null}}}}"#;

    #[test]
    fn screens_are_read_with_the_mode_in_use() {
        let answer: Value = serde_json::from_str(OUTPUTS).unwrap();
        let screens = screens_in(&answer["Ok"]["Outputs"], Some("HDMI-A-1"));
        let [first, second] = &screens[..] else {
            panic!("one is off: {screens:?}")
        };
        let first = &first.geometry;
        assert_eq!(
            (first.physical_width, first.physical_height, first.scale),
            (3840, 2160, 1.5)
        );
        assert!(!first.focused);
        let second = &second.geometry;
        assert_eq!(
            (second.physical_width, second.physical_height),
            (1080, 1920)
        );
        assert_eq!((second.logical.x, second.logical.y), (2560, -5));
        assert_eq!(second.transform, MonitorTransform::Rotate90);
        assert!(second.focused);
    }

    #[test]
    fn an_answer_is_one_line() {
        const QUESTION: &[u8] = b"\"Outputs\"\n";
        let path = socket::tests::served(QUESTION, |mut caller| {
            caller
                .write_all(OUTPUTS.replace('\n', " ").as_bytes())
                .unwrap();
            caller.write_all(b"\n").unwrap();
            // Niri keeps the connection open.
            let _ = caller.read(&mut [0]);
        });
        assert_eq!(ask(&path, "Outputs").unwrap()["DP-1"]["name"], "DP-1");

        for refusal in [
            r#"{"Err":"no"}"#,
            r#"["no"]"#,
            "no",
            r#"{"Ok":"no"}"#,
            r#"{"Ok":{"Outputs":null}}"#,
        ] {
            let path = socket::tests::served(QUESTION, move |mut caller| {
                writeln!(caller, "{refusal}").unwrap()
            });
            assert!(ask(&path, "Outputs").is_err());
        }
    }
}
