//! Reading a hand-written configuration file without losing it to one mistake: every value that
//! makes sense is kept, and what does not is reported and replaced by its default.

use std::fmt;

use toml::{Table, Value};

use crate::command_line::CommandLine;
use crate::config::{Config, ConfigError};
use crate::pixel::Rgba8;
use crate::shortcut::Shortcut;
use crate::{filename, folders, variables};

/// Sections for parts that Veil had once. They are worth no complaint.
const GONE: [&str; 1] = ["syl"];

/// One value (or the whole file) that could not be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigProblem {
    /// `section.key`, or empty when the file is not TOML.
    pub key: String,
    pub reason: String,
}

impl fmt::Display for ConfigProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.key.is_empty() {
            write!(f, "{}", self.reason)
        } else {
            write!(f, "{}: {}", self.key, self.reason)
        }
    }
}

/// A configuration together with everything that was wrong with the text it came from.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ConfigFile {
    pub config: Config,
    pub problems: Vec<ConfigProblem>,
    /// The text is not TOML, so none of it was used. Writing the configuration back would destroy
    /// whatever its author meant.
    pub unreadable: bool,
}

impl ConfigFile {
    pub fn read(text: &str) -> Self {
        let written: Table = match text.parse() {
            Ok(table) => table,
            Err(err) => {
                let reason = format!("this is not valid TOML: {}", one_line(&err));
                return Self {
                    problems: vec![ConfigProblem {
                        key: String::new(),
                        reason,
                    }],
                    unreadable: true,
                    ..Self::default()
                };
            }
        };
        let known = as_table(&Config::default()).unwrap_or_default();
        let mut problems = Vec::new();
        let mut kept = Table::new();
        for (section, value) in written {
            if GONE.contains(&section.as_str()) {
                continue;
            }
            let Some(known_keys) = known.get(&section).and_then(Value::as_table) else {
                problems.push(ConfigProblem {
                    key: section,
                    reason: "there is no such setting".into(),
                });
                continue;
            };
            let Value::Table(keys) = value else {
                problems.push(ConfigProblem {
                    reason: format!("this is a section, write it as [{section}]"),
                    key: section,
                });
                continue;
            };
            let mut kept_keys = Table::new();
            for (key, value) in keys {
                let path = format!("{section}.{key}");
                let Some(default) = known_keys.get(&key) else {
                    problems.push(ConfigProblem {
                        key: path,
                        reason: "there is no such setting".into(),
                    });
                    continue;
                };
                match problem_with(&section, &key, value.clone()) {
                    None => {
                        kept_keys.insert(key, value);
                    }
                    Some(reason) => {
                        problems.push(ConfigProblem {
                            key: path,
                            reason: format!("{reason}; using {default}"),
                        });
                    }
                }
            }
            kept.insert(section, Value::Table(kept_keys));
        }
        // Every value was accepted on its own, so together they form a configuration.
        let mut config: Config = kept.try_into().unwrap_or_default();
        let written = config.clone();
        config.clamp();
        problems.extend(out_of_limits(&written, &config));
        Self {
            config,
            problems,
            unreadable: false,
        }
    }
}

/// The numbers of `written` that had to change for `config`, which has all of them within limits.
fn out_of_limits(written: &Config, config: &Config) -> Vec<ConfigProblem> {
    let number = |value: &Value| match value {
        Value::Integer(number) => *number as f64,
        value => value.as_float().unwrap_or_default(),
    };
    let changes = changes(written, config).unwrap_or_default();
    let written = as_table(written).unwrap_or_default();
    let problem = |(section, key, limit): (String, String, Value)| {
        let value = written.get(&section)?.get(&key)?;
        let how = if number(value) > number(&limit) {
            "much"
        } else {
            "little"
        };
        Some(ConfigProblem {
            key: format!("{section}.{key}"),
            reason: format!("{value} is too {how}; using {limit}"),
        })
    };
    changes.into_iter().filter_map(problem).collect()
}

/// The text of a configuration in which something was changed.
#[derive(Debug)]
pub struct Rewritten {
    pub text: String,
    /// Its shape did not allow for that, so it was written anew. Its settings are the same, but its
    /// comments are gone, as is whatever else is no setting.
    pub is_anew: bool,
}

/// `text` with the settings that differ between `from` and `to` changed in place, so comments,
/// order and everything else in it stay as they were.
pub fn write_changes(text: &str, from: &Config, to: &Config) -> Result<Rewritten, ConfigError> {
    let changes = changes(from, to)?;
    if changes.is_empty() {
        return Ok(Rewritten {
            text: text.into(),
            is_anew: false,
        });
    }
    let wanted = changed(&ConfigFile::read(text).config, &changes)?;
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    for (section, key, value) in &changes {
        set_value(&mut lines, section, key, value);
    }
    lines.push(String::new());
    let edited = lines.join(if text.contains("\r\n") { "\r\n" } else { "\n" });
    let kept = ConfigFile::read(&edited);
    let is_anew = kept.unreadable || kept.config != wanted;
    Ok(Rewritten {
        text: if is_anew { wanted.render()? } else { edited },
        is_anew,
    })
}

/// `config` with the settings that differ between `from` and `to` as they are in `to`.
pub fn with_changes(config: &Config, from: &Config, to: &Config) -> Result<Config, ConfigError> {
    changed(config, &changes(from, to)?)
}

/// A setting by its section and key, with another value.
type Change = (String, String, Value);

fn changes(from: &Config, to: &Config) -> Result<Vec<Change>, ConfigError> {
    let before = as_table(from)?;
    let mut changes = Vec::new();
    for (section, keys) in as_table(to)? {
        let Value::Table(keys) = keys else { continue };
        for (key, value) in keys {
            if before.get(&section).and_then(|old| old.get(&key)) != Some(&value) {
                changes.push((section.clone(), key, value));
            }
        }
    }
    Ok(changes)
}

fn changed(config: &Config, changes: &[Change]) -> Result<Config, ConfigError> {
    let mut table = as_table(config)?;
    for (section, key, value) in changes {
        if let Some(Value::Table(keys)) = table.get_mut(section) {
            keys.insert(key.clone(), value.clone());
        }
    }
    Ok(table.try_into()?)
}

/// Every setting with its value as it is written in the file.
fn as_table(config: &Config) -> Result<Table, ConfigError> {
    Ok(config.render()?.parse()?)
}

/// Write `key = value` under `[section]`, over what sets it when there is something.
fn set_value(lines: &mut Vec<String>, section: &str, key: &str, value: &Value) {
    let is_header = |line: &String| line.trim_start().starts_with('[');
    let is_own = |line: &String| {
        // Some editors on Windows begin a file with this mark, which is seen nowhere.
        let line = line.strip_prefix('\u{feff}').unwrap_or(line);
        let name = without_comment(line).trim().strip_prefix('[');
        let name = name.and_then(|name| name.strip_suffix(']'));
        name.is_some_and(|name| name.trim() == section)
    };
    let Some(start) = lines.iter().position(is_own) else {
        if lines.last().is_some_and(|l| !l.trim().is_empty()) {
            lines.push(String::new());
        }
        lines.extend([format!("[{section}]"), format!("{key} = {value}")]);
        return;
    };
    let end = lines[start + 1..]
        .iter()
        .position(is_header)
        .map_or(lines.len(), |n| start + 1 + n);
    let sets_key = |line: &String| {
        line.split_once('=')
            .is_some_and(|(name, _)| name.trim() == key)
    };
    if let Some(first) = (start + 1..end).find(|at| sets_key(&lines[*at])) {
        // A list goes on until its brackets are closed.
        let is_whole = |last: &usize| lines[first..=*last].join("\n").parse::<Table>().is_ok();
        let last = (first..end).find(is_whole).unwrap_or(first);
        let code = without_comment(&lines[last]);
        let gap = &code[code.trim_end().len()..];
        let line = format!("{key} = {value}{gap}{}", &lines[last][code.len()..]);
        lines.splice(first..=last, [line]);
        return;
    }
    // The comments at the end may be about the next section.
    let is_setting = |line: &String| !line.trim().is_empty() && !line.trim().starts_with('#');
    let last = lines[start..end].iter().rposition(is_setting).unwrap_or(0);
    lines.insert(start + last + 1, format!("{key} = {value}"));
}

/// The part of a line of TOML before its comment.
fn without_comment(line: &str) -> &str {
    let mut quote = None;
    let mut escaped = false;
    for (at, c) in line.char_indices() {
        match quote {
            _ if escaped => escaped = false,
            Some('"') if c == '\\' => escaped = true,
            Some(open) if c == open => quote = None,
            Some(_) => {}
            None if c == '#' => return &line[..at],
            None if matches!(c, '"' | '\'') => quote = Some(c),
            None => {}
        }
    }
    line
}

/// Why `value` cannot be the setting `section.key`, in words for the person who wrote it.
pub fn problem_with(section: &str, key: &str, value: impl Into<Value>) -> Option<String> {
    let value = value.into();
    let alone = Table::from_iter([(
        section.to_string(),
        Value::Table(Table::from_iter([(key.to_string(), value.clone())])),
    )]);
    let config: Config = match alone.try_into() {
        Ok(config) => config,
        Err(err) => return Some(one_line(&err)),
    };
    if value.as_float().is_some_and(|v| !v.is_finite()) {
        return Some("it has to be a number".into());
    }
    let cut = |command: &CommandLine| command.words().err();
    match (section, key) {
        ("after_capture", "command") => return cut(&config.after_capture.command),
        ("ocr", "command") => return cut(&config.ocr.command),
        ("upload", "headers") => {
            return config
                .upload
                .headers
                .iter()
                .find_map(|header| header_problem(header));
        }
        _ => {}
    }
    let text = value.as_str()?;
    match (section, key) {
        (_, "save_dir") => folders::folder_problem(text),
        ("general", "filename_template") => filename::template_problem(text).map(Into::into),
        ("hotkeys", _) => Shortcut::parse(text).err().map(|err| err.to_string()),
        // Without one it is made out of the other.
        ("appearance", "clean_frame_custom_color_to") if text.is_empty() => None,
        (
            "appearance",
            "default_color" | "clean_frame_custom_color" | "clean_frame_custom_color_to",
        ) => Rgba8::from_hex(text)
            .is_none()
            .then(|| format!("\"{text}\" is not a color like #e5484d")),
        ("upload", "endpoint" | "public_base_url") => {
            let is_address = ["https://", "http://"]
                .iter()
                .any(|scheme| text.trim().to_ascii_lowercase().starts_with(scheme));
            (!text.trim().is_empty() && !is_address)
                .then(|| "an address begins with https:// or http://".into())
        }
        // The token itself does not belong in a file, nor on a screen.
        ("upload", "auth_header_env") => (!text.trim().is_empty()
            && !variables::is_name(text.trim()))
        .then(|| "this is the name of an environment variable, such as SHARE_TOKEN".into()),
        ("upload", "form_field") => text
            .contains(|c: char| c == '=' || c.is_control())
            .then(|| "a field of a form has a plain name, such as file".into()),
        _ => None,
    }
}

fn header_problem(header: &str) -> Option<String> {
    let name = header.split_once(':').map(|(name, _)| name.trim());
    let is_name = name.is_some_and(|name| {
        !name.is_empty()
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    });
    // Whatever is there instead may well be secret.
    (!is_name).then(|| "a header looks like X-Api-Key: $SHARE_KEY".into())
}

/// The part of a TOML error that says what is wrong, without the excerpt it draws around it.
fn one_line(err: &toml::de::Error) -> String {
    err.message()
        .lines()
        .next()
        .unwrap_or("it cannot be read")
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{CaptureEvent, ImageFormat};

    fn keys(file: &ConfigFile) -> Vec<&str> {
        file.problems.iter().map(|p| p.key.as_str()).collect()
    }

    #[test]
    fn one_bad_value_costs_only_itself() {
        let file = ConfigFile::read(
            "[general]\nfilename_template = \"kept\"\njpeg_quality = \"high\"\nformat = \"webp\"\n\n[capture]\nwindow_snap = false\n",
        );
        assert_eq!(file.config.general.filename_template, "kept");
        assert_eq!(file.config.general.format, ImageFormat::Webp);
        assert!(!file.config.capture.window_snap);
        assert_eq!(file.config.general.jpeg_quality, 92);
        assert_eq!(keys(&file), ["general.jpeg_quality"]);
        assert!(
            file.problems[0].to_string().ends_with("; using 92"),
            "{}",
            file.problems[0]
        );
        assert!(!file.unreadable);
    }

    #[test]
    fn unknown_names_are_reported_not_fatal() {
        let file = ConfigFile::read(
            "verbose = true\n[general]\nsave_dirr = \"/x\"\nshow_toast = false\n[pins]\na = 1\n",
        );
        assert!(!file.config.general.show_toast);
        assert_eq!(keys(&file), ["general.save_dirr", "pins", "verbose"]);
    }

    #[test]
    fn a_section_written_as_a_value_is_explained() {
        let file = ConfigFile::read("capture = \"all\"\n");
        assert_eq!(
            file.problems[0].to_string(),
            "capture: this is a section, write it as [capture]"
        );
    }

    #[test]
    fn values_that_parse_but_mean_nothing_are_caught() {
        let file = ConfigFile::read(
            "[general]\nfilename_template = \"100%\"\n[appearance]\nveil_opacity = nan\ndefault_color = \"reddish\"\ndefault_stroke_width = inf\n",
        );
        assert_eq!(
            keys(&file),
            [
                "appearance.default_color",
                "appearance.default_stroke_width",
                "appearance.veil_opacity",
                "general.filename_template"
            ]
        );
        assert_eq!(file.config, Config::default());
    }

    #[test]
    fn a_value_that_means_nothing_is_explained() {
        for (section, line, reason) in [
            (
                "general",
                "save_dir = \"~other/x\"",
                "Veil does not know where the home of ~other/x is: write the whole path",
            ),
            (
                "after_capture",
                "command = \"share 'my file\"",
                "there is a ' without its pair",
            ),
            ("ocr", "command = \"'ocr\"", "there is a ' without its pair"),
            (
                "hotkeys",
                "pin = \"Hyper+P\"",
                "there is no key called “Hyper”",
            ),
            (
                "upload",
                "endpoint = \"files.example.com\"",
                "an address begins with https:// or http://",
            ),
            (
                "upload",
                "auth_header_env = \"Bearer sk-123\"",
                "this is the name of an environment variable, such as SHARE_TOKEN;",
            ),
            (
                "upload",
                "headers = [\"X-Album: 7\", \"sk-123\"]",
                "a header looks like X-Api-Key: $SHARE_KEY;",
            ),
            (
                "upload",
                "form_field = \"file=@x\"",
                "a field of a form has a plain name, such as file;",
            ),
        ] {
            let file = ConfigFile::read(&format!("[{section}]\n{line}\n"));
            assert_eq!(file.problems.len(), 1, "{line}");
            let told = &file.problems[0].reason;
            assert!(told.starts_with(reason), "{told}");
            assert_eq!(file.config, Config::default());
        }
    }

    #[test]
    fn what_was_set_for_a_part_that_is_gone_is_no_problem() {
        let file = ConfigFile::read("[syl]\nenabled = false\nprompt = \"x\"\n");
        assert_eq!(file, ConfigFile::default());
        // Its owner may still want it: only what is changed in Settings is touched.
        let text = "[syl]\nenabled = false\n\n[general]\nformat = \"webp\"\n";
        let written = rewritten(text, |config| config.general.format = ImageFormat::Jpeg);
        assert_eq!(written, text.replace("webp", "jpeg"));
    }

    #[test]
    fn a_list_is_changed_in_place() {
        let text = "[after_capture]\non = [\"save\"] # and no more\ncommand = [\"a\", \"b c\"]\n";
        let written = rewritten(text, |config| {
            config.after_capture.on.push(CaptureEvent::Record);
        });
        assert_eq!(
            written,
            text.replace("[\"save\"]", "[\"save\", \"record\"]")
        );
    }

    #[test]
    fn a_list_over_several_lines_costs_nothing_else() {
        let list = "[\n  \"X-Album: 7\", # the [new] one\n\n  \"X-From: veil\",\n] # two";
        let text = format!(
            "# mine\n[ upload ] # to the server\nmethod = \"PUT\"\nheaders = {list}\nform_field = \
             \"file\"\n\n[of_another_program]\nkey = 1\n"
        );
        let written = rewritten(&text, |config| {
            config.upload.headers.pop();
        });
        assert_eq!(written, text.replace(list, "[\"X-Album: 7\"] # two"));
    }

    #[test]
    fn a_file_that_is_not_toml_is_flagged_so_nobody_overwrites_it() {
        let file = ConfigFile::read("[general\nsave_dir = ~/x\n");
        assert!(file.unreadable);
        assert_eq!(file.config, Config::default());
        assert!(
            file.problems[0]
                .to_string()
                .starts_with("this is not valid TOML: ")
        );
    }

    fn rewritten(text: &str, change: impl FnOnce(&mut Config)) -> String {
        let from = ConfigFile::read(text).config;
        let mut to = from.clone();
        change(&mut to);
        let written = write_changes(text, &from, &to).unwrap();
        assert!(!written.is_anew, "{text}");
        assert_eq!(ConfigFile::read(&written.text).config, to, "{written:?}");
        written.text
    }

    #[test]
    fn saving_changes_only_the_lines_of_what_changed() {
        let text = "# Mine\n[general]\nformat = \"png\"   # crisp # really\nsave_dir = \"~/a # b\"\n\n[capture]\nwindow_snap = true\n";
        let written = rewritten(text, |c| {
            c.general.format = ImageFormat::Webp;
            c.general.save_dir = "~/c".into();
            c.general.show_toast = false;
            c.ocr.enabled = false;
        });
        assert_eq!(
            written,
            "# Mine\n[general]\nformat = \"webp\"   # crisp # really\nsave_dir = \"~/c\"\nshow_toast = false\n\n[capture]\nwindow_snap = true\n\n[ocr]\nenabled = false\n"
        );
    }

    #[test]
    fn what_is_new_goes_to_its_section_and_not_to_the_comment_of_the_next() {
        let text = "[general]\nformat = \"webp\"\n\n# My recordings\n[record]\n\n# fps = 24\n";
        let written = rewritten(text, |c| {
            c.general.show_toast = false;
            c.record.fps = 30;
        });
        assert_eq!(
            written,
            "[general]\nformat = \"webp\"\nshow_toast = false\n\n# My recordings\n[record]\nfps = \
             30\n\n# fps = 24\n"
        );
    }

    #[test]
    fn saving_without_changes_leaves_the_text_alone() {
        for text in [
            "",
            "# nothing yet",
            "[general]\n  format=\"webp\"\n\n\n[hotkeys]\n",
        ] {
            assert_eq!(rewritten(text, |_| {}), text);
        }
    }

    #[test]
    fn saving_keeps_windows_line_ends_and_short_numbers() {
        let written = rewritten("[appearance]\r\nveil_opacity = 0.5\r\n", |c| {
            c.appearance.veil_opacity = 0.48
        });
        assert_eq!(written, "[appearance]\r\nveil_opacity = 0.48\r\n");
    }

    /// Some editors on Windows begin a file with it, and nobody sees it.
    #[test]
    fn a_byte_order_mark_is_no_trouble() {
        let text = "\u{feff}[general]\n# mine\nformat = \"webp\"\n";
        let file = ConfigFile::read(text);
        assert_eq!(file.problems, []);
        assert_eq!(file.config.general.format, ImageFormat::Webp);
        let written = rewritten(text, |c| c.general.format = ImageFormat::Png);
        assert_eq!(written, text.replace("webp", "png"));
    }

    #[test]
    fn saving_keeps_what_changed_in_the_file_meanwhile() {
        let opened = Config::default();
        let mut to = opened.clone();
        to.general.show_toast = false;
        let edited_since = "[general]\nformat = \"webp\" # by hand\n";
        let written = write_changes(edited_since, &opened, &to).unwrap();
        assert_eq!(
            written.text,
            "[general]\nformat = \"webp\" # by hand\nshow_toast = false\n"
        );
        let since = ConfigFile::read(edited_since).config;
        let both = with_changes(&since, &opened, &to).unwrap();
        assert_eq!(both, ConfigFile::read(&written.text).config);
    }

    #[test]
    fn saving_over_a_mistake_replaces_it_and_keeps_the_rest() {
        let written = rewritten(
            "[general]\njpeg_quality = \"high\"\nformat = \"webp\"\n",
            |c| c.general.jpeg_quality = 80,
        );
        assert_eq!(written, "[general]\njpeg_quality = 80\nformat = \"webp\"\n");
    }

    #[test]
    fn unusual_shapes_are_written_anew_rather_than_broken() {
        for text in [
            "general.format = \"webp\"\n",
            "general = { format = \"webp\" }\n",
            "[\"general\"]\nformat = \"webp\"\n",
        ] {
            let from = ConfigFile::read(text).config;
            let mut to = from.clone();
            to.general.format = ImageFormat::Jpeg;
            to.general.save_dir = "C:\\shots \"new\"".into();
            let written = write_changes(text, &from, &to).unwrap();
            assert!(written.is_anew, "{text}");
            assert_eq!(ConfigFile::read(&written.text).config, to);
        }
        let over_two_lines = "[general]\nsave_dir = \"\"\"\n~/x\"\"\"\nformat = \"webp\"\n";
        let written = rewritten(over_two_lines, |c| c.general.save_dir = "~/y".into());
        assert_eq!(
            written,
            "[general]\nsave_dir = \"~/y\"\nformat = \"webp\"\n"
        );
    }

    #[test]
    fn a_number_beyond_its_limits_is_told() {
        let file = ConfigFile::read(
            "[general]\njpeg_quality = 101\n[record]\nfps = 1\n[appearance]\nveil_opacity = 1.5\n",
        );
        let told: Vec<_> = file.problems.iter().map(ToString::to_string).collect();
        assert_eq!(
            told,
            [
                "appearance.veil_opacity: 1.5 is too much; using 0.92",
                "general.jpeg_quality: 101 is too much; using 100",
                "record.fps: 1 is too little; using 10",
            ]
        );
    }

    // The shortcuts are others on Windows, which the example only mentions.
    #[cfg(not(target_os = "windows"))]
    #[test]
    fn the_example_has_every_setting_the_way_it_is_without_a_file() {
        let example = include_str!("../../../config.example.toml");
        assert_eq!(ConfigFile::read(example), ConfigFile::default());
        let written: Table = example.parse().unwrap();
        for (section, keys) in as_table(&Config::default()).unwrap() {
            for key in keys.as_table().unwrap().keys() {
                let has_it = written
                    .get(&section)
                    .is_some_and(|keys| keys.get(key).is_some());
                assert!(has_it, "{section}.{key} is not in the example");
            }
        }
    }

    #[test]
    fn what_the_settings_of_the_first_version_wrote_is_read_without_a_word() {
        let file = ConfigFile::read(
            r##"
[general]
save_dir = "~/Pictures/Screenshots"
filename_template = "%Y-%m-%d_%H-%M-%S"
format = "png"
jpeg_quality = 92
export_scale = "native"
copy_after_save = true
show_toast = true
escape_always_cancels = false

[capture]
include_cursor = false
window_snap = true
loupe_enabled = true
magnifier_zoom = 10

[appearance]
theme = "system"
veil_opacity = 0.48
default_color = "#e5484d"
default_stroke_width = 3.5
redact_mode = "pixelate"
pixelate_block_px = 12
blur_radius = 10
clean_frame = false
clean_frame_padding = 32

[record]
save_dir = "~/Videos/Recordings"
fps = 60
gif_fps = 15
audio = "system"

[hotkeys]
enabled = true
capture = "Print"
screen = "Shift+Print"
window = "Ctrl+Print"
pin = "Super+Shift+P"
restore_pins = "Super+Shift+G"

[syl]
enabled = true
prompt = "Analyze this screenshot concisely:"

[ocr]
enabled = false
command = "tesseract stdin stdout --psm 6"

[upload]
enabled = false
endpoint = ""
method = "PUT"
auth_header_env = "VEIL_UPLOAD_AUTH"
public_base_url = ""
response_url_field = "url"
"##,
        );
        assert_eq!(file.problems, []);
        assert_eq!(file.config.general.save_dir, "~/Pictures/Screenshots");
        assert_eq!(file.config.capture.magnifier_zoom, 10);
        assert!(!file.config.ocr.enabled);
    }

    #[test]
    fn a_good_file_has_nothing_to_report() {
        let rendered = Config::default().render().unwrap();
        for text in ["", "# only a comment\n", rendered.as_str()] {
            assert_eq!(ConfigFile::read(text), ConfigFile::default());
        }
    }
}
